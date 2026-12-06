import { expect, test } from 'vitest'
import { diff, marks } from './diff'

const lines = (n: number, f = (i: number) => `l${i}`) => Array.from({ length: n }, (_, i) => f(i)).join('\n')

test('a diff with context', () => {
  const b = lines(20).replace('l10', 'x')
  expect(diff(lines(20), b).map((l) => `${l.kind[0]}${l.text}`)).toEqual(['sl8', 'sl9', 'rl10', 'ax', 'sl11', 'sl12'])
  const two = diff(lines(20), b.replace('l2\n', 'y\n'))
  expect(two.filter((l) => l.kind === 'gap').length).toBe(1)
  expect(diff('a\n', 'a')).toEqual([])
})

test('a long file is compared quickly', () => {
  const t = performance.now()
  const long = lines(8000)
  expect(diff(long, long.replace('l4000', 'x')).length).toBe(6)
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
