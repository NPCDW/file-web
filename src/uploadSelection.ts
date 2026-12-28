import { joinPath } from './files.ts'

export type UploadMode = 'file' | 'folder'

async function collectFolderFiles(entry: FileSystemEntry, parent: string, files: File[]) {
  const path = joinPath(parent, entry.name)
  if (entry.isFile) {
    const file = await new Promise<File>((resolve, reject) => (entry as FileSystemFileEntry).file(resolve, reject))
    Object.defineProperty(file, 'webkitRelativePath', { value: path, configurable: true })
    files.push(file)
    return
  }
  if (!entry.isDirectory) throw new Error('无法读取拖入的项目，请重新选择文件夹。')
  const reader = (entry as FileSystemDirectoryEntry).createReader()
  while (true) {
    const children = await new Promise<FileSystemEntry[]>((resolve, reject) => reader.readEntries(resolve, reject))
    if (!children.length) return
    for (const child of children) await collectFolderFiles(child, path, files)
  }
}

export async function readUploadDrop(transfer: DataTransfer, mode: UploadMode): Promise<File[]> {
  // Capture drag data before awaiting, while the browser still exposes the drop.
  const items = Array.from(transfer.items).filter(item => item.kind === 'file')
  const entries = items.map(item => item.webkitGetAsEntry?.() ?? null)
  const files = Array.from(transfer.files)

  if (mode === 'file') {
    if (entries.some(entry => entry?.isDirectory)) throw new Error('请拖入文件，上传文件夹请使用「上传文件夹」。')
    if (!files.length) throw new Error('请拖入要上传的文件。')
    return files
  }

  if (!entries.length || entries.some(entry => !entry)) {
    throw new Error('浏览器未提供文件夹信息，请点击上传框选择文件夹。')
  }
  const root = entries[0]!
  if (entries.length !== 1 || !root.isDirectory) throw new Error('每次请拖入一个文件夹。')
  const contents: File[] = []
  await collectFolderFiles(root, '', contents)
  if (!contents.length) throw new Error('此文件夹中没有可上传的文件。空文件夹请手动新建。')
  return contents
}
