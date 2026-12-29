import assert from 'node:assert/strict'
import { test } from 'node:test'
import { readUploadDrop } from './uploadSelection.ts'
import { uploadFolderContents } from './folderUpload.ts'

const fileEntry = (name, content = name) => ({
  name, isFile: true, isDirectory: false,
  file(resolve) { resolve(new File([content], name, { type: 'text/plain', lastModified: 123 })) },
})

function directoryEntry(name, ...batches) {
  return {
    name, isFile: false, isDirectory: true,
    createReader() {
      let index = 0
      return { readEntries(resolve) { resolve(batches[index++] ?? []) } }
    },
  }
}

function transfer(entries, files = []) {
  return {
    items: entries.map(entry => ({ kind: 'file', webkitGetAsEntry: () => entry })),
    files,
  }
}

test('file drops keep all original File objects and ignore non-file drag items', async () => {
  const files = [new File(['one'], 'one.txt'), new File(['two'], 'two.txt')]
  const drop = transfer(files.map(file => fileEntry(file.name)), files)
  drop.items.unshift({ kind: 'string', webkitGetAsEntry() { assert.fail('Do not read non-file items') } })
  const selected = await readUploadDrop(drop, 'file')
  assert.deepEqual(selected, files)
  assert.equal(selected[0], files[0])
})

test('file drops work when entry traversal is unavailable and reject empty drops', async () => {
  const files = [new File(['text'], 'notes.txt')]
  assert.deepEqual(await readUploadDrop({ items: [{ kind: 'file' }], files }, 'file'), files)
  await assert.rejects(readUploadDrop(transfer([]), 'file'), /请拖入要上传的文件/)
})

test('file mode rejects folders and mixed drops before uploading any files', async () => {
  const directory = directoryEntry('资料')
  const file = new File(['text'], 'notes.txt')
  for (const entries of [[directory], [fileEntry(file.name), directory]]) {
    await assert.rejects(readUploadDrop(transfer(entries, [file]), 'file'), /上传文件夹/)
  }
})

test('folder drops read every directory batch and preserve paths, file contents and metadata', async () => {
  const manyFiles = Array.from({ length: 101 }, (_, index) => fileEntry(`file-${index}.txt`))
  const nested = directoryEntry('子目录', manyFiles.slice(0, 100), manyFiles.slice(100))
  const root = directoryEntry('资料 空格', [nested, directoryEntry('空目录')], [fileEntry('说明.txt', '说明内容')])
  const drop = transfer([root])
  const pending = readUploadDrop(drop, 'folder')
  drop.items.length = 0
  drop.files.length = 0
  const files = await pending
  assert.equal(files.length, 102)
  assert.equal(files[0].webkitRelativePath, '资料 空格/子目录/file-0.txt')
  assert.equal(files[100].webkitRelativePath, '资料 空格/子目录/file-100.txt')
  assert.equal(files[101].webkitRelativePath, '资料 空格/说明.txt')
  assert.equal(await files[101].text(), '说明内容')
  assert.equal(files[101].type, 'text/plain')
  assert.equal(files[101].lastModified, 123)
  assert.deepEqual(files.directories, ['资料 空格', '资料 空格/子目录', '资料 空格/空目录'])

  const paths = []
  await uploadFolderContents('上传位置', files, {
    create: async path => { paths.push(path) },
    upload: async path => { paths.push(path) },
    active: () => true,
    progress() {},
    failure(_path, reason) { assert.fail(reason.message) },
  })
  assert.deepEqual(paths.slice(0, 2), ['上传位置/资料 空格', '上传位置/资料 空格/子目录'])
  assert.equal(paths[3], '上传位置/资料 空格/子目录/file-0.txt')
  assert.equal(paths.at(-1), '上传位置/资料 空格/说明.txt')
})

test('folder mode requires one top-level folder and supports a picker fallback when traversal is unavailable', async () => {
  for (const entries of [[fileEntry('notes.txt')], [directoryEntry('one'), directoryEntry('two')], [directoryEntry('one'), fileEntry('notes.txt')]]) {
    await assert.rejects(readUploadDrop(transfer(entries), 'folder'), /每次请拖入一个文件夹/)
  }
  for (const drop of [transfer([]), transfer([null]), { items: [{ kind: 'file' }], files: [] }]) {
    await assert.rejects(readUploadDrop(drop, 'folder'), /点击上传框选择文件夹/)
  }
  const empty = await readUploadDrop(transfer([directoryEntry('空目录')]), 'folder')
  assert.equal(empty.length, 0)
  assert.deepEqual(empty.directories, ['空目录'])
  const created = []
  await uploadFolderContents('', empty, {
    create: async path => { created.push(path) },
    upload: async () => assert.fail('An empty directory has no files to upload'),
    active: () => true,
    progress() {},
    failure(_path, reason) { assert.fail(reason.message) },
  })
  assert.deepEqual(created, ['空目录'])
})

test('folder traversal failures reject the entire selection before any upload can begin', async () => {
  const unreadableFile = { ...fileEntry('拒绝.txt'), file(_resolve, reject) { reject(new Error('无法读取文件')) } }
  const unreadableDirectory = {
    ...directoryEntry('拒绝目录'),
    createReader: () => ({ readEntries(_resolve, reject) { reject(new Error('无法读取目录')) } }),
  }
  for (const [entry, error] of [[unreadableFile, /无法读取文件/], [unreadableDirectory, /无法读取目录/]]) {
    const root = directoryEntry('资料', [fileEntry('正常.txt'), entry])
    await assert.rejects(readUploadDrop(transfer([root]), 'folder'), error)
  }
})
