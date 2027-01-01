import { computed, isReactive, onScopeDispose, shallowRef, watch } from 'vue'
import type { Entry } from './api'

export type EntryTarget = Pick<Entry, 'path' | 'kind'>

export interface EntryDragPreview {
  entry: Entry
  count: number
  x: number
  y: number
}

interface Point { x: number; y: number }
interface ResolvedTarget extends EntryTarget { navigation?: boolean }

function sameEntry(left: Entry, right: Entry): boolean {
  return left.path === right.path && left.kind === right.kind
}

export function isAncestorDirectory(path: string, ancestor: string): boolean {
  return path !== ancestor && (ancestor === '' || path.startsWith(ancestor + '/'))
}

export function canMoveEntries(items: readonly Entry[], target: EntryTarget): boolean {
  return items.length > 0 && target.kind === 'directory' && items.every(item =>
    target.path !== item.path && !(item.kind === 'directory' && target.path.startsWith(item.path + '/')),
  )
}

export function useEntryDrag(
  entries: () => readonly Entry[], selected: () => readonly Entry[],
  batch: () => boolean, enabled: () => boolean,
  move: (items: Entry[], target: EntryTarget, batch: boolean) => void,
  directory: () => string = () => '',
  onStart?: () => void,
  entryFor: (path: string) => Entry | undefined = path => entries().find(entry => entry.path === path),
  batchReady: () => boolean = () => true,
) {
  const targetPath = shallowRef<string>()
  const preview = shallowRef<EntryDragPreview>()
  const dragging = computed(() => preview.value !== undefined)
  const selectedKinds = computed(() => new Map(selected().map(entry => [entry.path, entry.kind])))
  const selectionIsCurrent = computed(() => selected().every(isCurrent))
  let gesture: {
    element: HTMLElement; doc: Document; view: Window; pointerId: number;
    origin: Point; pointer: Point; sources: Entry[];
    batch: boolean; directory: string; dragging: boolean;
  } | undefined
  let suppressClick = false
  let stopWatching: (() => void) | undefined

  function isCurrent(entry: Entry): boolean {
    return entryFor(entry.path)?.kind === entry.kind
  }

  function canDrag(entry: Entry): boolean {
    if (!enabled() || !isCurrent(entry)) return false
    return !batch() || (batchReady() && selectedKinds.value.get(entry.path) === entry.kind && selectionIsCurrent.value)
  }

  function sourcesValid(current: NonNullable<typeof gesture>): boolean {
    if (!enabled() || current.batch !== batch() || current.directory !== directory()) return false
    if (!current.sources.every(isCurrent)) return false
    if (!current.batch) return true
    if (!batchReady()) return false
    const items = selected()
    return items.length === current.sources.length
      && items.every((item, index) => sameEntry(item, current.sources[index]))
  }

  function targetAt(doc: Document, x: number, y: number): ResolvedTarget | undefined {
    const hit = doc.elementFromPoint?.(x, y)
    const element = hit?.closest?.('[data-entry-path], [data-drop-path]')
    if (!element) return undefined
    const dropPath = element.getAttribute('data-drop-path')
    if (dropPath !== null) return { path: dropPath, kind: 'directory', navigation: true }
    const entryPath = element.getAttribute('data-entry-path')
    if (entryPath === null) return undefined
    const kind = entryFor(entryPath)?.kind
    return kind ? { path: entryPath, kind } : undefined
  }

  function validTarget(entry: ResolvedTarget): boolean {
    const current = gesture
    if (!current) return false
    if (!sourcesValid(current)) return false
    const validLocation = !entry.navigation || isAncestorDirectory(directory(), entry.path)
    return validLocation && canMoveEntries(current.sources, entry)
  }

  function refreshTarget(current: NonNullable<typeof gesture>): ResolvedTarget | undefined {
    const target = targetAt(current.doc, current.pointer.x, current.pointer.y)
    const valid = target && validTarget(target) ? target : undefined
    targetPath.value = valid?.path
    return valid
  }

  function cancel() {
    stopWatching?.()
    stopWatching = undefined
    const current = gesture
    gesture = undefined
    targetPath.value = undefined
    preview.value = undefined
    if (!current) return
    if (current.dragging) suppressClick = true
    current.view.removeEventListener('pointermove', pointerMove)
    current.view.removeEventListener('pointerup', finish)
    current.view.removeEventListener('pointercancel', pointerCancel)
    current.view.removeEventListener('scroll', scroll, true)
    current.view.removeEventListener('blur', cancel)
    current.view.removeEventListener('keydown', keydown)
    current.element.removeEventListener('lostpointercapture', pointerCancel)
    if (current.element.hasPointerCapture?.(current.pointerId)) {
      current.element.releasePointerCapture(current.pointerId)
    }
  }

  function pointerCancel(event: PointerEvent) {
    if (event.pointerId === gesture?.pointerId) cancel()
  }

  function scroll() {
    if (gesture?.dragging) refreshTarget(gesture)
  }

  function keydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || !gesture) return
    if (gesture.dragging) event.preventDefault()
    cancel()
  }

  function pointerMove(event: PointerEvent) {
    const current = gesture
    if (!current || event.pointerId !== current.pointerId) return
    if (!(event.buttons & 1)) return cancel()
    current.pointer = { x: event.clientX, y: event.clientY }
    if (!current.dragging) {
      if (Math.hypot(event.clientX - current.origin.x, event.clientY - current.origin.y) < 5) return
      if (!sourcesValid(current)) return cancel()
      current.dragging = true
      current.element.setPointerCapture?.(current.pointerId)
      onStart?.()
      if (gesture !== current) return
    }
    event.preventDefault()
    preview.value = {
      entry: current.sources[0], count: current.sources.length,
      x: current.pointer.x, y: current.pointer.y,
    }
    refreshTarget(current)
  }

  function finish(event: PointerEvent) {
    const current = gesture
    if (!current || event.pointerId !== current.pointerId) return
    if (!current.dragging || event.button !== 0) return cancel()
    current.pointer = { x: event.clientX, y: event.clientY }
    const valid = refreshTarget(current)
    const sources = current.sources
    const isBatch = current.batch
    cancel()
    if (valid) move(sources, { path: valid.path, kind: valid.kind }, isBatch)
  }

  function start(event: PointerEvent, entry: Entry) {
    suppressClick = false
    const element = event.currentTarget as HTMLElement | null
    const doc = element?.ownerDocument
    const view = doc?.defaultView
    if (!element || !doc || !view || event.pointerType !== 'mouse' || event.button !== 0 || !event.isPrimary || !canDrag(entry)) return
    cancel()
    suppressClick = false
    const isBatch = batch()
    const sources = (isBatch ? selected() : [entry]).map(item => ({ ...item }))
    const origin = { x: event.clientX, y: event.clientY }
    gesture = {
      element, doc, view, pointerId: event.pointerId,
      origin, pointer: origin, sources, batch: isBatch, directory: directory(), dragging: false,
    }
    view.addEventListener('pointermove', pointerMove)
    view.addEventListener('pointerup', finish)
    view.addEventListener('pointercancel', pointerCancel)
    view.addEventListener('scroll', scroll, true)
    view.addEventListener('blur', cancel)
    view.addEventListener('keydown', keydown)
    element.addEventListener('lostpointercapture', pointerCancel)
    stopWatching = watch([entries, () => entries().length, selected, batch, batchReady, enabled, directory], cancel, {
      flush: 'sync', deep: isReactive(entries()) || isReactive(selected()),
    })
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

  onScopeDispose(cancel)

  return { targetPath, preview, dragging, canDrag, start, cancel, click, resetClick }
}
