export interface Line {
  kind: 'same' | 'added' | 'removed' | 'gap'
  text: string
}

/** More than this takes the browser too long to compare. */
const MOST = 4_000_000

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

function middle(a: string[], b: string[]): Line[] {
  const removed = (text: string): Line => ({ kind: 'removed', text })
  const added = (text: string): Line => ({ kind: 'added', text })
  if (a.length * b.length > MOST) return [...a.map(removed), ...b.map(added)]
  // longest common subsequence of a[i..] and b[j..]
  const t = Array.from({ length: a.length + 1 }, () => new Uint32Array(b.length + 1))
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--) t[i][j] = a[i] === b[j] ? t[i + 1][j + 1] + 1 : Math.max(t[i + 1][j], t[i][j + 1])
  const all: Line[] = []
  let i = 0
  let j = 0
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      all.push({ kind: 'same', text: a[i++] })
      j++
    } else if (i < a.length && (j >= b.length || t[i + 1][j] >= t[i][j + 1])) all.push(removed(a[i++]))
    else all.push(added(b[j++]))
  }
  return all
}

/** A line diff with two lines of context. */
export function diff(before: string, after: string): Line[] {
  const all = compare(before.replace(/\n$/, '').split('\n'), after.replace(/\n$/, '').split('\n'))
  const near = new Uint8Array(all.length)
  all.forEach((l, n) => {
    if (l.kind !== 'same') near.fill(1, Math.max(0, n - 2), n + 3)
  })
  const last = near.lastIndexOf(1)
  const out: Line[] = []
  all.forEach((l, n) => {
    if (near[n]) out.push(l)
    else if (out.length && out.at(-1)!.kind !== 'gap' && n < last) out.push({ kind: 'gap', text: '…' })
  })
  return out
}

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
