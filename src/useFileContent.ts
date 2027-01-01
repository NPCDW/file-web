import { computed, onUnmounted, reactive, ref, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'
import { api, ApiError, messageOf, writeNotice, writeOutcome, pathUrl } from './api.ts'
import type { Entry, Settings } from './api.ts'
import { formatSize, routeEntry, textLimit } from './files.ts'
import type { OpenIntent } from './files.ts'
import type { Details, DialogRef, Editor, Preview } from './workspaceDialog.ts'

export function useFileContent(options: {
  dialog: DialogRef
  settings: Ref<Settings | null>
  revision(): number
  openDirectory(path: string): void
  refresh(): void
  flash(message: string, error?: boolean): void
}) {
  const { dialog, settings, revision: currentRevision, openDirectory, refresh, flash } = options
  const draft = shallowRef<Editor | null>(null)
  const downloading = ref(false)
  const hasChanges = (editor: Editor) => editor.text !== editor.savedText
  const dirty = computed(() => Boolean((dialog.value?.kind === 'editor' && hasChanges(dialog.value)) || draft.value))

  async function openDetails(entry: Entry) {
    const panel = reactive<Details>({ kind: 'details', entry, loading: true, error: '' })
    dialog.value = panel
    try {
      panel.entry = await api.info(entry.path)
    } catch (reason) {
      panel.error = messageOf(reason)
    } finally {
      panel.loading = false
    }
  }

  async function loadContent(panel: Preview | Editor) {
    const limits = settings.value?.preferences
    if (!limits) return
    const asText = panel.kind === 'editor' && panel.asText
    const intent = panel.kind === 'preview' ? 'preview' : asText ? 'open' : 'edit'
    panel.gated = false
    panel.error = ''
    if (routeEntry(panel.entry, intent, limits).kind === 'details') {
      if (asText) return openDetails(panel.entry)
      panel.error = '此文件超出当前的在线预览或编辑上限，可以下载后打开。'
      return
    }
    if (panel.kind === 'preview' && panel.entry.preview !== 'text') return
    const revision = currentRevision()
    const isCurrent = () => revision === currentRevision() && dialog.value === panel
    panel.loading = true
    try {
      const result = await api.text(panel.entry.path, asText)
      if (!isCurrent()) return
      const limit = textLimit((settings.value?.preferences ?? limits).maxBytes)
      if (new Blob([result.text]).size > limit) {
        if (asText) return openDetails(panel.entry)
        throw new Error(`此文件超出 ${formatSize(limit)} 的文本上限，可以下载后打开。`)
      }
      panel.text = result.text
      if (panel.kind === 'editor') {
        panel.savedText = result.text
        panel.version = result.version
      }
    } catch (reason) {
      if (!isCurrent()) return
      if (asText && reason instanceof ApiError && [413, 415, 422].includes(reason.status)) return openDetails(panel.entry)
      panel.error = messageOf(reason)
    } finally {
      panel.loading = false
    }
  }

  function confirmOpen() {
    const panel = dialog.value
    if ((panel?.kind === 'preview' || panel?.kind === 'editor') && panel.gated) void loadContent(panel)
  }

  async function mediaFailed() {
    const panel = dialog.value
    if (panel?.kind !== 'preview' || panel.error) return
    try {
      await api.session()
      panel.error = '无法播放或显示这个文件。可以下载后用本地应用打开。'
    } catch (reason) {
      panel.error = messageOf(reason)
    }
  }

  function openEntry(entry: Entry, intent: OpenIntent = 'open') {
    const limits = settings.value?.preferences
    if (!limits) return
    const route = routeEntry(entry, intent, limits)
    if (route.kind === 'directory') openDirectory(entry.path)
    else if (route.kind === 'details') void openDetails(entry)
    else {
      const base = { entry, gated: route.gated, text: '', loading: false, error: '' }
      const panel = route.kind === 'preview' ? reactive<Preview>({ ...base, kind: 'preview', page: 0 })
        : reactive<Editor>({ ...base, kind: 'editor', asText: route.kind === 'try-text', savedText: '', version: null, saving: false, discard: false })
      dialog.value = panel
      if (!panel.gated) void loadContent(panel)
    }
  }

  async function saveEditor() {
    const panel = dialog.value
    const limits = settings.value?.preferences
    if (!limits || panel?.kind !== 'editor' || panel.saving || panel.writeBlocked || panel.discard || panel.version === null || !hasChanges(panel)) return
    const size = new Blob([panel.text]).size
    const limit = textLimit(limits.maxBytes)
    if (size > limit) { panel.error = `文本不能超过 ${formatSize(limit)}。请缩短内容后重试。`; return }
    panel.saving = true
    panel.error = ''
    const revision = currentRevision()
    const submitted = panel.text
    try {
      const { version, ...entry } = await api.save(panel.entry.path, submitted, panel.version, panel.asText)
      if (revision !== currentRevision()) return
      panel.entry = entry
      panel.savedText = submitted
      panel.version = version
      if (dialog.value === panel) {
        flash('文件已保存。')
        refresh()
      }
    } catch (reason) {
      if (revision !== currentRevision()) return
      panel.writeBlocked = writeOutcome(reason) !== 'notApplied'
      if (panel.writeBlocked) {
        panel.error = writeNotice(reason, [panel.entry.path]) + ' 请保留编辑内容，关闭后重新打开文件核对。'
        if (dialog.value === panel) refresh()
      } else panel.error = reason instanceof ApiError && reason.status === 409
        ? '文件已有更新，未覆盖服务器版本。请复制当前编辑内容后重新打开文件。' : messageOf(reason)
    } finally {
      if (revision === currentRevision()) panel.saving = false
    }
  }

  async function download(entry: Entry) {
    if (entry.kind !== 'file' || downloading.value) return
    const revision = currentRevision()
    downloading.value = true
    try {
      const file = await api.info(entry.path)
      if (revision !== currentRevision()) return
      if (file.kind !== 'file') throw new Error('该项目已不是普通文件，无法下载。')
      const link = document.createElement('a')
      link.href = pathUrl('download', file.path)
      link.download = file.name
      link.hidden = true
      document.body.append(link)
      link.click()
      link.remove()
    } catch (reason) {
      if (revision === currentRevision()) {
        const panel = dialog.value
        if ((panel?.kind === 'preview' || panel?.kind === 'details' || panel?.kind === 'editor') && panel.entry.path === entry.path) {
          panel.error = messageOf(reason)
        } else {
          flash(messageOf(reason), true)
        }
      }
    } finally {
      if (revision === currentRevision()) downloading.value = false
    }
  }

  function preventUnload(event: BeforeUnloadEvent) { event.preventDefault(); event.returnValue = true }
  watch(dirty, value => {
    if (value) window.addEventListener('beforeunload', preventUnload)
    else window.removeEventListener('beforeunload', preventUnload)
  }, { flush: 'sync' })

  onUnmounted(() => window.removeEventListener('beforeunload', preventUnload))

  function confirmDiscard() {
    const panel = dialog.value
    if (panel?.kind !== 'editor' || !hasChanges(panel)) return false
    panel.discard = true
    return true
  }

  function endSession(expired: boolean) {
    const panel = dialog.value
    if (expired && panel?.kind === 'editor' && hasChanges(panel)) {
      draft.value = panel
      panel.saving = false
      panel.discard = false
    } else if (!expired) {
      draft.value = null
    }
    downloading.value = false
    return draft.value ? '会话已过期。请重新登录以继续编辑，未保存的内容仍在此页面中。' : '会话已过期，请重新登录。'
  }

  function restoreDraft() {
    if (!draft.value) return
    dialog.value = draft.value
    draft.value = null
  }

  return { dirty, downloading, openEntry, openDetails, confirmOpen, mediaFailed, saveEditor, download, confirmDiscard, endSession, restoreDraft }
}
