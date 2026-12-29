import assert from 'node:assert/strict'
import { test } from 'node:test'
import { applyEditorChanges } from './editorLineEndings.ts'

test('editing text leaves unchanged mixed line endings intact', () => {
  const source = 'alpha\r\nbeta\ngamma\r\n'
  const model = 'alpha\r\nbeta\r\ngamma\r\n'
  const offset = model.indexOf('gamma')
  const updated = applyEditorChanges(source, model, [{ rangeOffset: offset, rangeLength: 5, text: 'delta' }], '\r\n')
  assert.equal(updated, 'alpha\r\nbeta\ndelta\r\n')
})

test('newlines inserted by the editor use the model separator', () => {
  const source = 'alpha\r\nbeta\ngamma\r\n'
  const model = 'alpha\r\nbeta\r\ngamma\r\n'
  const offset = model.indexOf('beta') + 'beta'.length
  const updated = applyEditorChanges(source, model, [{ rangeOffset: offset, rangeLength: 0, text: '\nnew' }], '\r\n')
  assert.equal(updated, 'alpha\r\nbeta\r\nnew\ngamma\r\n')
})

test('multiple model edits map against one original source snapshot', () => {
  const source = 'first\r\nsecond\nthird\r\n'
  const model = 'first\r\nsecond\r\nthird\r\n'
  const first = model.indexOf('first')
  const third = model.indexOf('third')
  const updated = applyEditorChanges(source, model, [
    { rangeOffset: first, rangeLength: 5, text: 'one' },
    { rangeOffset: third, rangeLength: 5, text: 'three' },
  ], '\r\n')
  assert.equal(updated, 'one\r\nsecond\nthree\r\n')
})
