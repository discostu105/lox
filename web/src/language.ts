import { load, send } from './api'
import { Buffer, type Copy, type Sent, type Server } from './buffer'
import type { SourceFile } from './model'

/** A place in a file. Lines count from 1, columns from 0. */
export interface Place {
  file: string
  line: number
  from: number
  to: number
}

export interface Problem extends Place {
  error: boolean
  message: string
  /** What to write there instead */
  fix: string | null
}

/** Ask the server something about the language. */
export const ask = <T>(question: string, body: { file?: string; text?: string; line?: number; column?: number; name?: string }) =>
  send('POST', `language/${question}`, body) as Promise<T>

// ── The files ────────────────────────────────────────────────────────────────

/** A file as the server has it. */
export interface Opened extends SourceFile {
  tag: string
  /** What an unsaved edit began from */
  before: string | null
}

export interface Files {
  project: boolean
  files: Opened[]
}

let revision = 0
let files: Files | undefined

/** The files as they were loaded last. */
export const lastFiles = () => files

/** The files of the server. `undefined`: something newer is on its way. */
export async function loadFiles(): Promise<Files | undefined> {
  const have = Object.fromEntries(files?.files.map((f) => [f.name, f.tag]) ?? [])
  const old = files
  const got = await load<{ project: boolean; revision: number; files: (Omit<Opened, 'text'> & { text: string | null })[] }>('files', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ have }),
  })
  if (got.revision < revision) return
  const now = got.files.map((f) => (f.text === null ? old!.files.find((o) => o.name === f.name)! : { ...f, text: f.text }))
  files = { project: got.project, files: now }
  for (const f of now) buffers.get(f.name)?.incoming(f.text)
  return files
}

async function put(file: string, before: string, after: string): Promise<Sent> {
  let res: Response
  try {
    res = await fetch('/api/edit', {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ file, before, after }),
    })
  } catch {
    return { error: 'loxli is not reachable.' }
  }
  const body = await res.json().catch(() => null)
  if (res.ok) {
    revision = Math.max(revision, body.revision)
    return 'stored'
  }
  return res.status === 412 ? { now: body.now } : { error: body?.error ?? `Error ${res.status}` }
}

const key = (file: string) => `unstored:${file}`

/** To write into the browser: a long file takes a while */
const toKeep = new Map<string, Copy | undefined>()
let keeping: ReturnType<typeof setTimeout> | undefined

function keepNow() {
  clearTimeout(keeping)
  keeping = undefined
  for (const [file, copy] of toKeep)
    try {
      if (copy) localStorage.setItem(key(file), JSON.stringify(copy))
      else localStorage.removeItem(key(file))
    } catch {
      // the browser blocks it
    }
  toKeep.clear()
}
addEventListener('pagehide', keepNow)
addEventListener('visibilitychange', keepNow)

const server: Server = {
  send: put,
  keep: (file, copy) => {
    toKeep.set(file, copy)
    keeping ??= setTimeout(keepNow, 400)
  },
  kept: (file) => {
    try {
      const c = JSON.parse(localStorage.getItem(key(file)) ?? 'null') as Copy | null
      return c && typeof c.text === 'string' && typeof c.stored === 'string' ? c : undefined
    } catch {
      return undefined
    }
  },
}

const buffers = new Map<string, Buffer>()

/** A file to edit. It stays when the page changes, until everything is stored. */
export function buffer(file: SourceFile): Buffer {
  let b = buffers.get(file.name)
  if (!b) {
    b = new Buffer(file.name, file.text, server)
    buffers.set(file.name, b)
  }
  return b
}

/** Store everything now. */
export const flushAll = () => Promise.all([...buffers.values()].map((b) => b.flush()))

// ── Docs ─────────────────────────────────────────────────────────────────────

/** The little Markdown that the docs of the language use. */
export function markdown(text: string): HTMLElement {
  const el = <K extends keyof HTMLElementTagNameMap>(tag: K, text = '') => {
    const e = document.createElement(tag)
    e.textContent = text
    return e
  }
  const inline = (to: HTMLElement, text: string) => {
    for (const m of text.matchAll(/`([^`]+)`|\*\*([^*]+)\*\*|\[([^\]]+)\]\((https:[^)]+)\)|[^`*[]+|./g)) {
      if (m[1]) to.append(el('code', m[1]))
      else if (m[2]) to.append(el('b', m[2]))
      else if (m[3]) {
        const a = el('a', m[3])
        a.href = m[4]
        a.target = '_blank'
        a.rel = 'noreferrer'
        to.append(a)
      } else to.append(m[0])
    }
  }
  const box = el('div')
  box.className = 'docs'
  let list: HTMLElement | undefined
  for (const [i, part] of text.split(/^```\w*\n?/m).entries()) {
    if (i % 2) {
      box.append(el('pre', part.trimEnd()))
      continue
    }
    for (const line of part.split('\n')) {
      const item = /^- (.*)/.exec(line)
      if (!item) list = undefined
      if (item) {
        if (!list) box.append((list = el('ul')))
        const li = el('li')
        inline(li, item[1])
        list.append(li)
      } else if (line.trim()) {
        const p = el('p')
        inline(p, line)
        box.append(p)
      }
    }
  }
  return box
}
