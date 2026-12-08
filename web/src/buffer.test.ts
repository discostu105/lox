import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { Buffer, type Copy, type Sent } from './buffer'

const kept = new Map<string, Copy>()
let answers: (Sent | Promise<Sent>)[] = []
const sent: string[] = []
const server = {
  send: async (_: string, before: string, after: string): Promise<Sent> => {
    sent.push(`${before} > ${after}`)
    return answers.shift() ?? 'stored'
  },
  keep: (file: string, copy?: Copy) => void (copy ? kept.set(file, copy) : kept.delete(file)),
  kept: (file: string) => kept.get(file),
}
const open = (text = 'a') => new Buffer('x.loxl', text, server)

beforeEach(() => {
  vi.useFakeTimers()
  kept.clear()
  sent.length = 0
  answers = []
})
afterEach(() => {
  vi.useRealTimers()
})

test('stores after a pause in typing', async () => {
  const b = open()
  b.edit('ab')
  await vi.advanceTimersByTimeAsync(500)
  b.edit('abc')
  expect(kept.get('x.loxl')).toEqual({ stored: 'a', text: 'abc' })
  await vi.advanceTimersByTimeAsync(500)
  expect(sent).toEqual([])
  await vi.advanceTimersByTimeAsync(500)
  expect(sent).toEqual(['a > abc'])
  expect(b.pending).toBe(false)
  expect(kept.size).toBe(0)
})

test('what is typed while it stores goes next', async () => {
  const b = open()
  let done = (_: Sent) => {}
  answers = [new Promise((f) => (done = f))]
  b.edit('b')
  const first = b.flush()
  b.edit('c')
  // an older state of the server
  b.incoming('a')
  done('stored')
  await first
  expect([b.stored, b.text]).toEqual(['b', 'c'])
  await vi.advanceTimersByTimeAsync(1000)
  expect(sent).toEqual(['a > b', 'b > c'])
})

test('tries again when the server is away', async () => {
  const b = open()
  answers = [{ error: 'loxli is not reachable.' }]
  b.edit('b')
  await b.flush()
  expect(b.error).toBe('loxli is not reachable.')
  expect(kept.get('x.loxl')?.text).toBe('b')
  await vi.advanceTimersByTimeAsync(5000)
  expect([b.error, b.pending]).toEqual([undefined, false])
})

test('somebody else edits the same file', async () => {
  const b = open()
  answers = [{ now: 'theirs' }]
  b.edit('mine')
  await b.flush()
  expect(b.theirs).toBe('theirs')
  // nothing is sent until somebody chooses
  b.edit('mine too')
  await vi.advanceTimersByTimeAsync(9000)
  expect(sent.length).toBe(1)
  expect(kept.get('x.loxl')?.text).toBe('mine too')
  await b.keepMine()
  expect(sent.at(-1)).toBe('theirs > mine too')
  expect([b.theirs, b.pending]).toEqual([undefined, false])
})

test('their text can be taken over', async () => {
  const b = open()
  const shown: string[] = []
  b.show = (t) => void shown.push(t)
  b.edit('mine')
  b.incoming('theirs')
  expect([b.theirs, b.text, shown]).toEqual(['theirs', 'mine', []])
  b.takeTheirs()
  expect([b.theirs, b.text, shown, b.pending]).toEqual([undefined, 'theirs', ['theirs'], false])
  expect(kept.size).toBe(0)
})

test('a change from elsewhere shows when nothing is typed', () => {
  const b = open()
  const shown: string[] = []
  b.show = (t) => void shown.push(t)
  b.incoming('b')
  b.incoming('b')
  expect([b.text, b.pending, shown]).toEqual(['b', false, ['b']])
})

test('a closed page goes on where it was', async () => {
  kept.set('x.loxl', { stored: 'a', text: 'typed' })
  const b = open()
  expect(b.text).toBe('typed')
  await vi.advanceTimersByTimeAsync(1000)
  expect(sent).toEqual(['a > typed'])

  kept.set('x.loxl', { stored: 'old', text: 'typed' })
  const c = open('new')
  expect([c.text, c.theirs]).toEqual(['typed', 'new'])
})
