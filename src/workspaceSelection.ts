import { computed, shallowRef, watch } from 'vue'
import type { Entry } from './api'

export function useWorkspaceSelection(
  visible: () => readonly Entry[], directory: () => string, valid: () => boolean,
  complete: () => boolean = () => true, totalCount: () => number = () => visible().length,
) {
  const paths = shallowRef<ReadonlySet<string>>(new Set())
  const knownEntries = new Map<string, Entry>()
  const positions = new Map<string, number>()
  function entryFor(path: string) {
    const entries = visible()
    const index = positions.get(path)
    return index === undefined ? undefined : entries[index]
  }
  const selectingAll = shallowRef(false)
  let selectionRevision = 0
  const selectedEntries = computed(() => {
    if (!paths.value.size) return []
    const entries = visible()
    const indices: number[] = []
    const pending: Entry[] = []
    for (const path of paths.value) {
      const index = positions.get(path)
      if (index !== undefined) indices.push(index)
      else {
        const entry = knownEntries.get(path)
        if (entry) pending.push(entry)
      }
    }
    return indices.sort((a, b) => a - b).map(index => entries[index]).concat(pending)
  })
  const selectedCount = computed(() => paths.value.size)
  const selectionReady = computed(() => {
    visible().length // Depend on both replacement and continuation of the snapshot.
    return !selectingAll.value && [...paths.value].every(path => positions.has(path))
  })
  const allSelected = computed(() => complete() && selectedCount.value > 0 && selectedCount.value === totalCount())
  const someSelected = computed(() => selectedCount.value > 0 && !allSelected.value)

  function cancelSelectAll() {
    selectionRevision++
    selectingAll.value = false
  }

  function clearSelection() {
    cancelSelectAll()
    knownEntries.clear()
    if (paths.value.size) paths.value = new Set()
  }

  watch([visible, () => visible().length], ([entries, length], [previous, previousLength = 0]) => {
    const append = previous === entries && previousLength <= length
    if (!append) positions.clear()
    for (let index = append ? previousLength : 0; index < length; index++) {
      const entry = entries[index]
      positions.set(entry.path, index)
      if (paths.value.has(entry.path)) knownEntries.set(entry.path, entry)
    }
  }, { flush: 'sync', immediate: true })

  watch([visible, directory, valid, complete], ([, nextDirectory, isValid, isComplete], [, previousDirectory]) => {
    if (nextDirectory !== previousDirectory || !isValid) return clearSelection()
    const current = paths.value
    if (!current.size) return
    if (isComplete) {
      const kept = [...current].filter(path => positions.has(path))
      if (!kept.length) return clearSelection()
      if (kept.length !== current.size) {
        for (const path of current) if (!positions.has(path)) knownEntries.delete(path)
        paths.value = new Set(kept)
      }
    }
  }, { flush: 'sync' })

  function toggleSelection(path: string, checked: boolean) {
    if (!valid()) return
    const entry = entryFor(path)
    if (checked && !entry) return
    cancelSelectAll()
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
    cancelSelectAll()
    const next = new Set<string>()
    for (const path of nextPaths) {
      const entry = entryFor(path) ?? knownEntries.get(path)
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
    if (valid()) replaceSelection(positions.keys())
  }

  async function selectAll(loadAll: (isCurrent: () => boolean) => Promise<boolean>) {
    if (!valid() || selectingAll.value) return false
    const revision = ++selectionRevision
    const isCurrent = () => revision === selectionRevision
    selectingAll.value = true
    try {
      if (!await loadAll(isCurrent) || !isCurrent() || !valid()) return false
      selectVisible(true)
      return true
    } finally {
      if (isCurrent()) selectingAll.value = false
    }
  }

  function matchesSelection(items: readonly { path: string; kind?: Entry['kind'] }[]) {
    return selectionReady.value && valid() && items.length === paths.value.size && new Set(items.map(item => item.path)).size === items.length && items.every(item => {
      const current = entryFor(item.path)
      return paths.value.has(item.path) && current && (!item.kind || current.kind === item.kind)
    })
  }

  return { matchesSelection, selectionReady, entryFor, selectAll, selectingAll, selectedEntries, selectedCount, allSelected, someSelected, isSelected: (path: string) => paths.value.has(path), toggleSelection, replaceSelection, selectVisible, clearSelection }
}
