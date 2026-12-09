import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { test } from 'node:test'
import { createRenderer, nextTick } from 'vue'
import { api, ApiError } from './api.ts'

// Only this module's extensionless runtime imports need Node's .ts resolution.
const workspaceUrl = new URL('./useWorkspace.ts', import.meta.url).href
const hooks = registerHooks({
  resolve(specifier, context, nextResolve) {
    return nextResolve(context.parentURL === workspaceUrl && /^\.\/[^/.]+$/.test(specifier)
      ? `${specifier}.ts` : specifier, context)
  },
})
let useWorkspace
try {
  useWorkspace = (await import(workspaceUrl)).useWorkspace
} finally {
  hooks.deregister()
}

const renderer = createRenderer({
  createComment: () => ({}),
  insert() {},
  remove() {},
  parentNode: () => null,
  nextSibling: () => null,
})
const from = '当前 目录'
const entry = (path, kind = 'file') => ({
  path, name: path.split('/').at(-1), kind, size: 0, modifiedAt: 0,
  permissions: 'rw-r--r--', mime: null, preview: null, editable: false,
})
const file = entry(`${from}/报告.txt`)
const folder = entry(`${from}/资料`, 'directory')
const extra = entry(`${from}/额外.txt`)
const target = entry(`${from}/收件 箱`, 'directory')
const link = entry(`${from}/link`, 'symlink')
const special = entry(`${from}/fifo`, 'other')
const rows = [file, folder, extra, target, link, special]
const destination = item => `${target.path}/${item.name}`
const calls = method => api[method].mock.calls.map(call => call.arguments)
const selected = workspace => workspace.selectedEntries.value.map(item => item.path)

async function settle(predicate) {
  for (let turn = 0; turn < 50; turn++) {
    await nextTick()
    if (predicate()) return
  }
  assert.fail('Workspace did not settle within 50 microtask turns')
}

async function fixture(t, { directory = from, listing = rows } = {}) {
  const previousWindow = Object.getOwnPropertyDescriptor(globalThis, 'window')
  Object.defineProperty(globalThis, 'window', { configurable: true, value: new EventTarget() })
  const timers = new Set()
  t.mock.method(globalThis, 'setTimeout', () => {
    const handle = Symbol('timer')
    timers.add(handle)
    return handle
  })
  t.mock.method(globalThis, 'clearTimeout', handle => { timers.delete(handle) })
  const defaults = {
    session: async () => {},
    settings: async () => ({ preferences: { maxBytes: null, autoBytes: 1024, shortcuts: [], layout: 'list' } }),
    list: async path => ({ directory: entry(path, 'directory'), entries: path === directory ? [...listing] : [] }),
    checkTransfer: async () => ({ conflict: null }),
    move: async (source, path) => entry(path, listing.find(item => item.path === source)?.kind),
  }
  for (const name of Object.keys(api)) {
    t.mock.method(api, name, defaults[name] ?? (async () => assert.fail(`Unexpected api.${name} call`)))
  }
  let app
  t.after(() => {
    try {
      app?.unmount()
      assert.equal(timers.size, 0, 'Unmount must clear pending flash timers')
    } finally {
      if (previousWindow) Object.defineProperty(globalThis, 'window', previousWindow)
      else delete globalThis.window
    }
  })
  let workspace
  app = renderer.createApp({
    setup() {
      workspace = useWorkspace()
      return () => null
    },
  })
  app.mount({})
  await settle(() => workspace.session.value === 'active' && workspace.settings.value && !workspace.loading.value)
  assert.deepEqual(calls('session'), [[false]])
  assert.equal(api.settings.mock.callCount(), 1)
  await workspace.load(directory)
  assert.deepEqual(workspace.entries.value, listing)
  api.list.mock.resetCalls()
  return workspace
}

test('dropped single, full batch and one-item batch moves keep selection until execution and refresh automatically', async t => {
  const workspace = await fixture(t)
  for (const [items, batch] of [[[file], false], [[link], false], [[special], false], [[file, folder, link, special], true], [[folder], true]]) {
    workspace.entries.value = [...rows]
    workspace.replaceSelection(batch ? items.map(item => item.path) : [])
    const before = selected(workspace)
    for (const method of ['checkTransfer', 'move', 'list']) api[method].mock.resetCalls()
    api.checkTransfer.mock.mockImplementation(async () => {
      assert.equal(workspace.dialog.value.dropped, true)
      assert.equal(workspace.dialog.value.batch, batch)
      assert.deepEqual(selected(workspace), before, 'Preflight must not clear the batch selection')
      return { conflict: null }
    })
    api.move.mock.mockImplementation(async (source, path) => {
      assert.equal(api.checkTransfer.mock.callCount(), items.length, 'Check every source before the first write')
      assert.deepEqual(selected(workspace), before, 'Selection must survive until all writes finish')
      return entry(path, rows.find(item => item.path === source).kind)
    })
    const refreshed = rows.filter(row => !items.some(item => item.path === row.path))
    api.list.mock.mockImplementation(async path => ({ directory: entry(path, 'directory'), entries: refreshed }))

    // Drag snapshots may contain old display names; current entries determine destinations.
    await workspace.moveEntriesTo(items.map(item => ({ ...item, name: '旧显示名' })), { ...target }, batch)
    await settle(() => !workspace.loading.value)
    assert.deepEqual(calls('checkTransfer'), items.map(item => ['move', item.path, destination(item)]))
    assert.deepEqual(calls('move'), items.map(item => [item.path, destination(item), false, undefined]))
    assert.equal(workspace.dialog.value, null)
    assert.deepEqual(workspace.toast.value, { text: `已移动 ${items.length} 项到 /${target.path}。`, error: false })
    assert.deepEqual(calls('list'), [[from, false]])
    assert.equal(workspace.path.value, from)
    assert.deepEqual(workspace.entries.value, refreshed)
    assert.equal(workspace.selectedCount.value, 0)
  }
})

test('navigation drops move single files, folders and batches to ancestors and root', async t => {
  const directory = '项目/资料/当前 目录'
  const listing = rows.map(item => entry(`${directory}/${item.name}`, item.kind))
  const workspace = await fixture(t, { directory, listing })
  for (const path of ['', '项目', '项目/资料']) {
    for (const [items, batch] of [[[listing[0]], false], [[listing[1]], false], [listing.slice(0, 2), true], [[listing[1]], true]]) {
      workspace.entries.value = [...listing]
      workspace.replaceSelection(batch ? items.map(item => item.path) : [])
      for (const method of ['checkTransfer', 'move', 'list']) api[method].mock.resetCalls()
      await workspace.moveEntriesTo(items, { path, kind: 'directory' }, batch)
      await settle(() => !workspace.loading.value)
      const to = item => path ? `${path}/${item.name}` : item.name
      assert.deepEqual(calls('checkTransfer'), items.map(item => ['move', item.path, to(item)]))
      assert.deepEqual(calls('move'), items.map(item => [item.path, to(item), false, undefined]))
      assert.equal(workspace.dialog.value, null)
      assert.deepEqual(workspace.toast.value, { text: `已移动 ${items.length} 项到 /${path}。`, error: false })
      assert.deepEqual(calls('list'), [[directory, false]])
      assert.equal(workspace.path.value, directory)
      assert.equal(workspace.selectedCount.value, 0)
    }
  }
})

test('navigation conflicts wait for an explicit choice before moving to root or an ancestor', async t => {
  const directory = '项目/资料/当前 目录'
  const listing = rows.map(item => entry(`${directory}/${item.name}`, item.kind))
  const workspace = await fixture(t, { directory, listing })
  const items = listing.slice(0, 2)
  for (const path of ['', '项目/资料']) {
    workspace.replaceSelection(items.map(item => item.path))
    const before = selected(workspace)
    for (const method of ['checkTransfer', 'move', 'list']) api[method].mock.resetCalls()
    api.checkTransfer.mock.mockImplementation(async (_mode, source) => ({ conflict: source === items[0].path ? 'file' : null }))
    await workspace.moveEntriesTo(items, { path, kind: 'directory' }, true)
    assert.equal(workspace.transferConflict.value.path, items[0].path)
    assert.equal(workspace.dialog.value.directory, '/' + path)
    assert.equal(api.checkTransfer.mock.callCount(), items.length)
    assert.deepEqual(calls('move'), [])
    assert.deepEqual(selected(workspace), before)
    workspace.resolveTransferConflict('rename')
    await settle(() => workspace.dialog.value === null && !workspace.loading.value)
    const to = item => path ? `${path}/${item.name}` : item.name
    assert.deepEqual(calls('move'), items.map((item, index) => [item.path, to(item), false, index === 0 ? 'rename' : undefined]))
    assert.deepEqual(calls('list'), [[directory, false]])
  }
})

test('navigation drops reject the current directory, similar prefixes and unknown paths without API calls', async t => {
  const directory = '项目/资料/当前 目录'
  const listing = rows.map(item => entry(`${directory}/${item.name}`, item.kind))
  const workspace = await fixture(t, { directory, listing })
  for (const path of [directory, '项目/资', '项目/资料/当前', '其他目录', `${directory}/缺失目录`]) {
    await workspace.moveEntriesTo([listing[0]], { path, kind: 'directory' }, false)
    assert.deepEqual(calls('checkTransfer'), [], path)
    assert.deepEqual(calls('move'), [], path)
    assert.equal(workspace.dialog.value, null)
  }
  await workspace.moveEntriesTo([listing[0]], { path: '', kind: 'file' }, false)
  workspace.path.value = ''
  await workspace.moveEntriesTo([listing[0]], { path: '', kind: 'directory' }, false)
  assert.deepEqual(calls('checkTransfer'), [])
  assert.deepEqual(calls('move'), [])
  assert.equal(workspace.dialog.value, null)
})

test('one unresolved conflict blocks every move and preserves batch selection until an explicit valid choice', async t => {
  const workspace = await fixture(t)
  const items = [folder, file]
  workspace.replaceSelection(items.map(item => item.path))
  const before = selected(workspace)
  api.checkTransfer.mock.mockImplementation(async (_mode, source) => ({ conflict: source === file.path ? 'file' : null }))
  const renamed = `${target.path}/报告-random.txt`
  api.move.mock.mockImplementation(async (source, path) => entry(source === file.path ? renamed : path))

  await workspace.moveEntriesTo(items, target, true)
  const panel = workspace.dialog.value
  assert.equal(panel.kind, 'transfer')
  assert.equal(panel.pending, false)
  assert.equal(panel.outcomes, null)
  assert.deepEqual(panel.checks.map(item => item.state), ['ready', 'conflict'])
  assert.equal(workspace.transferConflict.value.path, file.path)
  assert.deepEqual(selected(workspace), before)
  assert.deepEqual(calls('move'), [])
  assert.deepEqual(calls('list'), [])
  await workspace.submitTransfer()
  workspace.resolveTransferConflict('merge-overwrite')
  assert.equal(api.checkTransfer.mock.callCount(), 2)
  assert.deepEqual(calls('move'), [])
  assert.equal(workspace.dialog.value, panel)
  assert.deepEqual(selected(workspace), before)

  workspace.resolveTransferConflict('rename')
  await settle(() => workspace.dialog.value === null && !workspace.loading.value)
  assert.deepEqual(calls('move'), [
    [folder.path, destination(folder), false, undefined],
    [file.path, destination(file), false, 'rename'],
  ])
  assert.equal(panel.outcomes[1].destination, renamed)
  assert.equal(workspace.selectedCount.value, 0)
  assert.deepEqual(calls('list'), [[from, false]])
  assert.equal(workspace.toast.value.error, false)
})

test('directory conflicts only allow random rename or cancel for both move and copy, while file conflicts still allow overwrite', async t => {
  const workspace = await fixture(t)
  t.mock.method(api, 'copy', async (_source, path) => entry(path, 'directory'))
  for (const mode of ['move', 'copy']) {
    for (const method of ['checkTransfer', 'move', 'copy', 'list']) api[method].mock.resetCalls()
    api.checkTransfer.mock.mockImplementation(async () => ({ conflict: 'directory' }))

    workspace.startOperation(mode, folder)
    workspace.dialog.value.directory = '/' + target.path
    await workspace.submitTransfer()
    assert.equal(workspace.transferConflict.value.conflict, 'directory')
    workspace.resolveTransferConflict('overwrite')
    workspace.resolveTransferConflict('merge-overwrite')
    assert.equal(workspace.transferConflict.value.conflict, 'directory')
    workspace.closeDialog()
    assert.equal(workspace.dialog.value, null)
    assert.deepEqual(calls(mode), [])

    workspace.startOperation(mode, folder)
    workspace.dialog.value.directory = '/' + target.path
    const renamed = `${target.path}/资料 (random)`
    api[mode].mock.mockImplementation(async () => entry(renamed, 'directory'))
    await workspace.submitTransfer()
    workspace.resolveTransferConflict('rename')
    await settle(() => Boolean(workspace.dialog.value?.outcomes))
    assert.deepEqual(calls(mode), [[folder.path, destination(folder), false, 'rename']])
    assert.equal(workspace.dialog.value.outcomes[0].destination, renamed)
    workspace.closeDialog()
    await settle(() => !workspace.loading.value)
  }

  for (const method of ['checkTransfer', 'copy', 'list']) api[method].mock.resetCalls()
  api.checkTransfer.mock.mockImplementation(async () => ({ conflict: 'file' }))
  api.copy.mock.mockImplementation(async (_source, path) => entry(path))
  workspace.startOperation('copy', file)
  workspace.dialog.value.directory = '/' + target.path
  await workspace.submitTransfer()
  assert.equal(workspace.transferConflict.value.conflict, 'file')
  workspace.resolveTransferConflict('overwrite')
  await settle(() => Boolean(workspace.dialog.value?.outcomes))
  assert.deepEqual(calls('copy'), [[file.path, destination(file), false, 'overwrite']])
  workspace.closeDialog()
  await settle(() => !workspace.loading.value)
})

test('symlinks and special files can be copied individually', async t => {
  const workspace = await fixture(t)
  for (const item of [link, special]) {
    for (const method of ['checkTransfer', 'copy']) api[method].mock.resetCalls()
    api.copy.mock.mockImplementation(async (_source, path) => entry(path, item.kind))
    workspace.startOperation('copy', item)
    workspace.dialog.value.directory = '/' + target.path
    await workspace.submitTransfer()
    assert.deepEqual(calls('checkTransfer'), [['copy', item.path, destination(item)]])
    assert.deepEqual(calls('copy'), [[item.path, destination(item), false, undefined]])
    assert.deepEqual(workspace.dialog.value.outcomes, [{ path: item.path, state: 'succeeded', destination: destination(item) }])
    workspace.closeDialog()
    await settle(() => !workspace.loading.value)
  }
})

for (const phase of ['preflight', 'write']) {
  test(`mixed batch copy reports a ${phase} permission denial only for the rejected item`, async t => {
    const device = entry(`${from}/device`, 'other')
    const items = [file, folder, link, special, device]
    const workspace = await fixture(t, { listing: [...items, target] })
    const error = '没有权限复制此设备。'
    api.checkTransfer.mock.mockImplementation(async (_mode, source) => {
      if (phase === 'preflight' && source === device.path) throw new ApiError(403, error)
      return { conflict: null }
    })
    api.copy.mock.mockImplementation(async (source, path) => {
      if (source === device.path) throw new ApiError(403, error)
      return entry(path, items.find(item => item.path === source).kind)
    })

    workspace.replaceSelection(items.map(item => item.path))
    workspace.startBatch('copy')
    const panel = workspace.dialog.value
    panel.directory = '/' + target.path
    await workspace.submitTransfer()
    assert.deepEqual(calls('checkTransfer'), panel.entries.map(item => ['copy', item.path, destination(item)]))
    const writes = phase === 'write' ? panel.entries : panel.entries.filter(item => item.path !== device.path)
    assert.deepEqual(calls('copy'), writes.map(item => [item.path, destination(item), false, undefined]))
    for (const item of items) {
      assert.deepEqual(panel.outcomes.find(result => result.path === item.path), item === device
        ? { path: item.path, state: 'failed', error }
        : { path: item.path, state: 'succeeded', destination: destination(item) })
    }
  })
}

test('invalid, stale or disabled drops and changed batch selections never preflight or write', async t => {
  const workspace = await fixture(t)
  const cases = [
    { name: 'empty sources', items: [] },
    { name: 'self', items: [folder], to: folder },
    { name: 'selected target', items: [file, target], batch: true,
      prepare: () => workspace.replaceSelection([file.path, target.path]) },
    { name: 'non-directory target', to: extra },
    { name: 'symlink target', to: link },
    { name: 'special file target', to: special },
    { name: 'missing source', items: [entry(`${from}/missing.txt`)] },
    { name: 'source kind changed', items: [{ ...file, kind: 'directory' }] },
    { name: 'missing target', to: entry(`${from}/missing`, 'directory') },
    { name: 'target kind changed', to: { ...extra, kind: 'directory' } },
    { name: 'hidden source', prepare: () => { workspace.filter.value = target.name } },
    { name: 'hidden target', prepare: () => { workspace.filter.value = file.name } },
    { name: 'checking session', prepare: () => { workspace.session.value = 'checking' } },
    { name: 'logged-out session', prepare: () => { workspace.session.value = 'login' } },
    { name: 'list error', prepare: () => { workspace.listError.value = '列表读取失败' } },
    { name: 'loading', prepare: () => { workspace.loading.value = true } },
    { name: 'existing idle dialog', prepare: () => workspace.startOperation('new-folder') },
    { name: 'multiple non-batch sources', items: [file, folder] },
    { name: 'duplicate sources', items: [file, file], batch: true },
    { name: 'batch selection gained an item', items: [file], batch: true },
    { name: 'batch selection lost an item', items: [file, folder], batch: true,
      prepare: () => workspace.replaceSelection([file.path]) },
    { name: 'batch selection replaced an item', items: [file, folder], batch: true,
      prepare: () => workspace.replaceSelection([file.path, extra.path]) },
  ]
  for (const { name, items = [file], to = target, batch = false, prepare } of cases) {
    workspace.session.value = 'active'
    workspace.loading.value = false
    workspace.listError.value = ''
    workspace.dialog.value = null
    workspace.filter.value = ''
    workspace.entries.value = [...rows]
    workspace.replaceSelection([file.path, folder.path])
    prepare?.()
    const dialog = workspace.dialog.value
    const before = selected(workspace)
    await workspace.moveEntriesTo(items, to, batch)
    assert.deepEqual(calls('checkTransfer'), [], name)
    assert.deepEqual(calls('move'), [], name)
    assert.deepEqual(calls('list'), [], name)
    assert.equal(workspace.dialog.value, dialog, name)
    assert.deepEqual(selected(workspace), before, name)
  }
})

test('partial failures and unknown writes retain results, stop appropriately and cannot be blindly resubmitted', async t => {
  const workspace = await fixture(t)
  const items = [link, special, file]
  for (const [status, expected] of [[403, ['succeeded', 'failed', 'succeeded']], [0, ['succeeded', 'unknown', 'skipped']]]) {
    workspace.entries.value = [...rows]
    workspace.replaceSelection(items.map(item => item.path))
    for (const method of ['checkTransfer', 'move', 'list']) api[method].mock.resetCalls()
    const error = status === 403 ? '没有权限移动此项目。' : '网络连接中断。'
    api.move.mock.mockImplementation(async (source, path) => {
      if (source === special.path) throw new ApiError(status, error)
      return entry(path)
    })
    await workspace.moveEntriesTo(items, target, true)
    const panel = workspace.dialog.value
    assert.equal(panel.kind, 'transfer')
    assert.equal(panel.pending, false)
    assert.deepEqual(panel.outcomes.map(item => item.path), items.map(item => item.path))
    assert.deepEqual(panel.outcomes.map(item => item.state), expected)
    assert.equal(panel.outcomes[0].destination, destination(link))
    if (status === 0) {
      assert.match(panel.error, /不会自动重试/)
      assert.match(panel.outcomes[1].error, /未能确认服务端结果/)
    } else {
      assert.equal(panel.outcomes[1].error, error)
    }
    const writes = items.slice(0, status === 0 ? 2 : 3).map(item => [item.path, destination(item), false, undefined])
    assert.deepEqual(calls('move'), writes)
    assert.deepEqual(calls('list'), [], 'Keep results visible until the user closes the dialog')
    assert.equal(workspace.toast.value, null)
    assert.equal(workspace.selectedCount.value, 0)
    const outcomes = panel.outcomes
    await workspace.submitTransfer()
    workspace.resolveTransferConflict('rename')
    await workspace.moveEntriesTo(items, target, true)
    assert.equal(api.checkTransfer.mock.callCount(), items.length)
    assert.deepEqual(calls('move'), writes, 'Never retry completed or uncertain writes')
    assert.equal(workspace.dialog.value, panel)
    assert.equal(panel.outcomes, outcomes)
    workspace.closeDialog()
    await settle(() => !workspace.loading.value)
    assert.equal(workspace.dialog.value, null)
    assert.deepEqual(calls('list'), [[from, false]])
  }
})
