export interface Line {
  kind: 'same' | 'added' | 'removed' | 'gap'
  text: string
}

/** A line diff with two lines of context. */
export function diff(before: string, after: string): Line[] {
  const a = before.replace(/\n$/, '').split('\n')
  const b = after.replace(/\n$/, '').split('\n')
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
    } else if (i < a.length && (j >= b.length || t[i + 1][j] >= t[i][j + 1])) all.push({ kind: 'removed', text: a[i++] })
    else all.push({ kind: 'added', text: b[j++] })
  }
  const near = all.map((_, n) => all.slice(Math.max(0, n - 2), n + 3).some((l) => l.kind !== 'same'))
  const out: Line[] = []
  all.forEach((l, n) => {
    if (near[n]) out.push(l)
    else if (out.length && out.at(-1)!.kind !== 'gap' && near.includes(true, n)) out.push({ kind: 'gap', text: '…' })
  })
  return out
}
