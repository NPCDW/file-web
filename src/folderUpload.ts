import { joinPath, parentPath, validatePath } from './files.ts'
import type { FolderFiles } from './uploadSelection.ts'

interface FolderUploadHandlers {
  create(path: string): Promise<unknown>
  upload(path: string, file: File): Promise<unknown>
  active(): boolean
  progress(current: { phase: 'directory' | 'file'; name: string; done: number; total: number }): void
  failure(label: string, reason: unknown): void
}

function planFolderUpload(destination: string, files: readonly File[]) {
  const encoder = new TextEncoder()
  const directories = new Set<string>()
  const seen = new Set<string>()
  const seenDirectories = new Set<string>()
  const uploads: { file: File; name: string }[] = []
  let root: string | undefined

  const providedDirectories = (files as FolderFiles).directories ?? []
  for (const name of providedDirectories) {
    const parts = name.split('/')
    const path = joinPath(destination, name)
    const segments = path.split('/')
    if (validatePath(name) || validatePath(path) || encoder.encode(path).length > 4095 || segments.length > 128
      || segments.some(part => part.startsWith('.file-web-tmp-') || encoder.encode(part).length > 255)) {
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
    const segments = path.split('/')
    if (validatePath(name) || validatePath(path) || encoder.encode(path).length > 4095 || segments.length > 128
      || segments.some(part => part.startsWith('.file-web-tmp-') || encoder.encode(part).length > 255)) {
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

  for (const name of directories) {
    if (!handlers.active()) break
    handlers.progress({ phase: 'directory', name, done: done++, total })
    if (failed.has(parentPath(name))) {
      failed.add(name)
      continue
    }
    try {
      await handlers.create(joinPath(destination, name))
      created++
    } catch (reason) {
      if (!handlers.active()) break
      handlers.failure(name, reason)
      if (name === root) break
      failed.add(name)
    }
  }
  if (created) {
    for (const { file, name } of uploads) {
      if (!handlers.active()) break
      handlers.progress({ phase: 'file', name, done: done++, total })
      try {
        if (failed.has(parentPath(name))) throw new Error('父文件夹创建失败，未上传此文件。')
        await handlers.upload(joinPath(destination, name), file)
        uploaded++
      } catch (reason) {
        if (!handlers.active()) break
        handlers.failure(name, reason)
      }
    }
  }
  return { created, uploaded }
}
