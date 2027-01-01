import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { test } from 'node:test'
import { setImmediate as nextTurn } from 'node:timers/promises'
import { createRenderer, nextTick } from 'vue'
import { api, ApiError } from './api.ts'

// Only this module's extensionless runtime imports need Node's .ts resolution.
const workspaceUrl = new URL('./useWorkspace.ts', import.meta.url).href
const hooks = registerHooks({
  resolve(specifier, context, nextResolve) {
    return nextResolve(context.parentURL.startsWith(new URL('./', import.meta.url).href) && /^\.\/[^/.]+$/.test(specifier)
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
const calls = method => api[method].mock.calls.map(call => method === 'list' ? call.arguments.slice(0, 2) : call.arguments)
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
    storage: async () => ({ total: 1024 * 1024 * 1024, used: 256 * 1024 * 1024, available: 768 * 1024 * 1024 }),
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

const textResult = { text: 'line one\r\nline two\n', version: 'version-from-read' }
const unknown = { ...entry(`${from}/notes.custom`), size: textResult.text.length }
const extensionless = { ...entry(`${from}/notes`), size: 9 }
const unknownDirectory = { listing: [unknown, extensionless] }

async function pendingUnknownRead(workspace) {
  const read = Promise.withResolvers()
  api.text.mock.mockImplementation(() => read.promise)
  workspace.openEntry(unknown)
  await settle(() => api.text.mock.callCount() > 0)
  assert.deepEqual(calls('text'), [[unknown.path, true]])
  assert.deepEqual(calls('info'), [])
  return read
}

for (const [name, editable] of [['记录.txt', true], ['记录', false], ['记录.custom', false]]) {
  test(`creating ${name} immediately opens an editor and saves with the fetched version`, async t => {
    const workspace = await fixture(t)
    const created = { ...entry(`${from}/${name}`), editable, mime: editable ? 'text/plain; charset=utf-8' : null, preview: editable ? 'text' : null }
    api.create.mock.mockImplementation(async () => created)
    api.text.mock.mockImplementation(async () => ({ text: '', version: 'created-version' }))
    api.save.mock.mockImplementation(async () => ({ ...created, version: 'saved-version' }))

    workspace.startOperation('new-file')
    workspace.dialog.value.value = name
    await workspace.submitOperation()
    await settle(() => workspace.dialog.value?.version === 'created-version')
    assert.deepEqual(calls('create'), [[created.path, 'file']])
    assert.deepEqual(calls('text'), [[created.path, !editable]])
    assert.equal(workspace.dialog.value.kind, 'editor')
    assert.equal(workspace.dialog.value.entry.path, created.path)
    assert.equal(workspace.dialog.value.loading, false)
    assert.equal(workspace.dirty.value, false)
    assert.deepEqual(calls('list'), [[from, false]])

    workspace.dialog.value.text = '新文件内容'
    await workspace.saveEditor()
    assert.deepEqual(calls('save'), [[created.path, '新文件内容', 'created-version', !editable]])
    assert.equal(workspace.dirty.value, false)
  })
}

test('failed creation keeps the name dialog and does not open or read a file', async t => {
  const workspace = await fixture(t)
  api.create.mock.mockImplementation(async () => { throw new ApiError(409, '同名文件已存在') })
  workspace.startOperation('new-file')
  const panel = workspace.dialog.value
  panel.value = '记录.txt'
  await workspace.submitOperation()
  assert.equal(workspace.dialog.value, panel)
  assert.equal(panel.pending, false)
  assert.match(panel.error, /同名文件已存在/)
  assert.deepEqual(calls('text'), [])
  assert.deepEqual(calls('list'), [])
})

test('creating a folder still closes the name dialog and refreshes the directory', async t => {
  const workspace = await fixture(t)
  api.create.mock.mockImplementation(async path => entry(path, 'directory'))
  workspace.startOperation('new-folder')
  workspace.dialog.value.value = '新目录'
  await workspace.submitOperation()
  assert.equal(workspace.dialog.value, null)
  assert.deepEqual(calls('create'), [[`${from}/新目录`, 'directory']])
  assert.deepEqual(calls('text'), [])
  assert.deepEqual(calls('list'), [[from, false]])
})

test('creation finishing after logout cannot reopen the editor', async t => {
  const workspace = await fixture(t)
  const creation = Promise.withResolvers()
  api.create.mock.mockImplementation(() => creation.promise)
  api.logout.mock.mockImplementation(async () => {})
  workspace.startOperation('new-file')
  workspace.dialog.value.value = '记录.txt'
  const submitting = workspace.submitOperation()
  await workspace.disconnect()
  creation.resolve(entry(`${from}/记录.txt`))
  await submitting
  assert.equal(workspace.session.value, 'login')
  assert.equal(workspace.dialog.value, null)
  assert.deepEqual(calls('text'), [])
})

test('a completed upload does not supersede a pending typed navigation', async t => {
  const workspace = await fixture(t)
  const destination = '新目录'
  const listing = Promise.withResolvers()
  api.list.mock.mockImplementation(path => path === destination
    ? listing.promise
    : Promise.resolve({ directory: entry(path, 'directory'), entries: [] }))
  api.upload.mock.mockImplementation(async path => entry(path))
  const navigating = workspace.navigate('/新目录')
  await nextTurn()
  await workspace.uploadFiles([new File(['text'], 'upload.txt')])
  assert.deepEqual(calls('list'), [[destination, true]])
  listing.resolve({ directory: entry(destination, 'directory'), entries: [entry(destination + '/existing')] })
  await navigating
  assert.equal(workspace.path.value, destination)
  assert.equal(workspace.entries.value[0].path, destination + '/existing')
})

for (const mode of ['file', 'folder', 'new-file', 'new-folder']) {
  test(mode + ' keeps the dialog destination when a pending navigation completes', async t => {
    const workspace = await fixture(t)
    const listing = Promise.withResolvers()
    api.list.mock.mockImplementationOnce(() => listing.promise)
    api.create.mock.mockImplementation(async (path, kind) => entry(path, kind))
    api.text.mock.mockImplementation(async () => textResult)
    api.upload.mock.mockImplementation(async path => entry(path))
    const navigating = workspace.navigate('/new')
    const creating = mode.startsWith('new-')
    if (creating) workspace.startOperation(mode)
    else workspace.startUpload(mode)
    listing.resolve({ directory: entry('new', 'directory'), entries: [] })
    await navigating
    assert.equal(workspace.path.value, 'new')
    assert.equal(workspace.dialog.value.directory, from)
    if (creating) {
      workspace.dialog.value.value = 'note'
      await workspace.submitOperation()
      assert.equal(calls('create')[0][0], from + '/note')
    } else {
      const file = new File(['text'], 'note.txt')
      if (mode === 'folder') Object.defineProperty(file, 'webkitRelativePath', { value: 'dir/note.txt' })
      await workspace.submitUpload([file])
      assert.deepEqual(calls('upload'), [[from + '/' + (file.webkitRelativePath || file.name), file]])
      if (mode === 'folder') assert.deepEqual(calls('create'), [[from + '/dir', 'directory']])
    }
  })
}

test('a failed target jump refreshes the source after a successful move', async t => {
  const workspace = await fixture(t)
  workspace.startOperation('move', file)
  workspace.dialog.value.directory = '/' + target.path
  await workspace.submitTransfer()
  assert.equal(workspace.dialog.value.outcomes[0].state, 'succeeded')
  api.list.mock.mockImplementation(async path => {
    if (path === target.path) throw new ApiError(503, '目标暂时不可用')
    return { directory: entry(path, 'directory'), entries: rows.filter(item => item !== file) }
  })
  workspace.openTransferTarget()
  await settle(() => !workspace.loading.value)
  assert.deepEqual(calls('list'), [[target.path, false], [from, false]])
  assert.equal(workspace.path.value, from)
  assert.equal(workspace.entries.value.includes(file), false)
  assert.equal(workspace.toast.value.text, '目标暂时不可用')
})

test('a deferred refresh survives superseded navigation and runs only on failure', async t => {
  const workspace = await fixture(t)
  const first = Promise.withResolvers()
  const last = Promise.withResolvers()
  api.list.mock.mockImplementationOnce(() => first.promise)
  api.list.mock.mockImplementationOnce(() => last.promise, 1)
  api.upload.mock.mockImplementation(async path => entry(path))
  const old = workspace.navigate('/old')
  await workspace.uploadFiles([new File(['text'], 'note.txt')])
  const current = workspace.navigate('/current')
  first.reject(new ApiError(503, '旧请求失败'))
  await old
  assert.deepEqual(calls('list'), [['old', true], ['current', true]])
  last.reject(new ApiError(503, '当前请求失败'))
  await current
  assert.deepEqual(calls('list').at(-1), [from, false])
})

test('starting another directory request aborts the previous list request', async t => {
  const workspace = await fixture(t)
  const pending = Promise.withResolvers()
  api.list.mock.mockImplementation(path => path === 'slow'
    ? pending.promise
    : Promise.resolve({ directory: entry(path, 'directory'), entries: [entry(path + '/current')] }))
  const firstLoad = workspace.load('slow', true)
  const firstSignal = api.list.mock.calls[0].arguments[2]
  await workspace.load('fast')
  assert.equal(firstSignal.aborted, true)
  pending.resolve({ directory: entry('slow', 'directory'), entries: [entry('slow/stale')] })
  await firstLoad
  assert.equal(workspace.path.value, 'fast')
  assert.equal(workspace.entries.value[0].path, 'fast/current')
})

for (const mode of ['file', 'folder']) {
  test(`the ${mode} upload dialog waits for selection and uses the existing upload queue`, async t => {
    const workspace = await fixture(t)
    const files = [new File(['one'], 'one.txt'), new File(['two'], 'two.txt')]
    if (mode === 'folder') {
      files.forEach(file => Object.defineProperty(file, 'webkitRelativePath', { value: `相册/子目录/${file.name}` }))
    }
    api.create.mock.mockImplementation(async path => entry(path, 'directory'))
    api.upload.mock.mockImplementation(async path => entry(path))

    workspace.startUpload(mode)
    const panel = workspace.dialog.value
    assert.deepEqual(panel, { kind: 'upload', mode, directory: from })
    assert.deepEqual(calls('create'), [])
    assert.deepEqual(calls('upload'), [])
    await workspace.submitUpload([])
    assert.equal(workspace.dialog.value, panel)

    await workspace.submitUpload(files)
    assert.equal(workspace.dialog.value, null)
    assert.equal(workspace.upload.value, null)
    assert.deepEqual(workspace.uploadFailures.value, [])
    assert.deepEqual(calls('upload'), files.map(file => [`${from}/${mode === 'folder' ? file.webkitRelativePath : file.name}`, file]))
    assert.deepEqual(calls('create'), mode === 'folder' ? [[`${from}/相册`, 'directory'], [`${from}/相册/子目录`, 'directory']] : [])
    assert.deepEqual(calls('list'), [[from, false]])
    await workspace.submitUpload(files)
    assert.equal(api.upload.mock.callCount(), 2)
  })
}

test('closing an upload dialog or logging out prevents a late selection from uploading', async t => {
  const workspace = await fixture(t)
  api.logout.mock.mockImplementation(async () => {})
  const files = [new File(['text'], 'notes.txt')]
  workspace.startUpload('file')
  workspace.closeDialog()
  await workspace.submitUpload(files)
  assert.deepEqual(calls('upload'), [])

  workspace.startOperation('new-file')
  const panel = workspace.dialog.value
  workspace.startUpload('folder')
  assert.equal(workspace.dialog.value, panel)
  workspace.closeDialog()

  workspace.startUpload('folder')
  await workspace.disconnect()
  await workspace.submitUpload(files)
  workspace.startUpload('file')
  assert.equal(workspace.dialog.value, null)
  assert.deepEqual(calls('upload'), [])
})

test('an upload with an unknown write result stops the queue and asks the user to check the directory', async t => {
  const workspace = await fixture(t)
  api.upload.mock.mockImplementation(async () => { throw new ApiError(0, '连接中断') })
  await workspace.uploadFiles([
    new File(['first'], 'first.txt'),
    new File(['second'], 'second.txt'),
  ])
  assert.equal(api.upload.mock.callCount(), 1)
  assert.match(workspace.uploadFailures.value[0], /结果未确认/)
  assert.deepEqual(workspace.uploadReport.value, {
    summary: '成功 0 项，失败 0 项，结果不明 1 项，未执行 1 项', skipped: ['second.txt'],
  })
})

test('an interrupted folder upload reports pending directories and files by relative path', async t => {
  const workspace = await fixture(t)
  api.create.mock.mockImplementation(async path => {
    if (path.endsWith('/blocked')) throw new ApiError(0, '连接中断')
    return entry(path, 'directory')
  })
  const files = ['root/blocked/a.txt', 'root/other/b.txt'].map(path => {
    const file = new File(['text'], path.split('/').at(-1))
    return Object.defineProperty(file, 'webkitRelativePath', { value: path })
  })
  await workspace.uploadFolder(files)
  assert.equal(api.create.mock.callCount(), 2)
  assert.equal(api.upload.mock.callCount(), 0)
  assert.deepEqual(workspace.uploadReport.value, {
    summary: '成功 1 项，失败 0 项，结果不明 1 项，未执行 3 项',
    skipped: ['root/other', 'root/blocked/a.txt', 'root/other/b.txt'],
  })
  await workspace.uploadFolder([])
  assert.equal(workspace.uploadReport.value.skipped.length, 3)
})

for (const published of ['root', 'root/sub', 'root/sub/one.txt']) {
  test('folder upload continues after publication warning for ' + published + ' and counts it once', async t => {
    const workspace = await fixture(t)
    function failAfterPublishing(path) {
      if (path === from + '/' + published) throw new ApiError(500, '同步失败', 'postCommitCheckFailed', 'published', [path])
    }
    api.create.mock.mockImplementation(async path => {
      failAfterPublishing(path)
      return entry(path, 'directory')
    })
    api.upload.mock.mockImplementation(async path => {
      failAfterPublishing(path)
      return entry(path)
    })
    const files = ['root/sub/one.txt', 'root/sub/two.txt'].map(path => {
      const file = new File(['text'], path.split('/').at(-1))
      return Object.defineProperty(file, 'webkitRelativePath', { value: path })
    })
    await workspace.uploadFolder(files)
    assert.deepEqual(calls('create').map(([path]) => path), [from + '/root', from + '/root/sub'])
    assert.deepEqual(calls('upload').map(([path]) => path), [from + '/root/sub/one.txt', from + '/root/sub/two.txt'])
    assert.deepEqual(workspace.uploadReport.value, {
      summary: '成功 3 项，已发布但有异常 1 项，失败 0 项，未执行 0 项', skipped: [],
    })
    assert.equal(workspace.uploadFailures.value.length, 1)
    assert.ok(workspace.uploadFailures.value[0].includes('/' + from + '/' + published))
  })
}

test('a failed delete refreshes the parent listing before reporting the error', async t => {
  const workspace = await fixture(t)
  api.remove.mock.mockImplementation(async () => { throw new ApiError(403, '不能删除') })
  workspace.startDelete(folder)
  const panel = workspace.dialog.value
  await workspace.confirmDelete()
  assert.equal(workspace.dialog.value, panel)
  assert.match(panel.error, /不能删除/)
  assert.deepEqual(calls('list'), [[from, false]])
})

test('listing unknown files does not scan them; opening one reads it once and saves with that version', async t => {
  const workspace = await fixture(t, unknownDirectory)
  assert.deepEqual(calls('text'), [])
  assert.deepEqual(calls('info'), [])
  const read = await pendingUnknownRead(workspace)
  read.resolve(textResult)
  await settle(() => workspace.dialog.value?.kind === 'editor' && workspace.dialog.value.text === textResult.text)

  const edited = textResult.text + 'edited'
  workspace.dialog.value.text = edited
  api.save.mock.mockImplementation(async () => ({ ...unknown, version: 'new-version' }))
  await workspace.saveEditor()
  assert.deepEqual(calls('save'), [[unknown.path, edited, textResult.version, true]])
  assert.deepEqual(calls('text'), [[unknown.path, true]])
  assert.deepEqual(calls('info'), [])
})

for (const status of [422, 415, 413]) {
  test(`unknown-file validation error ${status} opens details only after the read fails`, async t => {
    const workspace = await fixture(t, unknownDirectory)
    const metadata = Promise.withResolvers()
    api.info.mock.mockImplementation(() => metadata.promise)
    const read = await pendingUnknownRead(workspace)
    read.reject(new ApiError(status, '无法作为文本打开。'))
    await settle(() => api.info.mock.callCount() > 0)
    assert.equal(workspace.dialog.value?.kind, 'details')
    metadata.resolve(unknown)
    assert.deepEqual(calls('info'), [[unknown.path]])
    assert.deepEqual(calls('text'), [[unknown.path, true]])
  })
}

for (const status of [0, 403, 500]) {
  test(`unknown-file read error ${status} is reported without falling back to details`, async t => {
    const workspace = await fixture(t, unknownDirectory)
    const read = await pendingUnknownRead(workspace)
    read.reject(new ApiError(status, '读取请求失败。'))
    await settle(() => workspace.dialog.value?.error || workspace.toast.value?.error)
    assert.notEqual(workspace.dialog.value?.kind, 'details')
    assert.deepEqual(calls('info'), [])
    assert.deepEqual(calls('text'), [[unknown.path, true]])
  })
}

for (const size of [1024, 1025]) {
  test(`an unknown ${size}-byte file waits for confirmation at the 1024-byte threshold`, async t => {
    const large = { ...unknown, size }
    const workspace = await fixture(t, { listing: [large] })
    api.text.mock.mockImplementation(async () => textResult)
    workspace.openEntry(large)
    await settle(() => Boolean(workspace.dialog.value))
    assert.deepEqual(calls('text'), [])
    assert.deepEqual(calls('info'), [])
    workspace.confirmOpen()
    await settle(() => workspace.dialog.value?.kind === 'editor' && workspace.dialog.value.text === textResult.text)
    assert.deepEqual(calls('text'), [[large.path, true]])
    assert.deepEqual(calls('info'), [])
  })
}

test('a late successful read cannot reopen a closed editor', async t => {
  const workspace = await fixture(t, unknownDirectory)
  const read = await pendingUnknownRead(workspace)
  workspace.closeDialog()
  read.resolve(textResult)
  await nextTurn()
  assert.equal(workspace.dialog.value, null)
  assert.deepEqual(calls('info'), [])
})

test('explicit details read only metadata and are not replaced by a stale validation failure', async t => {
  const workspace = await fixture(t, unknownDirectory)
  const read = await pendingUnknownRead(workspace)
  workspace.closeDialog()
  api.info.mock.mockImplementation(async () => extensionless)
  await workspace.openDetails(extensionless)
  read.reject(new ApiError(422, '不是文本。'))
  await nextTurn()
  assert.equal(workspace.dialog.value?.kind, 'details')
  assert.equal(workspace.dialog.value.entry.path, extensionless.path)
  assert.deepEqual(calls('info'), [[extensionless.path]])
  assert.deepEqual(calls('text'), [[unknown.path, true]])
})

test('an expired session stays closed when an older unknown-file read fails validation', async t => {
  const requestText = api.text // Use the real 401 notification, not just a rejected mock.
  const workspace = await fixture(t, unknownDirectory)
  const older = await pendingUnknownRead(workspace)
  workspace.closeDialog()
  t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 401 }))
  api.text.mock.mockImplementation(requestText)
  workspace.openEntry(extensionless)
  await settle(() => workspace.session.value === 'login')
  older.reject(new ApiError(422, '不是文本。'))
  await nextTurn()
  assert.equal(workspace.dialog.value, null)
  assert.deepEqual(calls('info'), [])
  assert.deepEqual(calls('text'), [[unknown.path, true], [extensionless.path, true]])
})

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

test('directory copy starts before polling and ignores a late progress response', async t => {
  const workspace = await fixture(t)
  const copy = Promise.withResolvers()
  const progress = Promise.withResolvers()
  api.checkTransfer.mock.mockImplementation(async () => ({ conflict: null, itemCount: 3 }))
  api.copy.mock.mockImplementation(() => copy.promise)
  api.copyProgress.mock.mockImplementation(() => progress.promise)
  workspace.startOperation('copy', folder)
  const panel = workspace.dialog.value
  panel.directory = '/' + target.path
  const submitted = workspace.submitTransfer()
  await settle(() => api.copy.mock.callCount() === 1)
  assert.equal(api.copyProgress.mock.callCount(), 0)
  const timer = setTimeout.mock.calls.find(call => call.arguments[1] === 120)
  timer.arguments[0]()
  assert.deepEqual(calls('copyProgress'), [[calls('copy')[0][4]]])
  copy.resolve(entry(destination(folder), 'directory'))
  await submitted
  const atCompletion = panel.progress
  progress.resolve({ copied: 2, total: 3 })
  await nextTick()
  assert.equal(panel.progress, atCompletion)
  assert.equal(panel.outcomes[0].state, 'succeeded')
})

test('single and batch copy keep changed source paths on successful outcomes', async t => {
  const workspace = await fixture(t)
  const changedPaths = [folder.path, `${folder.path}/旧稿.txt`]
  api.copy.mock.mockImplementation(async (source, path) => ({
    ...entry(path, source === folder.path ? 'directory' : 'file'),
    changedPaths: source === folder.path ? changedPaths : [],
  }))

  workspace.startOperation('copy', folder)
  workspace.dialog.value.directory = '/' + target.path
  await workspace.submitTransfer()
  const folderResult = { path: folder.path, state: 'succeeded', destination: destination(folder), changedPaths }
  assert.deepEqual(workspace.dialog.value.outcomes, [folderResult])
  workspace.closeDialog()
  await settle(() => !workspace.loading.value)

  workspace.replaceSelection([folder.path, file.path])
  workspace.startBatch('copy')
  workspace.dialog.value.directory = '/' + target.path
  await workspace.submitTransfer()
  assert.deepEqual(workspace.dialog.value.outcomes.find(item => item.path === folder.path), folderResult)
  assert.deepEqual(workspace.dialog.value.outcomes.find(item => item.path === file.path), {
    path: file.path, state: 'succeeded', destination: destination(file),
  })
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
    { name: 'hidden source', prepare: () => { workspace.setFilter(target.name) } },
    { name: 'hidden target', prepare: () => { workspace.setFilter(file.name) } },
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
    workspace.setFilter('')
    workspace.loading.value = false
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
      assert.match(panel.outcomes[1].error, /结果未确认/)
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

test('storage refreshes on load, ignores stale or failed responses and resets on logout', async t => {
  const workspace = await fixture(t)
  assert.deepEqual(workspace.storage.value, {
    total: 1024 * 1024 * 1024,
    used: 256 * 1024 * 1024,
    available: 768 * 1024 * 1024,
  })

  const first = Promise.withResolvers()
  const second = Promise.withResolvers()
  let call = 0
  api.storage.mock.mockImplementation(() => (++call === 1 ? first.promise : second.promise))

  const firstLoad = workspace.loadStorage(true)
  const secondLoad = workspace.loadStorage(true)
  const latest = { total: 2000, used: 1200, available: 800 }
  second.resolve(latest)
  await secondLoad
  await settle(() => workspace.storage.value === latest)
  first.resolve({ total: 2000, used: 100, available: 1900 })
  await firstLoad
  await nextTurn()
  assert.deepEqual(workspace.storage.value, latest)

  api.storage.mock.mockImplementation(async () => { throw new ApiError(500, '磁盘信息暂不可用') })
  await workspace.load(from)
  await nextTurn()
  assert.deepEqual(workspace.storage.value, latest)

  api.logout.mock.mockImplementation(async () => {})
  await workspace.disconnect()
  assert.equal(workspace.storage.value, null)
})
