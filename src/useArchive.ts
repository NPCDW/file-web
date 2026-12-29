import { reactive, ref, shallowRef } from 'vue'
import { api, ApiError, archiveDownloadUrl, messageOf } from './api.ts'
import type { Ref } from 'vue'
import type { Entry } from './api.ts'
import type { ArchiveForm, DialogRef } from './workspaceDialog.ts'
import type { useDirectoryListing } from './useDirectoryListing.ts'
import type { useWorkspaceSelection } from './workspaceSelection.ts'
import type { ArchiveFormat } from './api.ts'

export type ArchiveTask = { format: ArchiveFormat } & (
  { state: 'preparing'; id: string } |
  { state: 'handed-off' | 'expired' } |
  { state: 'ready'; filename: string; href: string; expiresAt: number } |
  { state: 'failed'; error: string }
)

const pollInterval = 1500

function waitForPoll(signal: AbortSignal) {
  return new Promise<void>(resolve => {
    if (signal.aborted) { resolve(); return }
    const timer = setTimeout(finish, pollInterval)
    function finish() {
      clearTimeout(timer)
      signal.removeEventListener('abort', finish)
      resolve()
    }
    signal.addEventListener('abort', finish, { once: true })
  })
}

function uncertain(reason: unknown) {
  return reason instanceof ApiError
    && (reason.status === 0 || [408, 502, 504].includes(reason.status) || (reason.status >= 200 && reason.status < 300))
}

export function useArchive(active: () => boolean, revision: () => number, flash: (message: string) => void) {
  const task = shallowRef<ArchiveTask | null>(null)
  const busy = ref(false)
  let controller: AbortController | undefined
  let expiryTimer: ReturnType<typeof setTimeout> | undefined

  function clear() {
    controller?.abort()
    controller = undefined
    busy.value = false
    clearTimeout(expiryTimer)
    expiryTimer = undefined
    task.value = null
  }

  function dismiss() {
    const preparing = task.value?.state === 'preparing'
    clear()
    if (preparing) flash('已停止跟踪，服务器可能仍在准备压缩包。')
  }

  function downloadStarted() {
    if (task.value?.state === 'ready') flash('下载请求已交给浏览器。若下载未开始，可以再次点击。')
  }

  async function create(paths: string[], format: ArchiveFormat) {
    if (!active() || busy.value || task.value?.state === 'ready') return
    clear()
    const currentRevision = revision()
    const requestController = new AbortController()
    const { signal } = requestController
    controller = requestController
    busy.value = true
    const id = crypto.randomUUID()
    task.value = { format, state: 'preparing', id }
    const current = () => active() && revision() === currentRevision && controller === requestController && !signal.aborted
    let submitted = false
    try {
      while (current() && !submitted) {
        try {
          const created = await api.createArchive(paths, format, id, signal)
          if (created?.id !== id) throw new Error('文件服务未返回有效的任务编号。')
          submitted = true
        } catch (reason) {
          if (!uncertain(reason)) throw reason
          await waitForPoll(signal)
        }
      }
      while (current()) {
        await waitForPoll(signal)
        if (!current()) return
        let status
        try {
          status = await api.archiveStatus(id, signal)
        } catch (reason) {
          if (uncertain(reason)) continue
          if (reason instanceof ApiError && reason.status === 404) {
            task.value = { format, state: 'expired' }
            return
          }
          throw reason
        }
        if (!current()) return
        if (status?.state === 'ready' && typeof status.filename === 'string' && status.filename) {
          const expiresAt = Number.isFinite(status.expiresAt) ? status.expiresAt : Date.now() + 15 * 60 * 1000
          const ready: ArchiveTask = { format, state: 'ready', filename: status.filename, href: archiveDownloadUrl(id), expiresAt }
          task.value = ready
          expiryTimer = setTimeout(() => {
            if (revision() === currentRevision && task.value === ready) task.value = { format, state: 'expired' }
          }, Math.max(0, expiresAt - Date.now()))
          return
        }
        if (status?.state === 'failed') {
          task.value = { format, state: 'failed', error: status.error || '服务器未能生成压缩包。' }
          return
        }
        if (status?.state !== 'preparing') throw new Error('文件服务未返回有效的压缩任务状态。')
      }
    } catch (reason) {
      if (current()) task.value = { format, state: 'failed', error: (submitted ? '无法查询任务进度' : '未能开始压缩任务') + '：' + messageOf(reason) }
    } finally {
      if (controller === requestController) {
        controller = undefined
        busy.value = false
      }
    }
  }

  return { task, busy, clear, create, dismiss, downloadStarted }
}

export const archiveSelectionLimit = 256

export function useArchiveDialog(options: {
  dialog: DialogRef
  dialogBusy: Ref<boolean>
  active(): boolean
  revision(): number
  listing: Pick<ReturnType<typeof useDirectoryListing>, 'entries' | 'loading' | 'listError'>
  selection: Pick<ReturnType<typeof useWorkspaceSelection>, 'selectedEntries' | 'isSelected'>
  flash(message: string): void
}) {
  const { dialog, dialogBusy, active, revision, selection, flash } = options
  const { entries, loading, listError } = options.listing
  const archive = useArchive(active, revision, flash)
  const archiveTask = archive.task

  function startArchive(entry?: Entry) {
    if (!active() || loading.value || listError.value || archive.busy.value || dialogBusy.value || archiveTask.value?.state === 'preparing' || archiveTask.value?.state === 'ready') return
    if (entry && entry.kind !== 'directory') return
    const paths = entry ? [entry.path] : selection.selectedEntries.value.map(item => item.path)
    if (!paths.length || paths.length > archiveSelectionLimit) return
    dialog.value = reactive<ArchiveForm>({ kind: 'archive', entry, paths, format: 'zip', error: '' })
  }

  async function submitArchive() {
    const panel = dialog.value
    if (panel?.kind !== 'archive' || archive.busy.value || !active() || loading.value) return
    const { entry, paths, format } = panel
    const unavailable = entry
      ? !entries.value.some(item => item.path === entry.path && item.kind === 'directory')
      : paths.some(target => !selection.isSelected(target))
    if (listError.value || unavailable) {
      panel.error = '部分项目已不可用，请关闭后重新选择。'
      return
    }
    dialog.value = null
    await archive.create(paths, format)
  }

  return { archiveTask, startArchive, submitArchive, archiveDownloadStarted: archive.downloadStarted, dismissArchive: archive.dismiss, clear: archive.clear }
}
