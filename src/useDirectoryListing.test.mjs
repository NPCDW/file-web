import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { test } from 'node:test'
import { nextTick } from 'vue'
import { api, ApiError } from './api.ts'

const moduleUrl = new URL('./useDirectoryListing.ts', import.meta.url).href
const hooks = registerHooks({
  resolve(specifier, context, nextResolve) {
    return nextResolve(context.parentURL.startsWith(new URL('./', import.meta.url).href) && /^\.\/[^/.]+$/.test(specifier)
      ? specifier + '.ts' : specifier, context)
  },
})
let useDirectoryListing
try {
  useDirectoryListing = (await import(moduleUrl)).useDirectoryListing
} finally {
  hooks.deregister()
}

const entry = (path, name = path) => ({ path, name, kind: 'file', size: 0, modifiedAt: 0, permissions: 'rw-r--r--', mime: null, preview: null, editable: false })
const directory = { ...entry(''), kind: 'directory', name: '/' }
const page = (entries, total, nextCursor = null) => ({ directory, entries, total, nextCursor })

function fixture(t, list) {
  t.mock.method(api, 'list', list)
  t.mock.method(api, 'storage', async () => ({ total: 1, used: 0, available: 1 }))
  const messages = []
  const listing = useDirectoryListing(() => true, () => true, () => 1, (message, error) => messages.push({ message, error }))
  return { listing, messages }
}

test('server page order and totals remain authoritative across continuations', async t => {
  const calls = []
  const { listing } = fixture(t, async (...args) => {
    calls.push(args)
    return calls.length === 1
      ? page([entry('z-last'), entry('a-first')], 4, 'snapshot.2')
      : page([entry('m-middle'), entry('b-next')], 4, null)
  })
  await listing.load()
  assert.deepEqual(listing.entries.value.map(item => item.path), ['z-last', 'a-first'])
  assert.equal(listing.total.value, 4)
  assert.equal(await listing.loadMore(), true)
  assert.deepEqual(listing.entries.value.map(item => item.path), ['z-last', 'a-first', 'm-middle', 'b-next'])
  assert.deepEqual(calls[1][3], { limit: 100, filter: '', sort: 'name', descending: false, cursor: 'snapshot.2' })
  assert.equal(listing.nextCursor.value, null)
})

test('skipped paths belong to the current snapshot and reset on navigation', async t => {
  const { listing } = fixture(t, async path => path === 'deep'
    ? { ...page([], 0), skippedPaths: 3 }
    : page([], 0))
  await listing.load('deep')
  assert.equal(listing.skippedPaths.value, 3)
  await listing.load('other')
  assert.equal(listing.skippedPaths.value, 0)
})

test('a nearest-parent fallback refreshes the original directory after a pending write', async t => {
  const pending = Promise.withResolvers()
  const { listing } = fixture(t, async path => path === 'gone' ? pending.promise : page([entry('new')], 1))
  const navigation = listing.navigate('/gone')
  listing.refresh()
  pending.resolve(page([], 0))
  await navigation
  assert.equal(listing.path.value, '')
  assert.deepEqual(listing.entries.value.map(item => item.path), ['new'])
  assert.equal(listing.loading.value, false)
})

test('simultaneous scroll and select-all share one continuation request', async t => {
  let continuationCalls = 0
  const next = Promise.withResolvers()
  const { listing } = fixture(t, async (_path, _nearest, _signal, options) => {
    if (options.cursor) {
      continuationCalls++
      return next.promise
    }
    return page([entry('one')], 2, 'snapshot.1')
  })
  await listing.load()
  const firstPage = listing.entries.value
  const loadAll = listing.loadAll(() => true)
  const scrollRequest = listing.loadMore()
  assert.equal(continuationCalls, 1)
  next.resolve(page([entry('two')], 2))
  assert.equal(await scrollRequest, true)
  assert.equal(await loadAll, true)
  assert.equal(listing.entries.value, firstPage)
  assert.deepEqual(listing.entries.value.map(item => item.path), ['one', 'two'])
})

for (const status of [400, 409]) test('a rejected continuation (' + status + ') exposes the refresh state', async t => {
  const { listing } = fixture(t, async (_path, _nearest, _signal, options) => {
    if (options.cursor) throw new ApiError(status, '目录列表游标已失效，请刷新后重试')
    return page([entry('one')], 2, 'snapshot.1')
  })
  await listing.load()
  assert.equal(await listing.loadMore(), false)
  assert.equal(listing.loadMoreError.value, 'expired')
  assert.equal(await listing.loadMore(), false)
  assert.equal(listing.entries.value.length, 1)
})

test('outdated navigation cannot replace the current directory or its continuation', async t => {
  const first = Promise.withResolvers()
  const { listing } = fixture(t, async path => {
    if (path === 'slow') return first.promise
    return { ...page([entry('current')], 2, 'current.1'), directory: { ...directory, path } }
  })
  const oldLoad = listing.load('slow')
  await listing.load('current')
  first.resolve({ ...page([entry('stale')], 1), directory: { ...directory, path: 'slow' } })
  await oldLoad
  assert.equal(listing.path.value, 'current')
  assert.equal(listing.nextCursor.value, 'current.1')
  assert.deepEqual(listing.entries.value.map(item => item.path), ['current'])
})

test('failed deferred navigation retains the visible directory and existing pages', async t => {
  const { listing } = fixture(t, async path => {
    if (path === 'missing') throw new ApiError(404, '目录不存在')
    return { ...page([entry('current')], 2, 'current.1'), directory: { ...directory, path } }
  })
  await listing.load('current')
  await listing.load('missing', false, true)
  await nextTick()
  assert.equal(listing.path.value, 'current')
  assert.equal(listing.nextCursor.value, 'current.1')
  assert.deepEqual(listing.entries.value.map(item => item.path), ['current'])
})
