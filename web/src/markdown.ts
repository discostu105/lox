// The Markdown of the assistant's answers: paragraphs, lists, code, bold and
// italics. Everything else stays text.

export interface Span {
  kind: 'text' | 'bold' | 'italic' | 'code'
  text: string
}

export interface Block {
  kind: 'p' | 'b' | 'ul' | 'ol' | 'pre'
  /** The paragraph, or the items of the list */
  lines: Span[][]
  /** The number of the first item */
  start?: number
}

const INLINE = /\*\*(?<b1>[^*\n]+)\*\*|__(?<b2>[^_\n]+)__|`(?<c>[^`\n]+)`|\*(?<i1>[^*\s][^*\n]*)\*|(?<![\p{L}\d_])_(?<i2>[^_\s][^_\n]*)_(?![\p{L}\d_])|\[(?<l>[^\]\n]+)\]\([^)\s]*\)/gu

export function spans(text: string): Span[] {
  const out: Span[] = []
  const add = (kind: Span['kind'], text: string) => text && out.push({ kind, text })
  let at = 0
  for (const m of text.matchAll(INLINE)) {
    add('text', text.slice(at, m.index))
    const g = m.groups!
    if (g.b1 ?? g.b2) add('bold', g.b1 ?? g.b2)
    else if (g.c) add('code', g.c)
    else if (g.i1 ?? g.i2) add('italic', g.i1 ?? g.i2)
    // a link leads out of the house: only its words
    else add('text', g.l ?? '')
    at = m.index + m[0].length
  }
  add('text', text.slice(at))
  return out
}

export function blocks(md: string): Block[] {
  const out: Block[] = []
  const lines = md.split('\n')
  let open: Block | undefined
  for (let i = 0; i < lines.length; i++) {
    const l = lines[i]
    if (/^\s*```/.test(l)) {
      const end = lines.findIndex((x, n) => n > i && /^\s*```/.test(x))
      const to = end < 0 ? lines.length : end
      out.push({ kind: 'pre', lines: [[{ kind: 'text', text: lines.slice(i + 1, to).join('\n') }]] })
      i = to
      open = undefined
      continue
    }
    if (!l.trim()) {
      // an empty line does not end a list
      if (open?.kind === 'p') open = undefined
      continue
    }
    const head = /^\s*#{1,6}\s+(.*)/.exec(l)
    const item = /^\s*(?:[-*•]|(\d{1,3})[.)])\s+(.*)/.exec(l)
    if (head) {
      out.push({ kind: 'b', lines: [spans(head[1])] })
      open = undefined
    } else if (item) {
      const kind = item[1] ? 'ol' : 'ul'
      if (open?.kind !== kind) out.push((open = { kind, lines: [], ...(item[1] && { start: Number(item[1]) }) }))
      open.lines.push(spans(item[2]))
    } else if (open && (open.kind === 'p' || (/^\s/.test(l) && lines[i - 1]?.trim()))) {
      open.lines.at(-1)!.push({ kind: 'text', text: ' ' }, ...spans(l.trim()))
    } else out.push((open = { kind: 'p', lines: [spans(l.trim())] }))
  }
  return out
}
