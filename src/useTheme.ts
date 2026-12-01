import { computed, onScopeDispose, ref, watch } from 'vue'

export type ThemePreference = 'system' | 'light' | 'dark'

const storageKey = 'file-web-theme'

function readPreference(): ThemePreference {
  try {
    const value = localStorage.getItem(storageKey)
    if (value === 'light' || value === 'dark') return value
  } catch {
    // Storage can be disabled; the theme still works for this page.
  }
  return 'system'
}

export function useTheme() {
  const preference = ref(readPreference())
  const system = window.matchMedia('(prefers-color-scheme: dark)')
  const systemDark = ref(system.matches)
  const dark = computed(() => preference.value === 'system' ? systemDark.value : preference.value === 'dark')
  const update = (event: MediaQueryListEvent) => { systemDark.value = event.matches }
  system.addEventListener('change', update)
  onScopeDispose(() => system.removeEventListener('change', update))

  watch(dark, value => { document.documentElement.dataset.theme = value ? 'dark' : 'light' }, { immediate: true })
  watch(preference, value => {
    try {
      if (value === 'system') localStorage.removeItem(storageKey)
      else localStorage.setItem(storageKey, value)
    } catch {
      // Keep the in-memory preference when storage is unavailable.
    }
  })
  return { preference, dark }
}
