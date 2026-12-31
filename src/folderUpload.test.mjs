import { test } from 'node:test'
import assert from 'node:assert/strict'
import { uploadFolderContents } from './folderUpload.ts'

const fileAt = webkitRelativePath => ({ name: webkitRelativePath.split('/').at(-1), webkitRelativePath })

function record(overrides = {}) {
  const calls = []
  const progress = []
  const failures = []
  const skipped = []
  const handlers = {
    create: async path => { calls.push(['directory', path]); await overrides.create?.(path) },
    upload: async (path, file) => { calls.push(['file', path]); await overrides.upload?.(path, file) },
    active: overrides.active ?? (() => true),
    progress: current => progress.push(current),
    skipped: path => skipped.push(path),
    failure: (path, error) => failures.push([path, error.message]),
  }
  return { handlers, calls, progress, failures, skipped }
}

test('folder uploads create each parent first and keep the original relative paths', async () => {
  const { handlers, calls, progress, failures } = record()
  const files = ['相册/旅行/深层/ 同名.jpg', '相册/另一处/ 同名.jpg', '相册/说明.txt'].map(fileAt)
  assert.deepEqual(await uploadFolderContents('目标 空格', files, handlers), { created: 4, uploaded: 3 })
  assert.deepEqual(calls, [
    ['directory', '目标 空格/相册'],
    ['directory', '目标 空格/相册/旅行'],
    ['directory', '目标 空格/相册/旅行/深层'],
    ['directory', '目标 空格/相册/另一处'],
    ['file', '目标 空格/相册/旅行/深层/ 同名.jpg'],
    ['file', '目标 空格/相册/另一处/ 同名.jpg'],
    ['file', '目标 空格/相册/说明.txt'],
  ])
  assert.deepEqual(progress.map(item => item.done), [0, 1, 2, 3, 4, 5, 6])
  assert.equal(progress[0].total, 7)
  assert.equal(progress[4].phase, 'file')
  assert.deepEqual(failures, [])
})

test('invalid relative paths and file/directory collisions are rejected before writing', async () => {
  const { handlers, calls } = record()
  const badPaths = [
    ['flat.txt'], ['root/../out.txt'], ['root//file.txt'], ['root/x\\file.txt'], ['root/file\0.txt'],
    ['root/.file-web-tmp-x/file.txt'], [`root/${'文'.repeat(86)}/file.txt`],
    [`${'dir/'.repeat(128)}file.txt`], ['root/item.txt', 'root/item.txt'],
    ['root/part', 'root/part/file.txt'], ['root/item.txt', 'other/file.txt'],
  ]
  for (const paths of badPaths) {
    await assert.rejects(uploadFolderContents('', paths.map(fileAt), handlers), Error, paths[0])
  }
  assert.deepEqual(await uploadFolderContents('', [], handlers), { created: 0, uploaded: 0 })
  assert.deepEqual(calls, [])
})

test('a top-level directory conflict stops the batch without merging', async () => {
  const { handlers, calls, failures, skipped } = record({ create: () => { throw new Error('目标已存在') } })
  const files = ['相册/旅行/封面.jpg', '相册/说明.txt'].map(fileAt)
  assert.deepEqual(await uploadFolderContents('', files, handlers), { created: 0, uploaded: 0 })
  assert.deepEqual(calls, [['directory', '相册']])
  assert.deepEqual(failures, [['相册', '目标已存在']])
  assert.deepEqual(skipped, ['相册/旅行', '相册/旅行/封面.jpg', '相册/说明.txt'])
})

test('a failed subdirectory skips its descendants and unrelated files continue', async () => {
  const { handlers, calls, failures, skipped } = record({
    create: path => { if (path === 'root/blocked') throw new Error('禁止创建') },
    upload: path => { if (path === 'root/open/fail') throw new Error('上传失败') },
  })
  const files = ['root/blocked/child/file', 'root/open/fail', 'root/open/ok'].map(fileAt)
  assert.deepEqual(await uploadFolderContents('', files, handlers), { created: 2, uploaded: 1 })
  assert.deepEqual(calls, [
    ['directory', 'root'], ['directory', 'root/blocked'], ['directory', 'root/open'],
    ['file', 'root/open/fail'], ['file', 'root/open/ok'],
  ])
  assert.deepEqual(skipped, ['root/blocked/child', 'root/blocked/child/file'])
  assert.deepEqual(failures, [
    ['root/blocked', '禁止创建'],
    ['root/open/fail', '上传失败'],
  ])
})

test('the folder queue stops issuing requests when the session changes', async () => {
  let active = true
  const { handlers, calls, failures, skipped } = record({
    active: () => active,
    upload: () => { active = false; throw new Error('会话失效') },
  })
  const files = ['root/one', 'root/two'].map(fileAt)
  assert.deepEqual(await uploadFolderContents('', files, handlers), { created: 1, uploaded: 0 })
  assert.deepEqual(calls, [['directory', 'root'], ['file', 'root/one']])
  assert.deepEqual(skipped, ['root/two'])
  assert.deepEqual(failures, [])
})
