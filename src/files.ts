import type { Entry } from './api'

export const MIB = 1024 * 1024
export const TEXT_LIMIT = 16 * MIB

export type OpenLimits = { maxBytes: number | null; autoBytes: number }
export const defaultOpenLimits: OpenLimits = { maxBytes: null, autoBytes: MIB }
export const collator = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' })
const dateFormat = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'short', hour12: false })
const numberFormat = new Intl.NumberFormat('zh-CN', { maximumFractionDigits: 1 })

export const typeLabel = (entry: Entry) => {
  if (entry.kind === 'directory') return '文件夹'
  if (entry.kind === 'symlink') return '符号链接'
  if (entry.kind === 'other') return '特殊文件'
  return entry.preview === 'text' ? '文本文件' : entry.preview === 'image' ? '图片'
    : entry.preview === 'audio' ? '音频' : entry.preview === 'video' ? '视频' : '文件'
}

export function formatSize(size: number) {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB']
  let unit = 0
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024
    unit++
  }
  return `${numberFormat.format(size)} ${units[unit]}`
}

export function formatDate(ms: number) {
  const date = new Date(ms)
  return Number.isFinite(date.getTime()) ? dateFormat.format(date) : '—'
}

export const textLimit = (maxBytes: OpenLimits['maxBytes']) => Math.min(TEXT_LIMIT, maxBytes ?? TEXT_LIMIT)
export const canPreview = (file: Entry, maxBytes: OpenLimits['maxBytes'] = null) => file.kind === 'file' && file.preview !== null
  && file.size <= (file.preview === 'text' ? textLimit(maxBytes) : maxBytes ?? Infinity)
export const canEdit = (file: Entry, maxBytes: OpenLimits['maxBytes'] = null) => file.kind === 'file' && file.editable && file.size <= textLimit(maxBytes)
const canTryText = (file: Entry, maxBytes: OpenLimits['maxBytes']) => file.kind === 'file'
  && file.mime === null && file.preview === null && !file.editable && file.size <= textLimit(maxBytes)

export type OpenIntent = 'open' | 'preview' | 'edit'
type OpenRoute = { kind: 'directory' } | { kind: 'details' } | { kind: 'preview' | 'editor' | 'try-text'; gated: boolean }

export function routeEntry(entry: Entry, intent: OpenIntent = 'open', limits = defaultOpenLimits): OpenRoute {
  if (entry.kind === 'directory' && intent === 'open') return { kind: 'directory' }
  const gated = entry.size >= limits.autoBytes
  if ((intent === 'open' || intent === 'edit') && canEdit(entry, limits.maxBytes)) return { kind: 'editor', gated }
  if ((intent === 'open' || intent === 'preview') && canPreview(entry, limits.maxBytes)) return { kind: 'preview', gated }
  if (intent === 'open' && canTryText(entry, limits.maxBytes)) return { kind: 'try-text', gated }
  return { kind: 'details' }
}

const PREVIEW_PAGE = 256 * 1024

export function previewPage(text: string, index: number) {
  const boundary = (offset: number) => {
    const code = text.charCodeAt(offset)
    return code >= 0xdc00 && code <= 0xdfff ? offset + 1 : offset
  }
  const start = boundary(index * PREVIEW_PAGE)
  const end = boundary((index + 1) * PREVIEW_PAGE)
  return { text: text.slice(start, end), hasNext: end < text.length }
}

export const joinPath = (directory: string, name: string) => directory ? `${directory}/${name}` : name
export const parentPath = (path: string) => path.substring(0, path.lastIndexOf('/'))

const pathEncoder = new TextEncoder()

export function validatePath(path: string) {
  if (!path) return '请输入名称或目标路径。'
  if (path.includes('\\') || path.includes('\0')) return '路径不能包含反斜杠或空字符。'
  const segments = path.split('/')
  if (segments.some(segment => !segment || segment === '.' || segment === '..')) {
    return '请使用相对路径，不能包含空路径段、「.」或「..」。'
  }
  if (segments.length > 128 || pathEncoder.encode(path).length > 4095) return '路径超出长度或层级限制。'
  if (segments.some(segment => pathEncoder.encode(segment).length > 255)) return '名称不能超过 255 个 UTF-8 字节。'
  if (segments.some(segment => segment.startsWith('.file-web-tmp-'))) return '名称不能使用保留的暂存前缀。'
  return ''
}

export function navigationPath(input: string) {
  if (!input || input === '/') return ''
  const path = input.slice(input.startsWith('/') ? 1 : 0, input.endsWith('/') ? -1 : undefined)
  const problem = validatePath(path)
  if (problem) throw new Error(problem)
  return path
}

export function validateName(name: string) {
  return name.includes('/') ? '名称不能包含斜杠。' : validatePath(name)
}
