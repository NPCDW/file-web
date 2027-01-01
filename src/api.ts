import type { Preferences } from './preferences'

export type StartupSettings = {
  root: string
  webRoot: string
  bind: string
  secureCookies: boolean
  uploadLimit: number
}
export type StartupField = keyof StartupSettings | 'token'
export type Settings = StartupSettings & {
  preferences: Preferences
  overridden: StartupField[]
  pendingRestart: boolean
  configError?: string
}
export type SettingsPatch = Partial<Pick<StartupSettings, 'secureCookies' | 'uploadLimit'> & {
  token: string; preferences: Partial<Preferences> & { addShortcut?: string; removeShortcut?: string }
}>

export interface Entry {
  path: string
  name: string
  kind: 'file' | 'directory' | 'symlink' | 'other'
  size: number
  modifiedAt: number
  permissions: string
  mime: string | null
  preview: 'text' | 'image' | 'audio' | 'video' | null
  editable: boolean
}

export interface ListingPage {
  directory: Entry
  entries: Entry[]
  total: number
  skippedPaths?: number
  nextCursor: string | null
}
export type ListSort = 'name' | 'type' | 'size' | 'date'
export type ListOptions = { cursor?: string; limit?: number; filter?: string; sort?: ListSort; descending?: boolean; directoriesOnly?: boolean }
interface TextFile { text: string; version: string }
export interface StorageCapacity { total: number; used: number; available: number }
export interface StorageVolume extends StorageCapacity { path: string }
export interface StorageInfo extends StorageCapacity { volumes?: StorageVolume[] }

export type TransferMode = 'move' | 'copy'
export type TransferConflict = 'file' | 'directory' | 'self' | 'other'
export type TransferPolicy = 'overwrite' | 'rename'
export type CopyResult = Entry & { itemCount: number; changedPaths: string[] }

export type ArchiveFormat = 'zip' | 'tar.gz'
export type ArchiveStatus = { state: 'preparing' } | { state: 'ready'; filename: string; expiresAt: number } | { state: 'failed'; error: string }

export type WriteOutcome = 'notApplied' | 'published' | 'partial' | 'unknown'

export class ApiError extends Error {
  readonly status: number
  readonly code?: string
  readonly outcome?: WriteOutcome
  readonly paths: string[]

  constructor(status: number, message: string, code?: string, outcome?: WriteOutcome, paths: string[] = []) {
    super(message)
    this.status = status
    this.code = code
    this.outcome = outcome
    this.paths = paths
  }
}

export function isUncertainResult(reason: unknown) {
  return reason instanceof ApiError
    && (reason.outcome ? reason.outcome === 'unknown'
      : [0, 408, 502, 504].includes(reason.status) || (reason.status >= 200 && reason.status < 300))
}

export function writeOutcome(reason: unknown): WriteOutcome {
  return (reason instanceof ApiError && reason.outcome) || (isUncertainResult(reason) ? 'unknown' : 'notApplied')
}

export function writeNotice(reason: unknown, fallbackPaths: string[] = []) {
  const outcome = writeOutcome(reason)
  const paths = reason instanceof ApiError && reason.paths.length ? reason.paths : fallbackPaths
  const check = paths.length ? ' 请核对实际路径：' + paths.map(path => '/' + path).join('、') + '。' : ' 请核对实际文件状态。'
  if (outcome === 'published') return '改动已发布，后续同步或检查失败。' + check + ' ' + messageOf(reason)
  if (outcome === 'partial') return '操作只完成了一部分。' + check + ' ' + messageOf(reason)
  if (outcome === 'unknown') return '结果未确认，无法确认服务端结果；请检查实际文件状态后再决定是否重试。' + (paths.length ? check : '')
  return messageOf(reason)
}

let authEpoch = 0
let onUnauthorized: (() => void) | undefined
export function setUnauthorizedHandler(handler?: () => void) { onUnauthorized = handler }
export function renewAuthEpoch() { authEpoch++ }

const errors: Record<number, string> = {
  400: '请求参数不正确，请检查名称或路径。',
  401: '会话无效，请重新登录。',
  403: '没有权限执行此操作。',
  404: '找不到该文件或目录，可能已被移动或删除。',
  409: '目标已存在或文件已被更改。',
  413: '文件超出服务器允许的大小。',
  415: '此操作不支持该文件类型。',
  422: '服务器无法处理此文件或路径。',
  500: '服务器遇到了问题，请稍后重试。',
  502: '无法连接到文件服务。',
  503: '文件服务暂不可用，请稍后重试。',
}

async function request<T>(url: string, init: RequestInit = {}, notifyUnauthorized = true): Promise<T> {
  const epoch = authEpoch
  const headers = new Headers(init.headers)
  headers.set('X-File-Web', '1')
  headers.set('Accept', 'application/json')
  let response: Response
  try {
    response = await fetch(url, { ...init, headers, credentials: 'same-origin', cache: 'no-store' })
  } catch {
    throw new ApiError(0, '无法连接到文件服务，请检查网络连接后重试。')
  }
  if (!response.ok) {
    if (response.status === 401 && notifyUnauthorized && epoch === authEpoch && !init.signal?.aborted) onUnauthorized?.()
    const data = await response.json().catch(() => null)
    const detail = typeof data?.error === 'string' ? data.error : ''
    const reason = errors[response.status] ?? `请求失败（HTTP ${response.status}）。`
    const outcome = ['notApplied', 'published', 'partial', 'unknown'].includes(data?.outcome) ? data.outcome as WriteOutcome : undefined
    const paths = Array.isArray(data?.paths) ? data.paths.filter((path: unknown) => typeof path === 'string') as string[] : []
    throw new ApiError(response.status, detail && detail !== reason ? `${reason} ${detail}` : reason,
      typeof data?.code === 'string' ? data.code : undefined, outcome, paths)
  }
  if (response.status === 204) return undefined as T
  try {
    return await response.json() as T
  } catch {
    throw new ApiError(response.status, '文件服务返回了无法识别的响应。')
  }
}

function json(method: 'POST' | 'PUT' | 'PATCH', body: object): RequestInit {
  return { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }
}

export function pathUrl(endpoint: 'list' | 'info' | 'text' | 'entry' | 'upload' | 'media' | 'download', path: string) {
  return `/api/${endpoint}?${new URLSearchParams({ path })}`
}

const archiveUrl = (id: string) => `/api/archives/${encodeURIComponent(id)}`
export const archiveDownloadUrl = (id: string) => `${archiveUrl(id)}/download`

export const api = {
  session: (notifyUnauthorized = true) => request<void>('/api/session', {}, notifyUnauthorized),
  login: (token: string) => request<void>('/api/login', {
    method: 'POST', headers: { Authorization: `Bearer ${token}` },
  }, false),
  logout: () => request<void>('/api/logout', { method: 'POST' }),
  settings: () => request<Settings>('/api/settings'),
  patchSettings: (changes: SettingsPatch) => request<Settings>('/api/settings', json('PATCH', changes)),
  list: (path: string, nearest = false, signal?: AbortSignal, options?: ListOptions) => {
    const query = new URLSearchParams({ path })
    if (nearest) query.set('nearest', 'true')
    if (options) {
      query.set('limit', String(options.limit ?? 100))
      if (options.cursor) query.set('cursor', options.cursor)
      if (options.filter) query.set('filter', options.filter)
      if (options.sort) query.set('sort', options.sort)
      if (options.descending) query.set('descending', 'true')
      if (options.directoriesOnly) query.set('directoriesOnly', 'true')
    }
    return request<ListingPage>('/api/list?' + query, { signal })
  },
  listDirectories: async (path: string, signal?: AbortSignal) => {
    const first = await api.list(path, false, signal, { limit: 200, directoriesOnly: true })
    const entries = [...first.entries]
    let cursor = first.nextCursor
    while (cursor) {
      const page = await api.list(path, false, signal, { limit: 200, cursor, directoriesOnly: true })
      entries.push(...page.entries)
      cursor = page.nextCursor
    }
    return { directory: first.directory, entries, skippedPaths: first.skippedPaths ?? 0 }
  },
  listAll: (path: string, signal?: AbortSignal) => api.listDirectories(path, signal),
  listDirectoryPage: (path: string, signal?: AbortSignal, cursor?: string) => api.list(path, false, signal, {
    limit: 100, cursor, directoriesOnly: true,
  }),
  info: (path: string) => request<Entry>(pathUrl('info', path)),
  storage: () => request<StorageInfo>('/api/storage'),
  text: (path: string, asText = false) => request<TextFile>(pathUrl('text', path) + (asText ? '&asText=true' : '')),
  save: (path: string, text: string, version: string, asText = false) => request<Entry & { version: string }>('/api/text', json('PUT', { path, text, version, asText })),
  create: (path: string, kind: 'file' | 'directory') => request<Entry>('/api/create', json('POST', { path, kind })),
  checkTransfer: (mode: TransferMode, source: string, destination: string) => request<{ conflict: TransferConflict | null; itemCount?: number }>('/api/transfer/check', json('POST', { mode, source, destination, includeCount: mode === 'copy' })),
  move: (source: string, destination: string, notifyUnauthorized = true, conflict?: TransferPolicy) => request<Entry>('/api/move', json('POST', { source, destination, conflict }), notifyUnauthorized),
  copy: (source: string, destination: string, notifyUnauthorized = true, conflict?: TransferPolicy, progressId?: string) => request<CopyResult>('/api/copy', json('POST', { source, destination, conflict, progressId }), notifyUnauthorized),
  copyProgress: (id: string) => request<{ copied: number; total: number }>('/api/transfer/progress?id=' + encodeURIComponent(id)),
  remove: (path: string, notifyUnauthorized = true) => request<void>(pathUrl('entry', path), { method: 'DELETE' }, notifyUnauthorized),
  upload: (path: string, file: File) => request<Entry>(pathUrl('upload', path), { method: 'POST', body: file }),
  createArchive: (paths: string[], format: ArchiveFormat, requestId: string, signal: AbortSignal) => request<{ id: string }>('/api/archives', { ...json('POST', { paths, format, requestId }), signal }),
  archiveStatus: (id: string, signal?: AbortSignal) => request<ArchiveStatus>(archiveUrl(id), { signal }),
}

export function messageOf(reason: unknown) {
  return reason instanceof Error ? reason.message : '操作未完成，请重试。'
}
