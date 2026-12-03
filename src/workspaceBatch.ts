import { ApiError, messageOf } from './api.ts'

export type BatchMode = 'move' | 'copy' | 'delete'
type BatchItem = { path: string; name: string }
export type BatchOutcome = { path: string } & (
  { state: 'succeeded'; destination?: string } | { state: 'skipped' } | { state: 'failed' | 'unknown'; error: string }
)

export const batchLabels: Record<BatchMode, string> = { move: '批量移动', copy: '批量复制', delete: '批量删除' }

export async function runBatch<T extends BatchItem>(items: readonly T[], handlers: {
  active(): boolean
  execute(item: T): Promise<{ path: string } | void>
  progress(current: { name: string; done: number; total: number }): void
  failure?(reason: unknown): string
}) {
  const outcomes: BatchOutcome[] = []
  let stop: 'unauthorized' | 'unknown' | 'inactive' | null = null
  for (const item of items) {
    if (!handlers.active()) { stop = 'inactive'; break }
    const { path, name } = item
    handlers.progress({ name, done: outcomes.length, total: items.length })
    try {
      const entry = await handlers.execute(item)
      outcomes.push(entry ? { path, state: 'succeeded', destination: entry.path } : { path, state: 'succeeded' })
    } catch (reason) {
      const status = reason instanceof ApiError ? reason.status : undefined
      if (status === 0 || status === 408 || status === 502 || status === 504 || (status !== undefined && status >= 200 && status < 300)) {
        outcomes.push({ path, state: 'unknown', error: '未能确认服务端结果；请检查实际文件状态后再决定是否重试。' })
        stop = 'unknown'
        break
      }
      const error = handlers.failure ? handlers.failure(reason)
        : status === 409 ? `目标冲突，未覆盖已有项目。 ${messageOf(reason)}` : messageOf(reason)
      outcomes.push({ path, state: 'failed', error })
      if (status === 401) { stop = 'unauthorized'; break }
    }
  }
  for (let index = outcomes.length; index < items.length; index++) {
    outcomes.push({ path: items[index].path, state: 'skipped' })
  }
  return { outcomes, stop }
}

export function batchSummary(outcomes: readonly BatchOutcome[]) {
  const counts = { succeeded: 0, failed: 0, unknown: 0, skipped: 0 }
  for (const { state } of outcomes) counts[state]++
  const summary = [`成功 ${counts.succeeded} 项`, `失败 ${counts.failed} 项`, `未执行 ${counts.skipped} 项`]
  if (counts.unknown) summary.splice(2, 0, `结果不明 ${counts.unknown} 项`)
  return summary.join('，')
}
