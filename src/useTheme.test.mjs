import { test } from 'node:test'
import assert from 'node:assert/strict'
import { effectScope, nextTick } from 'vue'
import { useTheme } from './useTheme.ts'

test('the theme follows the system until a browser preference overrides it', async t => {
  const media = new EventTarget()
  media.matches = true
  const setSystemDark = matches => {
    media.matches = matches
    media.dispatchEvent(Object.assign(new Event('change'), { matches }))
  }
  const dataset = {}
  const stored = new Map()
  const storage = {
    getItem: key => stored.get(key) ?? null,
    setItem: (key, value) => stored.set(key, value),
    removeItem: key => stored.delete(key),
  }
  for (const [key, value] of Object.entries({
    window: { matchMedia: query => {
      assert.equal(query, '(prefers-color-scheme: dark)')
      return media
    } },
    document: { documentElement: { dataset } },
    localStorage: storage,
  })) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, key)
    Object.defineProperty(globalThis, key, { configurable: true, value })
    t.after(() => {
      if (previous) Object.defineProperty(globalThis, key, previous)
      else delete globalThis[key]
    })
  }
  const load = () => {
    const scope = effectScope()
    t.after(() => scope.stop())
    return { ...scope.run(useTheme), stop: () => scope.stop() }
  }

  const first = load()
  assert.equal(first.preference.value, 'system')
  assert.equal(first.dark.value, true)
  assert.equal(dataset.theme, 'dark')
  setSystemDark(false)
  await nextTick()
  assert.equal(dataset.theme, 'light')

  first.preference.value = 'dark'
  await nextTick()
  assert.equal(dataset.theme, 'dark')
  first.stop()
  const reloaded = load()
  assert.equal(reloaded.preference.value, 'dark')
  assert.equal(dataset.theme, 'dark')

  reloaded.preference.value = 'light'
  setSystemDark(true)
  await nextTick()
  assert.equal(dataset.theme, 'light')
  reloaded.preference.value = 'system'
  await nextTick()
  assert.equal(dataset.theme, 'dark')
  assert.equal(stored.size, 0)
})
