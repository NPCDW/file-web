import { ref } from 'vue'
import { api, ApiError, messageOf } from './api.ts'
import { joinPath, validateName } from './files.ts'
import { uploadFolderContents } from './folderUpload.ts'
import type { DialogRef } from './workspaceDialog.ts'
import type { FolderFiles, UploadMode } from './uploadSelection.ts'

export type UploadProgress = { phase: 'directory' | 'file'; name: string; done: number; total: number }

function isUnknownWrite(reason: unknown) {
  return reason instanceof ApiError
    && (reason.status === 0 || [408, 502, 504].includes(reason.status) || (reason.status >= 200 && reason.status < 300))
}

function folderUploadCount(files: FolderFiles) {
  const directories = new Set(files.directories ?? [])
  for (const file of files) {
    const parts = file.webkitRelativePath.split('/')
    let path = ''
    for (const part of parts.slice(0, -1)) {
      path = joinPath(path, part)
      directories.add(path)
    }
  }
  return files.length + directories.size
}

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

  function submit(mode: UploadMode, files: FolderFiles) {
    return mode === 'folder' ? uploadFolder(files) : uploadFiles(files)
  }

  async function uploadFiles(files: readonly File[]) {
    if (!files.length || progress.value || !options.active()) return
    const destination = options.path()
    const revision = options.revision()
    failures.value = []
    progress.value = { phase: 'file', total: files.length, done: 0, name: files[0].name }
    let successes = 0
    for (const file of files) {
      if (revision !== options.revision()) return
      progress.value.name = file.name
      try {
        const problem = validateName(file.name)
        if (problem) throw new Error(problem)
        await api.upload(joinPath(destination, file.name), file)
        successes++
      } catch (reason) {
        if (revision !== options.revision()) return
        failures.value.push(file.name + '：' + (isUnknownWrite(reason) ? '服务端结果未确认，请检查目录后再决定是否重试。' : messageOf(reason)))
        if (isUnknownWrite(reason)) break
      }
      if (revision !== options.revision()) return
      progress.value.done++
    }
    progress.value = null
    if (successes) options.flash('已上传 ' + successes + ' 个文件。')
    if (destination === options.path()) options.refresh()
    else if (successes) options.refreshStorage()
  }

  async function uploadFolder(files: FolderFiles) {
    if ((!files.length && !files.directories?.length) || progress.value || !options.active()) return
    const destination = options.path()
    const revision = options.revision()
    const isCurrent = () => options.active() && revision === options.revision()
    failures.value = []
    progress.value = {
      phase: 'directory',
      total: folderUploadCount(files),
      done: 0,
      name: files[0]?.webkitRelativePath?.split('/')[0] || files.directories?.[0] || '文件夹',
    }
    let uncertain = false
    try {
      const { created, uploaded } = await uploadFolderContents(destination, files, {
        active: () => isCurrent() && !uncertain,
        create: target => api.create(target, 'directory'),
        upload: (target, file) => api.upload(target, file),
        progress: current => { if (isCurrent()) progress.value = current },
        failure: (label, reason) => {
          if (isCurrent()) failures.value.push(label + '：' + (isUnknownWrite(reason) ? '服务端结果未确认，请检查目录后再决定是否重试。' : messageOf(reason)))
          if (isUnknownWrite(reason)) uncertain = true
        },
      })
      if (isCurrent() && (created || uploaded)) options.flash('已创建 ' + created + ' 个文件夹，上传 ' + uploaded + ' 个文件。')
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

  function reset() {
    progress.value = null
    failures.value = []
  }

  return { progress, failures, submit, uploadFiles, uploadFolder, reset }
}

export function useUploadDialog(options: Parameters<typeof useUploads>[0] & { dialog: DialogRef }) {
  const { dialog, active } = options
  const uploads = useUploads(options)
  const upload = uploads.progress

  function startUpload(mode: UploadMode) {
    if (!active() || upload.value || dialog.value) return
    dialog.value = { kind: 'upload', mode }
  }

  function submitUpload(files: FolderFiles) {
    const panel = dialog.value
    if (panel?.kind !== 'upload' || (!files.length && !files.directories?.length) || upload.value || !active()) return
    dialog.value = null
    return uploads.submit(panel.mode, files)
  }

  return {
    upload, uploadFailures: uploads.failures, startUpload, submitUpload,
    uploadFiles: uploads.uploadFiles, uploadFolder: uploads.uploadFolder, reset: uploads.reset,
  }
}
