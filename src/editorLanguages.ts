type LanguageRegistration = {
  id: string; aliases?: readonly string[]; extensions?: readonly string[]; filenames?: readonly string[]
}

export type EditorLanguage = { id: string | null; label: string; terms: string[] }

export function listEditorLanguages(registrations: readonly LanguageRegistration[]) {
  const byId = new Map<string, { aliases: Set<string>; terms: Set<string> }>()
  for (const { id, aliases = [], extensions = [], filenames = [] } of registrations) {
    const entry = byId.get(id) ?? { aliases: new Set<string>(), terms: new Set([id]) }
    for (const alias of aliases) if (alias.trim()) entry.aliases.add(alias)
    for (const name of filenames) entry.terms.add(name)
    for (const ext of extensions) {
      entry.terms.add(ext)
      if (ext.startsWith('.')) entry.terms.add(ext.slice(1))
    }
    byId.set(id, entry)
  }
  const collator = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' })
  return Array.from(byId, ([id, { aliases, terms }]): EditorLanguage => {
    const label = id === 'plaintext' ? '纯文本' : aliases.values().next().value ?? id
    return { id, label, terms: [...new Set([label, ...aliases, ...terms].map(term => term.toLowerCase()))] }
  }).sort((a, b) => Number(b.id === 'plaintext') - Number(a.id === 'plaintext') || collator.compare(a.label, b.label))
}

export function searchEditorLanguages(languages: readonly EditorLanguage[], input: string) {
  const query = input.trim().toLowerCase()
  if (!query) return languages
  const exact: EditorLanguage[] = []
  const prefix: EditorLanguage[] = []
  const partial: EditorLanguage[] = []
  for (const language of languages) {
    const { terms } = language
    if (terms.includes(query)) exact.push(language)
    else if (terms.some(term => term.startsWith(query))) prefix.push(language)
    else if (terms.some(term => term.includes(query))) partial.push(language)
  }
  return [...exact, ...prefix, ...partial]
}

export function resolveEditorLanguage(mode: string | null, detected: string) {
  return mode ?? detected
}
