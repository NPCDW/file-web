import assert from 'node:assert/strict'
import { test } from 'node:test'
import { listEditorLanguages, resolveEditorLanguage, searchEditorLanguages } from './editorLanguages.ts'

const languages = listEditorLanguages([
  { id: 'json', aliases: ['JSON'], extensions: ['.json'] },
  { id: 'javascript', aliases: ['JavaScript', 'js'], extensions: ['.js', '.mjs'] },
  { id: 'javascript', aliases: ['', 'JS'], filenames: ['Jakefile'] },
  { id: 'yaml', aliases: ['YAML'], extensions: ['.yaml', '.yml'] },
  { id: 'dockerfile', aliases: ['Dockerfile'], filenames: ['Dockerfile', 'Containerfile'] },
  { id: 'cpp', aliases: ['C++'], extensions: ['.cpp'] },
  { id: 'shell', aliases: ['Shell'], extensions: ['.sh', '.bash'] },
  { id: 'plaintext', aliases: ['Plain Text'] },
  { id: 'some-mode' },
])

const find = query => searchEditorLanguages(languages, query).map(item => item.id)

test('auto restores the detected language after manual selection', () => {
  for (const detected of ['json', 'yaml', 'shell', 'plaintext']) {
    assert.equal(resolveEditorLanguage(null, detected), detected)
    assert.equal(resolveEditorLanguage('cpp', detected), 'cpp')
    assert.equal(resolveEditorLanguage(null, detected), detected)
  }
})

test('the language list includes every registered ID exactly once', () => {
  assert.equal(languages.length, 8)
  assert.equal(languages[0].label, '纯文本')
  assert.equal(languages.find(item => item.id === 'javascript').label, 'JavaScript')
  assert.equal(languages.find(item => item.id === 'some-mode').label, 'some-mode')
  assert.deepEqual(find(' \t '), languages.map(item => item.id))
})

test('search matches names, aliases, extensions and filenames regardless of case', () => {
  for (const [query, expected] of [
    ['C++', 'cpp'], ['.YML ', 'yaml'], ['yml', 'yaml'], ['.mjs', 'javascript'], ['Jakefile', 'javascript'],
    ['containerfile', 'dockerfile'], ['bash', 'shell'], ['纯文本', 'plaintext'], ['plain text', 'plaintext'],
  ]) {
    assert.deepEqual(find(query), [expected], query)
  }
  assert.deepEqual(find('no matching language'), [])
})

test('exact aliases rank before longer language names and extension prefixes', () => {
  assert.deepEqual(find('js'), ['javascript', 'json'])
})
