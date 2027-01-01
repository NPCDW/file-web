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
    if (delay === 250) queueMicrotask(callback)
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
    if (delay === 250) queueMicrotask(callback)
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
  await archive.downloadStarted()
  assert.equal(archive.task.value.href, href)
  assert.match(flashes[0], /可再次点击/)
  archive.dismiss()
  assert.equal(archive.task.value, null)
})

test('a consumed archive link changes task state after status confirmation and permits a new task', async t => {
  t.mock.method(globalThis, 'setTimeout', (callback, delay) => {
    if (delay === 1500 || delay === 250) queueMicrotask(callback)
    return { delay }
  })
  t.mock.method(globalThis, 'clearTimeout', () => {})
  let createCalls = 0
  let statusCalls = 0
  t.mock.method(api, 'createArchive', async (_paths, _format, id) => { createCalls++; return { id } })
  t.mock.method(api, 'archiveStatus', async () => {
    statusCalls++
    if (statusCalls > 1) throw new ApiError(404, '任务不存在')
    return { state: 'ready', filename: 'archive.zip', expiresAt: Date.now() + 60_000 }
  })
  const archive = useArchive(() => true, () => 1, () => {})
  await archive.create(['first'], 'zip')
  assert.equal(archive.task.value.state, 'ready')
  await archive.downloadStarted()
  assert.equal(archive.task.value.state, 'handed-off')
  assert.equal(archive.busy.value, false)
  await archive.create(['second'], 'tar.gz')
  assert.equal(createCalls, 2)
})

function fixtureDownload(t, handleStatus, { expiresAt = Date.now() + 60_000, timeout = false } = {}) {
  let expire
  t.mock.method(globalThis, 'setTimeout', (callback, delay) => {
    const timer = { canceled: false }
    if (delay === 1500 || delay === 250 || (timeout && delay === 1000)) {
      queueMicrotask(() => { if (!timer.canceled) callback() })
    } else if (delay > 1000) expire = callback
    return timer
  })
  t.mock.method(globalThis, 'clearTimeout', timer => { if (timer) timer.canceled = true })
  t.mock.method(api, 'createArchive', async (_paths, _format, id) => ({ id }))
  t.mock.method(api, 'archiveStatus', handleStatus)
  api.archiveStatus.mock.mockImplementationOnce(async () => ({ state: 'ready', filename: 'archive.zip', expiresAt }))
  const messages = []
  const archive = useArchive(() => true, () => 1, message => messages.push(message))
  return { archive, messages, expire: () => expire() }
}

test('download confirmation retries a network error and blocks another native activation until consumption is seen', async t => {
  const { archive } = fixtureDownload(t, async () => { throw new ApiError(404, '链接已消费') })
  await archive.create(['first'], 'zip')
  api.archiveStatus.mock.mockImplementationOnce(async () => { throw new ApiError(0, '网络中断') })
  const event = () => ({ defaultPrevented: false, preventDefault() { this.defaultPrevented = true } })
  const first = event()
  const duplicate = event()
  const check = archive.downloadStarted(first)
  assert.equal(archive.checkingDownload.value, true)
  await archive.downloadStarted(duplicate)
  assert.equal(first.defaultPrevented, false)
  assert.equal(duplicate.defaultPrevented, true)
  await check
  assert.equal(archive.task.value.state, 'handed-off')
  assert.equal(archive.checkingDownload.value, false)
  assert.equal(api.archiveStatus.mock.callCount(), 3)
})

test('download confirmation times out a stalled request and unlocks the link after a finite number of checks', async t => {
  const { archive, messages } = fixtureDownload(t, () => new Promise(() => {}), { timeout: true })
  await archive.create(['first'], 'zip')
  const ready = archive.task.value
  await archive.downloadStarted()
  assert.equal(archive.task.value, ready)
  assert.equal(archive.checkingDownload.value, false)
  const calls = api.archiveStatus.mock.calls.slice(1)
  assert.equal(calls.length, 6)
  assert.ok(calls.every(call => call.arguments[1].aborted))
  assert.match(messages.at(-1), /无法确认.*可再次点击/)
})

test('dismissing a pending download aborts its check and ignores a delayed response after another archive is ready', async t => {
  const old = Promise.withResolvers()
  const entered = Promise.withResolvers()
  let signal
  const { archive } = fixtureDownload(t, async () => ({ state: 'ready', filename: 'new.zip' }))
  await archive.create(['first'], 'zip')
  api.archiveStatus.mock.mockImplementationOnce((_id, request) => {
    signal = request
    entered.resolve()
    return old.promise
  })
  const check = archive.downloadStarted()
  await entered.promise
  archive.dismiss()
  assert.ok(signal.aborted)
  await check
  await archive.create(['next'], 'zip')
  const next = archive.task.value
  old.reject(new ApiError(404, '旧链接'))
  await Promise.resolve()
  assert.equal(archive.task.value, next)
  assert.equal(archive.checkingDownload.value, false)
})

test('link expiration aborts a pending download check and ignores a network response that arrives later', async t => {
  const old = Promise.withResolvers()
  const entered = Promise.withResolvers()
  let signal
  const { archive, expire } = fixtureDownload(t, (_id, request) => {
    signal = request
    entered.resolve()
    return old.promise
  })
  await archive.create(['first'], 'zip')
  const check = archive.downloadStarted()
  await entered.promise
  expire()
  assert.ok(signal.aborted)
  await check
  old.reject(new ApiError(0, '网络中断'))
  await Promise.resolve()
  assert.equal(archive.task.value.state, 'expired')
  assert.equal(archive.checkingDownload.value, false)
})
