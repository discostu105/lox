import { expect, test } from 'vitest'
import { Atlas } from './atlas'
import type { Automations } from './autos'
import { leadsOf, sourcesOf } from './causes'
import type { Switches } from './keys'
import type { Activity, Control, End, House } from './model'

const light = { uuid: 'light', name: 'Lamp', type: 'LightControllerV2', room: 'r', states: {}, subs: [] } as unknown as Control
const house = { rooms: [{ uuid: 'r', name: 'Hall' }], controls: [light] } as unknown as House
const act = { target: 'light', name: 'Lamp', room: 'Hall', action: 'NextMood', does: 'next mood', also: [], editable: true }
const switches = {
  panels: [
    { id: 'touch', name: 'Touch', room: 'Hall', keys: [{ uuid: 'k1', name: 'Key 1', acts: [act as never], logic: [] }, { uuid: 'k2', name: 'Key 2', acts: [], logic: [] }] },
    { id: 'flex', name: 'Flex', room: 'Hall', keys: [{ uuid: 'f1', name: 'Key 1', acts: [], logic: [{ uuid: 'f1', name: 'On the panel itself: Lamp (toggle)', to: ['light'] }] }] },
  ],
  targets: [],
} as unknown as Switches
const autos = {
  rules: [{ id: 'x', uuid: 'rule', title: 'Evening', active: true, groups: [[{ kind: 'time', at: 1200 }]], then: [{ kind: 'control', target: 'light', command: 'On' }], unclear: null, own: true }],
  pulses: [{ uuid: 'pulse', name: 'Morning', at: 400 }],
  targets: [],
} as unknown as Automations
const atlas = new Atlas(
  {
    things: [],
    refs: {},
    pages: [],
    devices: [
      { uuid: 'touch', title: 'Touch', room: 'Hall', parts: ['k1', 'k2'] },
      { uuid: 'eye', title: 'Eye', room: 'Hall', parts: ['motion'] },
    ],
  },
  house,
)
const end = (key: string, uuid: string, device?: string): End => ({ key, block: { uuid, title: uuid, type: 'X', device }, logic: false })
const from = [end('InputTriggerUp', 'k1', 'Touch'), end('Move', 'motion', 'Eye'), end('Sel2', 'pulse')]

test('what can switch a light', () => {
  const s = sourcesOf('light', from, house, switches, autos, atlas)
  expect(s.map((x) => [x.title, x.lines, x.to ?? x.key?.key.uuid])).toEqual([
    ['Touch, Key 1', ['Next mood'], 'k1'],
    ['Flex, Key 1', ['On the panel itself: Lamp (toggle)'], 'f1'],
    ['Evening', ['At 20:00'], '/automations#rule'],
    ['motion, Eye', ['Reports motion'], '/device/eye'],
    ['pulse', ['Mood 2'], '/automations#pulse'],
  ])
})

test('from what happened to where it can change', () => {
  const leads = (triggerType: string, trigger?: string) =>
    leadsOf({ triggerType } as Activity, 'light', trigger, from, true, switches, autos, atlas).map((l) => l.key?.key.uuid ?? l.to ?? 'settings')
  // the device is known, but not which of its keys
  expect(leads('device', 'touch')).toEqual(['k1'])
  expect(leads('control', 'k1')).toEqual(['k1'])
  expect(leads('device', 'eye')).toEqual(['settings', '/device/eye'])
  expect(leads('automaticRule', 'rule')).toEqual(['/automations#rule'])
  expect(leads('control', 'pulse')).toEqual(['/automations#pulse'])
  expect(leads('logic')).toEqual(['settings'])
  expect(leads('user', 'somebody')).toEqual([])
})

test('devices are found, and are in their room', () => {
  expect(atlas.find(house, [], 'eye').map((f) => f.path)).toEqual(['/device/eye'])
  expect(atlas.devicesIn('r').map((d) => d.uuid)).toEqual(['touch', 'eye'])
  expect(atlas.ways(atlas.at(['device', 'eye'], '')!.subject)).toMatchObject({ title: 'Eye', control: '/device/eye', room: 'r' })
})
