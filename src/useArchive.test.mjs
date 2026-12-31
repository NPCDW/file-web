import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createRenderer, nextTick } from 'vue'
import { api, ApiError } from './api.ts'
import { useArchive } from './useArchive.ts'

const renderer = createRenderer({
  createComment: () => ({}),
  insert() {},
  remove() {},
  parentNode: () => null,
  nextSibling: () => null,
})

test('a late 404 after dismissing an archive cannot replace the next ready link', async t => {
  t.mock.method(globalThis, 'setTimeout', (callback, delay) => {
    if (delay === 1500) queueMicrotask(callback)
  })
  const started = Promise.withResolvers()
  const oldStatus = Promise.withResolvers()
  t.mock.method(api, 'createArchive', async (_paths, _format, id) => ({ id }))
  t.mock.method(api, 'archiveStatus', async () => ({ state: 'ready', filename: 'new.tar.gz' }))
  api.archiveStatus.mock.mockImplementationOnce(() => {
    started.resolve()
    return oldStatus.promise
  })
  const archive = useArchive(() => true, () => 1, () => {})
  const first = archive.create(['old'], 'zip')
  await started.promise
  archive.dismiss()
  await archive.create(['new'], 'tar.gz')
  const link = archive.task.value
  assert.equal(link.state, 'ready')
  oldStatus.reject(new ApiError(404, '已过期'))
  await first
  assert.equal(archive.task.value, link)
  assert.equal(archive.busy.value, false)
})

test('archive creation retries the same request ID after an unknown result and keeps its ready link', async t => {
  t.mock.method(globalThis, 'setTimeout', (callback, delay) => {
    if (delay === 1500) queueMicrotask(callback)
    return { delay }
  })
  t.mock.method(globalThis, 'clearTimeout', () => {})
  const flashes = []
  let archive
  const app = renderer.createApp({
    setup() {
      archive = useArchive(() => true, () => 1, message => flashes.push(message))
      return () => null
    },
  })
  app.mount({})
  t.after(() => {
    app.unmount()
  })

  let createCalls = 0
  t.mock.method(api, 'createArchive', async (_paths, _format, id) => {
    createCalls++
    if (createCalls === 1) throw new ApiError(0, '连接中断')
    return { id }
  })
  t.mock.method(api, 'archiveStatus', async () => ({
    state: 'ready',
    filename: 'archive.zip',
    expiresAt: Date.now() + 60_000,
  }))

  await archive.create(['folder'], 'zip')
  await nextTick()
  assert.equal(createCalls, 2)
  assert.equal(api.createArchive.mock.calls[0].arguments[2], api.createArchive.mock.calls[1].arguments[2])
  assert.equal(archive.task.value.state, 'ready')
  const href = archive.task.value.href
  archive.downloadStarted()
  assert.equal(archive.task.value.href, href)
  assert.match(flashes[0], /可以再次点击/)
  archive.dismiss()
  assert.equal(archive.task.value, null)
})
