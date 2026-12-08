import { expect, test } from 'vitest'
import { isWish, patch, waiting, type Message } from './chat'

test('a wish is not a name', () => {
  expect(isWish('hall', 1)).toBe(false)
  expect(isWish('hall light', 2)).toBe(false)
  expect(isWish('xyz', 0)).toBe(false)
  expect(isWish('hall warmer', 0)).toBe(true)
  expect(isWish('make the hall warmer', 1)).toBe(true)
  expect(isWish('hall light?', 1)).toBe(true)
})

test('a message replaces or follows the others', () => {
  const m = (text: string): Message => ({ role: 'user', ts: 0, parts: [{ kind: 'text', text }], status: 'done', note: null, change: null })
  const c = { id: 'a', messages: [m('1'), m('2')] }
  expect(patch(c, 1, m('x'))?.messages.map((m) => m.parts[0].text)).toEqual(['1', 'x'])
  expect(patch(c, 2, m('x'))?.messages.length).toBe(3)
  // one in between is missing
  expect(patch(c, 3, m('x'))).toBe(undefined)
})

test('the last change that waits is the one to apply', () => {
  const m = (can_undo?: boolean): Message => ({
    role: 'assistant',
    ts: 0,
    parts: [],
    status: 'done',
    note: null,
    change: can_undo === undefined ? null : { changes: { lights: [], groups: [], other: [] }, careful: false, undone: false, can_undo },
  })
  expect(waiting([m(), m(true), m(true), m(false), m()])).toBe(2)
  expect(waiting([m(), m(false)])).toBe(-1)
})
