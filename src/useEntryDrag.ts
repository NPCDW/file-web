import { computed, onScopeDispose, shallowRef, watch } from 'vue'
import type { Entry } from './api'

export type EntryTarget = Pick<Entry, 'path' | 'kind'>

function isMovable(entry: Entry): boolean {
  return entry.kind === 'file' || entry.kind === 'directory'
}

function sameEntry(left: Entry, right: Entry): boolean {
  return left.path === right.path && left.kind === right.kind
}

export function isAncestorDirectory(path: string, ancestor: string): boolean {
  return path !== ancestor && (ancestor === '' || path.startsWith(ancestor + '/'))
}

export function canMoveEntries(items: readonly Entry[], target: EntryTarget): boolean {
  return items.length > 0 && target.kind === 'directory' && items.every(item =>
    isMovable(item) && target.path !== item.path
      && !(item.kind === 'directory' && target.path.startsWith(item.path + '/')),
  )
}

export function useEntryDrag(
  entries: () => readonly Entry[], selected: () => readonly Entry[],
  batch: () => boolean, enabled: () => boolean,
  move: (items: Entry[], target: EntryTarget, batch: boolean) => void,
  directory: () => string = () => '',
) {
  const targetPath = shallowRef<string>()
  const currentKinds = computed(() => new Map(entries().map(entry => [entry.path, entry.kind])))
  const selectedKinds = computed(() => new Map(selected().map(entry => [entry.path, entry.kind])))
  const movableSelection = computed(() => selected().every(item => isMovable(item) && isCurrent(item)))
  let gesture: { sources: Entry[]; batch: boolean; directory: string; view: Window } | undefined
  let suppressClick = false

  function isCurrent(entry: Entry): boolean {
    return currentKinds.value.get(entry.path) === entry.kind
  }

  function canDrag(entry: Entry): boolean {
    if (!enabled() || !isMovable(entry) || !isCurrent(entry)) return false
    return !batch() || (selectedKinds.value.get(entry.path) === entry.kind && movableSelection.value)
  }

  function validTarget(entry: EntryTarget): boolean {
    const current = gesture
    if (!current || !enabled() || current.batch !== batch() || current.directory !== directory()) return false
    const kinds = new Map(entries().map(item => [item.path, item.kind]))
    const ancestor = entry.kind === 'directory' && isAncestorDirectory(directory(), entry.path)
    if ((!ancestor && kinds.get(entry.path) !== entry.kind) || !canMoveEntries(current.sources, entry)) return false
    if (!current.sources.every(item => kinds.get(item.path) === item.kind)) return false
    if (!current.batch) return true
    const items = selected()
    return items.length === current.sources.length
      && items.every((item, index) => sameEntry(item, current.sources[index]))
  }

  function cancel() {
    const current = gesture
    gesture = undefined
    targetPath.value = undefined
    if (!current) return
    suppressClick = true
    current.view.removeEventListener('dragend', cancel)
    current.view.removeEventListener('blur', cancel)
    current.view.removeEventListener('keydown', keydown)
  }

  function keydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || !gesture) return
    event.preventDefault()
    cancel()
  }

  function start(event: DragEvent, entry: Entry) {
    cancel()
    const transfer = event.dataTransfer
    const element = event.currentTarget as HTMLElement | null
    const view = element?.ownerDocument.defaultView
    if (!transfer || !view || !canDrag(entry)) {
      event.preventDefault()
      return
    }
    const isBatch = batch()
    const sources = (isBatch ? selected() : [entry]).map(item => ({ ...item }))
    transfer.effectAllowed = 'move'
    transfer.setData('text/plain', 'file-web-entry')
    suppressClick = false
    gesture = { sources, batch: isBatch, directory: directory(), view }
    view.addEventListener('dragend', cancel)
    view.addEventListener('blur', cancel)
    view.addEventListener('keydown', keydown)
  }

  function over(event: DragEvent, entry: EntryTarget) {
    if (!event.dataTransfer || !validTarget(entry)) {
      targetPath.value = undefined
      if (event.dataTransfer) event.dataTransfer.dropEffect = 'none'
      return
    }
    event.preventDefault()
    event.dataTransfer.dropEffect = 'move'
    targetPath.value = entry.path
  }

  function leave(event: DragEvent, entry: EntryTarget) {
    if (targetPath.value !== entry.path) return
    const element = event.currentTarget as HTMLElement | null
    if (event.relatedTarget && element?.contains(event.relatedTarget as Node)) return
    targetPath.value = undefined
  }

  function drop(event: DragEvent, entry: EntryTarget) {
    const current = gesture
    const valid = event.dataTransfer && validTarget(entry)
    if (event.dataTransfer) event.dataTransfer.dropEffect = valid ? 'move' : 'none'
    if (valid) event.preventDefault()
    cancel()
    if (valid && current) move(current.sources, entry, current.batch)
  }

  function click(event: MouseEvent) {
    if (!suppressClick || event.detail <= 0) return
    suppressClick = false
    event.preventDefault()
    event.stopPropagation()
  }

  function resetClick() {
    suppressClick = false
  }

  watch([entries, selected, batch, enabled, directory], cancel, { flush: 'sync', deep: true })
  onScopeDispose(cancel)

  return { targetPath, canDrag, start, over, leave, drop, cancel, click, resetClick }
}
