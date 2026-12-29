import { computed, shallowRef, watch } from 'vue'
import type { Entry } from './api'

export function useWorkspaceSelection(
  visible: () => readonly Entry[], directory: () => string, valid: () => boolean,
  complete: () => boolean = () => true, totalCount: () => number = () => visible().length,
) {
  const paths = shallowRef<ReadonlySet<string>>(new Set())
  const knownEntries = new Map<string, Entry>()
  const availableEntries = computed(() => new Map(visible().map(entry => [entry.path, entry])))
  const selectingAll = shallowRef(false)
  let selectionRevision = 0
  const selectedEntries = computed(() => {
    if (!paths.value.size) return []
    const result = visible().filter(entry => paths.value.has(entry.path))
    const included = new Set(result.map(entry => entry.path))
    for (const path of paths.value) {
      const entry = knownEntries.get(path)
      if (entry && !included.has(path)) result.push(entry)
    }
    return result
  })
  const selectedCount = computed(() => paths.value.size)
  const allSelected = computed(() => complete() && selectedCount.value > 0 && selectedCount.value === totalCount())
  const someSelected = computed(() => selectedCount.value > 0 && !allSelected.value)

  function clearSelection() {
    selectionRevision++
    selectingAll.value = false
    knownEntries.clear()
    if (paths.value.size) paths.value = new Set()
  }

  watch([visible, directory, valid, complete], ([entries, nextDirectory, isValid, isComplete], [, previousDirectory]) => {
    if (nextDirectory !== previousDirectory || !isValid) return clearSelection()
    const current = paths.value
    if (!current.size) return
    for (const entry of entries) if (current.has(entry.path)) knownEntries.set(entry.path, entry)
    if (isComplete) {
      const kept = [...current].filter(path => availableEntries.value.has(path))
      if (!kept.length) return clearSelection()
      if (kept.length !== current.size) {
        for (const path of current) if (!availableEntries.value.has(path)) knownEntries.delete(path)
        paths.value = new Set(kept)
      }
    }
  }, { flush: 'sync' })

  function toggleSelection(path: string, checked: boolean) {
    if (!valid()) return
    const entry = availableEntries.value.get(path)
    if (checked && !entry) return
    const next = new Set(paths.value)
    if (checked && entry) {
      knownEntries.set(path, entry)
      next.add(path)
    } else {
      knownEntries.delete(path)
      next.delete(path)
    }
    if (!next.size) return clearSelection()
    paths.value = next
  }

  function replaceSelection(nextPaths: Iterable<string>) {
    if (!valid()) return
    const next = new Set<string>()
    for (const path of nextPaths) {
      const entry = availableEntries.value.get(path) ?? knownEntries.get(path)
      if (entry) {
        knownEntries.set(path, entry)
        next.add(path)
      }
    }
    if (!next.size) return clearSelection()
    for (const path of knownEntries.keys()) if (!next.has(path)) knownEntries.delete(path)
    paths.value = next
  }

  function selectVisible(checked: boolean) {
    if (!checked) return clearSelection()
    if (valid()) replaceSelection(availableEntries.value.keys())
  }

  async function selectAll(loadAll: (isCurrent: () => boolean) => Promise<boolean>) {
    if (selectingAll.value) return false
    const revision = ++selectionRevision
    const isCurrent = () => revision === selectionRevision
    selectingAll.value = true
    try {
      if (!await loadAll(isCurrent) || !isCurrent()) return false
      selectVisible(true)
      return true
    } finally {
      if (isCurrent()) selectingAll.value = false
    }
  }

  return { selectAll, selectingAll, selectedEntries, selectedCount, allSelected, someSelected, isSelected: (path: string) => paths.value.has(path), toggleSelection, replaceSelection, selectVisible, clearSelection }
}
