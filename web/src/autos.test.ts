import { expect, test } from 'vitest'
import { dayText, hm, minutes, short, shown, thenText, timesText, week, whenText, type Automations, type Setting } from './autos'

const a = { targets: [{ uuid: 'l', name: 'Lamp', room: null, kind: 'light', commands: [{ id: 'reset', does: 'off' }], asks: false }] } as unknown as Automations

test('times', () => {
  expect(hm(390)).toBe('06:30')
  expect(minutes('06:30')).toBe(390)
  expect(minutes('')).toBeUndefined()
})

test('days', () => {
  expect(dayText(['weekdays', 'sat'])).toBe('Mon, Tue, Wed, Thu, Fri, Sat')
  expect(dayText(['daily'])).toBe('Every day')
  expect(week(['weekend', 'holiday'])).toEqual({ days: ['sat', 'sun'], other: ['holiday'] })
  expect(short(['sun', 'sat'])).toEqual(['weekend'])
  expect(dayText(['holiday'])).toBe('Holidays')
})

test('a rule in words', () => {
  const r = {
    groups: [
      [
        { kind: 'sun' as const, what: 'sunset' },
        { kind: 'weekday' as const, days: ['sat', 'sun'] },
      ],
      [{ kind: 'weather' as const, field: 'sunshine', op: 'is', value: 1 }],
    ],
    then: [{ kind: 'control' as const, target: 'l', command: 'reset' }],
  }
  expect(whenText(r, a)).toBe('At sunset, Sat and Sun, or the sun shines')
  expect(thenText(r, a)).toBe('Lamp: off')
})

test('a schedule and settings', () => {
  expect(timesText({ days: ['mon'], times: [] })).toBe('Off')
  const s = { flag: false, choices: [], unit: 's', value: 300 } as unknown as Setting
  expect(shown(s)).toBe('5 min')
  expect(shown({ ...s, unit: '°' })).toBe('300°')
  expect(shown({ ...s, unit: 'clock', value: 65 })).toBe('01:05')
})
