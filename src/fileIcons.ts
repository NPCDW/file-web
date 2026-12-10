import {
  AppWindow, Disc, File, FileArchive, FileBox, FileCode, FileCog, FileImage, FileMusic, FileSpreadsheet,
  FileSymlink, FileText, FileVideoCamera, Folder, Package, ScrollText, type LucideIcon,
} from 'lucide-vue-next'
import type { Entry } from './api'
import { setiIcon, type SetiIcon } from './setiIcons.ts'

type FileLook = { icon: LucideIcon; tone: string }

const nodes = {
  directory: { icon: Folder, tone: 'folder' },
  symlink: { icon: FileSymlink, tone: 'link' },
  other: { icon: Package, tone: 'other' },
  file: { icon: File, tone: 'other' },
}

const logIcon = { icon: ScrollText, tone: 'document' }
const fallbacks = {
  audio: { icon: FileMusic, tone: 'audio', extensions: ['oga', 'opus', 'm4a', 'aac', 'aiff', 'mid', 'midi', 'wma'] },
  video: { icon: FileVideoCamera, tone: 'video', extensions: ['m4v', 'mkv', 'mpeg', 'wmv'] },
  image: { icon: FileImage, tone: 'image', extensions: ['bmp', 'tif', 'heic'] },
  text: { icon: FileText, tone: 'document', extensions: ['txt', 'rst', 'rtf', 'odt'] },
  code: { icon: FileCode, tone: 'document', extensions: ['json5', 'diff', 'patch'] },
  config: { icon: FileCog, tone: 'other', extensions: ['ini', 'service'] },
  spreadsheet: { icon: FileSpreadsheet, tone: 'image', extensions: ['tsv', 'xlsm', 'ods'] },
  archive: { icon: FileArchive, tone: 'folder', extensions: ['7z', 'rar', 'tar', 'gz', 'tgz', 'xz', 'txz', 'bz2', 'tbz2', 'zst'] },
  installer: {
    icon: FileBox, tone: 'folder',
    extensions: [
      'deb', 'udeb', 'rpm', 'pkg.tar.zst', 'pkg.tar.xz', 'pkg.tar.gz', 'appimage', 'snap', 'flatpak',
      'apk', 'apks', 'apkm', 'xapk', 'aab', 'ipa', 'msi', 'msp', 'msix', 'msixbundle', 'appx', 'appxbundle', 'pkg', 'mpkg',
    ],
  },
  diskImage: { icon: Disc, tone: 'link', extensions: ['dmg', 'iso'] },
  executable: { icon: AppWindow, tone: 'link', extensions: ['exe'] },
}
const byExtension = new Map<string, FileLook>()
for (const type of Object.values(fallbacks)) {
  for (const extension of type.extensions) byExtension.set(extension, type)
}

export function fileIcon({ kind, name, preview }: Pick<Entry, 'kind' | 'name' | 'preview'>): FileLook | SetiIcon {
  if (kind !== 'file') return nodes[kind]
  const lower = name.toLowerCase()
  const themed = setiIcon(lower)
  if (themed) return themed
  if (/\.log(?:\.\d+)?$/.test(lower)) return logIcon
  if (lower === 'hosts') return fallbacks.config
  for (let dot = lower.indexOf('.'); dot !== -1; dot = lower.indexOf('.', dot + 1)) {
    const match = byExtension.get(lower.slice(dot + 1))
    if (match && (dot > 0 || match === fallbacks.installer)) return match
  }
  return preview ? fallbacks[preview] : nodes.file
}
