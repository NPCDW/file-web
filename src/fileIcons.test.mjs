import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  AppWindow, Disc, File, FileArchive, FileBox, FileImage, FileMusic, FileSpreadsheet, FileSymlink,
  FileText, FileVideoCamera, Folder, Package, ScrollText,
} from 'lucide-vue-next'
import { createServer } from 'vite'
import { h } from 'vue'
import { renderToString } from 'vue/server-renderer'
import theme from './assets/seti/vs-seti-icon-theme.json' with { type: 'json' }
import { fileIcon } from './fileIcons.ts'

const look = (name, preview = null, kind = 'file') => fileIcon({ name, kind, preview })

function assertSeti(name, group, key, preview = null) {
  const id = theme[group][key]
  const dark = theme.iconDefinitions[id]
  const light = theme.iconDefinitions[theme.light[group][key] ?? id]
  assert.deepEqual(look(name, preview), {
    glyph: String.fromCodePoint(parseInt(dark.fontCharacter.slice(1), 16)),
    lightColor: light.fontColor ?? 'currentColor', darkColor: dark.fontColor ?? 'currentColor',
  }, name)
}

test('source files use the language-specific Seti glyphs without a preview', () => {
  const files = [
    ['main.js', 'javascript'], ['index.d.TS', 'typescript'], ['App.vue', 'vue'],
    ['main.py', 'python'], ['main.rs', 'rust'], ['main.go', 'go'],
  ]
  for (const [name, language] of files) assertSeti(name, 'languageIds', language)
  assert.equal(new Set(files.map(([name]) => look(name).glyph)).size, files.length)
  for (const [name, language] of [['view.jsx', 'javascriptreact'], ['view.tsx', 'typescriptreact'], ['package.json', 'json']]) {
    assertSeti(name, 'languageIds', language, 'text')
  }
})

test('Seti matches full names, dotfiles and the longest extension first', () => {
  for (const name of ['README.md', 'tsconfig.JSON', 'webpack.config.ts', 'todo.txt']) assertSeti(name, 'fileNames', name.toLowerCase())
  for (const [name, suffix] of [
    ['部署.TF.JSON', 'tf.json'], ['editor.test.ts', 'test.ts'], ['.eslintrc.json', 'eslintrc.json'],
    ['.npmrc', 'npmrc'], ['.ENV.mp4', 'env'], ['歌曲.MP3', 'mp3'], ['clip.final.mp4', 'mp4'],
    ['drawing.svg', 'svg'], ['report.csv', 'csv'], ['notes.pdf', 'pdf'],
  ]) assertSeti(name, 'fileExtensions', suffix)
  for (const [name, id] of [['Dockerfile', 'dockerfile'], ['Makefile', 'makefile'], ['.gitignore', 'ignore']]) {
    assertSeti(name, 'languageIds', id)
  }
})

test('ordinary and rotated logs use a scroll without overriding named files or archives', () => {
  for (const name of ['app.log', 'error.LOG', 'worker.log.12', '.log']) {
    assert.equal(look(name).icon, ScrollText, name)
    assert.equal(look(name, 'text').icon, ScrollText, name)
  }
  assertSeti('npm-debug.log', 'fileNames', 'npm-debug.log')
  assert.equal(look('worker.log.gz').icon, FileArchive)
})

test('database suffixes and SQLite sidecars use the Seti database glyph without a preview', () => {
  for (const name of [
    'data.db', 'data.db3', 'cache.SQLITE', 'cache.sqlite3', 'local.s3db', '.db', '.sqlite',
    'data.db-wal', 'cache.sqlite-shm', 'cache.sqlite3-journal',
  ]) assertSeti(name, 'languageIds', 'sql')
  for (const name of ['db', 'cache.sqlite.bak', 'other.shm']) assert.equal(look(name).icon, File, name)
})

test('software packages use a package icon distinct from archives, disk images and executables', () => {
  for (const name of [
    'tool_1.2_amd64.deb', 'client.release.APK', '.deb', '.apk', 'mobile.apks', 'app.ipa', 'server.rpm',
    'tool.AppImage', 'org.example.flatpak', 'setup.msi', 'app.msixbundle', 'setup.pkg', 'tool-2.1.pkg.tar.zst',
  ]) assert.equal(look(name).icon, FileBox, name)
  assert.equal(look('backup.tar.zst').icon, FileArchive)
  assertSeti('client.apk.zip', 'fileExtensions', 'zip')
  assert.equal(look('client.apk.bak').icon, File)
  for (const name of ['setup.dmg', 'linux.ISO']) assert.equal(look(name).icon, Disc, name)
  assert.equal(look('program.exe').icon, AppWindow)
})

test('unmatched names keep the existing suffix, preview and generic fallbacks', () => {
  assert.equal(look('backup.TAR.GZ').icon, FileArchive)
  assert.equal(look('budget.ods').icon, FileSpreadsheet)
  for (const [preview, expected] of [
    ['audio', FileMusic], ['video', FileVideoCamera], ['image', FileImage], ['text', FileText], [null, File],
  ]) assert.equal(look('song.mp3.unknown', preview).icon, expected)
  for (const name of ['.mp3', 'mp4', 'song.mp3.', 'item.constructor']) assert.equal(look(name).icon, File, name)
})

test('directories, links and special nodes never use a themed file icon', () => {
  for (const [kind, expected] of [['directory', Folder], ['symlink', FileSymlink], ['other', Package]]) {
    for (const name of ['sample.json', 'errors.log', 'store.sqlite', 'app.apk', 'release.deb']) {
      assert.equal(look(name, 'text', kind).icon, expected, name)
    }
  }
})

test('file icon renders a decorative glyph with both theme colors and keeps the SVG fallback', async t => {
  const server = await createServer({ server: { middlewareMode: true, watch: null, ws: false }, optimizeDeps: { noDiscovery: true } })
  t.after(() => server.close())
  const { default: FileIcon } = await server.ssrLoadModule('/src/components/FileIcon.vue')
  const render = (name, kind = 'file') => renderToString(h(FileIcon, { entry: { name, kind, preview: null } }))
  for (const name of ['main.ts', 'data.db', 'cache.sqlite']) {
    const html = await render(name)
    const icon = look(name)
    for (const value of [icon.glyph, icon.lightColor, icon.darkColor, 'aria-hidden="true"']) assert.ok(html.includes(value), name)
    assert.doesNotMatch(html, /<svg\b/)
  }
  for (const name of ['release.deb', 'client.APK']) assert.match(await render(name), /lucide-file-box-icon/)
  assert.match(await render('app.log'), /lucide-scroll-text-icon/)
  assert.match(await render('cache.sqlite', 'symlink'), /lucide-file-symlink-icon/)
})
