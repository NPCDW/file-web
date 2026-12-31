export type ModelChange = { rangeOffset: number; rangeLength: number; text: string }

export function applyEditorChanges(source: string, model: string, changes: readonly ModelChange[], eol: string, hasBom = source.startsWith('\uFEFF')) {
  // Monaco omits the original BOM and normalizes all line separators.
  const separators = /\r\n?|\n/g
  let sourceStart = hasBom ? 1 : 0
  let modelStart = 0
  let nextLine = model.indexOf('\n')
  function sourceOffset(offset: number) {
    while (nextLine >= 0 && nextLine < offset) {
      if (!separators.exec(source)) throw new Error('编辑器行号与原文不一致')
      sourceStart = separators.lastIndex
      modelStart = nextLine + 1
      nextLine = model.indexOf('\n', modelStart)
    }
    return sourceStart + offset - modelStart
  }
  const parts: string[] = []
  function append(text: string) {
    if (!text) return
    // A lone CR and a separate LF must still represent two lines after a deletion.
    if (text.startsWith('\n') && parts.at(-1)?.endsWith('\r')) parts.push('\n')
    parts.push(text)
  }
  let cursor = 0
  // Monaco applies edits from the end, including successive inserts at the same offset.
  const ordered = [...changes].sort((a, b) => b.rangeOffset - a.rangeOffset || b.rangeLength - a.rangeLength).reverse()
  for (const change of ordered) {
    append(source.slice(cursor, sourceOffset(change.rangeOffset)))
    append(change.text.replace(/\r\n?|\n/g, eol))
    cursor = sourceOffset(change.rangeOffset + change.rangeLength)
  }
  append(source.slice(cursor))
  return parts.join('')
}
