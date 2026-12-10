import theme from './assets/seti/vs-seti-icon-theme.json' with { type: 'json' }
import { languageExtensions, languageFilenames } from './setiLanguages.ts'

export type SetiIcon = { glyph: string; lightColor: string; darkColor: string }
type Definition = { fontCharacter: string; fontColor?: string }
const definitions: Record<string, Definition> = theme.iconDefinitions

function iconIndex(base: Record<string, string>, light: Record<string, string>) {
  const index = new Map<string, SetiIcon>()
  for (const [key, id] of Object.entries(base)) {
    const darkIcon = definitions[id]
    const lightIcon = definitions[light[key] ?? id]
    index.set(key, {
      glyph: String.fromCodePoint(parseInt(darkIcon.fontCharacter.slice(1), 16)),
      lightColor: lightIcon.fontColor ?? 'currentColor', darkColor: darkIcon.fontColor ?? 'currentColor',
    })
  }
  return index
}

const byName = iconIndex(theme.fileNames, theme.light.fileNames)
const byExtension = iconIndex(theme.fileExtensions, theme.light.fileExtensions)
const byLanguage = iconIndex(theme.languageIds, theme.light.languageIds)

// Seti lists these dotfiles as extensions; a name like `.mp3` still has no extension.
for (const name of [
  'babelrc', 'bazelignore', 'bazelrc', 'bazelversion', 'bowerrc', 'direnv', 'dockerignore', 'ds_store', 'env',
  'eslintignore', 'eslintrc', 'firebaserc', 'gitattributes', 'gitconfig', 'gitkeep', 'gitmodules', 'htaccess',
  'jscsrc', 'jshintrc', 'npmignore', 'npmrc', 'slugignore', 'stylelintignore', 'stylelintrc',
]) {
  const icon = byExtension.get(name)
  if (icon) byName.set(`.${name}`, icon)
}

function addLanguageAssociations(index: Map<string, SetiIcon>, groups: Record<string, readonly string[]>) {
  for (const [id, keys] of Object.entries(groups)) {
    const icon = byLanguage.get(id)
    if (!icon) continue
    for (const key of keys) {
      if (!index.has(key)) index.set(key, icon)
    }
  }
}
addLanguageAssociations(byName, languageFilenames)
addLanguageAssociations(byExtension, languageExtensions)

// Database files and SQLite sidecars share the SQL glyph, not the editor language.
const databaseSuffixes = ['db', 'db3', 'sqlite', 'sqlite3', 's3db']
  .flatMap(ext => [ext, `${ext}-wal`, `${ext}-shm`, `${ext}-journal`])
addLanguageAssociations(byExtension, { sql: databaseSuffixes })
addLanguageAssociations(byName, { sql: databaseSuffixes.map(ext => `.${ext}`) })

export function setiIcon(lowerName: string) {
  const named = byName.get(lowerName)
  if (named) return named
  if (lowerName.startsWith('.env.')) return byName.get('.env')
  const first = lowerName.indexOf('.')
  if (first === 0 && !lowerName.includes('.', 1)) return
  for (let dot = first; dot !== -1; dot = lowerName.indexOf('.', dot + 1)) {
    const match = byExtension.get(lowerName.slice(dot + 1))
    if (match) return match
  }
}
