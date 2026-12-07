// What a lamp does in a mood, as /api/moods sends it.

import { kelvin } from './model'

export type Level =
  | { kind: 'off' }
  | { kind: 'on' }
  | { kind: 'dim'; percent: number }
  | { kind: 'color'; r: number; g: number; b: number }
  | { kind: 'white'; percent: number; kelvin: number }
  | { kind: 'raw'; value: number }

export interface Circuit {
  n: number
  name: string
  kind: 'switch' | 'dimmer' | 'color' | 'full'
}

export interface Mood {
  name: string
  levels: Record<string, Level>
  fixed: boolean
}

export interface LightMoods {
  circuits: Circuit[]
  moods: Mood[]
  shared: number
  linked: boolean
}

export interface Hsv {
  h: number
  s: number
  v: number
}

/** Hue 0 to 360, the rest in percent, as are the channels. */
export function toHsv(r: number, g: number, b: number): Hsv {
  const v = Math.max(r, g, b)
  const d = v - Math.min(r, g, b)
  if (!v || !d) return { h: 0, s: 0, v }
  const h = v === r ? (g - b) / d : v === g ? (b - r) / d + 2 : (r - g) / d + 4
  return { h: Math.round(((h + 6) % 6) * 60), s: Math.round((d / v) * 100), v }
}

export function toRgb({ h, s, v }: Hsv): { r: number; g: number; b: number } {
  const f = (n: number) => {
    const k = (n + h / 60) % 6
    return Math.round(v * (1 - (s / 100) * Math.max(0, Math.min(k, 4 - k, 1))))
  }
  return { r: f(5), g: f(3), b: f(1) }
}

/** Its color at full brightness, and how bright it is, 0 to 1. */
export function glow(l: Level): { color: string; bright: number } {
  switch (l.kind) {
    case 'off':
    case 'raw':
      return { color: 'transparent', bright: 0 }
    case 'on':
      return { color: '#ffd79a', bright: 1 }
    case 'dim':
      return { color: '#ffd79a', bright: l.percent / 100 }
    case 'white':
      return { color: kelvin(l.kelvin), bright: l.percent / 100 }
    case 'color': {
      const { h, s, v } = toHsv(l.r, l.g, l.b)
      return { color: `hsl(${h} 100% ${100 - s / 2}%)`, bright: v / 100 }
    }
  }
}

const HUES = ['red', 'orange', 'yellow', 'lime', 'green', 'mint', 'turquoise', 'sky blue', 'blue', 'violet', 'magenta', 'pink']

export function words(l: Level): string {
  switch (l.kind) {
    case 'off':
      return 'off'
    case 'on':
      return 'on'
    case 'dim':
      return `${l.percent}%`
    case 'white':
      return l.percent ? `${warmth(l.kelvin)} ${l.percent}%` : 'off'
    case 'color': {
      const { h, s, v } = toHsv(l.r, l.g, l.b)
      return v ? `${s < 10 ? 'white' : (s < 50 ? 'pale ' : '') + HUES[Math.round(h / 30) % 12]} ${v}%` : 'off'
    }
    case 'raw':
      return 'a special value'
  }
}

export const warmth = (k: number) => (k < 3000 ? 'warm white' : k < 4500 ? 'neutral white' : 'cool white')

/** The level a lamp starts with when it is switched on. */
export function fresh(kind: Circuit['kind']): Level {
  return kind === 'switch'
    ? { kind: 'on' }
    : kind === 'dimmer'
      ? { kind: 'dim', percent: 100 }
      : kind === 'color'
        ? { kind: 'color', r: 100, g: 60, b: 20 }
        : { kind: 'white', percent: 100, kelvin: 2700 }
}

export const isLit = (l: Level | undefined) =>
  !!l && l.kind !== 'off' && !(l.kind === 'dim' && !l.percent) && !(l.kind === 'white' && !l.percent) && !(l.kind === 'color' && !l.r && !l.g && !l.b)
