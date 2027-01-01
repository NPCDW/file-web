import type { ShallowRef } from 'vue'
import type { ArchiveFormat, Entry, TransferMode } from './api.ts'
import type { UploadMode } from './uploadSelection.ts'
import type { BatchOutcome } from './workspaceBatch.ts'
import type { TransferCheck } from './workspaceTransfer.ts'

export type Operation = 'new-folder' | 'new-file' | 'rename' | 'move' | 'copy'
type Surface = { entry: Entry; loading: boolean; error: string }
export type Details = Surface & { kind: 'details' }
type Content = Surface & { gated: boolean }
export type Preview = Content & { kind: 'preview'; text: string; page: number }
export type Editor = Content & { kind: 'editor'; asText: boolean; text: string; savedText: string; version: string | null; saving: boolean; discard: boolean; writeBlocked?: boolean }
export type OperationForm = { kind: 'operation'; mode: Exclude<Operation, TransferMode>; directory: string; entry?: Entry; value: string; pending: boolean; error: string; writeBlocked?: boolean }
export type DeleteForm = { kind: 'delete'; entry: Entry; pending: boolean; error: string; writeBlocked?: boolean }
type BatchProgress = { name: string; done: number; total: number; copied?: number }
export type BatchForm = {
  kind: 'batch'; entries: Entry[]; pending: boolean; error: string
  progress: BatchProgress | null; outcomes: BatchOutcome[] | null
}
export type TransferForm = {
  kind: 'transfer'; mode: TransferMode; entries: Entry[]; from: string; batch: boolean; directory: string; name: string
  pending: boolean; error: string; target: string; progress: BatchProgress | null; outcomes: BatchOutcome[] | null
  checks: TransferCheck[]; applyToAll: boolean; dropped: boolean
}
export type ArchiveForm = { kind: 'archive'; entry?: Entry; paths: string[]; format: ArchiveFormat; error: string }
export type UploadForm = { kind: 'upload'; mode: UploadMode; directory: string }
export type Dialog = Details | Preview | Editor | OperationForm | DeleteForm | BatchForm | TransferForm | ArchiveForm | UploadForm

export type DialogRef = ShallowRef<Dialog | null>

export const operationLabel: Record<Operation, string> = {
  'new-folder': '新建文件夹', 'new-file': '新建文件', rename: '重命名', move: '移动', copy: '复制',
}

