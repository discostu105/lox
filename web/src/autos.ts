export type Cond =
  | { kind: 'time'; at: number }
  | { kind: 'weekday'; days: string[] }
  | { kind: 'sun'; what: string }
  | { kind: 'daylight'; on: boolean }
  | { kind: 'mode'; mode: string; on: boolean }
  | { kind: 'switch'; target: string; on: boolean }
  | { kind: 'weather'; field: string; op: string; value: number }
  | { kind: 'other'; text: string }

export type Do =
  | { kind: 'control'; target: string; command: string }
  | { kind: 'mode'; mode: string; on: boolean }
  | { kind: 'wait'; seconds: number }
  | { kind: 'notify'; subject: string; text: string }
  | { kind: 'other'; text: string }

export interface Rule {
  /** None: only in the app */
  id: string | null
  uuid?: string
  title: string
  active: boolean
  groups: Cond[][]
  then: Do[]
  unclear: string | null
  own: boolean
}

export interface RuleTarget {
  uuid: string
  name: string
  room: string | null
  kind: 'light' | 'blind' | 'switch' | 'central'
  commands: { id: string; does: string }[]
  asks: boolean
}

export interface Span {
  from: number
  to: number
  value: string | null
  activate: boolean
}

export interface Line {
  days: string[]
  times: Span[]
}

export interface Schedule {
  id: string
  timers: string[]
  lines: Line[]
}

export interface Automations {
  editable: boolean
  rules: Rule[]
  schedules: Schedule[]
  timers: string[]
  pulses: { uuid: string; name: string; at: number | null }[]
  modes: string[]
  targets: RuleTarget[]
}

export const DAYS = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun']
const SHORT: Record<string, string> = { mon: 'Mon', tue: 'Tue', wed: 'Wed', thu: 'Thu', fri: 'Fri', sat: 'Sat', sun: 'Sun' }
const WORD: Record<string, string> = { holiday: 'Holidays', vacation: 'Vacation', dayoff: 'Days off', heating: 'Heating period', cooling: 'Cooling period' }

/** Minutes since midnight as `06:30`. */
export const hm = (m: number) => `${String(Math.floor(m / 60)).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`

/** `06:30` as minutes since midnight. */
export function minutes(s: string): number | undefined {
  const m = /^(\d\d?):(\d\d)/.exec(s)
  return m ? Number(m[1]) * 60 + Number(m[2]) : undefined
}

const same = (a: string[], b: string[]) => a.length === b.length && a.every((x, i) => x === b[i])

/** Each day of the week that the words of a schedule stand for, and the rest. */
export function week(days: string[]): { days: string[]; other: string[] } {
  const on = (d: string, i: number) => days.includes(d) || days.includes('daily') || (i < 5 ? days.includes('weekdays') : days.includes('weekend'))
  return { days: DAYS.filter(on), other: days.filter((d) => !DAYS.includes(d) && !['daily', 'weekdays', 'weekend'].includes(d)) }
}

/** The other way around. */
export function short(days: string[]): string[] {
  const d = DAYS.filter((x) => days.includes(x))
  if (d.length === 7) return ['daily']
  if (same(d, DAYS.slice(0, 5))) return ['weekdays']
  if (same(d, DAYS.slice(5))) return ['weekend']
  return d
}

export const dayName = (d: string) => SHORT[d] ?? WORD[d] ?? d

export function dayText(days: string[]): string {
  const { days: d, other } = week(days)
  const s = short(d)
  const words = s[0] === 'daily' ? ['Every day'] : s[0] === 'weekdays' ? ['Mon to Fri'] : s[0] === 'weekend' ? ['Sat and Sun'] : s.map(dayName)
  return [...words, ...other.map(dayName)].join(', ')
}

export const timesText = (l: Line) =>
  l.times.map((t) => `${hm(t.from)} to ${hm(t.to)}${t.value ? ` (${t.value})` : ''}`).join(', ') || 'Off'

const named = (a: Automations, uuid: string) => a.targets.find((t) => t.uuid === uuid)?.name ?? 'Something'

export const SUN: [string, string][] = [
  ['sunrise', 'Sunrise'],
  ['sunset', 'Sunset'],
  ['dawn', 'Dawn'],
  ['dusk', 'Dusk'],
]

const unit = (field: string) => (field === 'wind' ? ' km/h' : '°')

export function condText(c: Cond, a: Automations): string {
  switch (c.kind) {
    case 'time':
      return `At ${hm(c.at)}`
    case 'weekday':
      return dayText(c.days)
    case 'sun':
      return `At ${c.what}`
    case 'daylight':
      return c.on ? 'By day' : 'By night'
    case 'mode':
      return `${c.on ? 'During' : 'Not during'} ${c.mode}`
    case 'switch':
      return `${named(a, c.target)} is ${c.on ? 'on' : 'off'}`
    case 'weather':
      return c.field === 'sunshine' ? (c.value ? 'The sun shines' : 'The sun does not shine') : `${c.field === 'wind' ? 'Wind' : 'Outside'} ${c.op} ${c.value}${unit(c.field)}`
    case 'other':
      return c.text
  }
}

export function doText(d: Do, a: Automations): string {
  switch (d.kind) {
    case 'control': {
      const t = a.targets.find((t) => t.uuid === d.target)
      return `${t?.name ?? 'Something'}: ${t?.commands.find((x) => x.id === d.command)?.does ?? d.command}`
    }
    case 'mode':
      return `${d.mode}: ${d.on ? 'on' : 'off'}`
    case 'wait':
      return `Wait ${d.seconds} s`
    case 'notify':
      return `Message "${d.subject}"`
    case 'other':
      return d.text
  }
}

const lower = (s: string) => (/^(At|By|During|Not|The|Every|Outside|Wind) /.test(s) ? s[0].toLowerCase() + s.slice(1) : s)

/** When a rule does something, in a sentence. */
export const whenText = (r: Pick<Rule, 'groups'>, a: Automations) =>
  r.groups.map((g) => g.map((c, i) => (i ? lower(condText(c, a)) : condText(c, a))).join(', ')).map((g, i) => (i ? lower(g) : g)).join(', or ')

export const thenText = (r: Pick<Rule, 'then'>, a: Automations) => r.then.map((d) => doText(d, a)).join(', ')

/** Seconds as people say them. */
export const span = (s: number) => (s >= 120 && s % 60 === 0 ? `${s / 60} min` : `${s} s`)

export interface Setting {
  key: string
  name: string
  help: string
  unit: string
  min: number
  max: number
  step: number
  flag: boolean
  choices: string[]
  advanced: boolean
  value: number | null
  shared: number
  connected: boolean
}

export function shown(s: Setting, v = s.value): string {
  if (v === null) return ''
  if (s.flag) return v ? 'Yes' : 'No'
  if (s.choices.length) return s.choices[v] ?? String(v)
  if (s.unit === 'clock') return hm(v)
  if (s.unit === 's') return span(v)
  return s.unit === '°' || s.unit === '%' ? `${v}${s.unit}` : `${v} ${s.unit}`.trim()
}
