import { openSearchPanel } from '@codemirror/search'
import { useDeferredValue, useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react'
import { desk, Editor, type Hooks } from './editor'
import { Below, Clash, DiscardFile, EditBar, Rename, type Panel } from './editbar'
import { base, entryAt, fileAt, folders, grep, linesAt, outline, parent, sourcePath, tabName, treeRows, type Entry, type Lines } from './files'
import { buffer as bufferOf, flushAll, type Files, type Opened } from './language'
import type { SourceFile } from './model'
import { useFiles, useProblems } from './problems'
import { go, useHash, usePathname } from './router'
import { Code, isC, type Snapshot } from './source'
import { stored } from './stored'
import { Icon, Link, plainClick, Wait } from './ui'

/** The source files: a tree on the left, the open file on the right. */
export function SourcePage({ again }: { again: unknown }) {
  const { data, error } = useFiles(again)
  useKeyboard()
  return (
    <>
      <h1 className="vh">Source</h1>
      {data ? <Ide {...data} /> : <Wait error={error} />}
    </>
  )
}

/** The room that the keyboard of a phone leaves. */
function useKeyboard() {
  useEffect(() => {
    const v = visualViewport
    const root = document.documentElement.style
    const fit = () => {
      const open = v && v.scale === 1 && innerHeight - v.height > 100
      if (open) root.setProperty('--room', `${Math.round(v.height)}px`)
      else root.removeProperty('--room')
      // Safari moves the page up instead
      if (open && v.offsetTop) scrollTo(0, 0)
    }
    v?.addEventListener('resize', fit)
    v?.addEventListener('scroll', fit)
    return () => {
      v?.removeEventListener('resize', fit)
      v?.removeEventListener('scroll', fit)
      root.removeProperty('--room')
    }
  }, [])
}

const MAC = /Mac|iP(hone|ad)/.test(navigator.platform)
const CTRL = MAC ? '⌘' : 'Ctrl+'

function Ide({ project, files }: Files) {
  const name = fileAt(usePathname())
  const lines = linesAt(useHash())
  const file = files.find((f) => f.name === name)
  const names = useMemo(() => files.map((f) => f.name), [files])
  const changed = useMemo(() => files.filter((f) => f.before !== null).map((f) => f.name), [files])
  const entries = useMemo(() => (file && !isC(file.name) ? outline(file.text) : []), [file])

  const [panel, setPanel] = useState<'files' | 'search'>('files')
  const [filter, setFilter] = useState('')
  const [query, setQuery] = useState('')
  const [only, setOnly] = useState(false)
  const [closed, setClosed] = useState<ReadonlySet<string>>(new Set())
  const [tabs, setTabs] = useState<string[]>(remembered)
  const [width, setWidth] = useState(() => clamp(Number(stored('source.width')) || 260))
  const [drawer, setDrawer] = useState(false)
  // counts up to show a place again that is already in the address
  const [jump, setJump] = useState(0)
  const [focus, setFocus] = useState(0)
  const scrolled = useRef(new Map<string, Snapshot>())
  const box = useRef<HTMLInputElement>(null)

  const open = (name: string, lines?: Lines, replace = false) => {
    go(sourcePath(name, lines), replace)
    setJump((n) => n + 1)
    setDrawer(false)
  }
  const find = (panel: 'files' | 'search', inFile = false) => {
    const text = getSelection()?.toString().trim() ?? ''
    if (panel === 'search' && text && !text.includes('\n')) setQuery(text)
    setPanel(panel)
    setOnly(inFile)
    setFocus((n) => n + 1)
  }

  useEffect(() => {
    if (focus) {
      box.current?.focus()
      box.current?.select()
    }
  }, [focus])
  useEffect(() => {
    const last = stored('source.last')
    if (!name && last && names.includes(last) && matchMedia('(min-width: 900px)').matches) go(sourcePath(last), true)
    // only when the page opens: Back may lead here
  }, [])
  const opened = file?.name
  useEffect(() => {
    if (!opened) return
    stored('source.last', opened)
    setTabs((t) => (t.includes(opened) ? t : [...t, opened]))
    setClosed((c) => new Set([...c].filter((d) => !folders(opened).includes(d))))
    setDrawer(false)
  }, [opened])
  useEffect(() => {
    stored('source.tabs', JSON.stringify(tabs))
  }, [tabs])
  useEffect(() => {
    const key = (e: globalThis.KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey) return
      const k = e.key.toLowerCase()
      if (k === 'f' && e.shiftKey) find('search')
      // the browser's own search does not see the lines out of sight
      else if (k === 'f' && desk.view) openSearchPanel(desk.view)
      else if (k === 'f' && opened) find('search', true)
      else if (k === 'p' && !e.shiftKey) find('files')
      // never the browser's "Save as"
      else if (k === 's' && project) flushAll()
      else return
      e.preventDefault()
    }
    addEventListener('keydown', key)
    return () => removeEventListener('keydown', key)
  }, [opened, project])

  const shown = tabs.filter((t) => names.includes(t))
  const close = (tab: string) => {
    const rest = shown.filter((t) => t !== tab)
    setTabs(rest)
    if (tab !== name) return
    stored('source.last', '')
    const next = rest[Math.min(shown.indexOf(tab), rest.length - 1)]
    go(next ? sourcePath(next) : '/source')
  }
  const searching = panel === 'search'
  const here = lines && entryAt(entries, lines[0])
  const list = <Outline entries={entries} here={here} open={(l) => open(name, l, true)} />

  return (
    <div className={name ? 'ide file' : 'ide'} style={{ '--sw': `${width}px` } as CSSProperties}>
      <header className="ih">
        {!name && (
          <Link to="/" className="ib">
            <Icon name="back" />
            <span className="vh">Home</span>
          </Link>
        )}
        <b>{name ? (project ? base(name) : name) : 'Source'}</b>
        {changed.includes(name) && <Mark />}
        <span className="sp" />
        {name && (
          <Link to="/source" className="ib">
            <Icon name="file" />
            <span className="vh">All files</span>
          </Link>
        )}
        {!!entries.length && (
          <button className="ib" aria-label="Outline" aria-expanded={drawer} onClick={() => setDrawer(!drawer)}>
            <Icon name="list" />
          </button>
        )}
      </header>
      <aside className="side" aria-label="Files">
        <div className="seg pt" role="group" aria-label="Panel">
          <button className={searching ? '' : 'on'} aria-pressed={!searching} title={`Files (${CTRL}P)`} onClick={() => setPanel('files')}>
            Files
          </button>
          <button
            className={searching ? 'on' : ''}
            aria-pressed={searching}
            title={`Search all files (${CTRL}Shift+F)`}
            onClick={() => find('search')}
          >
            Search
          </button>
        </div>
        {searching ? (
          <>
            <div className="fl">
              <Icon name="find" />
              <input
                key="search"
                ref={box}
                value={query}
                placeholder={only ? 'Search this file' : 'Search all files'}
                aria-label={only ? 'Search this file' : 'Search all files'}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'ArrowDown') focusFirst(e, '.hits a')
                  if (e.key === 'Enter') (e.currentTarget.closest('.side')?.querySelector('.hits a') as HTMLElement | null)?.click()
                  if (e.key === 'Escape') setPanel('files')
                }}
              />
              {file && (
                <button className={only ? 'tg on' : 'tg'} aria-pressed={only} onClick={() => setOnly(!only)}>
                  This file
                </button>
              )}
            </div>
            <Hits nested={project} files={only && file ? [file] : files} query={query} at={lines && `${name}:${lines[0]}`} open={open} />
          </>
        ) : (
          <>
            <div className="fl">
              <Icon name="find" />
              <input
                key="filter"
                ref={box}
                value={filter}
                placeholder="Find a file"
                aria-label="Find a file"
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setFilter(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'ArrowDown') focusFirst(e, '[role=treeitem][tabindex="0"]')
                  if (e.key === 'Escape') setFilter('')
                  if (e.key !== 'Enter') return
                  const first = treeRows(names, project, closed, filter).find((r) => r.open === undefined)
                  if (first && filter.trim()) {
                    open(first.path)
                    setFilter('')
                  }
                }}
              />
            </div>
            <Tree
              names={names}
              nested={project}
              active={name}
              changed={changed}
              filter={filter}
              closed={closed}
              setClosed={setClosed}
              open={open}
            />
            {!!entries.length && <Fold title="Outline">{list}</Fold>}
            {!project && <p className="sf">Read from the Miniserver's program</p>}
          </>
        )}
      </aside>
      <Divider width={width} set={setWidth} />
      <section className="ed" aria-label={name ? `File ${name}` : 'No file'}>
        {!!shown.length && (
          <nav className="tabs" aria-label="Open files">
            {shown.map((t) => (
              <Tab key={t} name={t} title={project ? tabName(t, shown) : t} on={t === name} changed={changed.includes(t)} close={() => close(t)} />
            ))}
          </nav>
        )}
        {drawer && <div className="drawer">{list}</div>}
        {file && project ? (
          <OpenFile key={file.name} file={file} files={files} mark={lines} jump={jump} open={open} />
        ) : file ? (
          <Code
            key={file.name}
            className="fill"
            label={file.name}
            text={file.text}
            mark={lines}
            jump={jump}
            scrolled={scrolled.current}
            pick={(n) => go(sourcePath(file.name, [n, n]), true)}
          />
        ) : (
          <div className="nofile">
            {name ? (
              <p>This file does not exist.</p>
            ) : (
              <>
                <p>Pick a file on the left.</p>
                <dl>
                  <dt>{CTRL}P</dt>
                  <dd>Find a file</dd>
                  <dt>{CTRL}Shift+F</dt>
                  <dd>Search all files</dd>
                  <dt>{CTRL}F</dt>
                  <dd>Search the open file</dd>
                  <dt>F12</dt>
                  <dd>Go to where a name comes from</dd>
                </dl>
              </>
            )}
          </div>
        )}
      </section>
    </div>
  )
}

/** A file of the project, to edit. */
function OpenFile(p: {
  file: Opened
  files: Opened[]
  mark?: Lines
  jump: number
  open: (name: string, lines?: Lines) => void
}) {
  const { file } = p
  const buffer = bufferOf(file)
  useSyncExternalStore(buffer.watch, buffer.snapshot)
  const { problems, typed } = useProblems(file, buffer)
  const [panel, setPanel] = useState<Panel>()
  const [dialog, setDialog] = useState<'rename' | 'discard'>()
  const [said, setSaid] = useState('')
  useEffect(() => {
    if (!said) return
    const t = setTimeout(() => setSaid(''), 5000)
    return () => clearTimeout(t)
  }, [said])
  const hooks: Hooks = {
    typed: () => {
      setSaid('')
      typed()
    },
    open: (name, lines) => (p.files.some((f) => f.name === name) ? p.open(name, lines) : setSaid(`${name} is not here.`)),
    uses: (name, places) => setPanel({ kind: 'uses', name, places }),
    rename: () => !isC(file.name) && setDialog('rename'),
    pick: (n) => go(sourcePath(file.name, [n, n]), true),
    say: setSaid,
  }
  const mine = useMemo(() => problems.filter((x) => x.file === file.name), [problems, file.name])
  return (
    <>
      {buffer.theirs !== undefined && <Clash buffer={buffer} theirs={buffer.theirs} />}
      <Editor buffer={buffer} before={file.before ?? file.text} mark={p.mark} jump={p.jump} problems={mine} hooks={hooks} />
      {panel && <Below panel={panel} file={file.name} files={p.files} problems={problems} open={hooks.open} close={() => setPanel(undefined)} />}
      <EditBar
        buffer={buffer}
        drafted={file.before !== null}
        problems={problems}
        said={said}
        show={setPanel}
        panel={panel}
        hooks={hooks}
        discard={() => setDialog('discard')}
      />
      {dialog === 'rename' && <Rename buffer={buffer} close={() => setDialog(undefined)} />}
      {dialog === 'discard' && <DiscardFile buffer={buffer} close={() => setDialog(undefined)} />}
    </>
  )
}

const Mark = () => (
  <i className="mk" title="Not saved">
    <span className="vh">not saved</span>
  </i>
)

/** The open files of the last visit. */
function remembered(): string[] {
  try {
    const t: unknown = JSON.parse(stored('source.tabs') ?? '[]')
    return Array.isArray(t) ? t.filter((x) => typeof x === 'string') : []
  } catch {
    return []
  }
}

function focusFirst(e: KeyboardEvent, selector: string) {
  const el = e.currentTarget.closest('.side')?.querySelector<HTMLElement>(selector)
  if (!el) return
  e.preventDefault()
  el.focus()
}

function Tab(p: { name: string; title: string; on: boolean; changed: boolean; close: () => void }) {
  const el = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (p.on) el.current?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [p.on])
  return (
    <div ref={el} className={p.on ? 'tab on' : 'tab'}>
      <Link to={sourcePath(p.name)} title={p.name} current={p.on}>
        {p.title}
        {p.changed && <Mark />}
      </Link>
      <button aria-label={`Close ${p.name}`} onClick={p.close}>
        <Icon name="close" />
      </button>
    </div>
  )
}

function Tree(p: {
  names: string[]
  nested: boolean
  active: string
  changed: string[]
  filter: string
  closed: ReadonlySet<string>
  setClosed: (c: ReadonlySet<string>) => void
  open: (name: string) => void
}) {
  const tree = useRef<HTMLDivElement>(null)
  const [cursor, setCursor] = useState('')
  const rows = useMemo(() => treeRows(p.names, p.nested, p.closed, p.filter), [p.names, p.nested, p.closed, p.filter])
  const has = (path: string) => rows.some((r) => r.path === path)
  const at = has(cursor) ? cursor : has(p.active) ? p.active : rows[0]?.path
  const changed = new Set([...p.changed, ...(p.nested ? p.changed.flatMap(folders) : [])])

  useEffect(() => {
    setCursor(p.active)
    tree.current?.querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'nearest' })
  }, [p.active])
  const move = (path: string | undefined) => {
    if (path === undefined) return
    setCursor(path)
    tree.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(path)}"]`)?.focus()
  }
  const toggle = (path: string, open: boolean) => {
    const next = new Set(p.closed)
    if (open) next.delete(path)
    else next.add(path)
    p.setClosed(next)
  }
  const key = (e: KeyboardEvent) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return
    const i = rows.findIndex((r) => r.path === at)
    const row = rows[i]
    if (!row) return
    const dir = row.open !== undefined
    if (e.key === 'ArrowDown') move(rows[i + 1]?.path)
    else if (e.key === 'ArrowUp') move(rows[i - 1]?.path)
    else if (e.key === 'Home') move(rows[0].path)
    else if (e.key === 'End') move(rows.at(-1)?.path)
    else if (e.key === 'ArrowRight') {
      if (dir && row.open) move(rows[i + 1]?.path)
      else if (dir) toggle(row.path, true)
    } else if (e.key === 'ArrowLeft') {
      if (dir && row.open && !p.filter.trim()) toggle(row.path, false)
      else if (row.level > 1) move(parent(row.path))
    } else if (e.key === 'Enter' || e.key === ' ') {
      if (dir) toggle(row.path, !row.open)
      else p.open(row.path)
    } else return
    e.preventDefault()
  }
  if (!rows.length) return <p className="m none sb">No file found</p>
  return (
    <div className="tree sb" role="tree" aria-label="Files" ref={tree} onKeyDown={key}>
      {rows.map((r) => {
        const common = {
          role: 'treeitem',
          className: r.path === p.active ? 'tr on' : 'tr',
          style: { '--l': r.level } as CSSProperties,
          title: r.path,
          tabIndex: r.path === at ? 0 : -1,
          'data-path': r.path,
          'aria-level': r.level,
          'aria-posinset': r.at,
          'aria-setsize': r.of,
          onFocus: () => setCursor(r.path),
        }
        const body = (
          <>
            <span>{r.name}</span>
            {changed.has(r.path) && <Mark />}
          </>
        )
        return r.open === undefined ? (
          <a
            key={r.path}
            {...common}
            aria-selected={r.path === p.active}
            href={sourcePath(r.path)}
            onClick={(e) => {
              if (!plainClick(e)) return
              e.preventDefault()
              p.open(r.path)
            }}
          >
            <Icon name="file" />
            {body}
          </a>
        ) : (
          <div key={`${r.path}/`} {...common} aria-expanded={r.open} onClick={() => toggle(r.path, !r.open)}>
            <Icon name="down" />
            {body}
          </div>
        )
      })}
    </div>
  )
}

function Hits(p: { nested: boolean; files: SourceFile[]; query: string; at?: string; open: (name: string, lines: Lines) => void }) {
  const query = useDeferredValue(p.query)
  const { found, more } = useMemo(() => grep(p.files, query), [p.files, query])
  const n = found.reduce((n, f) => n + f.hits.length, 0)
  const key = (e: KeyboardEvent<HTMLDivElement>) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key]
    if (!step) return
    e.preventDefault()
    const all = [...e.currentTarget.querySelectorAll<HTMLElement>('a')]
    const next = all.indexOf(document.activeElement as HTMLElement) + step
    if (next < 0) e.currentTarget.closest('.side')?.querySelector('input')?.focus()
    else all[next]?.focus()
  }
  if (!query.trim()) return <p className="m none sb">Type to search in the files.</p>
  return (
    <>
      <p className="sf" role="status">
        {more ? `The first ${n} lines` : n === 1 ? '1 line' : `${n} lines`}
        {found.length > 1 && ` in ${found.length} files`}
      </p>
      <div className="hits sb" onKeyDown={key}>
        {found.map((f) => (
          <section key={f.file} aria-label={f.file}>
            <h3 title={f.file}>
              <Icon name="file" />
              <b>{p.nested ? base(f.file) : f.file}</b>
              {p.nested && <span>{parent(f.file)}</span>}
            </h3>
            {f.hits.map((h) => (
              <a
                key={h.line}
                href={sourcePath(f.file, [h.line, h.line])}
                className={p.at === `${f.file}:${h.line}` ? 'on' : ''}
                onClick={(e) => {
                  if (!plainClick(e)) return
                  e.preventDefault()
                  p.open(f.file, [h.line, h.line])
                }}
              >
                <small>{h.line}</small>
                <code>
                  {h.parts[0]}
                  <mark>{h.parts[1]}</mark>
                  {h.parts[2]}
                </code>
              </a>
            ))}
          </section>
        ))}
      </div>
    </>
  )
}

const Outline = ({ entries, here, open }: { entries: Entry[]; here?: Entry; open: (lines: Lines) => void }) => (
  <ul className="ol">
    {entries.map((e) => (
      <li key={e.lines[0]}>
        <button
          className={`${e.kind} ${e.inner ? 'in' : ''} ${e === here ? 'on' : ''}`}
          aria-current={e === here || undefined}
          title={e.name}
          onClick={() => open(e.lines)}
        >
          <span>{e.name}</span>
          <small>{e.what}</small>
        </button>
      </li>
    ))}
  </ul>
)

function Fold({ title, children }: { title: string; children: ReactNode }) {
  const [folded, setFolded] = useState(stored('source.outline') === 'folded')
  const flip = () => {
    stored('source.outline', folded ? 'open' : 'folded')
    setFolded(!folded)
  }
  return (
    <div className={folded ? 'fold' : 'fold open'}>
      <button className="fh" aria-expanded={!folded} onClick={flip}>
        <Icon name="down" />
        {title}
      </button>
      {!folded && children}
    </div>
  )
}

const [MIN, MAX] = [180, 560]
const clamp = (w: number) => Math.round(Math.min(MAX, Math.max(MIN, w)))

/** Drag it, or use the arrow keys, to resize the panel on its left. */
function Divider({ width, set }: { width: number; set: (w: number) => void }) {
  const drag = useRef<number>(undefined)
  const keep = (w: number) => {
    set(clamp(w))
    stored('source.width', String(clamp(w)))
  }
  return (
    <div
      className="div"
      role="separator"
      aria-orientation="vertical"
      aria-label="Width of the file list"
      aria-valuemin={MIN}
      aria-valuemax={MAX}
      aria-valuenow={width}
      tabIndex={0}
      onPointerDown={(e) => {
        if (e.button) return
        e.preventDefault()
        e.currentTarget.setPointerCapture(e.pointerId)
        drag.current = width - e.clientX
      }}
      onPointerMove={(e) => drag.current !== undefined && set(clamp(drag.current + e.clientX))}
      onLostPointerCapture={() => {
        drag.current = undefined
        keep(width)
      }}
      onDoubleClick={() => keep(260)}
      onKeyDown={(e) => {
        const step = { ArrowLeft: -20, ArrowRight: 20 }[e.key]
        if (!step) return
        e.preventDefault()
        keep(width + step)
      }}
    />
  )
}
