export type VirtualLayout = 'list' | 'grid'
export type Rect = { left: number; top: number; width: number; height: number }

export const layoutMetrics = {
  list: { height: 60, gap: 0, inset: 0, minWidth: 0, offset: 39 },
  grid: { height: 58, gap: 9, inset: 15, minWidth: 214, offset: 13 },
} satisfies Record<VirtualLayout, Record<string, number>>

export function virtualColumns(layout: VirtualLayout, width: number) {
  const { gap, inset, minWidth } = layoutMetrics[layout]
  return layout === 'list' ? 1 : Math.max(1, Math.floor((width - 2 * inset + gap) / (minWidth + gap)))
}

export function calculateVirtualWindow(
  count: number, layout: VirtualLayout, visibleTop: number, visibleBottom: number, columns: number, overscan = 5,
) {
  const { height, gap } = layoutMetrics[layout]
  return calculateRowWindow(count, visibleTop, visibleBottom, height, gap, columns, overscan)
}

export function calculateRowWindow(
  count: number, visibleTop: number, visibleBottom: number, height: number, gap = 0, columns = 1, overscan = 5,
) {
  const stride = height + gap
  const rows = Math.ceil(count / columns)
  const firstRow = Math.min(rows, Math.max(0, Math.floor(visibleTop / stride) - overscan))
  const lastRow = Math.max(firstRow, Math.min(rows, Math.ceil(Math.max(0, visibleBottom) / stride) + overscan))
  return {
    start: Math.min(count, firstRow * columns),
    end: Math.min(count, lastRow * columns),
    columns,
    topSpacer: Math.max(0, firstRow * stride - gap),
    bottomSpacer: Math.max(0, (rows - lastRow) * stride - gap),
  }
}

export function intersectingIndices(count: number, layout: VirtualLayout, width: number, rect: Rect): number[] {
  if (!rect.width || !rect.height) return []
  const { height, gap, inset, offset } = layoutMetrics[layout]
  const columns = virtualColumns(layout, width)
  const { start, end } = calculateVirtualWindow(count, layout, rect.top - offset, rect.top + rect.height - offset, columns, 0)
  const tileWidth = (width - inset * 2 - gap * (columns - 1)) / columns
  const indices = []
  for (let index = start; index < end; index++) {
    const top = offset + Math.floor(index / columns) * (height + gap)
    const left = inset + (index % columns) * (tileWidth + gap)
    if (top < rect.top + rect.height && top + height > rect.top
      && left < rect.left + rect.width && left + tileWidth > rect.left) indices.push(index)
  }
  return indices
}
