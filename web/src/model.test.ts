import { expect, test } from 'vitest'
import { alerts, cause, color, cssColor, fmt, isOn, mood, search, state, type Control, type House } from './model'

const part = (type: string, states: string[], more: Partial<Control> = {}): Control => ({
  uuid: type,
  name: type,
  type,
  states: Object.fromEntries(states.map((s) => [s, s])),
  format: null,
  text: null,
  history: false,
  subs: [],
  ...more,
})

test('a light is off in the off mood only', () => {
  const c = part('LightControllerV2', ['activeMoods', 'moodList'])
  const moodList = '[{"id":1,"name":"Dinner"},{"id":778,"name":"Off"}]'
  expect(isOn(c, {})).toBe(undefined)
  expect(state(c, { activeMoods: '[778]', moodList })).toBe('Off')
  expect(state(c, { activeMoods: '[1]', moodList })).toBe('Dinner')
  // set by hand: no mood fits
  expect(state(c, { activeMoods: '[]', moodList })).toBe('On')
  expect(mood(c, { activeMoods: 'broken' })).toBe(undefined)
})

test('blinds', () => {
  const c = part('Jalousie', ['position', 'up', 'down'])
  expect(state(c, { position: 1 })).toBe('Closed')
  expect(state(c, { position: 0 })).toBe('Open')
  expect(state(c, { position: 0.4 })).toBe('40% closed')
  expect(state(c, { position: 0.4, down: 1 })).toBe('Closing')
})

test('number formats', () => {
  expect(fmt(21.46, '%.1f°')).toBe('21.5°')
  expect(fmt(1757.2, '<v> ppm')).toBe('1757 ppm')
  expect(fmt(50, '%.0f%%')).toBe('50%')
  expect(fmt(1.2345, null)).toBe('1.23')
})

test('lamp colors', () => {
  expect(cssColor('temp(100,2500)')).toBe('rgb(255 168 82)')
  expect(cssColor('temp(0,2500)')).toBe(undefined)
  expect(cssColor('hsv(120,100,40)')).toBe('hsl(120 100% 50%)')
  const c = part('LightControllerV2', [], { subs: [part('ColorPickerV2', ['color'])] })
  expect(color(c, { color: 'temp(80,6500)' })).toBe('rgb(214 230 255)')
})

test('causes', () => {
  const a = { control: 'c', ts: 0, what: 'on', triggerType: 'user', trigger: 'anna' }
  expect(cause(a)).toBe('User anna')
  expect(cause({ ...a, trigger: undefined, triggerType: 'logic' })).toBe('By itself')
  const block = { uuid: 'b', title: 'I3', type: 'LoxAIRsensor', device: 'Touch door' }
  expect(cause({ ...a, triggerType: 'control' }, block)).toBe('I3, Touch door')
})

const house: House = {
  name: 'Demo',
  rooms: [{ uuid: 'r', name: 'Küche' }],
  cats: [],
  controls: [
    part('LightControllerV2', [], { name: 'Insel', room: 'r' }),
    part('InfoOnlyAnalog', ['value'], { name: 'CO2', room: 'r', format: '%.0fppm' }),
  ],
  values: { value: 1800 },
  online: true,
}

test('search ignores accents and finds by room', () => {
  expect(search(house, 'kuche insel').map((x) => x.title)).toEqual(['Insel'])
  expect(search(house, 'küche')[0].path).toBe('/room/r')
  expect(search(house, ' ')).toEqual([])
})

test('stale air is worth a look', () => {
  expect(alerts(house).map((a) => a.title)).toEqual(['Stale air: 1800ppm CO2'])
  expect(alerts({ ...house, values: { value: 800 } })).toEqual([])
})
