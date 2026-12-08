export interface Action {
  id: string
  does: string
  also: [string, string][]
}

export interface Target {
  uuid: string
  name: string
  room: string | null
  kind: 'light' | 'blind' | 'switch' | 'central'
  actions: Action[]
}

export interface Doing {
  target: string
  name: string
  room: string | null
  action: string
  does: string
  also: [string, string][]
  editable: boolean
}

export interface Key {
  uuid: string
  name: string
  acts: Doing[]
  logic: { uuid: string; name: string; to?: string[] }[]
}

export interface Panel {
  id: string
  name: string
  room: string | null
  keys: Key[]
}

export interface Switches {
  panels: Panel[]
  targets: Target[]
}

/** A name, with its room unless that says nothing new. */
export function full(x: { name: string; room: string | null }, room?: string | null): string {
  return !x.room || x.room === room || x.name.toLowerCase().includes(x.room.toLowerCase()) ? x.name : `${x.name}, ${x.room}`
}

/** What a key does, a line for each. */
export function lines(k: Key, room?: string | null): string[] {
  const acts = k.acts.map((a) => [`${full(a, room)}: ${a.does}`, ...a.also.map(([when, does]) => `${when.toLowerCase()}: ${does}`)].join('; '))
  if (k.logic.length) acts.push(acts.length ? 'Also goes through logic' : 'Goes through logic')
  return acts.length ? acts : ['Nothing']
}

export const inUse = (p: Panel) => p.keys.some((k) => k.acts.length || k.logic.length)

/** The targets that fit what somebody types, those of the room first. */
export function pick<T extends { name: string; room: string | null }>(targets: T[], query: string, room: string | null): T[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean)
  return targets
    .filter((t) => words.every((w) => `${t.name} ${t.room ?? ''}`.toLowerCase().includes(w)))
    .sort((a, b) => Number(b.room === room) - Number(a.room === room) || (a.room ?? '').localeCompare(b.room ?? '') || a.name.localeCompare(b.name))
}

export const upper = (s: string) => s[0].toUpperCase() + s.slice(1)
