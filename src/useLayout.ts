import { computed, ref } from 'vue'
import type { Layout } from './preferences'

const storageKey = 'file-web-layout'

function readLayout(): Layout | undefined {
  try {
    const value = localStorage.getItem(storageKey)
    if (value === 'list' || value === 'grid') return value
    if (value === 'compact') return 'grid'
  } catch {
    // Storage can be disabled; fall back to the server default.
  }
}

export function useLayout(defaultLayout: () => Layout | undefined) {
  const preference = ref(readLayout())
  const layout = computed(() => preference.value ?? defaultLayout())

  function setLayout(value: Layout) {
    if (value === layout.value) return
    preference.value = value
    try {
      localStorage.setItem(storageKey, value)
    } catch {
      // Keep the in-memory layout when storage is unavailable.
    }
  }

  return { layout, setLayout }
}
