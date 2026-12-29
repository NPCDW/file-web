import { test } from 'node:test'
import assert from 'node:assert/strict'
import { ref } from 'vue'
import { useLayout } from './useLayout.ts'

const storageKey = 'file-web-layout'

function mockStorage(t, storage) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: storage })
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else delete globalThis.localStorage
  })
}

test('the browser follows the server default until the user switches layouts', t => {
  const stored = new Map()
  mockStorage(t, {
    getItem: key => stored.get(key) ?? null,
    setItem: (key, value) => stored.set(key, value),
  })
  const defaultLayout = ref()
  const load = () => useLayout(() => defaultLayout.value)
  const first = load()

  assert.equal(first.layout.value, undefined)
  defaultLayout.value = 'grid'
  assert.equal(first.layout.value, 'grid')
  first.setLayout('grid')
  assert.equal(stored.size, 0)
  defaultLayout.value = 'list'
  assert.equal(first.layout.value, 'list')
  assert.equal(stored.size, 0)

  first.setLayout('grid')
  assert.equal(first.layout.value, 'grid')
  assert.equal(stored.get(storageKey), 'grid')
  assert.equal(defaultLayout.value, 'list')
  assert.equal(load().layout.value, 'grid')

  defaultLayout.value = 'grid'
  assert.equal(first.layout.value, 'grid')
  assert.equal(load().layout.value, 'grid')
})

test('a saved compact layout migrates to the grid layout', t => {
  const stored = new Map([[storageKey, 'compact']])
  mockStorage(t, {
    getItem: key => stored.get(key) ?? null,
    setItem: (key, value) => stored.set(key, value),
  })
  const selection = useLayout(() => 'list')
  assert.equal(selection.layout.value, 'grid')
})

test('an invalid saved layout falls back to the server default', t => {
  mockStorage(t, { getItem: () => 'invalid' })
  assert.equal(useLayout(() => 'list').layout.value, 'list')
})

test('storage errors do not prevent switching layouts for the current page', t => {
  const unavailable = () => { throw new Error('Storage unavailable') }
  mockStorage(t, { getItem: unavailable, setItem: unavailable })
  const { layout, setLayout } = useLayout(() => 'grid')
  assert.equal(layout.value, 'grid')
  setLayout('list')
  assert.equal(layout.value, 'list')
})
