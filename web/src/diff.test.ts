import { expect, test } from 'vitest'
import { diff, hot, marks, type Row } from './diff'

const lines = (n: number, f = (i: number) => `l${i}`) => Array.from({ length: n }, (_, i) => f(i)).join('\n')

const kinds = (a: string, b: string) => diff(a, b).blocks.map((x) => `${x.kind} ${x.rows.length}`)

const sides = (rows: Row[]) => rows.map((r) => `${r.a?.text ?? ''}|${r.b?.text ?? ''}`)

test('far from a change is hidden', () => {
  const b = lines(30).replace('l15', 'x')
  expect(kinds(lines(30), b)).toEqual(['gap 12', 'same 3', 'change 1', 'same 3', 'gap 11'])
  expect(kinds(lines(30), b.replace('l12\n', 'y\n'))).toEqual(['gap 9', 'same 3', 'change 1', 'same 2', 'change 1', 'same 3', 'gap 11'])
  expect(diff('a\n', 'a')).toMatchObject({ added: 0, removed: 0 })
})

test('lines have their numbers on both sides', () => {
  const { blocks, added, removed } = diff('a\nb\nc\n', 'a\nx\ny\nc\n')
  expect([added, removed]).toEqual([2, 1])
  expect(blocks.at(-1)!.rows[0]).toMatchObject({ a: { n: 3 }, b: { n: 4 } })
})

test('a new file and an empty one', () => {
  expect(diff('', 'a\nb\n')).toMatchObject({ added: 2, removed: 0 })
  expect(sides(diff('', 'a\nb\n').blocks[0].rows)).toEqual(['|a', '|b'])
  expect(sides(diff('a\n', '').blocks[0].rows)).toEqual(['a|'])
})

test('a changed line is next to what it became', () => {
  const rows = diff('let warm = 2700K', '# new\nlet other = 1\nlet warm = 2400K').blocks[0].rows
  expect(sides(rows)).toEqual(['|# new', '|let other = 1', 'let warm = 2700K|let warm = 2400K'])
  expect(rows[2].a!.hot).toEqual([[11, 16]])
})

test('the words that differ', () => {
  expect(hot('dim(40, 10)', 'dim(45, 10)')).toEqual([[[4, 6]], [[4, 6]]])
  expect(hot('a b', 'a c b')).toEqual([[], [[2, 4]]])
  expect(hot('same', 'same')).toEqual([[], []])
})

test('changes at both ends of a long file', () => {
  const t = performance.now()
  const long = lines(9000)
  const d = diff(long, long.replace('l3\n', 'x\n').replace('l8990', 'y').replace('l500\n', ''))
  expect(d).toMatchObject({ added: 2, removed: 3 })
  expect(performance.now() - t).toBeLessThan(500)
})

test('both sides stay complete', () => {
  // numbers that look random
  let seed = 7
  const next = (n: number) => (seed = (seed * 1103515245 + 12345) % 2147483648) % n
  for (let i = 0; i < 300; i++) {
    const text = () => Array.from({ length: 1 + next(14) }, () => 'abcd'[(next(64) >> 3) % 4]).join('\n')
    const [a, b] = [text(), text()]
    const rows = diff(a, b).blocks.flatMap((x) => x.rows)
    const side = (of: 'a' | 'b') => rows.flatMap((r) => r[of] ?? []).map((s) => s.text).join('\n')
    expect([side('a'), side('b')]).toEqual([a, b])
    expect(rows.every((r) => !r.same || r.a!.text === r.b!.text)).toBe(true)
  }
})

test('a long file is compared quickly', () => {
  const t = performance.now()
  const long = lines(8000)
  expect(kinds(long, long.replace('l4000', 'x')).length).toBe(5)
  expect(diff(long, lines(8000, (i) => `m${i}`)).added).toBe(8000)
  expect(marks(long, lines(8000, (i) => `m${i}`)).length).toBe(8000)
  expect(performance.now() - t).toBeLessThan(1500)
})

test('marks the lines that differ', () => {
  expect(marks('a\nb\nc', 'a\nb\nc')).toEqual([])
  expect(marks('a\nb\nc', 'a\nx\nc')).toEqual([[2, 'changed']])
  expect(marks('a\nb\nc', 'a\nb\nn\nm\nc')).toEqual([
    [3, 'added'],
    [4, 'added'],
  ])
  expect(marks('a\nb\nc', 'a\nc')).toEqual([[2, 'removed']])
  expect(marks('a\nb', 'a')).toEqual([[1, 'removed']])
})
