import assert from 'node:assert/strict'
import { test } from 'node:test'
import { computed, effectScope, ref, shallowRef } from 'vue'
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

test('sorting and layout changes preserve selection; refreshed entries prune only missing paths', t => {
  const { entries, reverse, layout, selection } = fixture(t)
  selection.selectVisible(true)
  reverse.value = true
  layout.value = 'grid'
  layout.value = 'compact'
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
