import { computed, onMounted, onUnmounted, reactive, ref, shallowRef, watch } from 'vue'
import { api, ApiError, archiveDownloadUrl, messageOf, pathUrl, renewAuthEpoch, setUnauthorizedHandler } from './api'
import type { ArchiveFormat, Entry, Settings, SettingsPatch, StorageInfo, TransferMode, TransferPolicy } from './api'
import { collator, formatSize, joinPath, navigationPath, parentPath, routeEntry, textLimit, typeLabel, validateName, validatePath } from './files'
import type { OpenIntent } from './files'
import { canMoveEntries, isAncestorDirectory } from './useEntryDrag'
import type { EntryTarget } from './useEntryDrag'
import { uploadFolderContents } from './folderUpload'
import type { UploadMode } from './uploadSelection'
import { batchSummary, runBatch } from './workspaceBatch'
import type { BatchMode, BatchOutcome } from './workspaceBatch'
import { useWorkspaceSelection } from './workspaceSelection'
import { applyConflictPolicy, checkTransfers, runCheckedTransfers } from './workspaceTransfer'
import type { TransferCheck } from './workspaceTransfer'

export type Operation = 'new-folder' | 'new-file' | 'rename' | 'move' | 'copy'
export type SortKey = 'name' | 'type' | 'size' | 'date'
type Surface = { entry: Entry; loading: boolean; error: string }
type Details = Surface & { kind: 'details' }
type Content = Surface & { gated: boolean }
type Preview = Content & { kind: 'preview'; text: string; page: number }
type Editor = Content & { kind: 'editor'; asText: boolean; text: string; savedText: string; version: string | null; saving: boolean; discard: boolean }
type OperationForm = { kind: 'operation'; mode: Exclude<Operation, TransferMode>; entry?: Entry; value: string; pending: boolean; error: string }
type DeleteForm = { kind: 'delete'; entry: Entry; pending: boolean; error: string }
type BatchProgress = { name: string; done: number; total: number }
type BatchForm = {
  kind: 'batch'; entries: Entry[]; pending: boolean; error: string
  progress: BatchProgress | null; outcomes: BatchOutcome[] | null
}
type TransferForm = {
  kind: 'transfer'; mode: TransferMode; entries: Entry[]; from: string; batch: boolean; directory: string; name: string
  pending: boolean; error: string; target: string; progress: BatchProgress | null; outcomes: BatchOutcome[] | null
  checks: TransferCheck[]; applyToAll: boolean; dropped: boolean
}
type ArchiveForm = { kind: 'archive'; entry?: Entry; paths: string[]; format: ArchiveFormat; error: string }
type UploadForm = { kind: 'upload'; mode: UploadMode }
type Dialog = Details | Preview | Editor | OperationForm | DeleteForm | BatchForm | TransferForm | ArchiveForm | UploadForm
type UploadProgress = { phase: 'directory' | 'file'; name: string; done: number; total: number }
type ArchiveTask = { format: ArchiveFormat } & (
  { state: 'preparing' | 'handed-off' | 'expired' } | { state: 'ready'; filename: string; href: string } | { state: 'failed'; error: string }
)

export const operationLabel: Record<Operation, string> = {
  'new-folder': '新建文件夹', 'new-file': '新建文件', rename: '重命名', move: '移动', copy: '复制',
}

export const archiveSelectionLimit = 256
const archivePollInterval = 1500
const archiveReadyLifetime = 15 * 60 * 1000

function waitForArchivePoll(signal: AbortSignal) {
  return new Promise<void>(resolve => {
    if (signal.aborted) { resolve(); return }
    const timer = setTimeout(finish, archivePollInterval)
    function finish() {
      clearTimeout(timer)
      signal.removeEventListener('abort', finish)
      resolve()
    }
    signal.addEventListener('abort', finish, { once: true })
  })
}

export function useWorkspace() {
  const settings = shallowRef<Settings | null>(null)
  const settingsLoading = ref(false)
  const settingsError = ref('')
  const settingsSaving = ref(false)
  const session = ref<'checking' | 'login' | 'active'>('checking')
  const token = ref('')
  const loginBusy = ref(false)
  const loginError = ref('')
  const logoutBusy = ref(false)
  const loginNotice = ref('')
  const path = ref('')
  const entries = shallowRef<Entry[]>([])
  const storage = shallowRef<StorageInfo | null>(null)
  const loading = ref(false)
  const listError = ref('')
  const filter = ref('')
  const sort = ref<{ key: SortKey; descending: boolean }>({ key: 'name', descending: false })
  const dialog = shallowRef<Dialog | null>(null)
  const draft = shallowRef<Editor | null>(null)
  const upload = ref<UploadProgress | null>(null)
  const uploadFailures = ref<string[]>([])
  const archiveTask = shallowRef<ArchiveTask | null>(null)
  let archiveController: AbortController | undefined
  let archiveExpiryTimer: ReturnType<typeof setTimeout> | undefined
  let archiveClickTimer: ReturnType<typeof setTimeout> | undefined
  const downloading = ref(false)
  const toast = ref<{ text: string; error: boolean } | null>(null)
  let timer: ReturnType<typeof setTimeout> | undefined
  let listSequence = 0
  let storageSequence = 0
  let sessionRevision = 0

  const active = () => session.value === 'active'
  const hasChanges = (editor: Editor) => editor.text !== editor.savedText
  const dirty = computed(() => Boolean((dialog.value?.kind === 'editor' && hasChanges(dialog.value)) || draft.value))
  const directoryCount = computed(() => entries.value.filter(entry => entry.kind === 'directory').length)
  const crumbs = computed(() => {
    let current = ''
    return path.value ? path.value.split('/').map(name => ({ name, path: current = joinPath(current, name) })) : []
  })
  const visibleEntries = computed(() => {
    const query = filter.value.trim().toLocaleLowerCase()
    const { key, descending } = sort.value
    return entries.value.filter(entry => !query || entry.name.toLocaleLowerCase().includes(query)).sort((a, b) => {
      if (a.kind === 'directory' && b.kind !== 'directory') return -1
      if (b.kind === 'directory' && a.kind !== 'directory') return 1
      const byName = collator.compare(a.name, b.name)
      const order = key === 'name' ? byName : key === 'size' ? a.size - b.size
        : key === 'date' ? a.modifiedAt - b.modifiedAt : collator.compare(typeLabel(a), typeLabel(b))
      return (order || byName) * (descending ? -1 : 1)
    })
  })
  const selection = useWorkspaceSelection(() => visibleEntries.value, () => path.value, () => active() && !listError.value)
  const dialogBusy = computed(() => {
    const panel = dialog.value
    return panel?.kind === 'editor' ? panel.saving : Boolean(panel && 'pending' in panel && panel.pending)
  })
  const transferConflicts = computed(() => {
    const panel = dialog.value
    return panel?.kind === 'transfer' ? panel.checks.filter(item => item.state === 'conflict') : []
  })
  const pendingTransferConflicts = computed(() => transferConflicts.value.filter(item => !item.policy))
  const transferConflict = computed(() => pendingTransferConflicts.value[0])

  function flash(text: string, error = false) {
    if (timer) clearTimeout(timer)
    toast.value = { text, error }
    if (!error) timer = setTimeout(() => { toast.value = null }, 4500)
  }

  function endSession(expired = false, operationNotice = '') {
    const current = dialog.value
    if (expired && current?.kind === 'editor' && hasChanges(current)) {
      draft.value = current
      current.saving = false
      current.discard = false
    } else if (!expired) {
      draft.value = null
      path.value = ''
    }
    sessionRevision++
    renewAuthEpoch()
    listSequence++
    storageSequence++
    clearArchive()
    if (timer) clearTimeout(timer)
    entries.value = []
    storage.value = null
    settings.value = null
    settingsLoading.value = false
    settingsError.value = ''
    settingsSaving.value = false
    dialog.value = null
    toast.value = null
    upload.value = null
    uploadFailures.value = []
    downloading.value = false
    loading.value = false
    listError.value = ''
    filter.value = ''
    loginError.value = ''
    loginNotice.value = expired
      ? (draft.value ? '会话已过期。请重新登录以继续编辑，未保存的内容仍在此页面中。' : '会话已过期，请重新登录。') + operationNotice
      : ''
    session.value = 'login'
  }

  function beginSession() {
    sessionRevision++
    renewAuthEpoch()
    session.value = 'active'
    loginNotice.value = ''
    void loadSettings()
  }

  async function loadSettings() {
    if (!active() || settings.value || settingsLoading.value) return
    const revision = sessionRevision
    settingsLoading.value = true
    settingsError.value = ''
    try {
      const result = await api.settings()
      if (revision !== sessionRevision) return
      settings.value = result
      void load(path.value)
      if (draft.value) {
        dialog.value = draft.value
        draft.value = null
      }
    } catch (reason) {
      if (revision === sessionRevision) settingsError.value = messageOf(reason)
    } finally {
      if (revision === sessionRevision) settingsLoading.value = false
    }
  }

  async function connect() {
    const value = token.value.trim()
    if (!value || loginBusy.value) return
    loginBusy.value = true
    loginError.value = ''
    try {
      await api.login(value)
      token.value = ''
      beginSession()
    } catch (reason) {
      loginError.value = reason instanceof ApiError && reason.status === 401
        ? '访问令牌不正确，请确认后重试。' : messageOf(reason)
    } finally {
      loginBusy.value = false
    }
  }

  async function disconnect() {
    if (logoutBusy.value) return
    logoutBusy.value = true
    try {
      await api.logout()
      if (active()) endSession()
    } catch (reason) {
      if (active()) flash(messageOf(reason), true)
    } finally {
      logoutBusy.value = false
    }
  }

  async function persistSettings(build: (current: Settings) => SettingsPatch | Promise<SettingsPatch>) {
    const current = settings.value
    if (!current || !active()) throw new Error('尚未加载设置，请重试。')
    if (settingsSaving.value) throw new Error('正在保存其他设置，请稍后重试。')
    const revision = sessionRevision
    settingsSaving.value = true
    try {
      const changes = await build(current)
      if (revision !== sessionRevision) throw new Error('会话已更改，请重试。')
      const result = await api.patchSettings(changes)
      if (revision !== sessionRevision) throw new Error('会话已更改，请重试。')
      settings.value = result
      return result
    } finally {
      if (revision === sessionRevision) settingsSaving.value = false
    }
  }

  function updateSettings(changes: SettingsPatch) {
    return persistSettings(() => changes)
  }

  function addShortcut(target: string) {
    return persistSettings(async ({ preferences: { shortcuts } }) => {
      const problem = validatePath(target)
      if (problem) throw new Error(problem)
      if (shortcuts.includes(target)) throw new Error('此目录已在快捷目录中。')
      const entry = await api.info(target)
      if (entry.kind !== 'directory') throw new Error('只能将文件夹添加到快捷目录。')
      if (shortcuts.includes(entry.path)) throw new Error('此目录已在快捷目录中。')
      return { preferences: { shortcuts: [...shortcuts, entry.path] } }
    })
  }

  function selectDirectory(next: string) {
    if (next === path.value) return
    path.value = next
    entries.value = []
    filter.value = ''
  }

  async function loadStorage() {
    if (!active() || !settings.value) return
    const revision = sessionRevision
    const sequence = ++storageSequence
    try {
      const result = await api.storage()
      if (revision === sessionRevision && sequence === storageSequence) storage.value = result
    } catch {
      // Non-fatal: keep the last known disk usage if the storage query fails.
    }
  }

  async function load(next = path.value, nearest = false, stayOnError = false) {
    if (!active() || !settings.value) return
    const sequence = ++listSequence
    const deferDirectory = nearest || stayOnError
    if (!deferDirectory) {
      selectDirectory(next)
      listError.value = ''
    }
    loading.value = true
    void loadStorage()
    try {
      const result = await api.list(next, nearest)
      if (sequence !== listSequence) return
      if (deferDirectory) selectDirectory(result.directory.path)
      if (nearest && next !== result.directory.path) flash('已打开最近的父目录。')
      listError.value = ''
      entries.value = result.entries
    } catch (reason) {
      if (sequence !== listSequence) return
      if (deferDirectory) flash(messageOf(reason), true)
      else listError.value = messageOf(reason)
      if (stayOnError && next !== path.value) void load()
    } finally {
      if (sequence === listSequence) loading.value = false
    }
  }

  function navigate(input: string) {
    try {
      return load(navigationPath(input), true)
    } catch (reason) {
      flash(messageOf(reason), true)
    }
  }

  function changeSort(key: SortKey) {
    sort.value = { key, descending: sort.value.key === key ? !sort.value.descending : key === 'date' }
  }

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
    const revision = sessionRevision
    const isCurrent = () => revision === sessionRevision && dialog.value === panel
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
    if (route.kind === 'directory') void load(entry.path)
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
    if (!limits || panel?.kind !== 'editor' || panel.saving || panel.discard || panel.version === null || !hasChanges(panel)) return
    const size = new Blob([panel.text]).size
    const limit = textLimit(limits.maxBytes)
    if (size > limit) { panel.error = `文本不能超过 ${formatSize(limit)}。请缩短内容后重试。`; return }
    panel.saving = true
    panel.error = ''
    const submitted = panel.text
    try {
      const { version, ...entry } = await api.save(panel.entry.path, submitted, panel.version, panel.asText)
      panel.entry = entry
      panel.savedText = submitted
      panel.version = version
      if (dialog.value === panel) {
        flash('文件已保存。')
        void load()
      }
    } catch (reason) {
      panel.error = reason instanceof ApiError && reason.status === 409
        ? '文件已有更新，未覆盖服务器版本。请复制当前编辑内容后重新打开文件。' : messageOf(reason)
    } finally {
      panel.saving = false
    }
  }

  function startOperation(mode: Operation, entry?: Entry) {
    if (mode === 'move' || mode === 'copy') {
      if (entry) startTransfer(mode, [entry], false)
      return
    }
    dialog.value = reactive<OperationForm>({ kind: 'operation', mode, entry, pending: false, error: '', value: mode === 'rename' ? entry?.name ?? '' : '' })
  }

  async function submitOperation() {
    const panel = dialog.value
    if (panel?.kind !== 'operation' || panel.pending) return
    const form = panel.mode
    const value = panel.value
    panel.error = validateName(value)
    if (panel.error) return
    const entry = panel.entry
    const destination = joinPath(entry ? parentPath(entry.path) : path.value, value)
    if (entry && destination === entry.path) { panel.error = '请输入不同于原位置的名称或路径。'; return }
    panel.pending = true
    try {
      const result = form === 'rename' ? await api.move(entry!.path, destination)
        : await api.create(destination, form === 'new-folder' ? 'directory' : 'file')
      if (dialog.value !== panel) return
      dialog.value = null
      if (form === 'new-file') openEntry(result)
      flash(`${operationLabel[form]}成功：${result.name}`)
      void load()
    } catch (reason) {
      panel.error = reason instanceof ApiError && reason.status === 409 ? `目标已存在，没有覆盖原文件。 ${reason.message}` : messageOf(reason)
    } finally {
      panel.pending = false
    }
  }

  function startDelete(entry: Entry) {
    dialog.value = reactive<DeleteForm>({ kind: 'delete', entry, pending: false, error: '' })
  }

  async function confirmDelete() {
    const panel = dialog.value
    if (panel?.kind !== 'delete' || panel.pending) return
    panel.pending = true
    panel.error = ''
    try {
      await api.remove(panel.entry.path)
      if (dialog.value !== panel) return
      dialog.value = null
      flash(`已删除：${panel.entry.name}`)
      void load()
    } catch (reason) {
      panel.error = messageOf(reason)
    } finally {
      panel.pending = false
    }
  }

  function startBatch(mode: BatchMode) {
    const selected = selection.selectedEntries.value
    if (!active() || loading.value || listError.value || !selected.length || dialogBusy.value) return
    if (mode !== 'delete') {
      startTransfer(mode, selected, true)
      return
    }
    dialog.value = reactive<BatchForm>({ kind: 'batch', entries: selected, pending: false, error: '', progress: null, outcomes: null })
  }

  async function submitBatch() {
    const panel = dialog.value
    if (panel?.kind !== 'batch' || panel.pending || panel.outcomes || !active() || loading.value) return
    panel.error = ''
    if (listError.value || panel.entries.some(entry => !selection.isSelected(entry.path))) {
      panel.error = '部分项目已不可用，请关闭后重新选择。'
      return
    }
    const revision = sessionRevision
    const from = path.value
    const isCurrent = () => active() && revision === sessionRevision && dialog.value === panel
    panel.pending = true
    const { outcomes, stop } = await runBatch(panel.entries, {
      active: isCurrent,
      progress: current => { panel.progress = current },
      // Report the queue's counts before taking the user to sign in again on a 401.
      execute: entry => api.remove(entry.path, false),
    })
    if (!isCurrent()) return
    if (stop === 'unauthorized') {
      endSession(true, ` 批量操作已停止：${batchSummary(outcomes)}。`)
      return
    }
    if (stop === 'unknown') panel.error = '请求中断，已停止后续操作，不会自动重试。'
    panel.outcomes = outcomes
    panel.pending = false
    selection.clearSelection()
    if (from === path.value) void load()
    else void loadStorage()
  }

  async function moveEntriesTo(items: Entry[], target: EntryTarget, batch: boolean) {
    if (!active() || loading.value || listError.value || dialog.value || !items.length) return
    const current = new Map(visibleEntries.value.map(entry => [entry.path, entry]))
    const moving = items.flatMap(item => {
      const entry = current.get(item.path)
      return entry?.kind === item.kind ? [entry] : []
    })
    const ancestor = target.kind === 'directory' && isAncestorDirectory(path.value, target.path)
    if ((!ancestor && current.get(target.path)?.kind !== target.kind) || moving.length !== items.length) return
    if (!canMoveEntries(moving, target) || new Set(moving.map(entry => entry.path)).size !== moving.length) return
    if (!batch && moving.length !== 1) return
    if (batch && (selection.selectedCount.value !== moving.length || moving.some(entry => !selection.isSelected(entry.path)))) return
    startTransfer('move', moving, batch, target.path, true)
    await submitTransfer()
  }

  function startTransfer(mode: TransferMode, items: Entry[], batch: boolean, directory = path.value, dropped = false) {
    dialog.value = reactive<TransferForm>({
      kind: 'transfer', mode, entries: items, from: path.value, batch, directory: '/' + directory,
      name: batch ? '' : items[0].name, pending: false, error: '', target: '', progress: null, outcomes: null, checks: [], applyToAll: true, dropped,
    })
  }

  async function submitTransfer() {
    const panel = dialog.value
    if (panel?.kind !== 'transfer' || panel.pending || panel.checks.length || panel.outcomes || !active()) return
    panel.error = ''
    if (panel.batch && (listError.value || panel.entries.some(entry => !selection.isSelected(entry.path)))) {
      panel.error = '部分项目已不可用，请关闭后重新选择。'
      return
    }
    try {
      if (!panel.directory) throw new Error('请输入目标目录，根目录请填 /。')
      panel.target = navigationPath(panel.directory)
      const error = panel.batch ? '' : validateName(panel.name)
      if (error) throw new Error(error)
    } catch (reason) {
      panel.error = messageOf(reason)
      return
    }
    const items = panel.entries.map(({ path, name }) => ({
      path, name, destination: joinPath(panel.target, panel.batch ? name : panel.name),
    }))
    const isCurrent = () => active() && dialog.value === panel
    panel.pending = true
    const checks = await checkTransfers(items, {
      active: isCurrent,
      check: item => api.checkTransfer(panel.mode, item.path, item.destination),
    })
    if (!isCurrent()) return
    panel.checks = checks
    panel.pending = false
    if (!transferConflict.value) await executeTransfer(panel)
  }

  function resolveTransferConflict(policy: TransferPolicy) {
    const panel = dialog.value
    if (panel?.kind !== 'transfer' || panel.pending) return
    if (!applyConflictPolicy(panel.checks, policy, panel.batch && panel.applyToAll)) return
    panel.applyToAll = true
    if (!transferConflict.value) void executeTransfer(panel)
  }

  async function executeTransfer(panel: TransferForm) {
    const isCurrent = () => active() && dialog.value === panel
    panel.pending = true
    const result = await runCheckedTransfers(panel.checks, {
      active: isCurrent,
      progress: current => { panel.progress = current },
      execute: (item, policy) => api[panel.mode](item.path, item.destination, false, policy),
    })
    if (!isCurrent()) return
    panel.pending = false
    if (!result) return
    const { outcomes, stop } = result
    if (stop === 'unauthorized') {
      endSession(true, ` 操作已停止：${batchSummary(outcomes)}。`)
      return
    }
    if (stop === 'unknown') panel.error = '请求中断，已停止后续操作，不会自动重试。'
    panel.outcomes = outcomes
    if (outcomes.some(item => item.state === 'succeeded')) void loadStorage()
    if (panel.batch) selection.clearSelection()
    if (panel.dropped && outcomes.every(item => item.state === 'succeeded')) {
      flash(`已移动 ${outcomes.length} 项到 ${panel.directory}。`)
      closeDialog()
    }
  }

  function openTransferTarget() {
    const panel = dialog.value
    if (panel?.kind !== 'transfer' || !panel.outcomes || panel.pending) return
    dialog.value = null
    void load(panel.target, false, true)
  }

  function startArchive(entry?: Entry) {
    if (!active() || loading.value || listError.value || archiveController || dialogBusy.value) return
    if (entry && entry.kind !== 'directory') return
    const paths = entry ? [entry.path] : selection.selectedEntries.value.map(item => item.path)
    if (!paths.length || paths.length > archiveSelectionLimit) return
    dialog.value = reactive<ArchiveForm>({ kind: 'archive', entry, paths, format: 'zip', error: '' })
  }

  function clearArchive() {
    archiveController?.abort()
    archiveController = undefined
    clearTimeout(archiveExpiryTimer)
    clearTimeout(archiveClickTimer)
    archiveTask.value = null
  }

  function archiveDownloadStarted() {
    const task = archiveTask.value
    if (task?.state !== 'ready') return
    const revision = sessionRevision
    clearTimeout(archiveClickTimer)
    // Let the link's native activation happen before removing it from the page.
    archiveClickTimer = setTimeout(() => {
      if (revision !== sessionRevision || archiveTask.value !== task) return
      clearArchive()
      archiveTask.value = { format: task.format, state: 'handed-off' }
    }, 0)
  }

  function dismissArchive() {
    const preparing = archiveTask.value?.state === 'preparing'
    clearArchive()
    if (preparing) flash('已停止跟踪，服务器可能仍在准备压缩包。')
  }

  async function submitArchive() {
    const panel = dialog.value
    if (panel?.kind !== 'archive' || archiveController || !active() || loading.value) return
    const { entry, paths, format } = panel
    const unavailable = entry
      ? !entries.value.some(item => item.path === entry.path && item.kind === 'directory')
      : paths.some(target => !selection.isSelected(target))
    if (listError.value || unavailable) {
      panel.error = '部分项目已不可用，请关闭后重新选择。'
      return
    }
    dialog.value = null
    clearArchive()
    const revision = sessionRevision
    const controller = new AbortController()
    const { signal } = controller
    const isCurrent = () => active() && revision === sessionRevision && archiveController === controller && !signal.aborted
    archiveController = controller
    archiveTask.value = { format, state: 'preparing' }
    let submitted = false
    try {
      const task = await api.createArchive(paths, format, signal)
      if (!isCurrent()) return
      const id = task?.id
      if (typeof id !== 'string' || !id || id === '.' || id === '..') throw new Error('文件服务未返回有效的任务编号。')
      submitted = true
      while (isCurrent()) {
        await waitForArchivePoll(signal)
        if (!isCurrent()) return
        const status = await api.archiveStatus(id, signal)
        if (!isCurrent()) return
        if (status?.state === 'ready' && typeof status.filename === 'string' && status.filename) {
          const ready: ArchiveTask = { format, state: 'ready', filename: status.filename, href: archiveDownloadUrl(id) }
          archiveTask.value = ready
          archiveExpiryTimer = setTimeout(() => {
            if (revision === sessionRevision && archiveTask.value === ready) archiveTask.value = { format, state: 'expired' }
          }, archiveReadyLifetime)
          return
        }
        if (status?.state === 'failed') {
          archiveTask.value = { format, state: 'failed', error: status.error || '服务器未能生成压缩包。' }
          return
        }
        if (status?.state !== 'preparing') throw new Error('文件服务未返回有效的压缩任务状态。')
      }
    } catch (reason) {
      if (isCurrent()) {
        archiveTask.value = { format, state: 'failed', error: `${submitted ? '无法查询任务进度' : '未能开始压缩任务'}：${messageOf(reason)}` }
      }
    } finally {
      if (archiveController === controller) archiveController = undefined
    }
  }

  function closeDialog(discard = false) {
    if (dialogBusy.value) return
    const panel = dialog.value
    if (panel?.kind === 'editor' && !discard && hasChanges(panel)) {
      panel.discard = true
      return
    }
    dialog.value = null
    if (panel?.kind === 'transfer' && panel.outcomes) void load()
  }

  function startUpload(mode: UploadMode) {
    if (!active() || upload.value || dialog.value) return
    dialog.value = { kind: 'upload', mode }
  }

  function submitUpload(files: File[]) {
    const panel = dialog.value
    if (panel?.kind !== 'upload' || !files.length || upload.value || !active()) return
    dialog.value = null
    return panel.mode === 'folder' ? uploadFolder(files) : uploadFiles(files)
  }

  async function uploadFiles(files: File[]) {
    if (!files.length || upload.value || !active()) return
    const folder = path.value
    const revision = sessionRevision
    uploadFailures.value = []
    upload.value = { phase: 'file', total: files.length, done: 0, name: files[0].name }
    let successes = 0
    for (const file of files) {
      if (revision !== sessionRevision) return
      upload.value.name = file.name
      try {
        const problem = validateName(file.name)
        if (problem) throw new Error(problem)
        await api.upload(joinPath(folder, file.name), file)
        successes++
      } catch (reason) {
        if (revision !== sessionRevision) return
        uploadFailures.value.push(`${file.name}：${messageOf(reason)}`)
      }
      if (revision !== sessionRevision) return
      upload.value.done++
    }
    upload.value = null
    if (successes) flash(`已上传 ${successes} 个文件。`)
    if (folder === path.value) void load()
    else if (successes) void loadStorage()
  }

  async function uploadFolder(files: readonly File[]) {
    if (!files.length || upload.value || !active()) return
    const folder = path.value
    const revision = sessionRevision
    const isCurrent = () => active() && revision === sessionRevision
    uploadFailures.value = []
    upload.value = { phase: 'directory', total: files.length, done: 0, name: files[0].webkitRelativePath?.split('/')[0] || files[0].name }
    try {
      const { created, uploaded } = await uploadFolderContents(folder, files, {
        active: isCurrent,
        create: target => api.create(target, 'directory'),
        upload: (target, file) => api.upload(target, file),
        progress: current => { if (isCurrent()) upload.value = current },
        failure: (label, reason) => { if (isCurrent()) uploadFailures.value.push(`${label}：${messageOf(reason)}`) },
      })
      if (isCurrent() && (created || uploaded)) flash(`已创建 ${created} 个文件夹，上传 ${uploaded} 个文件。`)
    } catch (reason) {
      if (isCurrent()) uploadFailures.value.push(messageOf(reason))
    } finally {
      if (isCurrent()) {
        upload.value = null
        if (folder === path.value) void load()
        else void loadStorage()
      }
    }
  }

  async function download(entry: Entry) {
    if (entry.kind !== 'file' || downloading.value) return
    const revision = sessionRevision
    downloading.value = true
    try {
      const file = await api.info(entry.path)
      if (revision !== sessionRevision) return
      if (file.kind !== 'file') throw new Error('该项目已不是普通文件，无法下载。')
      const link = document.createElement('a')
      link.href = pathUrl('download', file.path)
      link.download = file.name
      link.hidden = true
      document.body.append(link)
      link.click()
      link.remove()
    } catch (reason) {
      if (revision === sessionRevision) {
        const panel = dialog.value
        if ((panel?.kind === 'preview' || panel?.kind === 'details' || panel?.kind === 'editor') && panel.entry.path === entry.path) {
          panel.error = messageOf(reason)
        } else {
          flash(messageOf(reason), true)
        }
      }
    } finally {
      if (revision === sessionRevision) downloading.value = false
    }
  }

  function preventUnload(event: BeforeUnloadEvent) { event.preventDefault(); event.returnValue = true }
  watch(dirty, value => {
    if (value) window.addEventListener('beforeunload', preventUnload)
    else window.removeEventListener('beforeunload', preventUnload)
  }, { flush: 'sync' })

  onMounted(async () => {
    setUnauthorizedHandler(() => { if (active()) endSession(true) })
    const revision = sessionRevision
    try {
      await api.session(false)
      if (revision === sessionRevision) beginSession()
    } catch (reason) {
      if (revision !== sessionRevision) return
      session.value = 'login'
      if (!(reason instanceof ApiError && reason.status === 401)) loginError.value = messageOf(reason)
    }
  })
  onUnmounted(() => {
    sessionRevision++
    listSequence++
    storageSequence++
    setUnauthorizedHandler()
    clearArchive()
    window.removeEventListener('beforeunload', preventUnload)
    if (timer) clearTimeout(timer)
  })

  return {
    session, token, loginBusy, loginError, loginNotice, logoutBusy, path, entries, storage, loading, listError, filter,
    settings, settingsLoading, settingsError, settingsSaving, loadSettings, updateSettings, addShortcut,
    sort, crumbs, visibleEntries, directoryCount, dialog, dialogBusy, dirty, upload, uploadFailures, downloading, toast,
    ...selection, startBatch, submitBatch, moveEntriesTo, submitTransfer, transferConflicts, pendingTransferConflicts, transferConflict,
    resolveTransferConflict, openTransferTarget, archiveTask, startArchive, submitArchive, archiveDownloadStarted, dismissArchive,
    connect, disconnect, load, navigate, changeSort, openEntry, openDetails, confirmOpen, mediaFailed, saveEditor, startOperation, submitOperation,
    startDelete, confirmDelete, closeDialog, startUpload, submitUpload, uploadFiles, uploadFolder, download, flash,
  }
}
