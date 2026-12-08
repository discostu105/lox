// The house as /api/house sends it, and what its values mean.

export type Value = number | string

export interface Part {
  uuid: string
  name: string
  type: string
  states: Record<string, string>
  format: string | null
  text: { on?: string; off?: string } | null
}

export interface Control extends Part {
  room?: string
  cat?: string
  history: boolean
  subs: Part[]
}

export interface Named {
  uuid: string
  name: string
}

export interface House {
  name: string | null
  rooms: Named[]
  cats: Named[]
  controls: Control[]
  values: Record<string, Value>
  online: boolean
  /** After a save */
  restarting?: boolean
}

export interface Activity {
  control: string
  ts: number
  what: string
  trigger?: string
  triggerType: string
  triggerUuid?: string
  impacts?: string[]
}

export interface Block {
  uuid: string
  title: string
  type: string
  key?: string
  page?: string
  room?: string
  device?: string
}

export interface Wiring {
  block: Block
  params: { key: string; text: string }[]
  inputs: { key: string; block: Block }[]
  outputs: { key: string; block: Block }[]
}

/** What is connected to an input or output of a control. */
export interface End {
  key: string
  block: Block
  /** There is logic in between */
  logic: boolean
}

export interface Why {
  wiring: Wiring | null
  triggers: Record<string, Block>
  /** What can switch it */
  from: End[]
  /** What it switches */
  to: End[]
}

export interface Device {
  status: 'ok' | 'offline' | 'missing' | 'not-in-program' | 'serial-changed'
  name: string
  type: string
  place?: string
  /** None: not in the program */
  uuid?: string
  serial?: string
  firmware?: string
}

export interface SourceFile {
  name: string
  text: string
}

export type Kind = 'light' | 'blind' | 'climate' | 'sensor' | 'switch' | 'energy' | 'other'

const KINDS: Record<string, Kind> = {
  LightController: 'light',
  LightControllerV2: 'light',
  Dimmer: 'light',
  ColorPicker: 'light',
  ColorPickerV2: 'light',
  Jalousie: 'blind',
  IRoomController: 'climate',
  IRoomControllerV2: 'climate',
  InfoOnlyAnalog: 'sensor',
  InfoOnlyDigital: 'sensor',
  PresenceDetector: 'sensor',
  SmokeAlarm: 'sensor',
  Switch: 'switch',
  Pushbutton: 'switch',
  Meter: 'energy',
  EFM: 'energy',
}

export const kindOf = (c: Part): Kind => KINDS[c.type] ?? 'other'

/** The mood the Miniserver uses for "all off". */
const MOOD_OFF = 778

type Values = House['values']

const num = (c: Part, state: string, v: Values): number | undefined => {
  const x = v[c.states[state]]
  return typeof x === 'number' ? x : undefined
}

function list(c: Part, state: string, v: Values): unknown[] | undefined {
  const x = v[c.states[state]]
  if (typeof x !== 'string') return undefined
  try {
    const l: unknown = JSON.parse(x)
    return Array.isArray(l) ? l : undefined
  } catch {
    return undefined
  }
}

/** Whether a light or switch is on; undefined while its state is unknown. */
export function isOn(c: Part, v: Values): boolean | undefined {
  if (c.states.activeMoods) {
    const moods = list(c, 'activeMoods', v)
    return moods && !(moods.length === 1 && moods[0] === MOOD_OFF)
  }
  const x = num(c, 'active', v) ?? num(c, 'position', v)
  return x === undefined ? undefined : x > 0
}

/** The active mood's name, when it is exactly one. */
export function mood(c: Part, v: Values): string | undefined {
  const active = list(c, 'activeMoods', v)
  if (active?.length !== 1 || active[0] === MOOD_OFF) return undefined
  const moods = list(c, 'moodList', v) as { id: number; name: string }[] | undefined
  return moods?.find((m) => m.id === active[0])?.name
}

/** The color a light shows, as CSS. */
export function color(c: Control, v: Values): string {
  for (const s of [c, ...c.subs]) {
    const x = v[s.states.color]
    const css = typeof x === 'string' ? cssColor(x) : undefined
    if (css) return css
  }
  return '#ffd79a'
}

export function cssColor(s: string): string | undefined {
  const t = /^temp\((\d+),(\d+)\)$/.exec(s)
  if (t) return Number(t[1]) > 0 ? kelvin(Number(t[2])) : undefined
  const h = /^hsv\((\d+),(\d+),(\d+)\)$/.exec(s)
  if (!h || Number(h[3]) === 0) return undefined
  // the lamp's own brightness is not the color's lightness
  return `hsl(${h[1]} 100% ${100 - Number(h[2]) / 2}%)`
}

const WARMTH: [number, number[]][] = [
  [2500, [255, 168, 82]],
  [3500, [255, 203, 145]],
  [4700, [255, 232, 208]],
  [6500, [214, 230, 255]],
]

export function kelvin(k: number): string {
  let i = WARMTH.findIndex(([w]) => k <= w)
  if (i < 0) i = WARMTH.length - 1
  if (i === 0) i = 1
  const [a, ca] = WARMTH[i - 1]
  const [b, cb] = WARMTH[i]
  const t = Math.min(1, Math.max(0, (k - a) / (b - a)))
  return `rgb(${ca.map((x, j) => Math.round(x + (cb[j] - x) * t)).join(' ')})`
}

/** How far a blind is closed, 0 to 1. */
export const closed = (c: Part, v: Values) => num(c, 'position', v)

/** A number in a Loxone format: `%.1f°` or `<v.1> ppm`. */
export function fmt(x: number, format: string | null): string {
  const m = /%(?:\.(\d+))?[fd]|<v(?:\.(\d+))?>/.exec(format ?? '')
  if (!m || !format) return String(Math.round(x * 100) / 100)
  const n = x.toFixed(Number(m[1] ?? m[2] ?? 0))
  return (format.slice(0, m.index) + n + format.slice(m.index + m[0].length)).replace(/%%/g, '%').trim()
}

/** What a control does now, in a word or two. */
export function state(c: Control, v: Values): string {
  switch (kindOf(c)) {
    case 'light': {
      const on = isOn(c, v)
      return on === undefined ? '' : on ? (mood(c, v) ?? 'On') : 'Off'
    }
    case 'switch': {
      const on = isOn(c, v)
      return on === undefined ? '' : on ? 'On' : 'Off'
    }
    case 'blind': {
      if (num(c, 'up', v)) return 'Opening'
      if (num(c, 'down', v)) return 'Closing'
      const p = closed(c, v)
      if (p === undefined) return ''
      return p >= 0.99 ? 'Closed' : p <= 0.01 ? 'Open' : `${Math.round(p * 100)}% closed`
    }
    case 'climate': {
      const t = num(c, 'tempActual', v)
      return t === undefined ? '' : `${t.toFixed(1)}°`
    }
    case 'energy': {
      const p = num(c, 'actual', v) ?? num(c, 'Ppwr', v)
      return p === undefined ? '' : fmt(p, c.format?.includes('%') || c.format?.includes('<') ? c.format : '%.2f kW')
    }
    case 'sensor': {
      if (c.type === 'InfoOnlyDigital') {
        const on = num(c, 'active', v)
        return on === undefined ? '' : on ? c.text?.on || 'On' : c.text?.off || 'Off'
      }
      if (c.type === 'SmokeAlarm') return num(c, 'level', v) ? 'Alarm' : 'Quiet'
      if (c.type === 'PresenceDetector') return num(c, 'active', v) ? 'Someone there' : 'Nobody there'
      const x = num(c, 'value', v)
      return x === undefined ? '' : fmt(x, c.format)
    }
    default:
      return ''
  }
}

export const inRoom = (h: House, room: string) => h.controls.filter((c) => c.room === room)

/** The rooms with something in them, by name. */
export function rooms(h: House): Named[] {
  const used = new Set(h.controls.map((c) => c.room))
  return h.rooms.filter((r) => used.has(r.uuid)).sort((a, b) => byName(a, b))
}

export const byName = (a: { name: string }, b: { name: string }) =>
  a.name.localeCompare(b.name, undefined, { numeric: true })

/** A room's temperature: its climate control, else its thermometer. */
export function temperature(h: House, room: string): string | undefined {
  const cs = inRoom(h, room)
  const c =
    cs.find((c) => kindOf(c) === 'climate') ??
    cs.find((c) => c.type === 'InfoOnlyAnalog' && c.format?.includes('°'))
  return (c && state(c, h.values)) || undefined
}

export interface Alert {
  title: string
  room?: string
  control: string
}

/** What someone at home would want to know. */
export function alerts(h: House): Alert[] {
  const out: Alert[] = []
  for (const c of h.controls) {
    if (c.type === 'SmokeAlarm' && num(c, 'level', h.values))
      out.push({ title: `${c.name}: alarm`, room: c.room, control: c.uuid })
    if (c.type === 'InfoOnlyAnalog' && c.format?.includes('ppm')) {
      const x = num(c, 'value', h.values)
      if (x !== undefined && x > 1400) out.push({ title: `Stale air: ${fmt(x, c.format)} ${c.name}`, room: c.room, control: c.uuid })
    }
  }
  return out
}

/** What switched a control, for people. */
export function cause(a: Activity, trigger?: Block): string {
  if (trigger) {
    const place = trigger.device ?? trigger.room
    return place && place !== trigger.title ? `${trigger.title}, ${place}` : trigger.title
  }
  if (a.trigger) return a.triggerType === 'user' ? `User ${a.trigger}` : a.trigger
  return a.triggerType === 'logic' ? 'By itself' : 'Unknown'
}

/** The controls, rooms that match every word typed. */
export function search(h: House, query: string, max = 6): { title: string; sub: string; path: string; kind: Kind | 'room' }[] {
  const words = fold(query).split(/\s+/).filter(Boolean)
  if (!words.length) return []
  const room = new Map(h.rooms.map((r) => [r.uuid, r.name]))
  const all = [
    ...rooms(h).map((r) => ({ title: r.name, sub: 'Room', path: `/room/${r.uuid}`, kind: 'room' as const })),
    ...h.controls.map((c) => ({
      title: c.name,
      sub: room.get(c.room ?? '') ?? '',
      path: `/control/${c.uuid}`,
      kind: kindOf(c),
    })),
  ]
  const first = fold(query).trim()
  return all
    .filter((x) => words.every((w) => fold(`${x.title} ${x.sub}`).includes(w)))
    .sort((a, b) => Number(fold(b.title).startsWith(first)) - Number(fold(a.title).startsWith(first)))
    .slice(0, max)
}

export const fold = (s: string) =>
  s
    .toLowerCase()
    .replace(/ß/g, 'ss')
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '')
