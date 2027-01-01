import assert from 'node:assert/strict'
import { test } from 'node:test'
import { computed, effectScope, ref, shallowRef, triggerRef, watch } from 'vue'
import { useWorkspaceSelection } from './workspaceSelection.ts'

const items = ['alpha.txt', 'beta.txt', 'almanac'].map(name => ({ path: name, name }))

function fixture(t) {
  const scope = effectScope()
  t.after(() => scope.stop())
  const entries = shallowRef(items)
  const folder = ref('')
  const valid = ref(true)
  const filter = ref('')
  const reverse = ref(false)
  const layout = ref('list')
  const visible = computed(() => {
    const filtered = entries.value.filter(entry => entry.name.includes(filter.value))
    return reverse.value ? filtered.reverse() : filtered
  })
  const selection = scope.run(() => useWorkspaceSelection(() => visible.value, () => folder.value, () => valid.value))
  return { entries, folder, valid, filter, reverse, layout, selection }
}

test('appended pages extend the path index and each refresh replaces it, including equal-length pages', t => {
  const scope = effectScope()
  t.after(() => scope.stop())
  const entries = shallowRef(items.slice(0, 1))
  const complete = ref(false)
  const selection = scope.run(() => useWorkspaceSelection(() => entries.value, () => '', () => true, () => complete.value))
  selection.toggleSelection(items[0].path, true)
  entries.value.push(items[1])
  triggerRef(entries)
  selection.toggleSelection(items[1].path, true)
  assert.deepEqual(selection.selectedEntries.value, items.slice(0, 2))
  entries.value = [items[2], items[1]]
  assert.equal(selection.entryFor(items[0].path), undefined)
  assert.equal(selection.entryFor(items[2].path), items[2])
  assert.deepEqual(selection.selectedEntries.value, [items[1], items[0]])
  const updated = { ...items[0], size: 17 }
  entries.value.push(updated)
  triggerRef(entries)
  complete.value = true
  assert.deepEqual(selection.selectedEntries.value, [items[1], updated])
  selection.selectVisible(true)
  assert.deepEqual(selection.selectedEntries.value, entries.value)
  assert.equal(selection.allSelected.value, true)
})

test('select all selects only current matches and a filter permanently drops hidden items', t => {
  const { filter, selection } = fixture(t)
  selection.toggleSelection('beta.txt', true)
  assert.equal(selection.someSelected.value, true)
  filter.value = 'al'
  assert.equal(selection.selectedCount.value, 0)
  selection.toggleSelection('beta.txt', true)
  assert.equal(selection.isSelected('beta.txt'), false)
  selection.selectVisible(true)
  assert.deepEqual(selection.selectedEntries.value.map(item => item.path), ['alpha.txt', 'almanac'])
  assert.equal(selection.allSelected.value, true)
  filter.value = ''
  assert.equal(selection.someSelected.value, true)
  assert.equal(selection.isSelected('beta.txt'), false)
  selection.selectVisible(false)
  assert.equal(selection.selectedCount.value, 0)
})

test('replacing selection filters hidden and unknown paths without restoring them later', t => {
  const { entries, filter, selection } = fixture(t)
  filter.value = 'al'
  selection.replaceSelection(['alpha.txt', 'beta.txt', 'missing.txt', 'almanac'])
  assert.deepEqual(selection.selectedEntries.value.map(item => item.path), ['alpha.txt', 'almanac'])
  assert.equal(selection.selectedCount.value, 2)
  assert.equal(selection.isSelected('beta.txt'), false)
  assert.equal(selection.isSelected('missing.txt'), false)
  assert.equal(selection.allSelected.value, true)
  assert.equal(selection.someSelected.value, false)
  filter.value = ''
  entries.value = [...items, { path: 'missing.txt', name: 'missing.txt' }]
  assert.equal(selection.selectedCount.value, 2)
  assert.equal(selection.isSelected('beta.txt'), false)
  assert.equal(selection.isSelected('missing.txt'), false)
  assert.equal(selection.allSelected.value, false)
  assert.equal(selection.someSelected.value, true)
})

test('replacing selection deduplicates paths and keeps selected entries in visible order', t => {
  const { selection } = fixture(t)
  selection.replaceSelection(['beta.txt', 'alpha.txt', 'beta.txt', 'alpha.txt'])
  assert.equal(selection.selectedCount.value, 2)
  assert.deepEqual(selection.selectedEntries.value.map(item => item.path), ['alpha.txt', 'beta.txt'])
  assert.equal(selection.allSelected.value, false)
  assert.equal(selection.someSelected.value, true)
})

test('replacing selection accepts an iterable and publishes only the final replacement', t => {
  const { selection } = fixture(t)
  selection.selectVisible(true)
  const updates = []
  t.after(watch(selection.selectedEntries, entries => {
    updates.push(entries.map(item => item.path))
  }, { flush: 'sync' }))
  selection.replaceSelection(new Set(['beta.txt']))
  assert.deepEqual(updates, [['beta.txt']])
  assert.equal(selection.selectedCount.value, 1)
  assert.equal(selection.isSelected('alpha.txt'), false)
  assert.equal(selection.isSelected('beta.txt'), true)
  assert.equal(selection.isSelected('almanac'), false)
})

test('an invalid listing rejects replacement selection and does not restore it when valid again', t => {
  const { valid, selection } = fixture(t)
  selection.replaceSelection(items.map(item => item.path))
  valid.value = false
  selection.replaceSelection(['alpha.txt', 'beta.txt'])
  assert.equal(selection.selectedCount.value, 0)
  assert.deepEqual(selection.selectedEntries.value, [])
  assert.equal(selection.isSelected('alpha.txt'), false)
  assert.equal(selection.allSelected.value, false)
  assert.equal(selection.someSelected.value, false)
  valid.value = true
  assert.equal(selection.selectedCount.value, 0)
})

test('an empty iterable clears replacement selection', t => {
  const { selection } = fixture(t)
  selection.replaceSelection(['alpha.txt', 'beta.txt'])
  selection.replaceSelection(new Set())
  assert.equal(selection.selectedCount.value, 0)
  assert.deepEqual(selection.selectedEntries.value, [])
  assert.equal(selection.isSelected('alpha.txt'), false)
  assert.equal(selection.isSelected('beta.txt'), false)
  assert.equal(selection.allSelected.value, false)
  assert.equal(selection.someSelected.value, false)
})

test('clearing the last selection cancels a pending select-all request', async t => {
  for (const clearLast of [
    ({ selection }) => selection.toggleSelection('alpha.txt', false),
    ({ selection }) => selection.replaceSelection([]),
    ({ entries }) => { entries.value = items.slice(1) },
  ]) {
    const state = fixture(t)
    const { selection } = state
    selection.toggleSelection('alpha.txt', true)
    const load = Promise.withResolvers()
    const selectAll = selection.selectAll(() => load.promise)
    clearLast(state)
    assert.equal(selection.selectedCount.value, 0)
    assert.equal(selection.selectingAll.value, false)
    load.resolve(true)
    assert.equal(await selectAll, false)
    assert.equal(selection.selectedCount.value, 0)
  }
})

test('replacement selection is pruned by filters, refreshed entries and directory changes', t => {
  const { entries, filter, folder, selection } = fixture(t)
  selection.replaceSelection(items.map(item => item.path))
  filter.value = 'al'
  assert.equal(selection.selectedCount.value, 2)
  assert.equal(selection.isSelected('beta.txt'), false)
  filter.value = ''
  assert.equal(selection.selectedCount.value, 2)
  assert.equal(selection.isSelected('beta.txt'), false)
  entries.value = [items[0], items[1], { path: 'new', name: 'new' }]
  assert.deepEqual(selection.selectedEntries.value.map(item => item.path), ['alpha.txt'])
  assert.equal(selection.selectedCount.value, 1)
  assert.equal(selection.isSelected('almanac'), false)
  assert.equal(selection.isSelected('new'), false)
  folder.value = 'another-directory'
  assert.equal(selection.selectedCount.value, 0)
})

test('sorting and layout changes preserve selection; refreshed entries prune only missing paths', t => {
  const { entries, reverse, layout, selection } = fixture(t)
  selection.selectVisible(true)
  reverse.value = true
  layout.value = 'grid'
  layout.value = 'list'
  assert.deepEqual(selection.selectedEntries.value.map(item => item.path), ['almanac', 'beta.txt', 'alpha.txt'])
  assert.equal(selection.allSelected.value, true)
  entries.value = [items[0], items[1], { path: 'new', name: 'new' }]
  assert.equal(selection.selectedCount.value, 2)
  assert.equal(selection.isSelected('almanac'), false)
  assert.equal(selection.isSelected('new'), false)
})

test('a directory change or invalid listing clears all selection, even with the same entries', t => {
  const { folder, valid, selection } = fixture(t)
  selection.selectVisible(true)
  folder.value = 'another-directory'
  assert.equal(selection.selectedCount.value, 0)
  selection.selectVisible(true)
  valid.value = false
  assert.equal(selection.selectedCount.value, 0)
  selection.selectVisible(true)
  assert.equal(selection.selectedCount.value, 0)
  valid.value = true
  assert.equal(selection.selectedCount.value, 0)
})

test('manual deselection or replacement wins while select-all is waiting on a page', async t => {
  for (const edit of [selection => selection.toggleSelection('beta.txt', false), selection => selection.replaceSelection(['alpha.txt'])]) {
    const { selection } = fixture(t)
    selection.replaceSelection(['alpha.txt', 'beta.txt'])
    const load = Promise.withResolvers()
    const task = selection.selectAll(() => load.promise)
    assert.equal(selection.matchesSelection(items.slice(0, 2)), false)
    edit(selection)
    load.resolve(true)
    assert.equal(await task, false)
    assert.equal(selection.selectingAll.value, false)
    assert.deepEqual(selection.selectedEntries.value, [items[0]])
    assert.equal(selection.matchesSelection([items[0]]), true)
  }
})

test('select-all keeps previous selection on load failure and commits only on success', async t => {
  const { selection, folder } = fixture(t)
  selection.selectVisible(false)
  selection.toggleSelection('beta.txt', true)
  assert.equal(await selection.selectAll(async () => false), false)
  assert.deepEqual(selection.selectedEntries.value, [items[1]])
  const task = selection.selectAll(async current => {
    folder.value = 'new'
    assert.equal(current(), false)
    return true
  })
  assert.equal(await task, false)
  assert.equal(selection.selectedCount.value, 0)
  assert.equal(await selection.selectAll(async () => true), true)
  assert.deepEqual(selection.selectedEntries.value, items)
})
