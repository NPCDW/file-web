import { onScopeDispose, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'

interface Point { x: number; y: number }
interface Rect { left: number; top: number; width: number; height: number }
interface SelectionItem { path: string; rect: Rect }

export function selectionRect(start: Point, end: Point): Rect {
  return {
    left: Math.min(start.x, end.x), top: Math.min(start.y, end.y),
    width: Math.abs(end.x - start.x), height: Math.abs(end.y - start.y),
  }
}

export function intersectingPaths(rect: Rect, items: readonly SelectionItem[], previous: readonly string[] = []): string[] {
  const paths = new Set(previous)
  for (const item of items) {
    if (rect.left < item.rect.left + item.rect.width && rect.left + rect.width > item.rect.left
      && rect.top < item.rect.top + item.rect.height && rect.top + rect.height > item.rect.top) paths.add(item.path)
  }
  return [...paths]
}

export function useMarqueeSelection(
  surface: Ref<HTMLElement | undefined>, enabled: () => boolean,
  selected: () => readonly string[], replaceSelection: (paths: Iterable<string>) => void, onStart: () => void,
  pathsInRect?: (rect: Rect) => readonly string[],
) {
  const rectangle = shallowRef<Rect>()
  let gesture: {
    element: HTMLElement; view: Window; pointerId: number; start: Point; origin: Point; current: Point;
    previous: readonly string[]; initial: readonly string[]; dragging: boolean;
    bounds?: DOMRect; items?: SelectionItem[];
  } | undefined
  let suppressClick = false

  function point(element: HTMLElement, client: Point): Point {
    const bounds = element.getBoundingClientRect()
    return {
      x: Math.max(0, Math.min(bounds.width, client.x - bounds.left)),
      y: Math.max(0, Math.min(bounds.height, client.y - bounds.top)),
    }
  }

  function update(event?: Event) {
    const current = gesture
    if (!current?.dragging) return
    const rect = selectionRect(current.start, point(current.element, current.current))
    rectangle.value = rect
    if (pathsInRect) {
      replaceSelection(new Set([...current.previous, ...pathsInRect(rect)]))
      return
    }
    if (!current.items || event?.type === 'scroll' || event?.type === 'resize') {
      current.bounds = current.element.getBoundingClientRect()
      current.items = Array.from(current.element.querySelectorAll<HTMLElement>('[data-entry-path]'), element => {
        const item = element.getBoundingClientRect()
        return {
          path: element.dataset.entryPath!,
          rect: {
            left: item.left - current.bounds!.left,
            top: item.top - current.bounds!.top,
            width: item.width,
            height: item.height,
          },
        }
      })
    }
    replaceSelection(intersectingPaths(rect, current.items, current.previous))
  }

  function move(event: PointerEvent) {
    const current = gesture
    if (!current || event.pointerId !== current.pointerId) return
    if (!(event.buttons & 1)) return cancel()
    current.current = { x: event.clientX, y: event.clientY }
    if (!current.dragging) {
      if (Math.hypot(event.clientX - current.origin.x, event.clientY - current.origin.y) < 5) return
      current.dragging = true
      current.element.setPointerCapture(current.pointerId)
      onStart()
    }
    event.preventDefault()
    update()
  }

  function cancel() {
    const current = gesture
    gesture = undefined
    rectangle.value = undefined
    if (!current) return
    current.view.removeEventListener('pointermove', move)
    current.view.removeEventListener('pointerup', finish)
    current.view.removeEventListener('pointercancel', pointerCancel)
    current.view.removeEventListener('scroll', update, true)
    current.view.removeEventListener('resize', update)
    current.view.removeEventListener('blur', cancel)
    current.view.removeEventListener('keydown', keydown)
    current.element.removeEventListener('lostpointercapture', pointerCancel)
    if (current.dragging) suppressClick = true
    if (current.element.hasPointerCapture(current.pointerId)) current.element.releasePointerCapture(current.pointerId)
  }

  function finish(event: PointerEvent) {
    if (!gesture || event.pointerId !== gesture.pointerId) return
    if (gesture.dragging) {
      gesture.current = { x: event.clientX, y: event.clientY }
      update()
    }
    cancel()
  }

  function pointerCancel(event: PointerEvent) {
    if (event.pointerId === gesture?.pointerId) cancel()
  }

  function keydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || !gesture) return
    event.preventDefault()
    const initial = gesture.initial
    cancel()
    replaceSelection(initial)
  }

  function start(event: PointerEvent) {
    suppressClick = false
    const element = surface.value
    const view = element?.ownerDocument.defaultView
    if (!element || !view || !enabled() || event.pointerType !== 'mouse' || event.button !== 0 || !event.isPrimary) return
    const selector = 'thead, .row-actions, [data-entry-draggable="true"], [data-entry-drag-pending="true"]'
    const target = event.target as Element | null
    if (target?.closest(selector)) return
    const path = event.composedPath?.()
    if (path?.some(node => typeof (node as Element).matches === 'function' && (node as Element).matches(selector))) return
    cancel()
    suppressClick = false
    const origin = { x: event.clientX, y: event.clientY }
    const initial = [...selected()]
    gesture = {
      element, view, pointerId: event.pointerId, start: point(element, origin), origin, current: origin,
      previous: event.ctrlKey || event.metaKey ? initial : [], initial, dragging: false,
    }
    view.addEventListener('pointermove', move)
    view.addEventListener('pointerup', finish)
    view.addEventListener('pointercancel', pointerCancel)
    view.addEventListener('scroll', update, true)
    view.addEventListener('resize', update)
    view.addEventListener('blur', cancel)
    view.addEventListener('keydown', keydown)
    element.addEventListener('lostpointercapture', pointerCancel)
  }

  function click(event: MouseEvent) {
    if (!suppressClick || event.detail === 0) return
    suppressClick = false
    event.preventDefault()
    event.stopPropagation()
  }

  watch([surface, enabled], cancel, { flush: 'sync' })
  onScopeDispose(cancel)

  return { rectangle, start, click, cancel }
}
