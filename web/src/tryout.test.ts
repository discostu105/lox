import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { Level } from './level'
import { Tryout } from './tryout'

const dim = (percent: number): Record<string, Level> => ({ 1: { kind: 'dim', percent } })

beforeEach(() => void vi.useFakeTimers())
afterEach(() => void vi.useRealTimers())

function tryout(fail?: string) {
  const said: string[] = []
  const errors: string[] = []
  const t = new Tryout(
    'L',
    (m) => errors.push(m),
    async (method, path, body) => {
      const percent = (body as { levels: Record<string, { percent: number }> } | undefined)?.levels[1].percent
      said.push([method, path, percent].filter((x) => x !== undefined).join(' '))
      if (method === fail) throw new Error('no')
      return { id: 'x' }
    },
  )
  return { t, said, errors }
}

test('sends the newest, not everything', async () => {
  const { t, said } = tryout()
  for (let i = 1; i <= 50; i++) {
    t.set(dim(i))
    await vi.advanceTimersByTimeAsync(10)
  }
  await vi.advanceTimersByTimeAsync(1000)
  expect(said[0]).toBe('POST try/L')
  expect(said.length).toBeLessThan(6)
  expect(said.at(-1)).toBe('PUT try/x 50')
  t.end()
  t.end()
  await vi.advanceTimersByTimeAsync(60_000)
  expect(said.filter((s) => s.startsWith('DELETE'))).toEqual(['DELETE try/x'])
  expect(said.at(-1)).toBe('DELETE try/x')
})

test('says that it is still there', async () => {
  const { t, said } = tryout()
  t.set(dim(5))
  await vi.advanceTimersByTimeAsync(31_000)
  expect(said).toEqual(['POST try/L', 'PUT try/x 5', 'PUT try/x 5', 'PUT try/x 5'])
  t.end()
})

test('ends at once, also while it begins', async () => {
  const { t, said } = tryout()
  t.set(dim(5))
  t.end()
  await vi.advanceTimersByTimeAsync(1000)
  expect(said).toEqual(['POST try/L', 'DELETE try/x'])
})

test('a failure ends it', async () => {
  const { t, said, errors } = tryout('PUT')
  t.set(dim(5))
  await vi.advanceTimersByTimeAsync(60_000)
  expect(errors).toEqual(['no'])
  expect(said).toEqual(['POST try/L', 'PUT try/x 5', 'DELETE try/x'])
})
