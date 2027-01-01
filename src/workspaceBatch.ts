import { ApiError, messageOf, writeNotice, writeOutcome } from './api.ts'

export type BatchMode = 'move' | 'copy' | 'delete'
type BatchItem = { path: string; name: string }
export type BatchResult = { path: string; itemCount?: number; changedPaths?: string[] }
export type BatchOutcome = { path: string } & (
  { state: 'succeeded'; destination?: string; itemCount?: number; changedPaths?: string[] } | { state: 'skipped' } | { state: 'failed' | 'unknown' | 'partial' | 'published'; error: string }
)

export const batchLabels: Record<BatchMode, string> = { move: '批量移动', copy: '批量复制', delete: '批量删除' }

export async function runBatch<T extends BatchItem>(items: readonly T[], handlers: {
  active(): boolean
  execute(item: T, report?: (copied: number) => void): Promise<BatchResult | void>
  progress(current: { name: string; done: number; total: number; copied?: number }): void
  weight?(item: T): number
  failure?(reason: unknown): string
}) {
  const outcomes: BatchOutcome[] = []
  const weight = handlers.weight ?? (() => 1)
  const weighted = Boolean(handlers.weight)
  let total = weighted ? items.reduce((sum, item) => sum + Math.max(1, weight(item)), 0) : items.length
  let done = 0
  let copied = 0
  let stop: 'unauthorized' | 'unknown' | 'partial' | 'inactive' | null = null
  for (const item of items) {
    if (!handlers.active()) { stop = 'inactive'; break }
    const { path, name } = item
    const progress = { name, done, total } as { name: string; done: number; total: number; copied?: number }
    if (weighted) progress.copied = copied
    handlers.progress(progress)
    let itemWeight = Math.max(1, weight(item))
    try {
      const report = (itemCopied: number) => {
        const extra = Math.max(0, itemCopied - itemWeight)
        handlers.progress({ name, done, total: total + extra, copied: copied + Math.max(0, itemCopied) })
      }
      const entry = await handlers.execute(item, weighted ? report : undefined)
      const outcome: BatchOutcome = { path, state: 'succeeded' }
      if (entry) outcome.destination = entry.path
      if (entry?.itemCount !== undefined) {
        outcome.itemCount = entry.itemCount
        if (weighted) {
          total += entry.itemCount - itemWeight
          itemWeight = entry.itemCount
        }
      }
      if (entry?.changedPaths?.length) outcome.changedPaths = entry.changedPaths
      outcomes.push(outcome)
      copied += itemWeight
    } catch (reason) {
      const status = reason instanceof ApiError ? reason.status : undefined
      const state = writeOutcome(reason)
      if (state !== 'notApplied') {
        outcomes.push({ path, state, error: writeNotice(reason) })
        if (state !== 'published') { stop = state; break }
        done += itemWeight
        copied += itemWeight
        continue
      }
      const error = handlers.failure ? handlers.failure(reason)
        : status === 409 ? `目标冲突，未覆盖已有项目。 ${messageOf(reason)}` : messageOf(reason)
      outcomes.push({ path, state: 'failed', error })
      if (status === 401) { stop = 'unauthorized'; break }
    }
    done += itemWeight
  }
  for (let index = outcomes.length; index < items.length; index++) {
    outcomes.push({ path: items[index].path, state: 'skipped' })
  }
  return { outcomes, stop }
}

export function batchSummary(outcomes: readonly BatchOutcome[]) {
  const counts = { succeeded: 0, failed: 0, unknown: 0, skipped: 0, partial: 0, published: 0 }
  for (const { state } of outcomes) counts[state]++
  return formatBatchCounts(counts)
}

export function formatBatchCounts(counts: Record<'succeeded' | 'failed' | 'unknown' | 'skipped', number> & Partial<Record<'published' | 'partial', number>>) {
  const summary = [`成功 ${counts.succeeded} 项`, `失败 ${counts.failed} 项`, `未执行 ${counts.skipped} 项`]
  if (counts.unknown) summary.splice(2, 0, `结果不明 ${counts.unknown} 项`)
  if (counts.partial) summary.splice(2, 0, `部分完成 ${counts.partial} 项`)
  if (counts.published) summary.splice(1, 0, `已发布但有异常 ${counts.published} 项`)
  return summary.join('，')
}
