import type { SourceFile } from './model'

// ── Links ────────────────────────────────────────────────────────────────────

export type Lines = [first: number, last: number]

/** The page of a source file: `/source/rooms/hall.loxl#L7-10`. */
export function sourcePath(name: string, lines?: Lines): string {
  const path = `/source/${name.split('/').map(encodeURIComponent).join('/')}`
  if (!lines) return path
  return lines[0] === lines[1] ? `${path}#L${lines[0]}` : `${path}#L${lines[0]}-${lines[1]}`
}

/** The file a path of the address bar is about. */
export function fileAt(path: string): string {
  const name = path.replace(/^\/source\/?/, '')
  try {
    return name.split('/').map(decodeURIComponent).join('/')
  } catch {
    return name
  }
}

export function linesAt(hash: string): Lines | undefined {
  const m = /^#L(\d+)(?:-L?(\d+))?$/.exec(hash)
  if (!m) return
  const [a, b] = [Number(m[1]), Number(m[2] ?? m[1])]
  return [Math.min(a, b), Math.max(a, b)]
}

// ── The tree ─────────────────────────────────────────────────────────────────

export interface TreeRow {
  path: string
  name: string
  /** 1 at the top */
  level: number
  /** Only a folder is open or not */
  open?: boolean
  /** Its place among its siblings, from 1 */
  at: number
  of: number
}

export const base = (path: string) => path.slice(path.lastIndexOf('/') + 1)

export const parent = (path: string) => path.slice(0, Math.max(0, path.lastIndexOf('/')))

/** The folders around a file, outermost first. */
export function folders(path: string): string[] {
  const p = parent(path)
  return p ? [...folders(p), p] : []
}

const alike = (text: string, query: string) => {
  const t = text.toLowerCase()
  return query
    .toLowerCase()
    .split(/\s+/)
    .every((w) => t.includes(w))
}

const order = new Intl.Collator(undefined, { numeric: true }).compare

/**
 * The visible rows. Searching opens every folder. Without `nested` a slash is
 * part of the name, as in the title of a page.
 */
export function treeRows(names: string[], nested: boolean, closed: ReadonlySet<string>, query = ''): TreeRow[] {
  const q = query.trim()
  const shown = q ? names.filter((n) => alike(n, q)) : names
  if (!nested) return shown.map((n, i) => ({ path: n, name: n, level: 1, at: i + 1, of: shown.length }))
  const inside = (dir: string, level: number): TreeRow[] => {
    const files = shown.filter((n) => parent(n) === dir).sort(order)
    const all = new Set(shown.flatMap(folders))
    const dirs = [...all].filter((d) => parent(d) === dir).sort(order)
    const of = dirs.length + files.length
    return [
      ...dirs.flatMap((d, i) => {
        const open = !!q || !closed.has(d)
        const row = { path: d, name: base(d), level, open, at: i + 1, of }
        return open ? [row, ...inside(d, level + 1)] : [row]
      }),
      ...files.map((f, i) => ({ path: f, name: base(f), level, at: dirs.length + i + 1, of })),
    ]
  }
  return inside('', 1)
}

/** What a tab is called: with its folder if another one has the same name. */
export function tabName(name: string, tabs: string[]): string {
  const same = tabs.filter((t) => base(t) === base(name)).length > 1
  return same ? name.split('/').slice(-2).join('/') : base(name)
}

// ── Outline ──────────────────────────────────────────────────────────────────

export interface Entry {
  name: string
  /** A block's type, or what kind of thing it is */
  what: string
  kind: 'block' | 'template' | 'set' | 'signal' | 'extern'
  lines: Lines
  /** Inside the template or moods before it */
  inner: boolean
}

/** A line without its comment and strings, which hide brackets and words. */
const bare = (line: string) => line.replace(/"(?:[^"\\]|\\.)*"?|#.*/g, (s) => (s[0] === '"' ? '""' : ''))

const balance = (code: string) => [...code].reduce((n, c) => n + (c === '(' ? 1 : c === ')' ? -1 : 0), 0)

const BLOCK = /^(extern\s+)?([a-z]\w*)\s*=(?!=)\s*(?:([A-Z]\w*)\s*\()?/
const SET = /^(moods|rule|schedule|tiles|access|recipients)\s+([a-z]\w*)/

/** The last line of what starts at a line, to fold it. Looks at no more lines than it must. */
export function foldEnd(line: (n: number) => string, n: number, last: number): number | undefined {
  const first = bare(line(n))
  if (/^(template|test|moods|rule|schedule|tiles|access|recipients)\s+[^=(.]/.test(first)) {
    for (let i = n + 1; i <= last; i++) if (/^end\b/.test(line(i))) return i
    return
  }
  if (!/=\s*[A-Z]\w*\s*\(/.test(first)) return
  let depth = balance(first)
  for (let i = n + 1; depth > 0 && i <= last; i++) {
    depth += balance(bare(line(i)))
    if (depth <= 0) return i
  }
}

/** What a file defines. */
export function outline(text: string): Entry[] {
  const lines = text.split('\n')
  const code = lines.map(bare)
  /** The last line of the call that starts at line `i` */
  const callEnd = (i: number) => {
    let depth = balance(code[i])
    let n = i
    while (depth > 0 && n + 1 < lines.length) depth += balance(code[++n])
    return n
  }
  const wordEnd = (i: number) => {
    const n = code.findIndex((l, n) => n > i && /^end\s*$/.test(l))
    return n < 0 ? lines.length - 1 : n
  }
  const out: Entry[] = []
  const add = (e: Omit<Entry, 'lines' | 'inner'>, i: number, last: number, inner = false) =>
    out.push({ ...e, lines: [i + 1, last + 1], inner })
  const block = (i: number, inner: boolean) => {
    const m = BLOCK.exec(inner ? code[i].trimStart() : code[i])
    if (!m) return i
    const last = callEnd(i)
    const kind = m[1] ? 'extern' : m[3] ? 'block' : 'signal'
    add({ name: m[2], what: m[3] ?? 'signal', kind }, i, last, inner)
    return last
  }
  for (let i = 0; i < lines.length; i++) {
    const template = /^template\s+(\w+)/.exec(code[i])
    const set = SET.exec(code[i])
    const test = /^test\s/.test(code[i]) && /"((?:[^"\\]|\\.)*)"/.exec(lines[i])
    if (template || set || test) {
      const last = wordEnd(i)
      if (template) {
        add({ name: template[1], what: 'template', kind: 'template' }, i, last)
        for (let n = callEnd(i) + 1; n < last; n++) n = block(n, true)
      } else if (set) {
        add({ name: set[2], what: set[1], kind: 'set' }, i, last)
        for (let n = i + 1; set[1] === 'moods' && n < last; n++) {
          const mood = /^\s*"((?:[^"\\]|\\.)*)"/.exec(lines[n])
          if (mood) add({ name: mood[1], what: '', kind: 'set' }, n, n, true)
        }
      } else if (test) add({ name: test[1], what: 'test', kind: 'set' }, i, last)
      i = last
    } else i = block(i, false)
  }
  return out
}

/** The entry that a line belongs to: the innermost one. */
export const entryAt = (entries: Entry[], line: number) =>
  entries.findLast((e) => e.lines[0] <= line && line <= e.lines[1])

// ── Search ───────────────────────────────────────────────────────────────────

export interface Hit {
  line: number
  /** The line as before the match, the match, and after it */
  parts: [string, string, string]
}

/** The lines that contain a text, by file. At most `max` lines. */
export function grep(files: SourceFile[], query: string, max = 300): { found: { file: string; hits: Hit[] }[]; more: boolean } {
  const found: { file: string; hits: Hit[] }[] = []
  if (!query.trim()) return { found, more: false }
  const re = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'iu')
  let left = max
  for (const f of files) {
    const hits: Hit[] = []
    for (const [i, text] of f.text.split('\n').entries()) {
      const m = re.exec(text)
      if (!m) continue
      if (!left--) {
        if (hits.length) found.push({ file: f.name, hits })
        return { found, more: true }
      }
      const before = text.slice(0, m.index).trimStart()
      // keep the match in sight on a long line
      const short = before.length > 28 ? `…${before.slice(-24)}` : before
      hits.push({ line: i + 1, parts: [short, m[0], text.slice(m.index + m[0].length)] })
    }
    if (hits.length) found.push({ file: f.name, hits })
  }
  return { found, more: false }
}

// ── C ────────────────────────────────────────────────────────────────────────

/** The brackets of a C program without a partner: where they are in the text. */
export function unpaired(text: string): number[] {
  const open: number[] = []
  const alone: number[] = []
  // comments and texts hide brackets
  for (const m of text.matchAll(/\/\/.*|\/\*[^]*?(?:\*\/|$)|"(?:[^"\\\n]|\\.)*"?|'(?:[^'\\\n]|\\.)*'?|[()[\]{}]/g)) {
    const i = '([{'.indexOf(m[0])
    if (i >= 0) open.push(m.index)
    else if (')]}'.includes(m[0])) {
      const at = open.at(-1)
      if (at !== undefined && '([{'.indexOf(text[at]) === ')]}'.indexOf(m[0])) open.pop()
      else alone.push(m.index)
    }
  }
  return [...open, ...alone].sort((a, b) => a - b)
}
