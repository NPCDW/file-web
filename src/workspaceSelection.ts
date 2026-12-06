import { computed, shallowRef, watch } from 'vue'
import type { Entry } from './api'

export function useWorkspaceSelection(
  visible: () => readonly Entry[], directory: () => string, valid: () => boolean,
) {
  const paths = shallowRef<ReadonlySet<string>>(new Set())
  const selectedEntries = computed(() => paths.value.size ? visible().filter(entry => paths.value.has(entry.path)) : [])
  const selectedCount = computed(() => paths.value.size)
  const allSelected = computed(() => selectedCount.value > 0 && selectedCount.value === visible().length)
  const someSelected = computed(() => selectedCount.value > 0 && !allSelected.value)

  function clearSelection() {
    if (paths.value.size) paths.value = new Set()
  }

  // Hidden entries are removed, not merely hidden until the filter is cleared.
  watch([visible, directory, valid], ([entries, nextDirectory, isValid], [, previousDirectory]) => {
    if (nextDirectory !== previousDirectory || !isValid) return clearSelection()
    const current = paths.value
    if (!current.size) return
    const kept = entries.filter(entry => current.has(entry.path))
    if (kept.length !== current.size) paths.value = new Set(kept.map(entry => entry.path))
  }, { flush: 'sync' })

  function toggleSelection(path: string, checked: boolean) {
    if (!valid() || (checked && !visible().some(entry => entry.path === path))) return
    const next = new Set(paths.value)
    if (checked) next.add(path)
    else next.delete(path)
    paths.value = next
  }

  function replaceSelection(nextPaths: Iterable<string>) {
    if (!valid()) return
    const visiblePaths = new Set(visible().map(entry => entry.path))
    paths.value = new Set([...nextPaths].filter(path => visiblePaths.has(path)))
  }

  function selectVisible(checked: boolean) {
    if (!checked) return clearSelection()
    if (valid()) paths.value = new Set(visible().map(entry => entry.path))
  }

  return { selectedEntries, selectedCount, allSelected, someSelected, isSelected: (path: string) => paths.value.has(path), toggleSelection, replaceSelection, selectVisible, clearSelection }
}
