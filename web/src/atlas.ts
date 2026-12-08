// Where everything is, in all three views: as a control or room, on a page of
// Loxone Config, and in the source.

import { linesAt, sourcePath, type Lines } from './files'
import type { House } from './model'

/** As /api/map sends it. */
export interface WorldMap {
  things: Thing[]
  /** References on pages, and what they stand for */
  refs: Record<string, string>
  pages: { uuid: string; title: string; file?: string; line?: number }[]
}

export interface Thing {
  uuid: string
  title: string
  /** The room's name */
  room?: string
  page?: string
  /** The reference to it on that page, if it is not there itself */
  by?: string
  file?: string
  /** Its definition first */
  lines?: Lines[]
}

export type View = 'control' | 'logic' | 'source'

/** What a page of lox is about. */
export type Subject = { kind: 'thing' | 'room' | 'page' | 'file'; id: string }

/** Where a subject is in each view. */
export interface Ways {
  title: string
  /** The room's UUID */
  room?: string
  /** It is a room, or only its room can be shown */
  isRoom: boolean
  control?: string
  logic?: string
  source?: string
}

export interface Count {
  id: string
  title: string
  blocks: number
  /** The first line there */
  line?: number
}

export class Atlas {
  private byId: Map<string, Thing>
  private rooms: Map<string, string>
  private controls: Map<string, House['controls'][0]>

  constructor(
    private map: WorldMap,
    private house: Pick<House, 'rooms' | 'controls'>,
  ) {
    this.byId = new Map(map.things.map((t) => [t.uuid, t]))
    this.rooms = new Map(house.rooms.map((r) => [r.name, r.uuid]))
    this.controls = new Map(house.controls.map((c) => [c.uuid, c]))
  }

  /** The block a reference on a page stands for. */
  real = (uuid: string) => this.map.refs[uuid] ?? uuid

  /** What an address is about, and how it shows it. `line` is the cursor's. */
  at(path: string[], hash: string, line?: number): { subject: Subject; view: View } | undefined {
    const [page, id, sub] = path
    if (!id) return
    if (page === 'control') return { subject: { kind: 'thing', id }, view: 'control' }
    if (page === 'room') return { subject: { kind: 'room', id }, view: sub === 'logic' || sub === 'source' ? sub : 'control' }
    if (page === 'logic') {
      const [block] = decode(hash.slice(1)).split(' ')
      const known = this.byId.has(this.real(block)) || this.controls.has(this.real(block))
      return { subject: known ? { kind: 'thing', id: this.real(block) } : { kind: 'page', id }, view: 'logic' }
    }
    if (page === 'source') {
      const file = path.slice(1).join('/')
      const at = line ?? linesAt(hash)?.[0]
      const t = at && this.thingAt(file, at)
      return { subject: t ? { kind: 'thing', id: t.uuid } : { kind: 'file', id: file }, view: 'source' }
    }
  }

  /** The block that a line is about. */
  thingAt(file: string, line: number): Thing | undefined {
    let best: Thing | undefined
    let size = Infinity
    for (const t of this.map.things) {
      if (t.file !== file) continue
      for (const [a, b] of t.lines ?? []) {
        if (line < a || line > b) continue
        // of several in one place, the one in the app
        const s = b - a + (this.controls.has(t.uuid) ? 0 : 0.5)
        if (s < size) [best, size] = [t, s]
      }
    }
    return best
  }

  ways({ kind, id }: Subject): Ways {
    if (kind === 'room') {
      const room = this.house.rooms.find((r) => r.uuid === id)
      return {
        title: room?.name ?? '',
        room: id,
        isRoom: true,
        control: `/room/${id}`,
        logic: this.pagesOf(id).length ? `/room/${id}/logic` : undefined,
        source: this.filesOf(id).length ? `/room/${id}/source` : undefined,
      }
    }
    if (kind === 'thing') {
      const t = this.byId.get(id)
      const c = this.controls.get(id)
      const room = c?.room ?? this.rooms.get(t?.room ?? '')
      return {
        title: c?.name ?? t?.title ?? '',
        room,
        isRoom: !c,
        control: c ? `/control/${id}` : room && `/room/${room}`,
        logic: t?.page && `/logic/${t.page}#${t.by ?? id}`,
        source: t?.file && sourcePath(t.file, t.lines?.[0]),
      }
    }
    const page = this.map.pages.find((p) => (kind === 'page' ? p.uuid === id : p.file === id))
    const here = this.map.things.filter((t) => (kind === 'page' ? t.page === id && !t.by : t.file === id))
    const room = this.rooms.get(most(here.map((t) => t.room)) ?? '')
    const on = page?.uuid ?? most(here.map((t) => t.page))
    const file = kind === 'file' ? id : (page?.file ?? most(here.map((t) => t.file)))
    return {
      title: page?.title ?? '',
      room,
      isRoom: true,
      control: room && `/room/${room}`,
      logic: on && `/logic/${on}`,
      source: file && sourcePath(file, kind === 'page' && page?.line ? [page.line, page.line] : undefined),
    }
  }

  /** The pages with blocks of a room, most of them first. */
  pagesOf(room: string): Count[] {
    const all = this.of(room).filter((t) => t.page)
    const own = all.filter((t) => !t.by)
    // a room may have only sensors, which other pages use
    return count(own.length ? own : all, (t) => t.page!).map((c) => ({ ...c, title: this.map.pages.find((p) => p.uuid === c.id)?.title ?? '' }))
  }

  /** The files with blocks of a room: its logic first, then its devices. */
  filesOf(room: string): Count[] {
    const own = this.of(room).filter((t) => t.file)
    const logic = (c: Count) => own.filter((t) => t.file === c.id && t.page && !t.by).length
    const files = count(own, (t) => t.file!).sort((a, b) => logic(b) - logic(a))
    return files.map((c) => ({
      ...c,
      line: Math.min(...own.filter((t) => t.file === c.id).flatMap((t) => (t.lines ?? []).map((l) => l[0]))),
    }))
  }

  private of(room: string): Thing[] {
    return this.map.things.filter((t) => (this.controls.get(t.uuid)?.room ?? this.rooms.get(t.room ?? '')) === room)
  }
}

function count(things: Thing[], by: (t: Thing) => string): Count[] {
  const n = new Map<string, number>()
  for (const t of things) n.set(by(t), (n.get(by(t)) ?? 0) + 1)
  return [...n].map(([id, blocks]) => ({ id, title: id, blocks })).sort((a, b) => b.blocks - a.blocks)
}

function most(all: (string | undefined)[]): string | undefined {
  const n = new Map<string, number>()
  for (const x of all) if (x) n.set(x, (n.get(x) ?? 0) + 1)
  return [...n].sort((a, b) => b[1] - a[1])[0]?.[0]
}

function decode(s: string): string {
  try {
    return decodeURIComponent(s)
  } catch {
    return s
  }
}
