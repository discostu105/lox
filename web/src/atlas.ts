// Where everything is, in all three views: as a control or room, on a page of
// Loxone Config, and in the source.

import { createContext, useContext } from 'react'
import { base, grep, linesAt, sourcePath, type Lines } from './files'
import { fold, search, type House, type Kind, type SourceFile } from './model'

/** As /api/map sends it. */
export interface WorldMap {
  things: Thing[]
  /** References on pages, and what they stand for */
  refs: Record<string, string>
  pages: { uuid: string; title: string; file?: string; line?: number }[]
  devices?: MapDevice[]
}

export interface MapDevice {
  uuid: string
  title: string
  /** The room's name */
  room?: string
  /** Its inputs and outputs */
  parts: string[]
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
  /** What the unsaved changes do to it */
  status?: 'new' | 'changed'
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
  /** It is a device, or a part of one */
  isDevice?: boolean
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

/** Something found by its name or its source. */
export interface Found {
  title: string
  sub: string
  path: string
  kind: Kind | 'room' | 'logic' | 'code' | 'device'
}

export class Atlas {
  private byId: Map<string, Thing>
  private rooms: Map<string, string>
  private controls: Map<string, House['controls'][0]>
  private devices = new Map<string, MapDevice>()

  constructor(
    private map: WorldMap,
    private house: Pick<House, 'rooms' | 'controls'>,
  ) {
    this.byId = new Map(map.things.map((t) => [t.uuid, t]))
    this.rooms = new Map(house.rooms.map((r) => [r.name, r.uuid]))
    this.controls = new Map(house.controls.map((c) => [c.uuid, c]))
    for (const d of map.devices ?? []) for (const u of [d.uuid, ...d.parts]) this.devices.set(u, d)
  }

  /** The block a reference on a page stands for. */
  real = (uuid: string) => this.map.refs[uuid] ?? uuid

  /** The device that something is, or is a part of. */
  deviceOf = (uuid: string): MapDevice | undefined => this.devices.get(uuid)

  devicesIn(room: string): MapDevice[] {
    return (this.map.devices ?? []).filter((d) => d.room && this.rooms.get(d.room) === room)
  }

  /** The page of something: to use it, else where it is in the logic. */
  pageOf(uuid: string): string | undefined {
    if (this.controls.has(uuid)) return `/control/${uuid}`
    const d = this.deviceOf(uuid)
    return d ? `/device/${d.uuid}` : this.ways({ kind: 'thing', id: uuid }).logic
  }

  /** What an address is about, and how it shows it. `line` is the cursor's. */
  at(path: string[], hash: string, line?: number): { subject: Subject; view: View } | undefined {
    const [page, id, sub] = path
    if (!id) return
    if (page === 'control' || page === 'device') return { subject: { kind: 'thing', id }, view: 'control' }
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
      const d = c ? undefined : this.deviceOf(id)
      const room = c?.room ?? this.rooms.get(t?.room ?? d?.room ?? '')
      return {
        title: c?.name ?? t?.title ?? (d?.uuid === id ? d.title : ''),
        room,
        isRoom: !c && !d,
        ...(d && { isDevice: true }),
        control: c ? `/control/${id}` : d ? `/device/${d.uuid}` : room && `/room/${room}`,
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

  /** Whether something has unsaved changes. */
  changed = (uuid: string) => !!this.byId.get(uuid)?.status

  /** Whether something in a room has. */
  changedIn = (room: string) => this.of(room).some((t) => t.status)

  /** Everything that fits what was typed: in the app, in Loxone Config, in the
   * source. Things open the way the user looks at things now. */
  find(house: House, files: SourceFile[], query: string, view: View = 'control'): Found[] {
    const words = fold(query).split(/\s+/).filter(Boolean)
    if (!words.length) return []
    const fits = (...text: (string | undefined)[]) => words.every((w) => fold(text.join(' ')).includes(w))
    const seen: Thing[] = []
    const names = search(house, query, 4).map((f): Found => {
      const [, kind, id] = f.path.split('/')
      const t = this.byId.get(id)
      if (t) seen.push(t)
      const ways = this.ways({ kind: kind === 'room' ? 'room' : 'thing', id })
      return { ...f, path: ways[view] ?? f.path }
    })
    const pages = this.map.pages
      .filter((p) => fits(p.title))
      .slice(0, 1)
      .map((p): Found => ({ title: p.title, sub: 'Page of Loxone Config', path: `/logic/${p.uuid}`, kind: 'logic' }))
    const devices = (this.map.devices ?? [])
      .filter((d) => fits(d.title, d.room))
      .slice(0, 2)
      .map((d): Found => {
        const t = this.byId.get(d.uuid)
        if (t) seen.push(t)
        const path = (view !== 'control' && this.ways({ kind: 'thing', id: d.uuid })[view]) || `/device/${d.uuid}`
        return { title: d.title, sub: ['Device', d.room].filter(Boolean).join(', '), path, kind: 'device' }
      })
    const blocks = this.map.things
      .filter((t) => !this.controls.has(t.uuid) && this.deviceOf(t.uuid)?.uuid !== t.uuid && fits(t.title, t.room, this.page(t)))
      // the words may all be in the name of its page
      .filter((t) => words.some((w) => fold(t.title).includes(w)))
      .slice(0, 2)
      .flatMap((t): Found[] => {
        const ways = this.ways({ kind: 'thing', id: t.uuid })
        const path = view === 'source' ? (ways.source ?? ways.logic) : (ways.logic ?? ways.source)
        if (!path) return []
        seen.push(t)
        return [{ title: t.title, sub: [this.page(t), t.room].filter(Boolean).join(', ') || base(t.file ?? ''), path, kind: 'other' }]
      })
    const known = (file: string, line: number) => seen.some((t) => t.file === file && t.lines?.some(([a, b]) => line >= a && line <= b))
    const lines =
      query.trim().length < 3
        ? []
        : grep(files, query.trim(), 60)
            .found.flatMap(({ file, hits }) => hits.filter((h) => !known(file, h.line)).map((h) => ({ file, ...h })))
            .slice(0, 2)
            .map((h): Found => ({ title: h.parts.join('').trim(), sub: `${base(h.file)}, line ${h.line}`, path: sourcePath(h.file, [h.line, h.line]), kind: 'code' }))
    return [...names, ...devices, ...pages, ...blocks, ...lines]
  }

  private page = (t: Thing) => this.map.pages.find((p) => p.uuid === t.page)?.title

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

/** The atlas of the house, for everything on a page. */
export const AtlasContext = createContext<Atlas | undefined>(undefined)
export const useAtlas = () => useContext(AtlasContext)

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
