export type ModelChange = { rangeOffset: number; rangeLength: number; text: string }

// Monaco omits the BOM and gives every line ending the same width. Cache pairs of
// line starts so edits only rescan the part after the closest unchanged checkpoint.
export function createEditorText(source: string, modelLength: number, eol: string, hasBom = source.startsWith('\uFEFF')) {
  const bom = hasBom ? 1 : 0
  const checkpoints = [{ model: 0, source: bom }]
  const separators = /\r\n?|\n/g
  const hasLoneCR = /\r(?!\n)/.test(source)

  function checkpointAt(offset: number) {
    let low = 0
    let high = checkpoints.length
    while (low + 1 < high) {
      const middle = Math.floor((low + high) / 2)
      if (checkpoints[middle].model <= offset) low = middle
      else high = middle
    }
    return low
  }

  // All offsets for one change event are visited in order. Keep a single scan
  // cursor so a multi-cursor edit or replace-all visits each line at most once.
  function offsetMapper(firstOffset: number) {
    if (source.length === modelLength + bom) return (offset: number) => offset + bom
    const checkpoint = checkpoints[checkpointAt(firstOffset)]
    let modelStart = checkpoint.model
    let sourceStart = checkpoint.source
    separators.lastIndex = sourceStart
    let lines = 0
    let nextLine = modelStart
    return (offset: number) => {
      if (offset === modelLength) return source.length
      while (modelStart < offset) {
        if (nextLine === modelStart) {
          const match = separators.exec(source)
          nextLine = match ? modelStart + match.index - sourceStart + eol.length : Infinity
        }
        if (nextLine > offset) break
        modelStart = nextLine
        sourceStart = separators.lastIndex
        if (++lines % 512 === 0 && modelStart > checkpoints.at(-1)!.model) {
          checkpoints.push({ model: modelStart, source: sourceStart })
        }
      }
      return sourceStart + offset - modelStart
    }
  }

  return function apply(changes: readonly ModelChange[], nextEol = eol) {
    if (!changes.length) return source
    // Monaco applies edits from the end, including successive inserts at one offset.
    const ordered = [...changes].sort((a, b) => b.rangeOffset - a.rangeOffset || b.rangeLength - a.rangeLength).reverse()
    const sourceOffset = offsetMapper(ordered[0].rangeOffset)
    let result = ''
    let cursor = 0
    let length = modelLength
    function append(text: string) {
      if (!text) return
      // Keep two breaks when a deletion brings a lone CR next to an LF.
      if (hasLoneCR && text.startsWith('\n') && result.endsWith('\r')) result += '\n'
      result += text
    }
    for (const change of ordered) {
      const start = sourceOffset(change.rangeOffset)
      append(source.slice(cursor, start))
      const text = change.text.replace(/\r\n?|\n/g, nextEol)
      append(text)
      length += text.length - change.rangeLength
      cursor = change.rangeLength ? sourceOffset(change.rangeOffset + change.rangeLength) : start
    }
    append(source.slice(cursor))
    // The separator immediately before the edit may have grown from CR to CRLF.
    checkpoints.length = checkpointAt(Math.max(0, ordered[0].rangeOffset - 1)) + 1
    source = result
    modelLength = length
    eol = nextEol
    return source
  }
}

export function applyEditorChanges(source: string, model: string, changes: readonly ModelChange[], eol: string, hasBom = source.startsWith('\uFEFF')) {
  return createEditorText(source, model.length, eol, hasBom)(changes)
}
