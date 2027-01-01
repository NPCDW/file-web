import { test } from 'node:test'
import assert from 'node:assert/strict'
import { createServer } from 'vite'
import { h } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { MIB, TEXT_LIMIT, canEdit, canPreview, navigationPath, previewPage, routeEntry, validateName, validatePath } from './files.ts'
import { api, ApiError } from './api.ts'
import { parseMib } from './preferences.ts'

test('all preview pages reconstruct the source without cutting Unicode characters', () => {
  const prefix = '中'.repeat(256 * 1024 - 1)
  const source = `${prefix}🙂尾`
  const first = previewPage(source, 0)
  const next = previewPage(source, 1)
  assert.equal(first.text, `${prefix}🙂`)
  assert.equal(next.text, '尾')
  assert.equal(first.hasNext, true)
  assert.equal(next.hasNext, false)
})

const file = (overrides = {}) => ({
  path: 'test.txt', name: 'test.txt', kind: 'file', size: 24, modifiedAt: 0,
  permissions: '644', mime: 'text/plain', preview: 'text', editable: true, ...overrides,
})

for (const [size, gated] of [[MIB - 1, false], [MIB, true], [MIB + 1, true]]) {
  test(`editable and preview-only entries stay on their chosen surfaces at ${size} bytes`, () => {
    const entry = file({ size })
    const previewOnly = file({ size, editable: false })
    assert.deepEqual(routeEntry(entry), { kind: 'editor', gated })
    assert.deepEqual(routeEntry(entry, 'preview'), { kind: 'preview', gated })
    assert.deepEqual(routeEntry(entry, 'edit'), { kind: 'editor', gated })
    assert.deepEqual(routeEntry(previewOnly), { kind: 'preview', gated })
    assert.deepEqual(routeEntry(previewOnly, 'edit'), { kind: 'details' })
  })
}

test('unsupported, special and oversized text entries stay in details even for explicit requests', () => {
  for (const entry of [file({ preview: null, editable: false }), file({ kind: 'symlink' }), file({ kind: 'other' }), file({ size: TEXT_LIMIT + 1 })]) {
    assert.deepEqual(routeEntry(entry), { kind: 'details' })
    assert.deepEqual(routeEntry(entry, 'preview'), { kind: 'details' })
    assert.deepEqual(routeEntry(entry, 'edit'), { kind: 'details' })
    assert.equal(canPreview(entry), false)
    assert.equal(canEdit(entry), false)
  }
})

test('directory rows only show More and keep editing in the menu for editable files', async t => {
  const server = await createServer({ server: { middlewareMode: true, watch: null, ws: false }, optimizeDeps: { noDiscovery: true } })
  t.after(() => server.close())
  const { default: EntryActions } = await server.ssrLoadModule('/src/components/EntryActions.vue')
  const entries = [file(), file({ preview: 'image', mime: 'image/png', editable: false }),
    ...['directory', 'symlink', 'other'].map(kind => file({ kind }))]
  for (const entry of entries) {
    const { kind } = entry
    const props = { entry, previewable: canPreview(entry), editable: canEdit(entry), downloading: false, archiveDisabled: false }
    const row = await renderToString(h(EntryActions, { ...props, expanded: false }))
    assert.equal(row.match(/<button\b/g)?.length, 1)
    assert.ok(row.includes(`aria-label="更多操作：${entry.name}"`))

    const menu = await renderToString(h(EntryActions, { ...props, expanded: true }))
    const hasButton = label => menu.includes(`>${label}</button>`)
    assert.equal(hasButton('编辑文本'), canEdit(entry))
    for (const label of ['复制', '移动', '重命名', '详细信息']) assert.ok(hasButton(label), `${kind}: ${label}`)
    for (const label of ['下载', '预览']) assert.equal(hasButton(label), kind === 'file', `${kind}: ${label}`)
    assert.equal(hasButton('打包下载'), kind === 'directory', kind)
  }
})

test('directories browse normally; supported large media opens a confirmation in preview', () => {
  const directory = file({ kind: 'directory', size: MIB + 1 })
  assert.deepEqual(routeEntry(directory), { kind: 'directory' })
  assert.deepEqual(routeEntry(directory, 'preview'), { kind: 'details' })
  for (const preview of ['image', 'video', 'audio']) {
    const media = file({ preview, editable: false, size: 40 * MIB })
    assert.deepEqual(routeEntry(media), { kind: 'preview', gated: true })
    assert.deepEqual(routeEntry(media, 'preview'), { kind: 'preview', gated: true })
    assert.deepEqual(routeEntry(media, 'edit'), { kind: 'details' })
  }
})

test('threshold is inclusive and hard limits take precedence for default and explicit routes', () => {
  const limits = { maxBytes: 2 * MIB, autoBytes: MIB / 2 }
  const blocked = { kind: 'details' }
  assert.deepEqual(routeEntry(file({ size: limits.autoBytes - 1 }), 'open', limits), { kind: 'editor', gated: false })
  assert.deepEqual(routeEntry(file({ size: limits.autoBytes }), 'open', limits), { kind: 'editor', gated: true })
  assert.deepEqual(routeEntry(file({ size: limits.maxBytes }), 'edit', limits), { kind: 'editor', gated: true })
  assert.deepEqual(routeEntry(file({ size: limits.maxBytes + 1 }), 'edit', limits), blocked)
  const image = file({ size: limits.maxBytes + 1, preview: 'image', editable: false })
  assert.deepEqual(routeEntry(image, 'open', limits), blocked)
  assert.deepEqual(routeEntry(image, 'preview', limits), blocked)
  assert.deepEqual(routeEntry(file({ size: 0 }), 'open', { maxBytes: 0, autoBytes: 0 }), { kind: 'editor', gated: true })
  assert.deepEqual(routeEntry(file({ size: 1 }), 'open', { maxBytes: 0, autoBytes: 0 }), blocked)
  assert.equal(canEdit(file({ size: TEXT_LIMIT }), 64 * MIB), true)
  assert.equal(canEdit(file({ size: TEXT_LIMIT + 1 }), 64 * MIB), false)
})

test('only a default open tries unknown regular files as text, within the usual size limits', () => {
  const unknown = file({ name: 'config.custom', path: 'config.custom', mime: null, preview: null, editable: false })
  const details = { kind: 'details' }
  assert.deepEqual(routeEntry(unknown), { kind: 'try-text', gated: false })
  assert.deepEqual(routeEntry({ ...unknown, size: MIB }), { kind: 'try-text', gated: true })
  assert.deepEqual(routeEntry({ ...unknown, size: TEXT_LIMIT }), { kind: 'try-text', gated: true })
  assert.deepEqual(routeEntry({ ...unknown, size: TEXT_LIMIT + 1 }), details)
  assert.deepEqual(routeEntry(unknown, 'open', { maxBytes: unknown.size - 1, autoBytes: MIB }), details)
  for (const intent of ['edit', 'preview']) assert.deepEqual(routeEntry(unknown, intent), details)
  for (const kind of ['symlink', 'other']) assert.deepEqual(routeEntry({ ...unknown, kind }), details)
  assert.deepEqual(routeEntry({ ...unknown, mime: 'application/octet-stream' }), details)
})

test('settings accept fractional MiB, zero and whole byte equivalents', () => {
  assert.equal(parseMib('0'), 0)
  assert.equal(parseMib('0.5'), MIB / 2)
  assert.equal(parseMib(String(1 / MIB)), 1)
  for (const invalid of ['', '-1', 'NaN', 'Infinity', '1e20']) assert.equal(parseMib(invalid), undefined)
})

test('settings use authenticated GET and a partial JSON PATCH preserving null and omitting untouched fields', async t => {
  const initial = {
    root: '/data', webRoot: 'dist', bind: '127.0.0.1:8080', secureCookies: true, uploadLimit: 1024 * MIB,
    preferences: { maxBytes: MIB, autoBytes: 2 * MIB, shortcuts: ['资料/草稿'], layout: 'list' },
    overridden: ['root'], pendingRestart: false,
  }
  const updated = { ...initial, preferences: { ...initial.preferences, maxBytes: null, layout: 'grid' }, pendingRestart: true }
  const changes = { token: 't'.repeat(32), preferences: { maxBytes: null, layout: 'grid' } }
  const fetch = t.mock.method(globalThis, 'fetch', async (url, init) => {
    assert.equal(url, '/api/settings')
    assert.equal(init.credentials, 'same-origin')
    assert.equal(init.headers.get('X-File-Web'), '1')
    if ((init.method ?? 'GET') === 'GET') return Response.json(initial)
    assert.equal(init.method, 'PATCH')
    assert.equal(init.headers.get('Content-Type'), 'application/json')
    assert.deepEqual(JSON.parse(init.body), changes)
    return Response.json(updated)
  })
  assert.deepEqual(await api.settings(), initial)
  assert.deepEqual(await api.patchSettings(changes), updated)
  assert.equal(fetch.mock.callCount(), 2)
})

test('failed settings requests report server errors and can be retried', async t => {
  const failure = Response.json({ error: '设置暂不可用。' }, { status: 503 })
  const restored = { preferences: { layout: 'grid' } }
  let attempts = 0
  t.mock.method(globalThis, 'fetch', async () => ++attempts === 1 ? failure : Response.json(restored))
  await assert.rejects(api.settings(), reason => reason instanceof ApiError && reason.status === 503 && reason.message.includes('设置暂不可用。'))
  assert.deepEqual(await api.settings(), restored)
})

test('navigation paths accept root slashes and preserve directory names', () => {
  assert.equal(navigationPath('/资料/ 含空格 /'), '资料/ 含空格 ')
  assert.equal(navigationPath('资料/记录 #1'), '资料/记录 #1')
  assert.equal(navigationPath('/'), '')
  assert.equal(navigationPath(''), '')
  for (const path of ['//', '//folder', '/folder//', 'a//b', 'a/./b', 'a/../b', 'a\\b', 'a\0b']) {
    assert.throws(() => navigationPath(path), Error, path)
  }
})

test('only typed navigation opts into nearest-directory listing', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', async url => {
    const query = new URL(url, 'http://localhost').searchParams
    assert.equal(query.get('path'), '资料/缺失 #1')
    return Response.json({ directory: { path: query.has('nearest') ? '资料' : query.get('path') }, entries: [] })
  })
  assert.equal((await api.list('资料/缺失 #1', true)).directory.path, '资料')
  assert.equal((await api.list('资料/缺失 #1')).directory.path, '资料/缺失 #1')
  assert.match(fetch.mock.calls[0].arguments[0], /&nearest=true$/)
  assert.doesNotMatch(fetch.mock.calls[1].arguments[0], /nearest/)
})

test('path checks reject separators in names and traversal or empty path segments', () => {
  for (const path of ['', '.', '..', '/file', 'a//b', 'a/./b', 'a/../b', 'a\\b', 'a\0b', 'folder/']) assert.ok(validatePath(path), path)
  assert.equal(validatePath('资料/记录 #1.txt'), '')
  assert.ok(validateName('资料/记录.txt'))
  assert.equal(validateName('记录 #1.txt'), '')
})

test('path validation shares UTF-8 byte, hierarchy and reserved-name limits with the server', () => {
  assert.equal(validatePath('a'.repeat(255)), '')
  assert.match(validatePath('a'.repeat(256)), /255 个 UTF-8 字节/)
  assert.match(validatePath('名'.repeat(128)), /255 个 UTF-8 字节/)
  assert.equal(validatePath(Array(128).fill('a').join('/')), '')
  assert.match(validatePath(Array(129).fill('a').join('/')), /层级限制/)
  assert.match(validatePath('.file-web-tmp-example'), /保留的暂存前缀/)
  assert.match(validatePath('root/' + 'x'.repeat(4091)), /路径超出长度/)
})

test('storage meter renders capacity, used, available and usage threshold states', async t => {
  const server = await createServer({ server: { middlewareMode: true, watch: null, ws: false }, optimizeDeps: { noDiscovery: true } })
  t.after(() => server.close())
  const { default: StorageUsage } = await server.ssrLoadModule('/src/components/StorageUsage.vue')

  const gib = 1024 * MIB
  const normal = await renderToString(h(StorageUsage, { storage: { total: 100 * gib, used: 40 * gib, available: 55 * gib } }))
  assert.match(normal, /40%/)
  assert.match(normal, /storage-normal/)
  assert.match(normal, /40 GiB/)
  assert.match(normal, /55 GiB/)
  assert.match(normal, /100 GiB/)

  const warning = await renderToString(h(StorageUsage, { storage: { total: 100 * gib, used: 85 * gib, available: 15 * gib } }))
  assert.match(warning, /85%/)
  assert.match(warning, /storage-warning/)

  const danger = await renderToString(h(StorageUsage, { storage: { total: 100 * gib, used: 96 * gib, available: 4 * gib } }))
  assert.match(danger, /96%/)
  assert.match(danger, /storage-danger/)

  const zero = await renderToString(h(StorageUsage, { storage: { total: 0, used: 0, available: 0 } }))
  assert.match(zero, /0%/)
  assert.match(zero, /storage-normal/)
})

test('storage panel supports single-volume responses and collapses multiple named volumes by default', async t => {
  const server = await createServer({ server: { middlewareMode: true, watch: null, ws: false }, optimizeDeps: { noDiscovery: true } })
  t.after(() => server.close())
  const { default: StoragePanel } = await server.ssrLoadModule('/src/components/StoragePanel.vue')
  const capacity = { total: 100 * MIB, used: 40 * MIB, available: 55 * MIB }

  for (const storage of [capacity, { ...capacity, volumes: [] }, { ...capacity, volumes: [{ ...capacity, path: '' }] }]) {
    const single = await renderToString(h(StoragePanel, { storage }))
    assert.match(single, /55 MiB/)
    assert.match(single, /40%/)
    assert.doesNotMatch(single, /aria-expanded/)
  }

  const volumes = [
    { ...capacity, path: '' },
    { total: 200 * MIB, used: 50 * MIB, available: 150 * MIB, path: '磁盘 A' },
    { total: 300 * MIB, used: 80 * MIB, available: 220 * MIB, path: '磁盘<&>' },
  ]
  const multiple = await renderToString(h(StoragePanel, { storage: { ...capacity, volumes } }))
  assert.match(multiple, /3 块磁盘/)
  assert.match(multiple, /class="storage-list"[^>]*aria-hidden="true" inert/)
  assert.doesNotMatch(multiple, /storage-popover/)
  assert.equal((multiple.match(/class="storage-card/g) ?? []).length, volumes.length)
  const rootStart = multiple.indexOf('class="storage-card storage-front"')
  const rootCard = multiple.slice(rootStart, multiple.indexOf('</section>', rootStart))
  assert.ok(rootStart >= 0)
  assert.ok(rootCard.includes('aria-label="/ 存储空间"'))
  assert.match(rootCard, /55 MiB/)
  assert.match(multiple, /aria-expanded="false"/)
  assert.match(multiple, /150 MiB/)
  assert.match(multiple, /220 MiB/)
  assert.match(multiple, /\/磁盘 A/)
  assert.match(multiple, /\/磁盘&lt;&amp;&gt;/)
  assert.doesNotMatch(multiple, /磁盘<&>/)

  const shiftedRoot = { total: 250 * MIB, used: 100 * MIB, available: 140 * MIB }
  const staleRootVolume = { ...capacity, path: '' }
  const storageWithDistinctRoot = await renderToString(h(StoragePanel, {
    storage: { ...shiftedRoot, volumes: [staleRootVolume, { total: 200 * MIB, used: 50 * MIB, available: 150 * MIB, path: '磁盘 A' }] },
  }))
  assert.equal((storageWithDistinctRoot.match(/class="storage-card/g) ?? []).length, 2)
  assert.match(storageWithDistinctRoot, /140 MiB/)
  assert.doesNotMatch(storageWithDistinctRoot, /55 MiB/)
})
