import assert from 'node:assert/strict'
import { test } from 'node:test'
import { effectScope, ref, shallowRef } from 'vue'
import { intersectingPaths, selectionRect, useMarqueeSelection } from './useMarqueeSelection.ts'

const items = [
  { path: 'alpha.txt', rect: { left: 10, top: 10, width: 80, height: 40 } },
  { path: 'folder', rect: { left: 110, top: 10, width: 80, height: 40 } },
  { path: 'beta.txt', rect: { left: 10, top: 70, width: 80, height: 40 } },
]

test('rectangle selection works in every drag direction and excludes adjacent items', () => {
  const expected = { left: 5, top: 5, width: 90, height: 50 }
  for (const [start, end] of [
    [{ x: 5, y: 5 }, { x: 95, y: 55 }], [{ x: 95, y: 55 }, { x: 5, y: 5 }],
    [{ x: 5, y: 55 }, { x: 95, y: 5 }], [{ x: 95, y: 5 }, { x: 5, y: 55 }],
  ]) {
    assert.deepEqual(selectionRect(start, end), expected)
    assert.deepEqual(intersectingPaths(selectionRect(start, end), items), ['alpha.txt'])
  }
  assert.deepEqual(intersectingPaths({ left: 90, top: 10, width: 20, height: 40 }, items), [])
  assert.deepEqual(intersectingPaths({ left: 80, top: 40, width: 40, height: 40 }, items), ['alpha.txt', 'folder', 'beta.txt'])
})

test('additive rectangle selection deduplicates the initial selection', () => {
  const rectangle = { left: 0, top: 0, width: 200, height: 60 }
  assert.deepEqual(intersectingPaths(rectangle, items, ['beta.txt', 'alpha.txt']), ['beta.txt', 'alpha.txt', 'folder'])
})

function event(type, properties = {}) {
  const result = new Event(type, { cancelable: true })
  for (const [key, value] of Object.entries(properties)) Object.defineProperty(result, key, { value })
  return result
}

function fixture(t, initial = []) {
  const view = new EventTarget()
  const bounds = { left: 100, top: 200, width: 300, height: 300 }
  const captures = new Set()
  const element = Object.assign(new EventTarget(), {
    ownerDocument: { defaultView: view },
    closest: () => null,
    getBoundingClientRect: () => ({ ...bounds }),
    querySelectorAll: selector => {
      assert.equal(selector, '[data-entry-path]')
      return items.map(item => ({
        dataset: { entryPath: item.path },
        getBoundingClientRect: () => ({ ...item.rect, left: bounds.left + item.rect.left, top: bounds.top + item.rect.top }),
      }))
    },
    setPointerCapture: id => captures.add(id),
    hasPointerCapture: id => captures.has(id),
    releasePointerCapture: id => { captures.delete(id); element.dispatchEvent(event('lostpointercapture', { pointerId: id })) },
  })
  const enabled = ref(true)
  const surface = shallowRef(element)
  const updates = []
  let selected = [...initial]
  let starts = 0
  const scope = effectScope()
  t.after(() => scope.stop())
  const control = scope.run(() => useMarqueeSelection(surface, () => enabled.value, () => selected, paths => {
    selected = [...paths]
    updates.push(selected)
  }, () => { starts++ }))
  function pointer(type, x, y, options = {}) {
    return event(type, {
      pointerId: 1, pointerType: 'mouse', isPrimary: true, button: 0, buttons: type === 'pointerup' ? 0 : 1,
      clientX: bounds.left + x, clientY: bounds.top + y, target: element, ...options,
    })
  }
  function down(x, y, options) { control.start(pointer('pointerdown', x, y, options)) }
  function move(x, y, options) { view.dispatchEvent(pointer('pointermove', x, y, options)) }
  function up(x, y, options) { view.dispatchEvent(pointer('pointerup', x, y, options)) }
  function click(detail = 1) { const click = event('click', { detail }); control.click(click); return click }
  return { view, bounds, captures, element, enabled, surface, scope, control, updates, down, move, up, click, selected: () => selected, starts: () => starts }
}

test('a click or small pointer movement does not start selection or suppress the click', t => {
  const f = fixture(t, ['beta.txt'])
  f.down(15, 15)
  f.move(17, 17)
  f.up(17, 17)
  assert.equal(f.control.rectangle.value, undefined)
  assert.deepEqual(f.updates, [])
  assert.equal(f.captures.size, 0)
  assert.equal(f.starts(), 0)
  assert.equal(f.click().defaultPrevented, false)
})

test('the drag-start callback runs once per gesture at the movement threshold', t => {
  const f = fixture(t)
  f.down(0, 0)
  assert.equal(f.starts(), 0)
  f.move(3, 4)
  assert.equal(f.starts(), 1)
  assert.deepEqual(f.selected(), [])
  f.move(95, 55)
  assert.equal(f.starts(), 1)
  assert.deepEqual(f.selected(), ['alpha.txt'])
  f.up(95, 55)
  assert.equal(f.starts(), 1)
  f.down(0, 0)
  f.move(200, 60)
  assert.equal(f.starts(), 2)
  assert.deepEqual(f.selected(), ['alpha.txt', 'folder'])
  f.up(200, 60)
})

test('dragging from an item replaces selection, handles outside release and suppresses only its click', t => {
  const f = fixture(t, ['beta.txt'])
  f.down(15, 15)
  f.move(95, 55)
  assert.deepEqual(f.selected(), ['alpha.txt'])
  assert.equal(f.captures.has(1), true)
  f.up(400, 400)
  assert.deepEqual(f.selected(), ['alpha.txt', 'folder', 'beta.txt'])
  assert.equal(f.control.rectangle.value, undefined)
  assert.equal(f.captures.size, 0)
  assert.equal(f.click().defaultPrevented, true)
  f.down(15, 15)
  f.up(15, 15)
  assert.equal(f.click().defaultPrevented, false)
})

test('Ctrl and Cmd append to the initial selection without accumulating items as the rectangle shrinks', t => {
  for (const modifier of ['ctrlKey', 'metaKey']) {
    const f = fixture(t, ['beta.txt'])
    f.down(0, 0, { [modifier]: true })
    f.move(200, 60)
    assert.deepEqual(f.selected(), ['beta.txt', 'alpha.txt', 'folder'])
    f.move(95, 55)
    assert.deepEqual(f.selected(), ['beta.txt', 'alpha.txt'])
    f.up(95, 55)
  }
})

test('scrolling updates hit testing in content coordinates while the pointer stays still', t => {
  const f = fixture(t)
  f.down(0, 0)
  f.move(95, 55)
  assert.deepEqual(f.selected(), ['alpha.txt'])
  f.bounds.top -= 60
  f.view.dispatchEvent(event('scroll'))
  assert.deepEqual(f.control.rectangle.value, { left: 0, top: 0, width: 95, height: 115 })
  assert.deepEqual(f.selected(), ['alpha.txt', 'beta.txt'])
  f.up(95, 115)
})

test('Escape restores the original selection and clears dragging even without additive selection', t => {
  const f = fixture(t, ['beta.txt'])
  f.down(0, 0)
  f.move(95, 55)
  const escape = event('keydown', { key: 'Escape' })
  f.view.dispatchEvent(escape)
  assert.equal(escape.defaultPrevented, true)
  assert.deepEqual(f.selected(), ['beta.txt'])
  assert.equal(f.control.rectangle.value, undefined)
  assert.equal(f.captures.size, 0)
  const count = f.updates.length
  f.move(200, 200)
  f.up(200, 200)
  assert.equal(f.updates.length, count)
  assert.equal(f.click().defaultPrevented, true)
})

test('touch, non-primary pointers, right clicks, table headers and disabled mode do not start a marquee', t => {
  const f = fixture(t)
  for (const options of [
    { pointerType: 'touch' }, { pointerType: 'pen' }, { isPrimary: false }, { button: 2 },
    { target: { closest: () => ({ tagName: 'THEAD' }) } },
  ]) {
    f.down(0, 0, options)
    f.move(200, 200)
    f.up(200, 200)
  }
  f.enabled.value = false
  f.down(0, 0)
  f.move(200, 200)
  f.up(200, 200)
  assert.deepEqual(f.updates, [])
  assert.equal(f.control.rectangle.value, undefined)
})

test('draggable entry names and row action controls leave their gestures to entry dragging and actions', t => {
  const f = fixture(t, ['beta.txt'])
  for (const selector of ['[data-entry-draggable="true"]', '.row-actions']) {
    const target = { closest: query => query.split(', ').includes(selector) ? {} : null }
    f.down(15, 15, { target })
    f.move(95, 55)
    f.up(95, 55)
    assert.equal(f.starts(), 0)
    assert.equal(f.click().defaultPrevented, false)
    assert.deepEqual(f.selected(), ['beta.txt'])
  }
  f.down(0, 0)
  f.move(95, 55)
  f.up(95, 55)
  assert.equal(f.starts(), 1)
  assert.deepEqual(f.selected(), ['alpha.txt'])
})

test('a new header, draggable entry, action click or touch tap is not swallowed after a canceled drag releases elsewhere', t => {
  const targets = ['thead', '[data-entry-draggable="true"]', '.row-actions'].map(selector => ({
    target: { closest: query => query.split(', ').includes(selector) ? {} : null },
  }))
  for (const options of [...targets, { pointerType: 'touch' }]) {
    const f = fixture(t)
    f.down(0, 0)
    f.move(95, 55)
    f.view.dispatchEvent(event('keydown', { key: 'Escape' }))
    f.up(400, 400)
    f.down(15, 15, options)
    f.up(15, 15, options)
    assert.equal(f.click().defaultPrevented, false)
  }
})

test('releasing the left button ends selection while another mouse button is still held', t => {
  const f = fixture(t)
  f.down(0, 0)
  f.move(95, 55)
  f.move(200, 200, { buttons: 2 })
  assert.deepEqual(f.selected(), ['alpha.txt'])
  assert.equal(f.control.rectangle.value, undefined)
  assert.equal(f.captures.size, 0)
  const count = f.updates.length
  f.move(200, 200, { buttons: 2 })
  f.up(200, 200)
  assert.equal(f.updates.length, count)
})

test('other pointers cannot change or end an active drag', t => {
  const f = fixture(t)
  f.down(0, 0)
  f.move(95, 55)
  const count = f.updates.length
  f.move(200, 200, { pointerId: 2 })
  f.up(200, 200, { pointerId: 2 })
  f.view.dispatchEvent(event('pointercancel', { pointerId: 2 }))
  assert.equal(f.updates.length, count)
  assert.notEqual(f.control.rectangle.value, undefined)
  f.up(95, 55)
  assert.equal(f.control.rectangle.value, undefined)
})

test('cancel, blur, lost capture, mode change, surface removal and scope disposal clean up the gesture', t => {
  const cancellations = [
    f => f.control.cancel(),
    f => f.view.dispatchEvent(event('pointercancel', { pointerId: 1 })),
    f => f.view.dispatchEvent(event('blur')),
    f => f.element.releasePointerCapture(1),
    f => { f.enabled.value = false },
    f => { f.surface.value = undefined },
    f => f.scope.stop(),
  ]
  for (const cancel of cancellations) {
    const f = fixture(t)
    f.down(0, 0)
    f.move(95, 55)
    cancel(f)
    assert.equal(f.control.rectangle.value, undefined)
    assert.equal(f.captures.size, 0)
    const count = f.updates.length
    f.move(200, 200)
    f.up(200, 200)
    f.view.dispatchEvent(event('scroll'))
    assert.equal(f.updates.length, count)
    assert.equal(f.click(0).defaultPrevented, false)
  }
})
