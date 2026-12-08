import { useEffect, useState } from 'react'
import type { Saving } from './changes'
import type { News } from './chat'
import type { Activity, House, Value } from './model'

export class ApiError extends Error {
  constructor(
    message: string,
    public status: number,
  ) {
    super(message)
  }
}

export async function load<T>(path: string, init?: RequestInit): Promise<T> {
  let res: Response
  try {
    res = await fetch(`/api/${path}`, init)
  } catch {
    throw new ApiError('loxli is not reachable.', 0)
  }
  const body = await res.json().catch(() => null)
  if (!res.ok) throw new ApiError(body?.error ?? `Error ${res.status}`, res.status)
  return body as T
}

/** Change something. */
export const send = (method: string, path: string, body?: unknown) =>
  load(path, {
    method,
    // also when the page closes
    keepalive: method === 'DELETE',
    ...(body !== undefined && { headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }),
  })

export interface Loaded<T> {
  data?: T
  error?: string
}

/** What was loaded last, and what `again` was then. */
const last = new Map<string, { again: unknown; data: unknown }>()

/** Load a path, again when it or `again` changes. A page that comes back shows
 * at once what it had, if nothing changed since. */
export function useLoad<T>(path: string | null, again?: unknown): Loaded<T> {
  const [got, set] = useState<Loaded<T> & { path: string | null }>({ path })
  useEffect(() => {
    if (!path) return
    let gone = false
    load<T>(path).then(
      (data) => {
        if (again !== undefined) last.set(path, { again, data })
        if (!gone) set({ path, data })
      },
      (e: Error) => gone || set((g) => ({ path, data: g.path === path ? g.data : undefined, error: e.message })),
    )
    return () => {
      gone = true
    }
  }, [path, again])
  // never the last page's data
  if (got.path === path && (got.data !== undefined || got.error)) return got
  const had = path ? last.get(path) : undefined
  return had && again !== undefined && had.again === again ? { data: had.data as T } : {}
}

export interface Live {
  house?: House
  /** Counts up with every new activity */
  activity: number
  /** Counts up with every change of the draft */
  draft: number
  /** Counts up with every check for changes from outside */
  outside: number
  saving?: Saving
  /** The assistant's */
  news?: News
  /** Counts up after a connection, when events may be missing */
  again: number
  error?: string
  /** The session ended */
  locked: boolean
}

/** The house, kept current by the server's events. */
export function useLive(open: boolean): Live {
  const [live, set] = useState<Live>({ activity: 0, draft: 0, outside: 0, again: 0, locked: false })
  useEffect(() => {
    if (!open) return
    let gone = false
    let es: EventSource
    // values that arrive while the house loads are newer than it
    let late: Record<string, Value> = {}
    const fetchHouse = () => {
      late = {}
      return load<House>('house')
        .then((got) => ({ ...got, values: { ...got.values, ...late } }))
        .then(
          (house) => gone || set((l) => ({ ...l, house, error: undefined, locked: false, activity: l.activity + 1 })),
          (e: ApiError) => gone || set((l) => ({ ...l, error: e.message, locked: e.status === 401 })),
        )
    }
    const patch = (f: (h: House) => House) => set((l) => (l.house ? { ...l, house: f(l.house) } : l))
    const connect = () => {
      es = new EventSource('/api/events')
      // also after a reconnect, when changes were missed
      es.onopen = () => {
        fetchHouse()
        load<Saving>('save').then(
          (saving) => gone || set((l) => ({ ...l, saving, draft: l.draft + 1, outside: l.outside + 1, again: l.again + 1 })),
          () => {},
        )
      }
      es.onerror = () => {
        if (gone) return
        set((l) => ({ ...l, error: 'Not connected. Trying again.' }))
        if (es.readyState === EventSource.CLOSED) {
          fetchHouse()
          setTimeout(() => gone || connect(), 5000)
        }
      }
      const on = <T,>(name: string, f: (data: T) => void) =>
        es.addEventListener(name, (e) => f(JSON.parse((e as MessageEvent<string>).data) as T))
      on<Record<string, Value>>('values', (v) => {
        Object.assign(late, v)
        patch((h) => ({ ...h, values: { ...h.values, ...v } }))
      })
      on<boolean>('online', (online) => patch((h) => ({ ...h, online })))
      on<boolean>('restarting', (restarting) => patch((h) => ({ ...h, restarting })))
      on<Activity[]>('activity', () => set((l) => ({ ...l, activity: l.activity + 1 })))
      on('house', () => {
        fetchHouse()
        set((l) => ({ ...l, again: l.again + 1 }))
      })
      on<News>('ai', (news) => set((l) => ({ ...l, news })))
      on('draft', () => set((l) => ({ ...l, draft: l.draft + 1 })))
      on('outside', () => set((l) => ({ ...l, outside: l.outside + 1 })))
      on<Saving>('save', (saving) => set((l) => ({ ...l, saving })))
    }
    connect()
    return () => {
      gone = true
      es.close()
    }
  }, [open])
  return live
}
