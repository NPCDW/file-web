import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { once } from 'node:events'
import { createServer } from 'node:net'
import { mkdtemp, mkdir, copyFile, chmod, writeFile, readFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { brotliDecompressSync } from 'node:zlib'
import chromium from '@sparticuz/chromium'
import { chromium as playwright } from 'playwright-core'

const workspace = process.cwd()
const binary = join(workspace, 'src-api/target/debug/file-web')
const build = spawnSync('cargo', ['build', '--locked', '--manifest-path', 'src-api/Cargo.toml'], {
  cwd: workspace,
  encoding: 'utf8',
})
assert.equal(build.status, 0, build.stderr)

const temporary = await mkdtemp(join(tmpdir(), 'file-web-browser-'))
const binaryDirectory = join(temporary, 'bin')
const dataDirectory = join(temporary, 'data')
await mkdir(binaryDirectory)
await mkdir(dataDirectory)
await copyFile(binary, join(binaryDirectory, 'file-web'))
await chmod(join(binaryDirectory, 'file-web'), 0o755)
await mkdir(join(dataDirectory, 'picker'))
await mkdir(join(dataDirectory, 'drag-work'))
await mkdir(join(dataDirectory, 'slow-folder', 'child'), { recursive: true })
for (let index = 0; index < 2000; index++) {
  await mkdir(join(dataDirectory, 'picker', 'sub-' + String(index).padStart(4, '0')))
}
for (let index = 0; index < 203; index++) {
  const filename = 'bulk-' + String(index).padStart(3, '0') + '.txt'
  await writeFile(join(dataDirectory, filename), 'item ' + index)
}
await writeFile(join(dataDirectory, 'format.json'), '{"alpha":1,"nested":{"ready":true}}')
await writeFile(join(dataDirectory, 'format.js'), 'const result={alpha:1,nested:{ready:true}}')
await writeFile(join(dataDirectory, 'format.ts'), 'const result: { alpha: number }={alpha:1}')
await writeFile(join(dataDirectory, 'format.css'), '.card{color:red;background:white}')
await writeFile(join(dataDirectory, 'format.html'), '<main><h1>Hello</h1><p>World</p></main>')
await writeFile(join(dataDirectory, 'format.py'), 'value={"alpha":1,"nested":{"ready":True}}')
await writeFile(join(dataDirectory, 'format.rs'), 'fn main(){let value=1;}')
const mixedText = '\ufefffirst\r\nsecond\nthird\rfinal'
await writeFile(join(dataDirectory, 'format.unknown'), mixedText)

const portServer = createServer()
portServer.listen(0, '127.0.0.1')
await once(portServer, 'listening')
const port = portServer.address().port
await new Promise((resolveClose, reject) => portServer.close(error => error ? reject(error) : resolveClose()))
const token = 'browser-test-token-7f3d3b9a1c4e6f8b'
const server = spawn(join(binaryDirectory, 'file-web'), [], {
  cwd: workspace,
  env: {
    ...process.env,
    FILE_WEB_ROOT: dataDirectory,
    FILE_WEB_UI: resolve(workspace, 'dist'),
    FILE_WEB_BIND: '127.0.0.1:' + port,
    FILE_WEB_TOKEN: token,
    FILE_WEB_SECURE_COOKIE: 'false',
    FILE_WEB_UPLOAD_LIMIT: '1048576',
  },
  stdio: ['ignore', 'pipe', 'pipe'],
})
let serverOutput = ''
server.stderr.on('data', chunk => { serverOutput += chunk.toString() })
server.stdout.on('data', chunk => { serverOutput += chunk.toString() })
const base = 'http://127.0.0.1:' + port
let ready = false
for (let attempt = 0; attempt < 100; attempt++) {
  try {
    await fetch(base + '/api/session')
    ready = true
    break
  } catch {
    await new Promise(resolveWait => setTimeout(resolveWait, 100))
  }
}
let browser
try {
  assert.equal(ready, true, serverOutput)
  const runtime = join(temporary, 'chromium-runtime')
  await mkdir(runtime)
  const runtimeArchive = new URL('../../bin/al2023.tar.br', import.meta.resolve('@sparticuz/chromium'))
  const libraries = spawnSync('tar', ['-xf', '-', '-C', runtime], {
    input: brotliDecompressSync(await readFile(runtimeArchive)),
    encoding: 'utf8',
  })
  assert.equal(libraries.status, 0, libraries.stderr)
  browser = await playwright.launch({
    executablePath: await chromium.executablePath(),
    args: chromium.args.filter(flag => !['--disable-web-security', '--allow-running-insecure-content'].includes(flag)),
    env: { ...process.env, LD_LIBRARY_PATH: [join(runtime, 'lib'), process.env.LD_LIBRARY_PATH].filter(Boolean).join(':') },
    headless: true,
  })
  const page = await browser.newPage({ acceptDownloads: true, viewport: { width: 1440, height: 1000 } })
  page.setDefaultTimeout(10_000)
  await page.addInitScript(() => { globalThis.MonacoEnvironment = { globalAPI: true } })
  let disposingEditor = false
  const pageErrors = []
  const workerErrors = []
  const textWrites = []
  page.on('console', message => {
    if (message.type() === 'error' && /unknown service|worker/i.test(message.text())) workerErrors.push(message.text())
  })
  page.on('request', request => {
    if (request.method() === 'PUT' && new URL(request.url()).pathname === '/api/text') textWrites.push(request.url())
  })
  page.on('pageerror', error => pageErrors.push({ message: error.stack ?? error.message, disposingEditor }))
  async function closeEditor() {
    disposingEditor = true
    await page.getByRole('button', { name: '关闭对话框' }).click()
    const discard = page.getByRole('button', { name: '放弃更改' })
    if (await discard.count()) await discard.click()
    await page.waitForTimeout(200)
    disposingEditor = false
  }
  async function openEditor(extension, language) {
    await page.getByRole('searchbox', { name: '搜索当前目录' }).fill('format.' + extension)
    await page.locator('[data-entry-path="format.' + extension + '"] .entry-name').click()
    await page.locator('.monaco-editor').waitFor()
    await page.waitForFunction(expected => globalThis.monaco?.editor.getModels()[0]?.getLanguageId() === expected, language)
  }
  async function selectLanguage(label) {
    await page.locator('.language-trigger').click()
    await page.getByRole('combobox', { name: '搜索语言' }).fill(label)
    await page.getByRole('option', { name: label, exact: true }).click()
  }
  async function formatFromContextMenu() {
    await page.waitForFunction(() => globalThis.monaco?.editor.getEditors()[0]?.getAction('editor.action.formatDocument')?.isSupported())
    const previous = await page.evaluate(() => globalThis.monaco.editor.getModels()[0].getValue())
    await page.locator('.monaco-editor .view-lines').click({ button: 'right', position: { x: 80, y: 12 } })
    const format = page.getByRole('menuitem', { name: 'Format Document' })
    await format.waitFor()
    // Monaco installs its menu mouseup handlers after a 100 ms opening guard.
    await page.waitForTimeout(140)
    await format.click()
    await page.waitForFunction(before => globalThis.monaco.editor.getModels()[0].getValue() !== before, previous)
  }
  await page.goto(base)
  await page.locator('#access-token').fill(token)
  await page.getByRole('button', { name: '登录', exact: true }).click()
  await page.locator('.file-panel').waitFor()

  await page.getByRole('button', { name: '设置', exact: true }).click()
  await page.locator('#startup-root').waitFor()
  for (const field of ['root', 'webRoot', 'bind']) {
    assert.notEqual(await page.locator('#startup-' + field).getAttribute('readonly'), null)
  }
  assert.equal(await page.getByRole('button', { name: '保存启动参数', exact: true }).isDisabled(), true)
  const settingsResponse = await page.evaluate(async () => {
    const responses = []
    for (const patch of [{ root: null }, { bind: '0.0.0.0:8080', preferences: { layout: 'list' } }]) {
      const response = await fetch('/api/settings', {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json', 'X-File-Web': '1' },
        body: JSON.stringify(patch),
      })
      responses.push(response.status)
    }
    return responses
  })
  assert.deepEqual(settingsResponse, [400, 400])
  console.log('settings: three readonly fields, explicit null and mixed PATCH rejected')
  await page.getByRole('navigation', { name: '工作区导航' }).getByRole('button', { name: '我的文件', exact: true }).click()
  await page.locator('.file-panel').waitFor()

  const continuationReached = Promise.withResolvers()
  const releaseContinuation = Promise.withResolvers()
  await page.route('**/api/list**', async route => {
    if (new URL(route.request().url()).searchParams.has('cursor')) {
      continuationReached.resolve()
      await releaseContinuation.promise
    }
    await route.continue()
  })
  await page.getByRole('searchbox', { name: '搜索当前目录' }).fill('bulk-')
  await page.locator('[data-entry-path="bulk-000.txt"]').waitFor()
  await page.locator('[data-entry-path="bulk-000.txt"]').click({ modifiers: ['Control'] })
  await page.locator('[data-entry-path="bulk-001.txt"]').click({ modifiers: ['Control'] })
  await page.getByRole('button', { name: /全选当前结果/ }).click()
  await continuationReached.promise
  await page.locator('[data-entry-path="bulk-000.txt"]').click()
  releaseContinuation.resolve()
  await page.getByRole('button', { name: /全选当前结果/ }).waitFor()
  await page.locator('.selection-count').filter({ hasText: '已选 1 项' }).waitFor()
  await page.locator('.list-sort button').locator('svg').click()
  await page.locator('.list-sort button').click({ position: { x: 2, y: 2 } })
  await page.locator('[data-entry-path="bulk-001.txt"] [aria-pressed="true"]').waitFor()
  await page.getByRole('button', { name: '删除', exact: true }).click()
  await page.locator('dialog .batch-entries').waitFor()
  assert.match(await page.locator('dialog .batch-entries').innerText(), /bulk-001\.txt/)
  assert.doesNotMatch(await page.locator('dialog .batch-entries').innerText(), /bulk-000\.txt/)
  await page.getByRole('button', { name: '取消', exact: true }).click()
  await page.unroute('**/api/list**')
  console.log('selection: delayed 203-item continuation preserves manual deselection and delete list')

  await page.getByRole('button', { name: '复制', exact: true }).click()
  const slowRequestReached = Promise.withResolvers()
  const releaseSlowRequest = Promise.withResolvers()
  let delaySlowRequest = true
  await page.route('**/api/list**', async route => {
    const url = new URL(route.request().url())
    if (delaySlowRequest && url.searchParams.get('path') === 'slow-folder') {
      delaySlowRequest = false
      slowRequestReached.resolve()
      await releaseSlowRequest.promise
    }
    await route.continue().catch(() => {})
  })
  await page.getByRole('button', { name: '展开 /slow-folder', exact: true }).click()
  await slowRequestReached.promise
  await page.getByRole('button', { name: '取消', exact: true }).click()
  releaseSlowRequest.resolve()
  await page.getByRole('button', { name: '复制', exact: true }).click()
  await page.getByRole('button', { name: '展开 /slow-folder', exact: true }).click()
  await page.locator('.directory-picker .directory-name[title="/slow-folder/child"]').waitFor()
  await page.unroute('**/api/list**')
  console.log('directory picker: closing a delayed tree request aborts it and a fresh dialog reads correct results')

  await page.getByRole('button', { name: '展开 /picker', exact: true }).click()
  await page.locator('.directory-picker').getByText('sub-0000', { exact: true }).waitFor()
  assert.ok(await page.locator('.directory-picker > li').count() <= 20)
  for (let pageIndex = 0; pageIndex < 19; pageIndex++) {
    const height = await page.locator('.directory-picker').evaluate(element => {
      element.scrollTop = element.scrollHeight
      return element.scrollHeight
    })
    const more = page.locator('.directory-picker').getByRole('button', { name: '加载更多', exact: true })
    await more.click()
    await page.waitForFunction(previous => document.querySelector('.directory-picker').scrollHeight > previous, height)
  }
  await page.locator('.directory-picker').evaluate(element => { element.scrollTop = element.scrollHeight })
  const lastDirectory = page.locator('.directory-name[title="/picker/sub-1999"]')
  await lastDirectory.waitFor()
  await lastDirectory.click()
  assert.equal(await page.locator('#transfer-directory').inputValue(), '/picker/sub-1999')
  await page.getByRole('button', { name: '取消', exact: true }).click()
  await page.locator('.page-intro h1').click()
  console.log('directory picker: selected the last of 2,000 entries with viewport-bounded rendering')

  await openEditor('unknown', 'plaintext')
  await closeEditor()
  for (const [extension, language] of [['json', 'json'], ['ts', 'typescript']]) {
    await openEditor(extension, language)
    await formatFromContextMenu()
    await closeEditor()
  }
  await page.reload()
  await page.locator('.file-panel').waitFor()
  await openEditor('json', 'json')
  await formatFromContextMenu()
  await closeEditor()
  for (const [extension, language] of [['js', 'javascript'], ['ts', 'typescript'], ['css', 'css'], ['html', 'html']]) {
    await openEditor(extension, language)
    await formatFromContextMenu()
    await closeEditor()
  }
  for (const [extension, language] of [['py', 'python'], ['rs', 'rust']]) {
    await openEditor(extension, language)
    await closeEditor()
  }
  await openEditor('unknown', 'plaintext')
  const originalModel = await page.evaluate(() => globalThis.monaco.editor.getModels()[0].getValue(undefined, true))
  assert.equal(originalModel.charCodeAt(0), 0xfeff)
  await selectLanguage('Python')
  await page.waitForFunction(() => globalThis.monaco.editor.getModels()[0].getLanguageId() === 'python')
  await selectLanguage('TypeScript')
  await selectLanguage('CSS')
  await selectLanguage('纯文本')
  await page.waitForFunction(() => globalThis.monaco.editor.getModels()[0].getLanguageId() === 'plaintext')
  assert.equal(await page.evaluate(() => globalThis.monaco.editor.getModels()[0].getValue(undefined, true)), originalModel)
  assert.equal(await page.getByRole('button', { name: '保存更改', exact: true }).isDisabled(), true)
  await closeEditor()
  assert.deepEqual(textWrites, [])
  assert.equal(await readFile(join(dataDirectory, 'format.unknown'), 'utf8'), mixedText)
  assert.deepEqual(workerErrors, [])
  assert.ok(pageErrors.every(error => !/unknown service/i.test(error.message)), JSON.stringify(pageErrors))
  console.log('editor: plaintext-first then JSON/TS, JSON-first, formatting by contextual menu, rapid mode switching, original BOM and mixed endings preserved')

  await page.getByRole('searchbox', { name: '搜索当前目录' }).fill('bulk-001.txt')
  await page.locator('[data-entry-path="bulk-001.txt"]').click({ modifiers: ['Control'] })
  await page.getByRole('button', { name: '打包下载', exact: true }).click()
  await page.getByRole('button', { name: '开始打包', exact: true }).click()
  const archiveLink = page.locator('a.archive-download')
  await archiveLink.waitFor({ timeout: 30_000 })
  const downloadEvent = page.waitForEvent('download')
  await archiveLink.click()
  const download = await downloadEvent
  assert.match(download.suggestedFilename(), /archive|bulk-001/)
  await page.getByText('已将下载交给浏览器', { exact: false }).waitFor({ timeout: 8_000 })
  assert.equal(await page.locator('a.archive-download').count(), 0)
  await page.locator('#main-content').click({ position: { x: 40, y: 15 } })
  await page.getByRole('button', { name: '新建文件', exact: true }).click()
  await page.locator('#operation-value').fill('write-failure.txt')
  await page.route('**/api/create', route => route.fulfill({
    status: 500,
    contentType: 'application/json',
    body: JSON.stringify({ error: '目录同步失败', code: 'postCommitCheckFailed', outcome: 'published', paths: ['write-failure.txt'] }),
  }))
  await page.getByRole('button', { name: '新建文件', exact: true }).last().click()
  await page.getByRole('alert').filter({ hasText: 'write-failure.txt' }).waitFor()
  assert.equal(await page.getByRole('button', { name: '新建文件', exact: true }).last().isDisabled(), true)
  await page.unroute('**/api/create')
  await page.getByRole('button', { name: '取消', exact: true }).click()
  console.log('writes: post-publication error reports actual path and blocks blind resubmission')

  const formatCleanup = await page.evaluate(async () => {
    const statuses = []
    for (const path of ['format.json', 'format.js', 'format.ts', 'format.css', 'format.html', 'format.py', 'format.rs', 'format.unknown']) {
      const response = await fetch('/api/entry?' + new URLSearchParams({ path }), {
        method: 'DELETE', headers: { 'X-File-Web': '1' },
      })
      statuses.push(response.status)
    }
    return statuses
  })
  assert.deepEqual(formatCleanup, [204, 204, 204, 204, 204, 204, 204, 204])

  await page.reload()
  await page.locator('.file-panel').waitFor()
  await page.getByRole('button', { name: '列表视图', exact: true }).click()
  await page.locator('[data-entry-path="bulk-000.txt"]').waitFor()
  await page.locator('[data-entry-path="bulk-000.txt"]').click({ modifiers: ['Control'] })
  await page.locator('[data-entry-path="bulk-001.txt"]').click({ modifiers: ['Control'] })
  await page.getByRole('button', { name: '大小', exact: true }).click()
  await page.locator('.file-table .sort-button').first().locator('svg').click()
  await page.locator('.selection-count').filter({ hasText: '已选 2 项' }).waitFor()
  console.log('sorting: list header text and icon preserve the selection')
  await page.locator('.page-intro h1').click()
  await page.getByRole('button', { name: '网格视图', exact: true }).click()
  await page.locator('[data-entry-path="bulk-000.txt"]').click({ modifiers: ['Control'] })
  await page.getByRole('button', { name: '全选当前结果' }).click()
  const total = Number.parseInt(await page.locator('.list-label .count').innerText(), 10)
  assert.equal(total, 206)
  await page.locator('.selection-count').filter({ hasText: '已选 ' + total + ' 项' }).waitFor({ timeout: 30_000 })
  for (const path of ['drag-work', 'picker', 'slow-folder']) {
    await page.locator('[data-entry-path="' + path + '"]').click()
  }
  await page.locator('.selection-count').filter({ hasText: '已选 203 项' }).waitFor()
  await page.locator('.list-sort select').selectOption('date')
  await page.locator('.list-sort button svg').click()
  await page.locator('.list-sort button').click({ position: { x: 2, y: 2 } })
  await page.locator('.list-sort select').selectOption('name')
  await page.locator('.selection-count').filter({ hasText: '已选 203 项' }).waitFor()
  await page.getByRole('button', { name: '移动', exact: true }).waitFor()
  await page.waitForFunction(() => [...document.querySelectorAll('#batch-operations button')]
    .some(button => button.textContent.includes('移动') && !button.disabled))
  await page.locator('[data-entry-path="bulk-000.txt"]').waitFor()
  const source = page.locator('[data-entry-path="bulk-000.txt"] .entry-name')
  const target = page.locator('[data-entry-path="drag-work"]')
  const sourceBox = await source.boundingBox()
  const targetBox = await target.boundingBox()
  assert.ok(sourceBox && targetBox)
  await page.mouse.move(sourceBox.x + sourceBox.width / 2, sourceBox.y + sourceBox.height / 2)
  await page.mouse.down()
  await page.mouse.move(targetBox.x + targetBox.width / 2, targetBox.y + targetBox.height / 2, { steps: 12 })
  await page.mouse.up()
  await page.locator('.toast').filter({ hasText: '已移动 203 项到 /drag-work' }).waitFor({ timeout: 60_000 })
  const movedCount = await page.evaluate(async () => {
    const response = await fetch('/api/list?path=drag-work&limit=200')
    return (await response.json()).total
  })
  assert.equal(movedCount, 203)
  console.log('drag: all 203 sorted selected files were moved to the empty directory by the batch drop')

  await page.locator('[data-entry-path="drag-work"]').click({ modifiers: ['Control'] })
  await page.locator('[data-entry-path="picker"]').click({ modifiers: ['Control'] })
  await page.locator('.list-sort select').selectOption('date')
  await page.locator('.list-sort button svg').click()
  await page.locator('.list-sort button').click({ position: { x: 2, y: 2 } })
  await page.locator('.selection-count').filter({ hasText: '已选 2 项' }).waitFor()
  console.log('sorting: list headers and grid sort icons/edges preserve selection in both layouts')

  await page.locator('.page-intro h1').click()
  await page.route('**/api/list?*', route => {
    if (new URL(route.request().url()).searchParams.get('path') === 'picker') {
      return route.fulfill({ status: 403, contentType: 'application/json', body: JSON.stringify({ error: '读取目录失败' }) })
    }
    return route.continue()
  })
  await page.locator('[data-entry-path="picker"] .entry-name').click()
  await page.locator('.list-state[role="alert"]').waitFor()
  assert.equal(await page.getByRole('button', { name: '重试', exact: true }).count(), 1)
  await page.getByRole('button', { name: '返回上级', exact: true }).click()
  await page.getByRole('heading', { name: '我的文件', exact: true }).waitFor()
  await page.unroute('**/api/list?*')
  console.log('listing: one retry action and the return-to-parent action work on a directory read error')
  const knownMonacoCancellations = pageErrors.filter(error => error.disposingEditor
    && error.message.startsWith('Canceled: Canceled\n')
    && error.message.includes('clearAndDisposeAll') && error.message.includes('/assets/CodeEditor-'))
  const unexpectedErrors = pageErrors.filter(error => !knownMonacoCancellations.includes(error))
  assert.deepEqual(unexpectedErrors, [])
  assert.equal(knownMonacoCancellations.length, pageErrors.length)
  console.log('monaco: ' + knownMonacoCancellations.length + ' exact worker Canceled promises during model disposal, no other page errors')
  process.stdout.write('browser regression passed\n')
} catch (error) {
  process.stderr.write(serverOutput)
  throw error
} finally {
  await browser?.close()
  if (server.exitCode === null && server.signalCode === null) {
    server.kill('SIGTERM')
    await once(server, 'exit').catch(() => {})
  }
  await rm(temporary, { recursive: true, force: true })
}
