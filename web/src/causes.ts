// What can switch a control, and where to change it.

import type { Atlas } from './atlas'
import { whenText, type Automations } from './autos'
import { upper, type Key, type Panel, type Switches } from './keys'
import { kindOf, type Activity, type End, type House } from './model'
import type { IconName } from './ui'

export const causeIcon = (a: Activity): IconName =>
  a.triggerType === 'user' ? 'user' : a.triggerType === 'logic' || a.triggerType === 'rule' || a.triggerType === 'automaticRule' ? 'activity' : 'tap'

export interface KeyAt {
  panel: Panel
  key: Key
}

/** One thing that can switch a control. */
export interface Source {
  id: string
  icon: IconName
  title: string
  /** What it does */
  lines: string[]
  /** Where it can change: a key here, or on a page */
  key?: KeyAt
  to?: string
}

/** What an input of a control is for, by its name in the program. */
const INPUT: Record<string, string> = {
  Move: 'Reports motion',
  EnMove: 'Turns the motion automatic off',
  Brightness: 'Reports the brightness',
  On: 'All on',
  Off: 'Off',
  Reset: 'Off',
  InputTrigger: 'Switches it',
  InputTriggerUp: 'Next mood',
  InputTriggerDown: 'Previous mood',
  EndUp: 'Opens it',
  EndDown: 'Closes it',
  Up: 'Up while held',
  Down: 'Down while held',
  EnAutoShade: 'Turns the sun automatic off',
  ReactAutoShade: 'Starts the sun automatic',
  Safety: 'Moves it to safety',
  Wind: 'Reports wind',
  Temp: 'Reports the temperature',
  TempO: 'Reports the temperature outside',
  AlarmClock: 'Alarm clock',
}

export function inputText({ key, logic }: End): string {
  const n = /^(Sel|I)(\d+)$/.exec(key)
  const text = INPUT[key] ?? (n ? `${n[1] === 'Sel' ? 'Mood' : 'Lamp'} ${n[2]}` : `Input ${key}`)
  return logic ? `${text}, through logic` : text
}

export const keysOf = (s?: Switches): KeyAt[] => s?.panels.flatMap((panel) => panel.keys.map((key) => ({ panel, key }))) ?? []

/** What a key does to a control. */
function doesTo(k: Key, uuid: string): string[] {
  return [
    ...k.acts.filter((a) => a.target === uuid).map((a) => upper(a.does)),
    // of a panel with a display
    ...k.logic.filter((l) => l.to?.includes(uuid)).map((l) => l.name),
  ]
}

/** The keys that switch a control. */
export const keysFor = (uuid: string, s?: Switches) => keysOf(s).filter(({ key }) => doesTo(key, uuid).length)

/** Everything that can switch a control: keys first, then automations. */
export function sourcesOf(uuid: string, from: End[], house: House, switches?: Switches, autos?: Automations, atlas?: Atlas): Source[] {
  const keys = keysFor(uuid, switches)
  const out: Source[] = keys.map((k) => ({
    id: k.key.uuid,
    icon: 'switch',
    title: `${k.panel.name}, ${k.key.name}`,
    lines: doesTo(k.key, uuid),
    key: k,
  }))
  const rest: Source[] = []
  for (const e of from) {
    const { block } = e
    if (keys.some(({ key }) => key.uuid === block.uuid)) continue
    const had = rest.find((s) => s.id === block.uuid)
    if (had) {
      const text = inputText(e)
      if (!had.lines.includes(text)) had.lines.push(text)
      continue
    }
    const c = house.controls.find((c) => c.uuid === block.uuid)
    const key = keysOf(switches).find(({ key }) => key.uuid === block.uuid)
    const pulse = autos?.pulses.some((p) => p.uuid === block.uuid)
    rest.push({
      id: block.uuid,
      icon: c ? kindOf(c) : pulse ? 'clock' : key ? 'switch' : block.device ? 'device' : 'other',
      title: c?.name ?? [block.title || block.type, block.device].filter((x, i, all) => x && all.indexOf(x) === i).join(', '),
      lines: [inputText(e)],
      to: pulse ? `/automations#${block.uuid}` : atlas?.pageOf(block.uuid),
    })
  }
  const rules = (autos?.rules ?? [])
    .filter((r) => r.active && r.then.some((d) => d.kind === 'control' && d.target === uuid))
    .map((r): Source => ({ id: r.uuid ?? r.title, icon: 'clock', title: r.title, lines: [whenText(r, autos!)], to: `/automations#${r.uuid}` }))
  return [...out, ...rules, ...rest]
}

/** Where to change what switched a control last. */
export interface Lead {
  label: string
  key?: KeyAt
  to?: string
  /** The settings on the same page */
  settings?: boolean
}

export function leadsOf(a: Activity, uuid: string, trigger: string | undefined, from: End[], settings: boolean, switches?: Switches, autos?: Automations, atlas?: Atlas): Lead[] {
  if (a.triggerType === 'user') return []
  const own: Lead[] = settings ? [{ label: 'Change its settings', settings: true }] : []
  if (!trigger || trigger === uuid) return a.triggerType === 'logic' ? own : []
  if (autos?.rules.some((r) => r.uuid === trigger)) return [{ label: 'Show the automation', to: `/automations#${trigger}` }]
  if (autos?.pulses.some((p) => p.uuid === trigger)) return [{ label: 'Change the time', to: `/automations#${trigger}` }]
  const device = atlas?.deviceOf(trigger)
  const mine = (u: string) => u === trigger || (device?.uuid === trigger && device.parts.includes(u))
  // a device is named without its key
  const keys = keysFor(uuid, switches).filter(({ key }) => mine(key.uuid))
  if (keys.length === 1) return [{ label: 'Change what this key does', key: keys[0] }]
  const to = atlas?.pageOf(trigger)
  const show: Lead[] = to ? [{ label: device ? 'Show the device' : to.startsWith('/logic') ? 'Show the logic' : 'Show it', to }] : []
  const motion = from.some((e) => e.key === 'Move' && mine(e.block.uuid))
  return motion ? [...own.map((l) => ({ ...l, label: 'Change the motion settings' })), ...show] : show
}
