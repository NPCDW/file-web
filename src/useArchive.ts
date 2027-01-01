import { reactive, ref, shallowRef } from 'vue'
import { api, ApiError, archiveDownloadUrl, isUncertainResult, messageOf } from './api.ts'
import type { Ref } from 'vue'
import type { Entry } from './api.ts'
import type { ArchiveForm, DialogRef } from './workspaceDialog.ts'
import type { useDirectoryListing } from './useDirectoryListing.ts'
import type { useWorkspaceSelection } from './workspaceSelection.ts'
import type { ArchiveFormat } from './api.ts'

export type ArchiveTask = { format: ArchiveFormat } & (
  { state: 'preparing'; id: string } |
  { state: 'handed-off' | 'expired' } |
  { state: 'ready'; id: string; filename: string; href: string; expiresAt: number } |
  { state: 'failed'; error: string }
)

const pollInterval = 1500
const handoffInterval = 250
const handoffAttempts = 6
const statusTimeLimit = 1000

function waitForPoll(signal: AbortSignal, delay = pollInterval) {
  return new Promise<void>(resolve => {
    if (signal.aborted) { resolve(); return }
    const timer = setTimeout(finish, delay)
    function finish() {
      clearTimeout(timer)
      signal.removeEventListener('abort', finish)
      resolve()
    }
    signal.addEventListener('abort', finish, { once: true })
  })
}

function checkedArchiveStatus(id: string, signal: AbortSignal) {
  const request = new AbortController()
  const timeout = setTimeout(() => request.abort(), statusTimeLimit)
  const abort = () => request.abort()
  signal.addEventListener('abort', abort, { once: true })
  return new Promise<Awaited<ReturnType<typeof api.archiveStatus>>>((resolve, reject) => {
    function finish() {
      clearTimeout(timeout)
      signal.removeEventListener('abort', abort)
      request.signal.removeEventListener('abort', timedOut)
    }
    function timedOut() {
      finish()
      reject(new ApiError(408, '查询下载状态超时。'))
    }
    request.signal.addEventListener('abort', timedOut, { once: true })
    if (signal.aborted) return abort()
    api.archiveStatus(id, request.signal).then(status => { finish(); resolve(status) }, reason => { finish(); reject(reason) })
  })
}

export function useArchive(active: () => boolean, revision: () => number, flash: (message: string) => void) {
  const task = shallowRef<ArchiveTask | null>(null)
  const busy = ref(false)
  const checkingDownload = ref(false)
  let controller: AbortController | undefined
  let handoffController: AbortController | undefined
  let expiryTimer: ReturnType<typeof setTimeout> | undefined

  function clearHandoff() {
    handoffController?.abort()
    handoffController = undefined
    checkingDownload.value = false
  }

  function clear() {
    controller?.abort()
    clearHandoff()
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

  async function downloadStarted(event?: Pick<MouseEvent, 'preventDefault' | 'defaultPrevented'>) {
    const ready = task.value
    if (!active() || ready?.state !== 'ready' || handoffController || Date.now() >= ready.expiresAt) {
      event?.preventDefault()
      return
    }
    if (event?.defaultPrevented) return
    const request = new AbortController()
    handoffController = request
    checkingDownload.value = true
    const currentRevision = revision()
    const current = () => active() && revision() === currentRevision && task.value === ready && handoffController === request && !request.signal.aborted
    let lastStatusReady = false
    try {
      for (let attempt = 0; attempt < handoffAttempts && current(); attempt++) {
        await waitForPoll(request.signal, handoffInterval)
        if (!current()) return
        try {
          const status = await checkedArchiveStatus(ready.id, request.signal)
          lastStatusReady = status?.state === 'ready'
        } catch (reason) {
          if (!current()) return
          if (reason instanceof ApiError && reason.status === 404) {
            task.value = Date.now() >= ready.expiresAt ? { format: ready.format, state: 'expired' } : { format: ready.format, state: 'handed-off' }
            if (task.value.state === 'handed-off') flash('服务器已确认下载链接被消费。')
            return
          }
          if (isUncertainResult(reason) || (reason instanceof ApiError && reason.status >= 500)) {
            lastStatusReady = false
            continue
          }
          throw reason
        }
      }
      if (current()) flash(lastStatusReady ? '下载链接仍可用。若浏览器未开始下载，可再次点击。' : '无法确认下载状态，可再次点击下载链接。')
    } catch (reason) {
      if (current()) flash('无法确认下载状态，可再次点击下载链接。 ' + messageOf(reason))
    } finally {
      if (handoffController === request) clearHandoff()
    }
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
          if (!isUncertainResult(reason)) throw reason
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
          if (!current()) return
          if (isUncertainResult(reason)) continue
          if (reason instanceof ApiError && reason.status === 404) {
            task.value = { format, state: 'expired' }
            return
          }
          throw reason
        }
        if (!current()) return
        if (status?.state === 'ready' && typeof status.filename === 'string' && status.filename) {
          const expiresAt = Number.isFinite(status.expiresAt) ? status.expiresAt : Date.now() + 15 * 60 * 1000
          const ready: ArchiveTask = { format, state: 'ready', id, filename: status.filename, href: archiveDownloadUrl(id), expiresAt }
          task.value = ready
          expiryTimer = setTimeout(() => {
            if (revision() !== currentRevision || task.value !== ready) return
            clearHandoff()
            task.value = { format, state: 'expired' }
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

  return { task, busy, checkingDownload, clear, create, dismiss, downloadStarted }
}

export const archiveSelectionLimit = 256

export function useArchiveDialog(options: {
  dialog: DialogRef
  dialogBusy: Ref<boolean>
  active(): boolean
  revision(): number
  listing: Pick<ReturnType<typeof useDirectoryListing>, 'entries' | 'loading' | 'listError'>
  selection: Pick<ReturnType<typeof useWorkspaceSelection>, 'selectedEntries' | 'matchesSelection' | 'selectionReady'>
  flash(message: string): void
}) {
  const { dialog, dialogBusy, active, revision, selection, flash } = options
  const { entries, loading, listError } = options.listing
  const archive = useArchive(active, revision, flash)
  const archiveTask = archive.task

  function startArchive(entry?: Entry) {
    if (!active() || loading.value || listError.value || archive.busy.value || dialogBusy.value || archiveTask.value?.state === 'preparing' || archiveTask.value?.state === 'ready') return
    if (entry ? entry.kind !== 'directory' : !selection.selectionReady.value) return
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
      : !selection.matchesSelection(paths.map(path => ({ path })))
    if (listError.value || unavailable) {
      panel.error = '部分项目已不可用，请关闭后重新选择。'
      return
    }
    dialog.value = null
    await archive.create(paths, format)
  }

  return { archiveTask, startArchive, submitArchive, archiveDownloadStarted: archive.downloadStarted, checkingArchiveDownload: archive.checkingDownload, dismissArchive: archive.dismiss, clear: archive.clear }
}
