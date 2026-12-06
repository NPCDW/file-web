import assert from 'node:assert/strict'
import { test } from 'node:test'
import { effectScope, isShallow, reactive, watch } from 'vue'
import { canMoveEntries, useEntryDrag } from './useEntryDrag.ts'

function entry(path, kind = 'file') {
  return {
    path, name: path.split('/').at(-1), kind, size: 12, modifiedAt: 1,
    permissions: 'rw-r--r--', mime: null, preview: null, editable: false,
  }
}

const file = entry('private/alpha.txt')
const folder = entry('folder', 'directory')
const destination = entry('destination', 'directory')
const descendant = entry('folder/nested/deeper', 'directory')
const neighbor = entry('folder-other', 'directory')
const link = entry('link', 'symlink')
const special = entry('device', 'other')
const listing = [file, folder, destination, descendant, neighbor, link, special]

class View extends EventTarget {
  listeners = new Map()

  addEventListener(type, listener, options) {
    const listeners = this.listeners.get(type) ?? new Set()
    listeners.add(listener)
    this.listeners.set(type, listeners)
    super.addEventListener(type, listener, options)
  }

  removeEventListener(type, listener, options) {
    const listeners = this.listeners.get(type)
    listeners?.delete(listener)
    if (!listeners?.size) this.listeners.delete(type)
    super.removeEventListener(type, listener, options)
  }
}

class Transfer {
  effectAllowed = 'uninitialized'
  dropEffect = 'none'
  data = new Map()
  files = []

  setData(type, value) {
    this.data.set(type, value)
  }

  getData() {
    assert.fail('internal drag sources must never be read from DataTransfer')
  }
}

function event(type, properties = {}) {
  const result = new Event(type, { cancelable: true })
  for (const [key, value] of Object.entries(properties)) Object.defineProperty(result, key, { value })
  return result
}

function fixture(t, options = {}) {
  const view = new View()
  const child = new EventTarget()
  const element = Object.assign(new EventTarget(), {
    ownerDocument: { defaultView: view },
    contains: target => target === element || target === child,
  })
  const initial = {
    entries: (options.entries ?? listing).map(item => ({ ...item })),
    selected: (options.selected ?? []).map(item => ({ ...item })),
    batch: options.batch ?? false,
    enabled: options.enabled ?? true,
    directory: options.directory ?? '',
  }
  const state = options.reactive === false ? initial : reactive(initial)
  const transfer = new Transfer()
  const moves = []
  const scope = effectScope()
  t.after(() => scope.stop())
  const control = scope.run(() => useEntryDrag(
    () => state.entries, () => state.selected, () => state.batch, () => state.enabled,
    (items, target, batch) => {
      assert.equal(control.targetPath.value, undefined, 'cleanup precedes move')
      assert.equal(view.listeners.size, 0, 'move runs after global listeners are removed')
      moves.push({ items, target, batch })
      options.onMove?.(items, target, batch)
    },
    () => state.directory,
  ))
  function drag(type, properties = {}) {
    return event(type, { currentTarget: element, target: child, dataTransfer: transfer, ...properties })
  }
  function start(item = file, properties) {
    const result = drag('dragstart', properties)
    control.start(result, item)
    return result
  }
  function over(item = destination, properties) {
    const result = drag('dragover', properties)
    control.over(result, item)
    return result
  }
  function leave(item = destination, properties) {
    const result = drag('dragleave', properties)
    control.leave(result, item)
    return result
  }
  function drop(item = destination, properties) {
    const result = drag('drop', properties)
    control.drop(result, item)
    return result
  }
  function click(detail = 1) {
    const result = event('click', { detail })
    control.click(result)
    return result
  }
  return { view, child, element, state, transfer, moves, scope, control, drag, start, over, leave, drop, click }
}

function assertCanceled(f) {
  assert.equal(f.control.targetPath.value, undefined)
  assert.equal(f.view.listeners.size, 0)
  assert.equal(f.over().defaultPrevented, false)
  assert.equal(f.drop().defaultPrevented, false)
  assert.deepEqual(f.moves, [])
}

test('move eligibility requires supported sources and a directory outside every source', () => {
  assert.equal(canMoveEntries(Object.freeze([file, folder]), destination), true)
  assert.equal(canMoveEntries([folder], neighbor), true)
  assert.equal(canMoveEntries([file], entry('', 'directory')), true)
  assert.equal(canMoveEntries([], destination), false)
  for (const target of [file, link, special]) assert.equal(canMoveEntries([folder], target), false)
  for (const source of [link, special]) {
    assert.equal(canMoveEntries([source], destination), false)
    assert.equal(canMoveEntries([file, source], destination), false)
  }
  for (const [items, target] of [
    [[file], entry(file.path, 'directory')], [[folder], folder], [[folder], descendant],
    [[file, folder], descendant], [[file, destination], destination],
  ]) assert.equal(canMoveEntries(items, target), false)
})

test('normal drags allow only current files and directories, regardless of selection', t => {
  const f = fixture(t, { selected: [link] })
  assert.equal(isShallow(f.control.targetPath), true)
  for (const item of [file, folder]) assert.equal(f.control.canDrag({ ...item }), true)
  for (const item of [link, special, entry('missing'), entry(file.path, 'directory')]) {
    assert.equal(f.control.canDrag(item), false)
  }
  f.state.enabled = false
  assert.equal(f.control.canDrag(file), false)
})

test('batch drags require the grabbed item and every selected source to remain eligible', t => {
  const f = fixture(t, { batch: true, selected: [file, folder] })
  assert.equal(f.control.canDrag(file), true)
  assert.equal(f.control.canDrag(folder), true)
  assert.equal(f.control.canDrag(destination), false)
  for (const selected of [[], [file, link], [file, special], [file, entry('missing')], [file, entry(folder.path)]]) {
    f.state.selected = selected
    assert.equal(f.control.canDrag(file), false)
  }
})

test('normal drop moves one snapshot synchronously, leaves selection intact and consumes the gesture', t => {
  const f = fixture(t, { selected: [folder, link] })
  const selected = [...f.state.selected]
  assert.equal(f.start().defaultPrevented, false)
  assert.equal(f.transfer.effectAllowed, 'move')
  assert.deepEqual([...f.transfer.data.keys()], ['text/plain'])
  const payload = f.transfer.data.get('text/plain')
  assert.equal(typeof payload, 'string')
  assert.ok(payload.length > 0)
  for (const item of listing) assert.equal(payload.includes(item.path), false)
  assert.deepEqual([...f.view.listeners.keys()].sort(), ['blur', 'dragend', 'keydown'])
  assert.equal(f.over().defaultPrevented, true)
  assert.equal(f.transfer.dropEffect, 'move')
  assert.equal(f.control.targetPath.value, destination.path)
  assert.equal(f.drop().defaultPrevented, true)
  assert.deepEqual(f.moves, [{ items: [file], target: destination, batch: false }])
  assert.notEqual(f.moves[0].items[0], file)
  assert.deepEqual(f.state.selected, selected)
  assert.equal(f.drop().defaultPrevented, false)
  assert.equal(f.moves.length, 1)
})

test('batch drops snapshot every selected entry in order and preserve single-item batch mode', t => {
  for (const selected of [[folder, file], [file]]) {
    const f = fixture(t, { batch: true, selected })
    f.start(file)
    f.over()
    assert.equal(f.drop().defaultPrevented, true)
    assert.deepEqual(f.moves, [{ items: selected, target: destination, batch: true }])
    assert.deepEqual(f.state.selected, selected)
    assert.notEqual(f.moves[0].items, f.state.selected)
  }
})

test('navigation drops move files, folders and full batches into ancestors and root', t => {
  const directory = '项目/资料/当前目录'
  const sources = [entry(`${directory}/报告.txt`), entry(`${directory}/文件夹`, 'directory')]
  for (const path of ['', '项目', '项目/资料']) {
    const target = { path, kind: 'directory' }
    for (const [items, batch] of [[[sources[0]], false], [[sources[1]], false], [sources, true], [[sources[0]], true]]) {
      const f = fixture(t, { directory, entries: sources, selected: items, batch })
      f.start(items[0])
      assert.equal(f.over(target).defaultPrevented, true)
      assert.equal(f.transfer.dropEffect, 'move')
      assert.equal(f.control.targetPath.value, path)
      assert.equal(f.drop(target).defaultPrevented, true)
      assert.deepEqual(f.moves, [{ items, target, batch }])
      assert.equal(f.control.targetPath.value, undefined)
      assert.equal(f.click().defaultPrevented, true)
    }
  }
})

test('navigation rejects external drags, the current directory and paths outside its ancestors', t => {
  const directory = '项目/资料/当前目录'
  const source = entry(`${directory}/报告.txt`)
  const root = { path: '', kind: 'directory' }
  const external = fixture(t, { directory, entries: [source] })
  assert.equal(external.over(root).defaultPrevented, false)
  assert.equal(external.drop(root).defaultPrevented, false)
  assert.deepEqual(external.moves, [])
  for (const target of [
    { path: directory, kind: 'directory' }, { path: '项目/资', kind: 'directory' },
    { path: '项目/资料/当前目录旁', kind: 'directory' }, { path: `${directory}/缺失目录`, kind: 'directory' },
    { path: '其他目录', kind: 'directory' }, { path: '项目', kind: 'file' },
  ]) {
    const f = fixture(t, { directory, entries: [source] })
    f.start(source)
    assert.equal(f.over(target).defaultPrevented, false, target.path)
    assert.equal(f.transfer.dropEffect, 'none')
    assert.equal(f.control.targetPath.value, undefined)
    assert.equal(f.drop(target).defaultPrevented, false, target.path)
    assert.deepEqual(f.moves, [])
  }
})

test('root highlighting survives child transitions and clears on leave and cancellation', t => {
  const root = { path: '', kind: 'directory' }
  const f = fixture(t, { directory: 'private' })
  f.start()
  f.over(root)
  assert.equal(f.control.targetPath.value, '')
  f.leave(root, { relatedTarget: f.child })
  assert.equal(f.control.targetPath.value, '')
  f.leave(root, { relatedTarget: null })
  assert.equal(f.control.targetPath.value, undefined)
  f.over(root)
  f.control.cancel()
  assert.equal(f.control.targetPath.value, undefined)
  assert.deepEqual(f.moves, [])
})

test('navigation drops revalidate the directory, sources and full batch at release', t => {
  const directory = '项目/资料/当前目录'
  const sources = [entry(`${directory}/报告.txt`), entry(`${directory}/文件夹`, 'directory')]
  const root = { path: '', kind: 'directory' }
  for (const change of [
    f => { f.state.directory = '其他目录' },
    f => { f.state.entries = f.state.entries.slice(0, 1) },
    f => { f.state.selected = f.state.selected.slice(0, 1) },
    f => { f.state.enabled = false },
  ]) {
    const f = fixture(t, { directory, entries: sources, selected: sources, batch: true, reactive: false })
    f.start(sources[0])
    assert.equal(f.over(root).defaultPrevented, true)
    change(f)
    assert.equal(f.drop(root).defaultPrevented, false)
    assert.equal(f.control.targetPath.value, undefined)
    assert.deepEqual(f.moves, [])
  }
  const f = fixture(t, { directory, entries: sources })
  f.start(sources[0])
  f.over(root)
  f.state.directory = '其他目录'
  assert.equal(f.control.targetPath.value, undefined, 'reactive navigation cancels immediately')
  assert.equal(f.view.listeners.size, 0)
})

test('invalid starts prevent native dragging and never install global listeners', t => {
  const cases = [
    { item: link }, { item: special }, { item: entry('missing') }, { item: entry(file.path, 'directory') },
    { enabled: false }, { batch: true }, { batch: true, selected: [folder] },
    { batch: true, selected: [file, link] }, { batch: true, selected: [file, special] },
    { batch: true, selected: [file, entry('missing')] },
    { batch: true, selected: [file, entry(folder.path)] },
  ]
  for (const options of cases) {
    const f = fixture(t, options)
    assert.equal(f.start(options.item ?? file).defaultPrevented, true)
    assert.equal(f.transfer.data.size, 0)
    assertCanceled(f)
    assert.equal(f.click().defaultPrevented, false)
  }
})

test('external payloads and gestures from another instance cannot authorize a drop', t => {
  const source = fixture(t)
  source.start()
  for (const transfer of [new Transfer(), source.transfer]) {
    const f = fixture(t)
    transfer.setData('text/plain', JSON.stringify([file, folder]))
    transfer.files = [{ name: file.name }]
    transfer.dropEffect = 'move'
    assert.equal(f.over(destination, { dataTransfer: transfer }).defaultPrevented, false)
    assert.equal(transfer.dropEffect, 'none')
    assert.equal(f.drop(destination, { dataTransfer: transfer }).defaultPrevented, false)
    assert.deepEqual(f.moves, [])
    assert.equal(f.control.targetPath.value, undefined)
  }
})

test('over highlights only valid current directories and resets dropEffect for every invalid target', t => {
  const f = fixture(t)
  f.start(folder)
  for (const target of [folder, descendant, file, link, special, entry('missing', 'directory'), entry(file.path, 'directory')]) {
    assert.equal(f.over().defaultPrevented, true)
    assert.equal(f.control.targetPath.value, destination.path)
    assert.equal(f.over(target).defaultPrevented, false)
    assert.equal(f.control.targetPath.value, undefined)
    assert.equal(f.transfer.dropEffect, 'none')
  }
  assert.equal(f.over(neighbor).defaultPrevented, true)
  assert.equal(f.control.targetPath.value, neighbor.path)
})

test('batch selection cannot be dropped onto any selected target', t => {
  const f = fixture(t, { batch: true, selected: [file, destination] })
  f.start(file)
  f.over(neighbor)
  assert.equal(f.over().defaultPrevented, false)
  assert.equal(f.transfer.dropEffect, 'none')
  assert.equal(f.drop().defaultPrevented, false)
  assertCanceled(f)
})

test('leave ignores child transitions and stale rows, then clears a real exit', t => {
  const f = fixture(t)
  f.start()
  f.over()
  for (const relatedTarget of [f.child, f.element]) {
    f.leave(destination, { relatedTarget })
    assert.equal(f.control.targetPath.value, destination.path)
  }
  f.leave(folder, { relatedTarget: null })
  assert.equal(f.control.targetPath.value, destination.path)
  f.leave(destination, { relatedTarget: new EventTarget() })
  assert.equal(f.control.targetPath.value, undefined)
  f.over()
  f.leave(destination, { relatedTarget: null })
  assert.equal(f.control.targetPath.value, undefined)
})

test('DataTransfer and the initiating element document view are required to start', t => {
  for (const properties of [
    { dataTransfer: null }, { currentTarget: null }, { currentTarget: { ownerDocument: { defaultView: null } } },
  ]) {
    const f = fixture(t)
    assert.equal(f.start(file, properties).defaultPrevented, true)
    assertCanceled(f)
    assert.equal(f.click().defaultPrevented, false)
  }
  const f = fixture(t)
  f.start()
  f.over()
  assert.equal(f.over(destination, { dataTransfer: null }).defaultPrevented, false)
  assert.equal(f.control.targetPath.value, undefined)
  assert.equal(f.drop(destination, { dataTransfer: null }).defaultPrevented, false)
  assertCanceled(f)
})

test('drop revalidates all sources, the entire batch selection, mode, availability and target', t => {
  const changes = [
    f => { f.state.entries = f.state.entries.filter(item => item.path !== folder.path) },
    f => { f.state.entries.find(item => item.path === folder.path).kind = 'file' },
    f => { f.state.entries = f.state.entries.filter(item => item.path !== destination.path) },
    f => { f.state.entries.find(item => item.path === destination.path).kind = 'symlink' },
    f => { f.state.selected = [file] },
    f => { f.state.selected.push(neighbor) },
    f => { f.state.selected[1].kind = 'symlink' },
    f => { f.state.selected.reverse() },
    f => { f.state.batch = false },
    f => { f.state.enabled = false },
  ]
  for (const change of changes) {
    const f = fixture(t, { reactive: false, batch: true, selected: [file, folder] })
    f.start(file)
    f.over()
    change(f)
    assert.equal(f.control.targetPath.value, destination.path, 'plain getters bypass reactive watch cancellation')
    assert.equal(f.drop().defaultPrevented, false)
    assert.equal(f.transfer.dropEffect, 'none')
    assertCanceled(f)
  }
})

test('ordinary source snapshots cannot follow an entry mutated after dragstart', t => {
  for (const change of [item => { item.path = 'renamed.txt' }, item => { item.kind = 'directory' }]) {
    const f = fixture(t, { reactive: false })
    const source = f.state.entries[0]
    f.start(source)
    f.over()
    change(source)
    assert.equal(f.drop().defaultPrevented, false)
    assertCanceled(f)
  }
})

test('drop captures batch mode before synchronous cleanup watchers run, and move cannot reuse the gesture', t => {
  let f
  f = fixture(t, {
    batch: true, selected: [file],
    onMove: () => {
      assert.equal(f.state.batch, false)
      assert.equal(f.drop().defaultPrevented, false)
    },
  })
  f.scope.run(() => watch(f.control.targetPath, path => {
    if (path === undefined) f.state.batch = false
  }, { flush: 'sync' }))
  f.start()
  f.over()
  f.drop()
  assert.deepEqual(f.moves, [{ items: [file], target: destination, batch: true }])
})

test('cancel, dragend, blur, Escape and scope disposal remove listeners without clearing selection', t => {
  const cancellations = [
    f => f.control.cancel(),
    f => f.view.dispatchEvent(event('dragend')),
    f => f.view.dispatchEvent(event('blur')),
    f => {
      const escape = event('keydown', { key: 'Escape' })
      f.view.dispatchEvent(escape)
      assert.equal(escape.defaultPrevented, true)
    },
    f => f.scope.stop(),
  ]
  for (const cancel of cancellations) {
    const f = fixture(t, { batch: true, selected: [file, folder] })
    f.start()
    f.over()
    cancel(f)
    assertCanceled(f)
    assert.deepEqual(f.state.selected, [file, folder])
    assert.equal(f.click(0).defaultPrevented, false)
    assert.equal(f.click().defaultPrevented, true)
    assert.equal(f.click().defaultPrevented, false)
    const escape = event('keydown', { key: 'Escape' })
    f.view.dispatchEvent(escape)
    assert.equal(escape.defaultPrevented, false)
  }
})

test('non-Escape keys leave dragging active and starting a replacement gesture does not leak listeners', t => {
  const f = fixture(t)
  f.start()
  f.over()
  const enter = event('keydown', { key: 'Enter' })
  f.view.dispatchEvent(enter)
  assert.equal(enter.defaultPrevented, false)
  assert.equal(f.control.targetPath.value, destination.path)
  f.start(folder)
  assert.equal(f.control.targetPath.value, undefined)
  for (const listeners of f.view.listeners.values()) assert.equal(listeners.size, 1)
  f.drop()
  assert.deepEqual(f.moves, [{ items: [folder], target: destination, batch: false }])
})

test('click capture suppresses exactly one pointer click, preserves keyboard clicks and resets on pointerdown', t => {
  const f = fixture(t)
  f.control.cancel()
  assert.equal(f.click().defaultPrevented, false)
  f.start()
  f.over()
  f.drop()
  assert.equal(f.click(0).defaultPrevented, false)
  const click = f.click(1)
  assert.equal(click.defaultPrevented, true)
  assert.equal(click.cancelBubble, true)
  assert.equal(f.click(1).defaultPrevented, false)
  f.start()
  f.control.cancel()
  assert.equal(f.click(0).defaultPrevented, false)
  f.element.addEventListener('pointerdown', f.control.resetClick)
  f.element.dispatchEvent(event('pointerdown'))
  assert.equal(f.click(1).defaultPrevented, false)
})

test('all reactive inputs cancel synchronously, including in-place list and selection changes', t => {
  const changes = [
    f => { f.state.entries = [...f.state.entries] },
    f => { f.state.entries.push(entry('new.txt')) },
    f => { f.state.entries[0].path = 'renamed.txt' },
    f => { f.state.entries[0].kind = 'directory' },
    f => { f.state.entries[0].size++ },
    f => { f.state.selected = [...f.state.selected] },
    f => { f.state.selected.push(neighbor) },
    f => { f.state.selected.splice(0, 1) },
    f => { f.state.selected[0].kind = 'directory' },
    f => { f.state.batch = false },
    f => { f.state.enabled = false },
  ]
  for (const change of changes) {
    const f = fixture(t, { batch: true, selected: [file, folder] })
    f.start()
    f.over()
    change(f)
    assertCanceled(f)
    assert.equal(f.click().defaultPrevented, true)
  }
})
