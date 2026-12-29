import { computed, nextTick, onBeforeUnmount, onMounted, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'
import { calculateVirtualWindow, intersectingIndices, layoutMetrics, virtualColumns } from './virtualList.ts'
import type { Rect, VirtualLayout } from './virtualList.ts'

export function useVirtualList<T extends { path: string }>(
  surface: Ref<HTMLElement | undefined>, items: () => readonly T[], layout: () => VirtualLayout,
  loadMore: () => Promise<boolean>,
) {
  const virtualWindow = shallowRef(calculateVirtualWindow(0, 'list', 0, 0, 1))
  let frame = 0

  function measure() {
    const element = surface.value
    if (!element) return
    const currentLayout = layout()
    const bounds = element.getBoundingClientRect()
    const { offset } = layoutMetrics[currentLayout]
    const top = -bounds.top - offset
    const columns = virtualColumns(currentLayout, element.clientWidth)
    const next = calculateVirtualWindow(items().length, currentLayout, top, top + window.innerHeight, columns)
    const previous = virtualWindow.value
    if (next.start !== previous.start || next.end !== previous.end || next.columns !== previous.columns
      || next.topSpacer !== previous.topSpacer || next.bottomSpacer !== previous.bottomSpacer) {
      const focused = document.activeElement?.closest<HTMLElement>('[data-entry-index]')
      const index = Number(focused?.dataset.entryIndex)
      if (focused && element.contains(focused) && (index < next.start || index >= next.end)) element.focus({ preventScroll: true })
      virtualWindow.value = next
      if (focused && !focused.isConnected) {
        nextTick(() => {
          if (!surface.value) return
          const replacement = surface.value.querySelector<HTMLElement>('[data-entry-index="' + Math.min(index, items().length - 1) + '"] .entry-name')
          ;(replacement ?? surface.value).focus({ preventScroll: true })
        })
      }
    }
  }

  function scheduleMeasure() {
    if (frame) return
    frame = requestAnimationFrame(() => {
      frame = 0
      measure()
    })
  }

  function pathsInRect(rect: Rect) {
    const element = surface.value
    if (!element) return []
    const entries = items()
    return intersectingIndices(entries.length, layout(), element.clientWidth, rect).map(index => entries[index].path)
  }

  async function focusIndex(index: number, action: boolean) {
    const element = surface.value
    const entry = items()[index]
    if (!element || !entry) return
    const currentLayout = layout()
    const { offset, height, gap } = layoutMetrics[currentLayout]
    const columns = virtualColumns(currentLayout, element.clientWidth)
    const top = element.getBoundingClientRect().top + offset + Math.floor(index / columns) * (height + gap)
    if (top < 0 || top + height > window.innerHeight) {
      window.scrollBy({ top: top < 0 ? top : top + height - window.innerHeight, behavior: 'instant' })
    }
    measure()
    await nextTick()
    if (surface.value !== element || items()[index]?.path !== entry.path) return
    const row = element.querySelector<HTMLElement>('[data-entry-index="' + index + '"]')
    const button = action ? row?.querySelector<HTMLElement>('.row-actions > button') : undefined
    const focusTarget = button ?? row?.querySelector<HTMLElement>('.entry-name')
    focusTarget?.focus({ preventScroll: true })
  }

  async function onKeydown(event: KeyboardEvent) {
    const target = event.target as HTMLElement
    const row = target.closest<HTMLElement>('[data-entry-index]')
    const current = Number(row?.dataset.entryIndex)
    const { start, end, columns } = virtualWindow.value
    const count = items().length
    if (event.altKey || event.metaKey || event.ctrlKey || event.defaultPrevented || !count) return
    let index: number
    let action = false
    if (event.key === 'Tab' && row && (target.matches('.entry-name') || target.matches('.row-actions > button'))) {
      const hasMenu = Boolean(row.querySelector('.row-actions > button'))
      if (event.shiftKey && current === start && start > 0 && target.matches('.entry-name')) {
        index = current - 1
        action = hasMenu
      } else if (!event.shiftKey && current === end - 1 && end < count && (!hasMenu || target.matches('.row-actions > button'))) {
        index = current + 1
      } else return
    } else if (target === surface.value && event.key === 'Tab' && !event.shiftKey) {
      index = start
    } else if (target === surface.value || target.matches('.entry-name')) {
      if (event.key === 'ArrowDown') index = row ? current + columns : start
      else if (event.key === 'ArrowUp') index = row ? current - columns : start
      else if (event.key === 'ArrowRight' && columns > 1) index = row ? current + 1 : start
      else if (event.key === 'ArrowLeft' && columns > 1) index = row ? current - 1 : start
      else if (event.key === 'Home') index = 0
      else if (event.key === 'End') index = count - 1
      else return
    } else return
    event.preventDefault()
    if (index >= count) {
      await loadMore()
      if (!target.isConnected || document.activeElement !== target) return
    }
    await focusIndex(Math.max(0, Math.min(index, items().length - 1)), action)
  }

  watch([surface, layout, () => items().length, () => items().map(item => item.path).join('\0')], measure, { flush: 'post' })
  watch(surface, (element, _, onCleanup) => {
    if (!element) return
    const observer = new ResizeObserver(scheduleMeasure)
    observer.observe(element)
    onCleanup(() => observer.disconnect())
  }, { flush: 'post' })
  onMounted(() => {
    window.addEventListener('scroll', scheduleMeasure, { passive: true })
    window.addEventListener('resize', scheduleMeasure, { passive: true })
    measure()
  })
  onBeforeUnmount(() => {
    cancelAnimationFrame(frame)
    window.removeEventListener('scroll', scheduleMeasure)
    window.removeEventListener('resize', scheduleMeasure)
  })

  const styles = computed(() => {
    const { offset, height, gap, inset } = layoutMetrics[layout()]
    return {
      '--virtual-columns': virtualWindow.value.columns,
      '--virtual-height': height + 'px',
      '--virtual-offset': offset + 'px',
      '--virtual-gap': gap + 'px',
      '--virtual-inset': inset + 'px',
    }
  })
  return {
    entries: computed(() => items().slice(virtualWindow.value.start, virtualWindow.value.end)),
    topSpacer: computed(() => virtualWindow.value.topSpacer),
    bottomSpacer: computed(() => virtualWindow.value.bottomSpacer),
    start: computed(() => virtualWindow.value.start),
    styles, pathsInRect, onKeydown,
  }
}
