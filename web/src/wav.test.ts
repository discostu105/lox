import { expect, test } from 'vitest'
import { Listener, wav } from './wav'

test('a WAV file', () => {
  const w = wav(new Float32Array([0, 1, -2]))
  expect(w.length).toBe(50)
  expect(String.fromCharCode(...w.slice(0, 4), ...w.slice(8, 12))).toBe('RIFFWAVE')
  const d = new DataView(w.buffer)
  expect(d.getUint32(24, true)).toBe(16000)
  expect([44, 46, 48].map((i) => d.getInt16(i, true))).toEqual([0, 32767, -32767])
})

/** What it says in the end, and when. */
function listen(loud: (ms: number) => number) {
  const l = new Listener()
  for (let t = 0; t < 90_000; t += 100) {
    const is = l.hear(t, loud(t))
    if (is !== 'go on') return [is, t]
  }
}

test('a pause ends it, also in a noisy room', () => {
  for (const noise of [0.001, 0.02]) {
    const [is, at] = listen((t) => (t > 1000 && t < 4000 ? 0.15 : noise))!
    expect(is).toBe('done')
    expect(at).toBeGreaterThan(5000)
    expect(at).toBeLessThan(6500)
  }
})

test('a short pause does not', () => {
  expect(listen((t) => (t > 1000 && t < 8000 && t % 1500 < 700 ? 0.15 : 0.001))![1]).toBeGreaterThan(8000)
})

test('silence, and somebody who does not stop', () => {
  expect(listen(() => 0.001)![0]).toBe('nothing')
  expect(listen((t) => (t % 500 ? 0.2 : 0.01))![1]).toBeGreaterThan(50_000)
})
