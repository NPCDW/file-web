import assert from 'node:assert/strict'
import { test } from 'node:test'
import { applyEditorChanges, createEditorText } from './editorLineEndings.ts'

test('Monaco offsets exclude the BOM and count lone CR as a line break', () => {
  const change = { rangeOffset: 1, rangeLength: 1, text: 'X' }
  assert.equal(applyEditorChanges('\uFEFFabc', 'abc', [change], '\n'), '\uFEFFaXc')
  assert.equal(applyEditorChanges('abc\rdef', 'abc\ndef', [{ ...change, rangeOffset: 5 }], '\n'), 'abc\rdXf')
  assert.equal(applyEditorChanges('\uFEFFa\rb\r\nc\nd', 'a\r\nb\r\nc\r\nd', [
    { ...change, rangeOffset: 9 }, { ...change, rangeOffset: 0 },
  ], '\r\n'), '\uFEFFX\rb\r\nc\nX')
})

test('deleting between a lone CR and LF preserves both breaks for the next edit', () => {
  const updated = applyEditorChanges('a\rb\nc', 'a\nb\nc', [{ rangeOffset: 2, rangeLength: 1, text: '' }], '\n')
  assert.equal(updated, 'a\r\n\nc')
  const result = applyEditorChanges(updated, 'a\n\nc', [{ rangeOffset: 3, rangeLength: 1, text: 'd' }], '\n')
  assert.equal(result, 'a\r\n\nd')
})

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

test('simultaneous inserts at one offset follow Monaco application order', () => {
  const edits = ['c', 'b'].map(text => ({ rangeOffset: 1, rangeLength: 0, text }))
  assert.equal(applyEditorChanges('ad', 'ad', edits, '\n'), 'abcd')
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

for (const eol of ['\n', '\r\n']) {
  test('cached offsets survive edits before and after mixed line endings, EOL width ' + eol.length, () => {
    let source = '\uFEFF' + 'foo\r\nbar\nbaz\r'.repeat(1500) + 'tail'
    const normalized = () => source.slice(1).replace(/\r\n?|\n/g, eol)
    const apply = createEditorText(source, normalized().length, eol)
    for (const index of [4000, 4010, 512, 100, 3500, 0, 4400]) {
      const model = normalized()
      const offset = model.split(eol).slice(0, index).join(eol).length + (index ? eol.length : 0)
      const change = { rangeOffset: offset, rangeLength: 2, text: 'a\nb' }
      const expected = applyEditorChanges(source, model, [change], eol)
      source = apply([change])
      assert.equal(source, expected)
      assert.equal(normalized(), model.slice(0, offset) + 'a' + eol + 'b' + model.slice(offset + 2))
    }
  })
}

test('successive edits keep the BOM and preserve two lines across CR and LF boundaries', () => {
  const apply = createEditorText('\uFEFFa\rb\nc', 5, '\n')
  assert.equal(apply([{ rangeOffset: 2, rangeLength: 1, text: '' }]), '\uFEFFa\r\n\nc')
  assert.equal(apply([{ rangeOffset: 3, rangeLength: 1, text: 'd' }]), '\uFEFFa\r\n\nd')
  assert.equal(apply([{ rangeOffset: 0, rangeLength: 4, text: 'z\r\ny' }], '\r\n'), '\uFEFFz\r\ny')
  assert.equal(apply([{ rangeOffset: 3, rangeLength: 1, text: 'x' }]), '\uFEFFz\r\nx')
})
