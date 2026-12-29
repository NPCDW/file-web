import assert from 'node:assert/strict'
import { test } from 'node:test'
import { calculateVirtualWindow, intersectingIndices, layoutMetrics, virtualColumns } from './virtualList.ts'

test('virtual windows stay within a ten-thousand-row range and preserve exact spacer geometry', () => {
  for (const layout of ['list', 'grid']) {
    const columns = layout === 'list' ? 1 : 4
    const count = 100_000
    const bottom = 675_000
    const window = calculateVirtualWindow(count, layout, bottom, bottom + 900, columns)
    const { height, gap } = layoutMetrics[layout]
    const rows = Math.ceil(count / columns)
    assert(window.end > window.start)
    assert(window.end - window.start <= (Math.ceil(900 / (height + gap)) + 11) * columns)
    assert.equal(window.topSpacer + window.start / columns * (height + gap), window.start ? window.topSpacer + (Math.floor(bottom / (height + gap)) - 5) * (height + gap) : 0)
    assert(window.bottomSpacer >= 0)
    assert(window.end <= count)
    assert(rows >= window.end / columns)
  }
})

test('layout column calculation follows the same tile minimum widths used by CSS', () => {
  assert.equal(virtualColumns('list', 1600), 1)
  assert.equal(virtualColumns('grid', 970), 4)
  assert.equal(virtualColumns('grid', 300), 1)
})

test('marquee geometry maps rows and columns, including a final partial row', () => {
  assert.deepEqual(intersectingIndices(10, 'grid', 970, { left: 15, top: 13, width: 325, height: 58 }), [0, 1])
  assert.deepEqual(intersectingIndices(10, 'grid', 970, { left: 15, top: 13, width: 940, height: 58 }), [0, 1, 2, 3])
  assert.deepEqual(intersectingIndices(10, 'grid', 970, { left: 0, top: 13, width: 1, height: 58 }), [])
})

test('windows clamp scrolling beyond the final row', () => {
  assert.deepEqual(calculateVirtualWindow(12, 'list', 1_000_000, 1_000_100, 1), {
    start: 12, end: 12, columns: 1, topSpacer: 720, bottomSpacer: 0,
  })
  assert.deepEqual(calculateVirtualWindow(0, 'grid', 1_000_000, 1_000_100, 5), {
    start: 0, end: 0, columns: 5, topSpacer: 0, bottomSpacer: 0,
  })
})
