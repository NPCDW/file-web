import { ref, shallowRef } from 'vue'
import { formatBatchCounts } from './workspaceBatch.ts'
import { api, isUncertainResult, messageOf } from './api.ts'
import { joinPath, validateName } from './files.ts'
import { uploadFolderContents } from './folderUpload.ts'
import type { DialogRef } from './workspaceDialog.ts'
import type { FolderFiles, UploadMode } from './uploadSelection.ts'

export type UploadProgress = { phase: 'directory' | 'file'; name: string; done: number; total: number }

export function useUploads(options: {
  active(): boolean
  revision(): number
  path(): string
  refresh(): void
  refreshStorage(): void
  flash(message: string): void
}) {
  const progress = ref<UploadProgress | null>(null)
  const failures = ref<string[]>([])
  const report = shallowRef<{ summary: string; skipped: string[] } | null>(null)

  function recordFailure(name: string, reason: unknown) {
    const uncertain = isUncertainResult(reason)
    failures.value.push(name + '：' + (uncertain ? '服务端结果未确认，请检查目录后再决定是否重试。' : messageOf(reason)))
    return uncertain
  }

  function reportResults(succeeded: number, uncertain: boolean, skipped: string[]) {
    if (!failures.value.length) return
    const unknown = Number(uncertain)
    const summary = formatBatchCounts({ succeeded, failed: failures.value.length - unknown, unknown, skipped: skipped.length })
    report.value = { summary, skipped }
  }

  function submit(mode: UploadMode, files: FolderFiles, destination = options.path()) {
    return mode === 'folder' ? uploadFolder(files, destination) : uploadFiles(files, destination)
  }

  async function uploadFiles(files: readonly File[], destination = options.path()) {
    if (!files.length || progress.value || !options.active()) return
    const revision = options.revision()
    reset()
    progress.value = { phase: 'file', total: files.length, done: 0, name: files[0].name }
    let successes = 0
    let uncertain = false
    const skipped: string[] = []
    for (const [index, file] of files.entries()) {
      if (revision !== options.revision()) return
      progress.value.name = file.name
      try {
        const problem = validateName(file.name)
        if (problem) throw new Error(problem)
        await api.upload(joinPath(destination, file.name), file)
        successes++
      } catch (reason) {
        if (revision !== options.revision()) return
        uncertain = recordFailure(file.name, reason)
        if (uncertain) {
          for (const remaining of files.slice(index + 1)) skipped.push(remaining.name)
          break
        }
      }
      if (revision !== options.revision()) return
      progress.value.done++
    }
    progress.value = null
    reportResults(successes, uncertain, skipped)
    if (successes) options.flash('已上传 ' + successes + ' 个文件。')
    if (destination === options.path()) options.refresh()
    else if (successes) options.refreshStorage()
  }

  async function uploadFolder(files: FolderFiles, destination = options.path()) {
    if ((!files.length && !files.directories?.length) || progress.value || !options.active()) return
    const revision = options.revision()
    const isCurrent = () => options.active() && revision === options.revision()
    reset()
    // Reserve the queue while validating the folder, even if planning rejects it.
    progress.value = { phase: 'directory', name: files.directories?.[0] ?? '文件夹', done: 0, total: 1 }
    let uncertain = false
    const skipped: string[] = []
    try {
      const { created, uploaded } = await uploadFolderContents(destination, files, {
        active: () => isCurrent() && !uncertain,
        create: target => api.create(target, 'directory'),
        upload: (target, file) => api.upload(target, file),
        progress: current => { if (isCurrent()) progress.value = current },
        failure: (label, reason) => {
          if (isCurrent()) uncertain = recordFailure(label, reason)
        },
        skipped: label => skipped.push(label),
      })
      if (!isCurrent()) return
      reportResults(created + uploaded, uncertain, skipped)
      if (created || uploaded) options.flash('已创建 ' + created + ' 个文件夹，上传 ' + uploaded + ' 个文件。')
    } catch (reason) {
      if (isCurrent()) failures.value.push(messageOf(reason))
    } finally {
      if (isCurrent()) {
        progress.value = null
        if (destination === options.path()) options.refresh()
        else options.refreshStorage()
      }
    }
  }

  function dismissReport() {
    report.value = null
    failures.value = []
  }

  function reset() {
    progress.value = null
    dismissReport()
  }

  return { progress, failures, report, dismissReport, submit, uploadFiles, uploadFolder, reset }
}

export function useUploadDialog(options: Parameters<typeof useUploads>[0] & { dialog: DialogRef }) {
  const { dialog, active } = options
  const uploads = useUploads(options)
  const upload = uploads.progress

  function startUpload(mode: UploadMode) {
    if (!active() || upload.value || dialog.value) return
    dialog.value = { kind: 'upload', mode, directory: options.path() }
  }

  function submitUpload(files: FolderFiles) {
    const panel = dialog.value
    if (panel?.kind !== 'upload' || (!files.length && !files.directories?.length) || upload.value || !active()) return
    dialog.value = null
    return uploads.submit(panel.mode, files, panel.directory)
  }

  return {
    upload, uploadFailures: uploads.failures, uploadReport: uploads.report, dismissUploadReport: uploads.dismissReport,
    startUpload, submitUpload,
    uploadFiles: uploads.uploadFiles, uploadFolder: uploads.uploadFolder, reset: uploads.reset,
  }
}
