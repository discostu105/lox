interface Line {
  kind: 'same' | 'added' | 'removed'
  text: string
}

/** More edits than this take the browser too long to find. */
const MOST = 2000

/** Every line of two texts. */
function compare(a: string[], b: string[]): Line[] {
  // most edits are small
  let top = 0
  while (top < a.length && top < b.length && a[top] === b[top]) top++
  let end = 0
  while (end < a.length - top && end < b.length - top && a.at(-1 - end) === b.at(-1 - end)) end++
  const same = (text: string): Line => ({ kind: 'same', text })
  return [
    ...a.slice(0, top).map(same),
    ...middle(a.slice(top, a.length - end), b.slice(top, b.length - end)),
    ...a.slice(a.length - end).map(same),
  ]
}

/** Myers' algorithm: it is quick when little changed, however long the texts. */
function middle(a: string[], b: string[]): Line[] {
  const removed = (text: string): Line => ({ kind: 'removed', text })
  const added = (text: string): Line => ({ kind: 'added', text })
  if (!a.length || !b.length) return [...a.map(removed), ...b.map(added)]
  // v[k]: how far into `a` so many edits lead on the diagonal a - b = k
  const most = Math.min(MOST, a.length + b.length)
  const v = new Int32Array(2 * most + 3)
  const mid = most + 1
  const past: Int32Array[] = []
  const down = (w: Int32Array, o: number, d: number, k: number) => k === -d || (k !== d && w[o + k - 1] < w[o + k + 1])
  for (let d = 0; d <= most; d++) {
    past.push(v.slice(mid - d - 1, mid + d + 2))
    for (let k = -d; k <= d; k += 2) {
      let x = down(v, mid, d, k) ? v[mid + k + 1] : v[mid + k - 1] + 1
      while (x < a.length && x - k < b.length && a[x] === b[x - k]) x++
      v[mid + k] = x
      if (x >= a.length && x - k >= b.length) return trace(d)
    }
  }
  return [...a.map(removed), ...b.map(added)]

  /** The way back from the end. */
  function trace(edits: number): Line[] {
    const out: Line[] = []
    let [x, y] = [a.length, b.length]
    for (let d = edits; d >= 0; d--) {
      const w = past[d]
      const o = d + 1
      const k = x - y
      const came = down(w, o, d, k) ? k + 1 : k - 1
      const px = d ? w[o + came] : 0
      const py = d ? px - came : 0
      while (x > px && y > py) {
        out.push({ kind: 'same', text: a[--x] })
        y--
      }
      if (!d) break
      if (x > px) out.push(removed(a[--x]))
      else out.push(added(b[--y]))
    }
    return out.reverse()
  }
}

// ── Side by side ─────────────────────────────────────────────────────────────

export type Span = [from: number, to: number]

/** A line on one side. */
export interface Side {
  /** From 1 */
  n: number
  text: string
  /** The parts that the other side does not have */
  hot: Span[]
}

/** What stands next to each other: before and after. */
export interface Row {
  same: boolean
  a?: Side
  b?: Side
}

/** `gap`: far from any change. */
export interface Block {
  kind: 'same' | 'change' | 'gap'
  rows: Row[]
}

export interface Diff {
  blocks: Block[]
  added: number
  removed: number
}

/** Unchanged lines shown around a change. */
const AROUND = 3
/** Fewer are not worth hiding. */
const HIDE = 4

export function lines(text: string): string[] {
  return text ? text.replace(/\n$/, '').split('\n') : []
}

/** Two texts, next to each other. */
export function diff(before: string, after: string): Diff {
  const all = compare(lines(before), lines(after))
  const runs: Block[] = []
  let [x, y] = [0, 0]
  for (let i = 0; i < all.length; ) {
    const same = all[i].kind === 'same'
    const a: Side[] = []
    const b: Side[] = []
    for (; i < all.length && (all[i].kind === 'same') === same; i++) {
      const { kind, text } = all[i]
      if (kind !== 'added') a.push({ n: ++x, text, hot: [] })
      if (kind !== 'removed') b.push({ n: ++y, text, hot: [] })
    }
    runs.push(same ? { kind: 'same', rows: a.map((l, k) => ({ same, a: l, b: b[k] })) } : { kind: 'change', rows: pair(a, b) })
  }
  const blocks = runs.flatMap((r, i): Block[] => {
    if (r.kind === 'change') return [r]
    const head = i > 0 ? AROUND : 0
    const tail = i < runs.length - 1 ? AROUND : 0
    const { rows } = r
    if (rows.length < head + tail + HIDE) return [r]
    const part = (kind: Block['kind'], rows: Row[]): Block[] => (rows.length ? [{ kind, rows }] : [])
    return [...part('same', rows.slice(0, head)), ...part('gap', rows.slice(head, rows.length - tail)), ...part('same', rows.slice(rows.length - tail))]
  })
  return {
    blocks,
    added: all.filter((l) => l.kind === 'added').length,
    removed: all.filter((l) => l.kind === 'removed').length,
  }
}

const words = (s: string) => s.match(/[\p{L}\p{N}_]+|\s+|./gu) ?? []

/** Lines with more in common than this are one line that changed. */
const ALIKE = 0.45

/** How much two lines have in common: 0 to 1. */
function alike(a: string, b: string): number {
  const of = (s: string) => words(s).filter((w) => w.trim())
  const [x, y] = [of(a), of(b)]
  const total = x.length + y.length
  if (!total) return 1
  return (2 * middle(x, y).filter((l) => l.kind === 'same').length) / total
}

/** Put lines that changed next to what they became. */
function pair(a: Side[], b: Side[]): Row[] {
  if (a.length * b.length > 900) {
    const n = Math.max(a.length, b.length)
    return Array.from({ length: n }, (_, i) => ({ same: false, a: a[i], b: b[i] }))
  }
  const like = a.map((l) => b.map((r) => alike(l.text, r.text)))
  // the best sum of a[i..] and b[j..]
  const t = Array.from({ length: a.length + 1 }, () => new Float64Array(b.length + 1))
  const both = (i: number, j: number) => (like[i][j] > ALIKE ? like[i][j] + t[i + 1][j + 1] : -1)
  for (let i = a.length - 1; i >= 0; i--) for (let j = b.length - 1; j >= 0; j--) t[i][j] = Math.max(both(i, j), t[i + 1][j], t[i][j + 1])
  const rows: Row[] = []
  let [i, j] = [0, 0]
  let left: Side[] = []
  let right: Side[] = []
  // what has no partner still shares rows
  const flush = () => {
    for (let k = 0; k < Math.max(left.length, right.length); k++) rows.push({ same: false, a: left[k], b: right[k] })
    left = []
    right = []
  }
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && both(i, j) >= t[i][j]) {
      flush()
      const [l, r] = hot(a[i++].text, b[j++].text)
      rows.push({ same: false, a: { ...a[i - 1], hot: l }, b: { ...b[j - 1], hot: r } })
    } else if (i < a.length && (j >= b.length || t[i + 1][j] >= t[i][j + 1])) left.push(a[i++])
    else right.push(b[j++])
  }
  flush()
  return rows
}

/** Which parts of two lines differ. */
export function hot(a: string, b: string): [Span[], Span[]] {
  const out: [Span[], Span[]] = [[], []]
  const add = (s: Span[], from: number, n: number) => {
    const last = s.at(-1)
    if (last?.[1] === from) last[1] += n
    else s.push([from, from + n])
  }
  let [x, y] = [0, 0]
  for (const { kind, text } of compare(words(a), words(b))) {
    if (kind === 'removed') add(out[0], x, text.length)
    if (kind === 'added') add(out[1], y, text.length)
    if (kind !== 'added') x += text.length
    if (kind !== 'removed') y += text.length
  }
  return out
}

// ── Marks ────────────────────────────────────────────────────────────────────

/** A line number, from 1. `removed`: lines before it are gone. */
export type Mark = [line: number, kind: 'added' | 'changed' | 'removed']

/** Which lines of `after` differ. */
export function marks(before: string, after: string): Mark[] {
  if (before === after) return []
  const out: Mark[] = []
  const b = after.split('\n')
  const all = compare(before.split('\n'), b)
  let line = 1
  for (let n = 0; n < all.length; ) {
    if (all[n].kind === 'same') {
      line++
      n++
      continue
    }
    let gone = 0
    const first = line
    for (; n < all.length && all[n].kind !== 'same'; n++) {
      if (all[n].kind === 'removed') gone++
      else line++
    }
    if (line === first) out.push([Math.min(first, b.length), 'removed'])
    for (let l = first; l < line; l++) out.push([l, gone ? 'changed' : 'added'])
  }
  return out
}
