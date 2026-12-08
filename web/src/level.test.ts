import { expect, test } from 'vitest'
import { isLit, toHsv, toRgb, words } from './level'

test('colors survive the sliders', () => {
  for (const c of [
    { r: 100, g: 0, b: 0 },
    { r: 100, g: 60, b: 20 },
    { r: 0, g: 0, b: 15 },
    { r: 50, g: 50, b: 50 },
    { r: 30, g: 0, b: 60 },
  ]) {
    const { h, s, v } = toHsv(c.r, c.g, c.b)
    const back = toRgb({ h, s, v })
    for (const k of ['r', 'g', 'b'] as const) expect(Math.abs(back[k] - c[k])).toBeLessThanOrEqual(1)
  }
})

test('levels in words', () => {
  expect(words({ kind: 'white', percent: 40, kelvin: 2700 })).toBe('warm white 40%')
  expect(words({ kind: 'color', r: 0, g: 0, b: 15 })).toBe('blue 15%')
  expect(words({ kind: 'color', r: 100, g: 100, b: 100 })).toBe('white 100%')
  expect(isLit({ kind: 'color', r: 0, g: 0, b: 0 })).toBe(false)
})
