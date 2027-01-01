import { writeOutcome } from './api.ts'
import { joinPath, parentPath, validatePath } from './files.ts'
import type { FolderFiles } from './uploadSelection.ts'

interface FolderUploadHandlers {
  create(path: string): Promise<unknown>
  upload(path: string, file: File): Promise<unknown>
  active(): boolean
  progress(current: { phase: 'directory' | 'file'; name: string; done: number; total: number }): void
  failure(label: string, reason: unknown): void
  skipped?(label: string): void
}

function planFolderUpload(destination: string, files: readonly File[]) {
  const directories = new Set<string>()
  const seen = new Set<string>()
  const seenDirectories = new Set<string>()
  const uploads: { file: File; name: string }[] = []
  let root: string | undefined

  const providedDirectories = (files as FolderFiles).directories ?? []
  for (const name of providedDirectories) {
    const parts = name.split('/')
    const path = joinPath(destination, name)
    if (validatePath(name) || validatePath(path)) {
      throw new Error('文件夹路径无效或过长：' + name)
    }
    root ??= parts[0]
    if (parts[0] !== root) throw new Error('每次只能上传一个顶层文件夹。')
    if (seenDirectories.has(name)) throw new Error('文件夹中存在重复路径：' + name)
    seenDirectories.add(name)
    directories.add(name)
  }

  for (const file of files) {
    const name = file.webkitRelativePath
    const parts = name?.split('/') ?? []
    if (parts.length < 2 || parts.at(-1) !== file.name) throw new Error('浏览器未提供有效的文件夹相对路径。')
    const path = joinPath(destination, name)
    if (validatePath(name) || validatePath(path)) {
      throw new Error(`文件路径无效或过长：${name}`)
    }
    root ??= parts[0]
    if (parts[0] !== root) throw new Error('每次只能上传一个顶层文件夹。')
    if (seen.has(name)) throw new Error(`文件夹中存在重复路径：${name}`)
    seen.add(name)
    uploads.push({ file, name })

    let directory = ''
    for (const part of parts.slice(0, -1)) {
      directory = joinPath(directory, part)
      directories.add(directory)
    }
  }

  for (const directory of directories) {
    if (seen.has(directory)) throw new Error(`文件和文件夹路径冲突：${directory}`)
  }
  return { root, directories, uploads }
}

export async function uploadFolderContents(destination: string, files: readonly File[], handlers: FolderUploadHandlers) {
  const { root, directories, uploads } = planFolderUpload(destination, files)
  const failed = new Set<string>()
  const total = directories.size + uploads.length
  let done = 0
  let created = 0
  let uploaded = 0
  let rootAvailable = false
  let stop = false

  for (const name of directories) {
    if (!handlers.active()) break
    handlers.progress({ phase: 'directory', name, done: done++, total })
    if (failed.has(parentPath(name))) {
      failed.add(name)
      handlers.skipped?.(name)
      continue
    }
    try {
      await handlers.create(joinPath(destination, name))
      if (name === root) rootAvailable = true
      created++
    } catch (reason) {
      if (!handlers.active()) break
      handlers.failure(name, reason)
      const outcome = writeOutcome(reason)
      if (outcome === 'published') {
        if (name === root) rootAvailable = true
        continue
      }
      if (outcome === 'partial' || outcome === 'unknown') { stop = true; break }
      failed.add(name)
      if (name === root) break
    }
  }
  if (!stop && rootAvailable) {
    for (const { file, name } of uploads) {
      if (!handlers.active()) break
      handlers.progress({ phase: 'file', name, done: done++, total })
      if (failed.has(parentPath(name))) {
        if (handlers.skipped) handlers.skipped(name)
        else handlers.failure(name, new Error('父文件夹创建失败，未上传此文件。'))
        continue
      }
      try {
        await handlers.upload(joinPath(destination, name), file)
        uploaded++
      } catch (reason) {
        if (!handlers.active()) break
        handlers.failure(name, reason)
        const outcome = writeOutcome(reason)
        if (outcome === 'partial' || outcome === 'unknown') break
      }
    }
  }
  if (done < total && handlers.skipped) {
    let index = 0
    for (const name of directories) {
      if (index++ >= done) handlers.skipped(name)
    }
    for (const { name } of uploads) {
      if (index++ >= done) handlers.skipped(name)
    }
  }
  return { created, uploaded }
}
