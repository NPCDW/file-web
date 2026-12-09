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

function event(type, properties = {}) {
  const result = new Event(type, { cancelable: true })
  for (const [key, value] of Object.entries(properties)) Object.defineProperty(result, key, { value })
  return result
}

function entryHit(path, nested = false) {
  const row = {
    getAttribute: name => name === 'data-entry-path' ? path : null,
    closest: selector => selector.includes('[data-entry-path]') ? row : null,
  }
  return nested ? { closest: selector => row.closest(selector) } : row
}

function dropHit(path, nested = false) {
  const crumb = {
    getAttribute: name => name === 'data-drop-path' ? path : null,
    closest: selector => selector.includes('[data-drop-path]') ? crumb : null,
  }
  return nested ? { closest: selector => crumb.closest(selector) } : crumb
}

function fixture(t, options = {}) {
  const view = new View()
  const captures = new Set()
  let hit = null
  let starts = 0
  const doc = {
    defaultView: view,
    elementFromPoint: () => hit,
  }
  const element = Object.assign(new EventTarget(), {
    ownerDocument: doc,
    setPointerCapture: id => captures.add(id),
    hasPointerCapture: id => captures.has(id),
    releasePointerCapture: id => {
      if (!captures.delete(id)) return
      element.dispatchEvent(event('lostpointercapture', { pointerId: id }))
    },
  })
  const initial = {
    entries: (options.entries ?? listing).map(item => ({ ...item })),
    selected: (options.selected ?? []).map(item => ({ ...item })),
    batch: options.batch ?? false,
    enabled: options.enabled ?? true,
    directory: options.directory ?? '',
  }
  const state = options.reactive === false ? initial : reactive(initial)
  const moves = []
  const scope = effectScope()
  t.after(() => scope.stop())
  const control = scope.run(() => useEntryDrag(
    () => state.entries, () => state.selected, () => state.batch, () => state.enabled,
    (items, target, batch) => {
      assert.equal(control.targetPath.value, undefined, 'cleanup precedes move')
      assert.equal(control.dragging.value, false, 'dragging state clears before move')
      assert.equal(control.preview.value, undefined, 'preview clears before move')
      assert.equal(view.listeners.size, 0, 'move runs after global listeners are removed')
      assert.equal(captures.size, 0, 'pointer capture releases before move')
      moves.push({ items, target, batch })
      options.onMove?.(items, target, batch)
    },
    () => state.directory,
    () => {
      starts++
      options.onStart?.()
    },
  ))
  function pointer(type, x = 0, y = 0, properties = {}) {
    return event(type, {
      currentTarget: element, target: element, clientX: x, clientY: y,
      pointerId: 1, pointerType: 'mouse', button: 0, buttons: type === 'pointerup' ? 0 : 1, isPrimary: true,
      ...properties,
    })
  }
  function down(item = file, x = 10, y = 10, properties) {
    const result = pointer('pointerdown', x, y, properties)
    control.start(result, item)
    return result
  }
  function move(target = destination, x = 40, y = 40, properties) {
    if (target === null) hit = null
    else if (target?.navigation) hit = dropHit(target.path, target.nested)
    else if (target) hit = entryHit(target.path, target.nested)
    const result = pointer('pointermove', x, y, properties)
    view.dispatchEvent(result)
    return result
  }
  function up(target = destination, x = 40, y = 40, properties) {
    if (target === null) hit = null
    else if (target?.navigation) hit = dropHit(target.path, target.nested)
    else if (target) hit = entryHit(target.path, target.nested)
    const result = pointer('pointerup', x, y, properties)
    view.dispatchEvent(result)
    return result
  }
  function click(detail = 1) {
    const result = event('click', { detail })
    control.click(result)
    return result
  }
  return {
    view, doc, element, captures, state, moves, scope, control,
    starts: () => starts, setHit: next => { hit = next }, pointer, down, move, up, click,
  }
}

function assertCanceled(f) {
  assert.equal(f.control.targetPath.value, undefined)
  assert.equal(f.control.dragging.value, false)
  assert.equal(f.control.preview.value, undefined)
  assert.equal(f.view.listeners.size, 0)
  assert.equal(f.captures.size, 0)
}

test('every kind can move into a directory outside the sources', () => {
  assert.equal(canMoveEntries(Object.freeze([file, folder, link, special]), destination), true)
  assert.equal(canMoveEntries([folder], neighbor), true)
  assert.equal(canMoveEntries([file], entry('', 'directory')), true)
  assert.equal(canMoveEntries([], destination), false)
  for (const target of [file, link, special]) assert.equal(canMoveEntries([folder], target), false)
  for (const source of [link, special]) assert.equal(canMoveEntries([source], destination), true)
  for (const [items, target] of [
    [[file], entry(file.path, 'directory')], [[folder], folder], [[folder], descendant],
    [[file, folder], descendant], [[file, destination], destination],
  ]) assert.equal(canMoveEntries(items, target), false)
})

test('normal drags allow every current entry, regardless of selection', t => {
  const f = fixture(t, { selected: [link] })
  assert.equal(isShallow(f.control.targetPath), true)
  assert.equal(isShallow(f.control.preview), true)
  for (const item of [file, folder, link, special]) assert.equal(f.control.canDrag({ ...item }), true)
  for (const item of [entry('missing'), entry(file.path, 'directory'), entry(link.path, 'other')]) {
    assert.equal(f.control.canDrag(item), false)
  }
  f.state.enabled = false
  assert.equal(f.control.canDrag(file), false)
})

test('batch drags require a selected handle and every selected source to be current', t => {
  const items = [file, folder, link, special]
  const f = fixture(t, { batch: true, selected: items })
  for (const item of items) assert.equal(f.control.canDrag(item), true)
  assert.equal(f.control.canDrag(destination), false)
  for (const selected of [[], [file, entry('missing')], [file, entry(folder.path)], [file, entry(special.path, 'symlink')]]) {
    f.state.selected = selected
    assert.equal(f.control.canDrag(file), false)
  }
})

test('clicks and sub-threshold movements never enter dragging state or suppress activation', t => {
  const f = fixture(t)
  f.down(file, 10, 10)
  assert.equal(f.control.dragging.value, false)
  assert.equal(f.control.preview.value, undefined)
  assert.equal(f.captures.size, 0)
  assert.equal(f.move(destination, 13, 13).defaultPrevented, false)
  assert.equal(f.control.dragging.value, false)
  assert.equal(f.control.targetPath.value, undefined)
  assert.equal(f.starts(), 0)
  f.up(destination, 13, 13)
  assertCanceled(f)
  assert.deepEqual(f.moves, [])
  assert.equal(f.click().defaultPrevented, false)
})

test('crossing the drag threshold activates grabbing state, preview and drop target, then moves on release', t => {
  const f = fixture(t, { selected: [folder, link] })
  const selected = [...f.state.selected]
  f.down(file, 10, 10)
  assert.equal(f.control.dragging.value, false)
  assert.equal(f.move({ ...destination, nested: true }, 15, 10).defaultPrevented, true)
  assert.equal(f.starts(), 1)
  assert.equal(f.control.dragging.value, true)
  assert.deepEqual(f.control.preview.value, { entry: file, count: 1, x: 15, y: 10 })
  assert.notEqual(f.control.preview.value.entry, file)
  assert.deepEqual([...f.captures], [1])
  assert.equal(f.control.targetPath.value, destination.path)
  f.up({ ...destination, nested: true }, 18, 12)
  assertCanceled(f)
  assert.deepEqual(f.moves, [{ items: [file], target: { path: destination.path, kind: 'directory' }, batch: false }])
  assert.notEqual(f.moves[0].items[0], file)
  assert.deepEqual(f.state.selected, selected)
  assert.equal(f.click().defaultPrevented, true)
  assert.equal(f.moves.length, 1)
})

test('batch drops snapshot every selected entry in order and expose count in preview', t => {
  for (const selected of [[folder, link, file, special], [link]]) {
    const f = fixture(t, { batch: true, selected })
    f.down(selected.at(-1))
    f.move(destination, 25, 25)
    assert.equal(f.control.preview.value?.count, selected.length)
    assert.deepEqual(f.control.preview.value?.entry, selected[0])
    f.up(destination, 25, 25)
    assert.deepEqual(f.moves, [{ items: selected, target: { path: destination.path, kind: 'directory' }, batch: true }])
    assert.deepEqual(f.state.selected, selected)
    assert.notEqual(f.moves[0].items, f.state.selected)
  }
})

test('navigation drops move every source kind and full batches into ancestors and root', t => {
  const directory = '项目/资料/当前目录'
  const sources = [file, folder, link, special].map(item => entry(`${directory}/${item.name}`, item.kind))
  for (const path of ['', '项目', '项目/资料']) {
    const target = { path, kind: 'directory', navigation: true, nested: true }
    for (const [items, batch] of [...sources.map(item => [[item], false]), [sources, true], [[sources[0]], true]]) {
      const f = fixture(t, { directory, entries: sources, selected: items, batch })
      f.down(items[0])
      assert.equal(f.move(target).defaultPrevented, true)
      assert.equal(f.control.targetPath.value, path)
      f.up(target)
      assert.deepEqual(f.moves, [{ items, target: { path, kind: 'directory' }, batch }])
      assertCanceled(f)
      assert.equal(f.click().defaultPrevented, true)
    }
  }
})

test('navigation rejects the current directory, paths outside ancestors and uninitiated releases', t => {
  const directory = '项目/资料/当前目录'
  const source = entry(`${directory}/报告.txt`)
  const root = { path: '', kind: 'directory', navigation: true }
  const idle = fixture(t, { directory, entries: [source] })
  idle.up(root)
  assert.deepEqual(idle.moves, [])
  for (const path of [directory, '项目/资', '项目/资料/当前目录旁', `${directory}/缺失目录`, '其他目录']) {
    const target = { path, kind: 'directory', navigation: true }
    const f = fixture(t, { directory, entries: [source] })
    f.down(source)
    f.move(target)
    assert.equal(f.control.targetPath.value, undefined, path)
    f.up(target)
    assert.deepEqual(f.moves, [])
  }
})

test('scrolling while dragging refreshes the drop target under the stationary pointer', t => {
  const f = fixture(t)
  f.down(file, 10, 10)
  f.move(null, 30, 30)
  assert.equal(f.control.targetPath.value, undefined)
  f.setHit(entryHit(destination.path))
  f.view.dispatchEvent(event('scroll'))
  assert.equal(f.control.targetPath.value, destination.path)
  f.setHit(null)
  f.view.dispatchEvent(event('scroll'))
  assert.equal(f.control.targetPath.value, undefined)
})

test('navigation drops revalidate the directory, sources and full batch at release', t => {
  const directory = '项目/资料/当前目录'
  const sources = [entry(`${directory}/报告.txt`), entry(`${directory}/文件夹`, 'directory')]
  const root = { path: '', kind: 'directory', navigation: true }
  for (const change of [
    f => { f.state.directory = '其他目录' },
    f => { f.state.entries = f.state.entries.slice(0, 1) },
    f => { f.state.selected = f.state.selected.slice(0, 1) },
    f => { f.state.enabled = false },
  ]) {
    const f = fixture(t, { directory, entries: sources, selected: sources, batch: true, reactive: false })
    f.down(sources[0])
    f.move(root)
    assert.equal(f.control.targetPath.value, '')
    change(f)
    f.up(root)
    assertCanceled(f)
    assert.deepEqual(f.moves, [])
  }
  const f = fixture(t, { directory, entries: sources })
  f.down(sources[0])
  f.move(root)
  f.state.directory = '其他目录'
  assertCanceled(f)
})

test('invalid starts, touch, non-primary pointers and right clicks never install listeners', t => {
  const cases = [
    { item: entry('missing') }, { item: entry(file.path, 'directory') },
    { enabled: false }, { batch: true }, { batch: true, selected: [folder] },
    { item: link, batch: true, selected: [file, special] },
    { item: special, batch: true, selected: [link, entry(special.path, 'file')] },
    { batch: true, selected: [file, entry('missing')] },
    { batch: true, selected: [file, entry(folder.path)] },
    { pointer: { pointerType: 'touch' } }, { pointer: { isPrimary: false } }, { pointer: { button: 2 } },
    { pointer: { currentTarget: null } }, { pointer: { currentTarget: { ownerDocument: null } } },
    { pointer: { currentTarget: { ownerDocument: { defaultView: null } } } },
  ]
  for (const options of cases) {
    const f = fixture(t, options)
    f.down(options.item ?? file, 10, 10, options.pointer)
    assertCanceled(f)
    assert.equal(f.click().defaultPrevented, false)
  }
})

test('pointermove highlights only valid current directories and clears for invalid or empty targets', t => {
  const f = fixture(t)
  f.down(folder)
  for (const target of [null, folder, descendant, file, link, special, entry('missing', 'directory')]) {
    f.move(destination)
    assert.equal(f.control.targetPath.value, destination.path)
    f.move(target)
    assert.equal(f.control.targetPath.value, undefined)
  }
  f.move(neighbor)
  assert.equal(f.control.targetPath.value, neighbor.path)
})

test('batch selection cannot be dropped onto any selected target', t => {
  const f = fixture(t, { batch: true, selected: [file, destination] })
  f.down(file)
  f.move(neighbor)
  assert.equal(f.control.targetPath.value, neighbor.path)
  f.move(destination)
  assert.equal(f.control.targetPath.value, undefined)
  f.up(destination)
  assertCanceled(f)
  assert.deepEqual(f.moves, [])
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
    f.down(file)
    f.move(destination)
    change(f)
    assert.equal(f.control.targetPath.value, destination.path, 'plain getters bypass reactive watch cancellation')
    f.up(destination)
    assertCanceled(f)
    assert.deepEqual(f.moves, [])
  }
})

test('ordinary source snapshots cannot follow an entry mutated after pointerdown', t => {
  for (const change of [item => { item.path = 'renamed.txt' }, item => { item.kind = 'directory' }]) {
    const f = fixture(t, { reactive: false })
    const source = f.state.entries[0]
    f.down(source)
    f.move(destination)
    change(source)
    f.up(destination)
    assertCanceled(f)
    assert.deepEqual(f.moves, [])
  }
})

test('drop captures batch mode before synchronous cleanup watchers run, and move cannot reuse the gesture', t => {
  let f
  f = fixture(t, {
    batch: true, selected: [file],
    onMove: () => {
      assert.equal(f.state.batch, false)
      f.up(destination)
    },
  })
  f.scope.run(() => watch(f.control.targetPath, path => {
    if (path === undefined) f.state.batch = false
  }, { flush: 'sync' }))
  f.down(file)
  f.move(destination)
  f.up(destination)
  assert.deepEqual(f.moves, [{ items: [file], target: { path: destination.path, kind: 'directory' }, batch: true }])
})

test('cancel, pointercancel, lost capture, blur, Escape, button loss and scope disposal clean up without clearing selection', t => {
  const cancellations = [
    f => f.control.cancel(),
    f => f.view.dispatchEvent(event('pointercancel', { pointerId: 1 })),
    f => f.element.releasePointerCapture(1),
    f => f.view.dispatchEvent(event('blur')),
    f => f.move(destination, 60, 60, { buttons: 2 }),
    f => f.up(destination, 60, 60, { button: 2 }),
    f => {
      const escape = event('keydown', { key: 'Escape' })
      f.view.dispatchEvent(escape)
      assert.equal(escape.defaultPrevented, true)
    },
    f => f.scope.stop(),
  ]
  for (const cancel of cancellations) {
    const f = fixture(t, { batch: true, selected: [file, folder] })
    f.down(file)
    f.move(destination)
    cancel(f)
    assertCanceled(f)
    assert.deepEqual(f.state.selected, [file, folder])
    assert.deepEqual(f.moves, [])
    assert.equal(f.click(0).defaultPrevented, false)
    assert.equal(f.click().defaultPrevented, true)
    assert.equal(f.click().defaultPrevented, false)
  }
})

test('other pointers and non-Escape keys leave an active drag intact', t => {
  const f = fixture(t)
  f.down(file)
  f.move(destination)
  const enter = event('keydown', { key: 'Enter' })
  f.view.dispatchEvent(enter)
  assert.equal(enter.defaultPrevented, false)
  f.move(null, 80, 80, { pointerId: 2 })
  f.up(null, 80, 80, { pointerId: 2 })
  f.view.dispatchEvent(event('pointercancel', { pointerId: 2 }))
  assert.equal(f.control.dragging.value, true)
  assert.equal(f.control.targetPath.value, destination.path)
  f.down(folder)
  assert.equal(f.control.dragging.value, false)
  assert.equal(f.control.targetPath.value, undefined)
  for (const listeners of f.view.listeners.values()) assert.equal(listeners.size, 1)
  f.move(destination)
  f.up(destination)
  assert.deepEqual(f.moves, [{ items: [folder], target: { path: destination.path, kind: 'directory' }, batch: false }])
})

test('click capture suppresses exactly one pointer click, preserves keyboard clicks and resets on pointerdown', t => {
  const f = fixture(t)
  f.control.cancel()
  assert.equal(f.click().defaultPrevented, false)
  f.down(file)
  f.move(destination)
  f.up(destination)
  assert.equal(f.click(0).defaultPrevented, false)
  const click = f.click(1)
  assert.equal(click.defaultPrevented, true)
  assert.equal(click.cancelBubble, true)
  assert.equal(f.click(1).defaultPrevented, false)
  f.down(file)
  f.move(destination)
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
    f.down(file)
    f.move(destination)
    change(f)
    assertCanceled(f)
    assert.equal(f.click().defaultPrevented, true)
  }
})
