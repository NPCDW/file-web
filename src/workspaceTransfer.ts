import { messageOf } from './api.ts'
import type { TransferConflict, TransferPolicy } from './api.ts'
import { runBatch } from './workspaceBatch.ts'
import type { BatchOutcome, BatchResult } from './workspaceBatch.ts'

export type TransferItem = { path: string; name: string; destination: string; itemCount?: number }
export type TransferCheck = TransferItem & (
  { state: 'ready'; itemCount: number } | { state: 'conflict'; conflict: TransferConflict; itemCount: number; policy?: TransferPolicy } | { state: 'failed'; error: string }
)

export const conflictChoices: Record<TransferConflict, { message: string; options: { policy: TransferPolicy; label: string }[] }> = {
  file: {
    message: '目标目录已有同名文件。覆盖会替换目标文件；加随机后缀则保留两份。',
    options: [{ policy: 'overwrite', label: '覆盖文件' }, { policy: 'rename', label: '加随机后缀' }],
  },
  directory: {
    message: '目标目录已有同名文件夹，不能覆盖。可以加随机后缀，保留原有文件夹。',
    options: [{ policy: 'rename', label: '加随机后缀' }],
  },
  self: {
    message: '源与目标是同一项，不能覆盖自身。可以加随机后缀，在同一目录完成操作。',
    options: [{ policy: 'rename', label: '加随机后缀' }],
  },
  other: {
    message: '目标名称已被其他类型的项目占用，不能覆盖。可以加随机后缀，保留原有项目。',
    options: [{ policy: 'rename', label: '加随机后缀' }],
  },
}

export function applyConflictPolicy(checks: readonly TransferCheck[], policy: TransferPolicy, applyToAll: boolean) {
  const current = checks.find(item => item.state === 'conflict' && !item.policy)
  if (current?.state !== 'conflict' || !conflictChoices[current.conflict].options.some(option => option.policy === policy)) return false
  current.policy = policy
  if (applyToAll) {
    for (const item of checks) {
      if (item.state === 'conflict' && !item.policy && item.conflict === current.conflict) item.policy = policy
    }
  }
  return true
}

export async function checkTransfers(items: readonly TransferItem[], handlers: {
  active(): boolean
  check(item: TransferItem): Promise<{ conflict: TransferConflict | null; itemCount?: number }>
}) {
  const checks: TransferCheck[] = []
  let next = 0
  async function inspect() {
    while (handlers.active() && next < items.length) {
      const index = next++
      const item = items[index]
      try {
        const response = await handlers.check(item)
        const { conflict } = response
        const itemCount = typeof response.itemCount === 'number' && Number.isSafeInteger(response.itemCount) && response.itemCount > 0 ? response.itemCount : 1
        if (conflict === null) checks[index] = { ...item, state: 'ready', itemCount }
        else if (typeof conflict === 'string' && Object.hasOwn(conflictChoices, conflict)) checks[index] = { ...item, state: 'conflict', conflict, itemCount }
        else throw new Error('文件服务返回了无法识别的冲突类型。')
      } catch (reason) {
        checks[index] = { ...item, state: 'failed', error: messageOf(reason) }
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(items.length, 4) }, inspect))
  return checks
}

export async function runCheckedTransfers(checks: readonly TransferCheck[], handlers: {
  active(): boolean
  execute(item: TransferItem, policy?: TransferPolicy, report?: (copied: number) => void): Promise<BatchResult>
  progress(current: { name: string; done: number; total: number }): void
}) {
  if (checks.some(item => item.state === 'conflict' && !item.policy)) return null
  const ready = checks.filter(item => item.state !== 'failed')
  const { outcomes, stop } = await runBatch(ready, {
    active: handlers.active,
    progress: handlers.progress,
    weight: item => item.itemCount ?? 1,
    execute: (item, report) => handlers.execute(item, item.state === 'conflict' ? item.policy : undefined, report),
    failure: messageOf,
  })
  let index = 0
  return {
    stop,
    outcomes: checks.map((item): BatchOutcome => item.state === 'failed'
      ? { path: item.path, state: 'failed', error: item.error } : outcomes[index++]),
  }
}
