import assert from 'node:assert/strict'
import { test } from 'node:test'
import { ApiError } from './api.ts'
import { batchSummary, runBatch } from './workspaceBatch.ts'

const entries = ['first', 'second', 'third'].map(name => ({ path: `origin/${name}`, name }))

function queued(steps) {
  const called = []
  const progress = []
  let current = 0
  const result = runBatch(entries, {
    active: () => true,
    progress: update => progress.push(update),
    execute: async entry => {
      called.push(entry.path)
      await steps[current++]?.()
    },
  })
  return { called, result, progress }
}

test('batch serializes requests and continues after an ordinary conflict', async () => {
  const first = Promise.withResolvers()
  const { called, result, progress } = queued([
    () => first.promise,
    () => { throw new ApiError(409, '目标已存在。') },
  ])
  assert.deepEqual(called, ['origin/first'])
  assert.deepEqual(progress, [{ name: 'first', done: 0, total: 3 }])
  first.resolve()
  const { outcomes, stop } = await result
  assert.deepEqual(called, entries.map(entry => entry.path))
  assert.deepEqual(progress.map(item => item.done), [0, 1, 2])
  assert.equal(stop, null)
  assert.deepEqual(outcomes.map(item => item.state), ['succeeded', 'failed', 'succeeded'])
  assert.match(outcomes[1].error, /未覆盖/)
  assert.equal(batchSummary(outcomes), '成功 2 项，失败 1 项，未执行 0 项')
})

test('batch stops after unauthorized and reports the remaining items as not executed', async () => {
  const { called, result } = queued([undefined, () => { throw new ApiError(401, '请重新登录。') }])
  const { outcomes, stop } = await result
  assert.equal(stop, 'unauthorized')
  assert.deepEqual(called, ['origin/first', 'origin/second'])
  assert.deepEqual(outcomes.map(item => item.state), ['succeeded', 'failed', 'skipped'])
  assert.equal(batchSummary(outcomes), '成功 1 项，失败 1 项，未执行 1 项')
})

test('an unconfirmed request is not retried or called a definite failure', async () => {
  for (const status of [0, 200, 408, 502, 504]) {
    const { called, result } = queued([() => { throw new ApiError(status, '连接中断。') }])
    const { outcomes, stop } = await result
    assert.equal(stop, 'unknown')
    assert.deepEqual(called, ['origin/first'])
    assert.deepEqual(outcomes.map(item => item.state), ['unknown', 'skipped', 'skipped'])
    assert.equal(batchSummary(outcomes), '成功 0 项，失败 0 项，结果不明 1 项，未执行 2 项')
  }
})

test('invalidating the session while a request is pending prevents any later requests', async () => {
  const first = Promise.withResolvers()
  let active = true
  const called = []
  const result = runBatch(entries, {
    active: () => active,
    progress: () => {},
    execute: entry => {
      called.push(entry.path)
      return first.promise
    },
  })
  active = false
  first.resolve()
  assert.equal((await result).stop, 'inactive')
  assert.deepEqual(called, ['origin/first'])
})

test('completed copies replace preflight estimates in later progress updates', async () => {
  const progress = []
  await runBatch(entries, {
    active: () => true,
    weight: () => 3,
    progress: update => progress.push(update),
    execute: async (item, report) => {
      if (item.name === 'second') report(5)
      return { path: item.name, itemCount: item.name === 'first' ? 2 : 5 }
    },
  })
  assert.deepEqual(progress[1], { name: 'second', done: 2, total: 8, copied: 2 })
  assert.deepEqual(progress[2], { name: 'second', done: 2, total: 10, copied: 7 })
  assert.deepEqual(progress[3], { name: 'third', done: 7, total: 10, copied: 7 })
})

test('weighted copy progress reports committed items and leaves a failed directory uncounted', async () => {
  const progress = []
  const result = await runBatch(entries.slice(0, 2), {
    active: () => true,
    progress: update => progress.push(update),
    weight: item => item.name === 'first' ? 4 : 3,
    execute: async item => {
      if (item.name === 'second') throw new Error('copy failed')
      return { path: 'backup/' + item.name, itemCount: 4 }
    },
  })
  assert.deepEqual(progress, [
    { name: 'first', done: 0, total: 7, copied: 0 },
    { name: 'second', done: 4, total: 7, copied: 4 },
  ])
  assert.equal(result.outcomes[0].itemCount, 4)
  assert.equal(result.outcomes[1].state, 'failed')
})

test('published write errors keep the committed path and partial failures stop every later write', async () => {
  const called = []
  const result = await runBatch(entries, {
    active: () => true,
    progress: () => {},
    execute: async entry => {
      called.push(entry.path)
      if (entry.name === 'first') throw new ApiError(500, '目录同步失败', 'postCommitCheckFailed', 'published', ['backup/first'])
      if (entry.name === 'second') throw new ApiError(409, '部分删除', 'removeIncomplete', 'partial', ['origin/second'])
    },
  })
  assert.equal(result.stop, 'partial')
  assert.deepEqual(called, ['origin/first', 'origin/second'])
  assert.deepEqual(result.outcomes.map(outcome => outcome.state), ['published', 'partial', 'skipped'])
  assert.ok(result.outcomes[0].error.includes('/backup/first'))
  assert.equal(batchSummary(result.outcomes), '成功 0 项，已发布但有异常 1 项，失败 0 项，部分完成 1 项，未执行 1 项')
})
