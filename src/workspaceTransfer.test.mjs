import assert from 'node:assert/strict'
import { test } from 'node:test'
import { api, ApiError } from './api.ts'
import { applyConflictPolicy, checkTransfers, conflictChoices, runCheckedTransfers } from './workspaceTransfer.ts'

const items = ['报告.txt', '文件夹', '普通.txt', '缺失.txt', '未知.txt'].map(name => ({
  name, path: `当前/${name}`, destination: `目标 目录/${name}`,
}))

test('transfer checks are read-only and keep results in selection order', async () => {
  const first = Promise.withResolvers()
  const started = []
  const result = checkTransfers(items, {
    active: () => true,
    check: async item => {
      const index = items.indexOf(item)
      started.push(index)
      if (index === 0) { await first.promise; return { conflict: 'file' } }
      if (index === 1) return { conflict: 'directory' }
      if (index === 2) return { conflict: null }
      if (index === 3) throw new ApiError(404, '文件不存在。')
      return { conflict: 'unexpected' }
    },
  })
  assert.deepEqual(started, [0, 1, 2, 3])
  first.resolve()
  const checks = await result
  assert.deepEqual(checks.map(({ path, state, conflict }) => [path, state, conflict]), [
    [items[0].path, 'conflict', 'file'], [items[1].path, 'conflict', 'directory'], [items[2].path, 'ready', undefined],
    [items[3].path, 'failed', undefined], [items[4].path, 'failed', undefined],
  ])
  assert.match(checks[4].error, /无法识别/)
})

test('conflict choices only offer overwrite for regular file conflicts and never offer directory merge', () => {
  const policies = kind => conflictChoices[kind].options.map(({ policy }) => policy)
  assert.deepEqual(policies('file'), ['overwrite', 'rename'])
  assert.deepEqual(policies('directory'), ['rename'])
  assert.deepEqual(policies('self'), ['rename'])
  assert.deepEqual(policies('other'), ['rename'])
})

test('apply all resolves pending same-kind conflicts without changing earlier choices or other kinds', () => {
  const checks = [
    { ...items[0], state: 'conflict', conflict: 'file', policy: 'rename' },
    { ...items[2], state: 'conflict', conflict: 'file' },
    { ...items[1], state: 'conflict', conflict: 'directory' },
    { ...items[3], state: 'conflict', conflict: 'file' },
    { ...items[4], state: 'conflict', conflict: 'self' },
    { name: '备份', path: '当前/备份', destination: '目标 目录/备份', state: 'conflict', conflict: 'directory' },
  ]
  assert.equal(applyConflictPolicy(checks, 'overwrite', true), true)
  assert.deepEqual(checks.map(item => item.policy), ['rename', 'overwrite', undefined, 'overwrite', undefined, undefined])
  assert.equal(applyConflictPolicy(checks, 'overwrite', true), false)
  assert.equal(applyConflictPolicy(checks, 'merge-rename', true), false)
  assert.equal(applyConflictPolicy(checks, 'rename', true), true)
  assert.deepEqual(checks.map(item => item.policy), ['rename', 'overwrite', 'rename', 'overwrite', undefined, 'rename'])
})

test('without apply all, the choice resolves only the current conflict', () => {
  const checks = [items[0], items[2]].map(item => ({ ...item, state: 'conflict', conflict: 'file' }))
  assert.equal(applyConflictPolicy(checks, 'rename', false), true)
  assert.deepEqual(checks.map(item => item.policy), ['rename', undefined])
})

test('pending conflicts prevent all writes; approved batches report actual names and preflight failures', async () => {
  const checks = [
    { ...items[2], state: 'ready' },
    { ...items[0], state: 'conflict', conflict: 'file' },
    { ...items[3], state: 'failed', error: '文件不存在。' },
  ]
  const executed = []
  const renamed = '目标 目录/报告-a1b2c3.txt'
  const handlers = {
    active: () => true,
    progress: () => {},
    execute: async (item, policy) => {
      executed.push([item.path, policy])
      return { path: policy === 'rename' ? renamed : item.destination }
    },
  }
  assert.equal(await runCheckedTransfers(checks, handlers), null)
  assert.deepEqual(executed, [])
  checks[1].policy = 'rename'
  const { outcomes, stop } = await runCheckedTransfers(checks, handlers)
  assert.equal(stop, null)
  assert.deepEqual(executed, [[items[2].path, undefined], [items[0].path, 'rename']])
  assert.deepEqual(outcomes, [
    { path: items[2].path, state: 'succeeded', destination: items[2].destination },
    { path: items[0].path, state: 'succeeded', destination: renamed },
    { path: items[3].path, state: 'failed', error: '文件不存在。' },
  ])
})

test('preflight and execution preserve Unicode paths and send a policy only when chosen', async t => {
  const { path, destination } = items[0]
  const requests = []
  t.mock.method(globalThis, 'fetch', async (url, init) => {
    requests.push([url, init.method, JSON.parse(init.body)])
    return Response.json(url === '/api/transfer/check' ? { conflict: 'file' } : { path: destination })
  })
  assert.deepEqual(await api.checkTransfer('copy', path, destination), { conflict: 'file' })
  await api.copy(path, destination, false, 'rename')
  await api.move(path, destination)
  assert.deepEqual(requests, [
    ['/api/transfer/check', 'POST', { mode: 'copy', source: path, destination, includeCount: true }],
    ['/api/copy', 'POST', { source: path, destination, conflict: 'rename' }],
    ['/api/move', 'POST', { source: path, destination }],
  ])
})
