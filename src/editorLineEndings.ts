export type ModelChange = { rangeOffset: number; rangeLength: number; text: string }

function sourceOffset(source: string, model: string, offset: number) {
  const prefix = model.slice(0, offset)
  const lineNumber = prefix.match(/\n/g)?.length ?? 0
  const column = offset - prefix.lastIndexOf('\n') - 1
  let sourceStart = 0
  let modelStart = 0

  for (let line = 0; line < lineNumber; line++) {
    const modelEnd = model.indexOf('\n', modelStart)
    const sourceEnd = source.indexOf('\n', sourceStart)
    if (modelEnd < 0 || sourceEnd < 0) return source.length
    modelStart = modelEnd + 1
    sourceStart = sourceEnd + 1
  }

  return Math.min(source.length, sourceStart + column)
}

export function applyEditorChanges(source: string, model: string, changes: readonly ModelChange[], eol: string) {
  const edits = changes.map(change => ({
    start: sourceOffset(source, model, change.rangeOffset),
    end: sourceOffset(source, model, change.rangeOffset + change.rangeLength),
    text: change.text.replace(/\r\n|\r|\n/g, eol),
  }))
  let result = source
  for (const edit of edits.sort((left, right) => right.start - left.start)) {
    result = result.slice(0, edit.start) + edit.text + result.slice(edit.end)
  }
  return result
}
