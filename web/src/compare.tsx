import { highlightTree, tagHighlighter, tags as t } from '@lezer/highlight'
import { Fragment, memo, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from 'react'
import type { Draft } from './changes'
import { diff, lines, type Block, type Diff, type Row, type Side, type Span } from './diff'
import { base, parent, sourcePath } from './files'
import { c, isC, loxl } from './source'
import { stored } from './stored'
import { Icon, Link } from './ui'
import './compare.css'

// ── Colors ───────────────────────────────────────────────────────────────────

const colors = tagHighlighter([
  { tag: t.comment, class: 'tc' },
  { tag: t.string, class: 'ts' },
  { tag: t.number, class: 'tn' },
  { tag: t.keyword, class: 'tk' },
  { tag: t.typeName, class: 'tt' },
  { tag: t.propertyName, class: 'tp' },
])

interface Paint {
  from: number
  to: number
  cls: string
}

/** The colors of each line. */
function paint(text: string, name?: string): Paint[][] {
  const starts = [0]
  for (const l of lines(text)) starts.push(starts.at(-1)! + l.length + 1)
  const out: Paint[][] = starts.map(() => [])
  let n = 0
  highlightTree((isC(name) ? c : loxl).parser.parse(text), colors, (from, to, cls) => {
    // a comment in C may have several lines
    for (let at = from; at < to; ) {
      while (n + 1 < starts.length && starts[n + 1] <= at) n++
      const end = Math.min(to, (starts[n + 1] ?? Infinity) - 1)
      if (end > at) out[n]?.push({ from: at - starts[n], to: end - starts[n], cls })
      at = Math.max(end, at) + 1
    }
  })
  return out
}

/** A line in its colors, with the parts marked that are new or gone. */
function Text({ side, paints = [] }: { side: Side; paints?: Paint[] }) {
  const cuts = new Set([0, side.text.length])
  for (const p of paints) cuts.add(p.from).add(p.to)
  for (const [from, to] of side.hot) cuts.add(from).add(to)
  const at = [...cuts].filter((x) => x <= side.text.length).sort((a, b) => a - b)
  const within = (x: number, [from, to]: Span) => x >= from && x < to
  return at.slice(0, -1).map((from, i) => {
    const color = paints.find((p) => within(from, [p.from, p.to]))?.cls
    const hot = side.hot.some((h) => within(from, h))
    const s = side.text.slice(from, at[i + 1])
    return color || hot ? (
      <span key={from} className={`${color ?? ''}${hot ? ' hot' : ''}`}>
        {s}
      </span>
    ) : (
      s
    )
  })
}

// ── Lines ────────────────────────────────────────────────────────────────────

interface Look {
  /** Both sides next to each other */
  split: boolean
  /** The file, for links to its lines */
  name?: string
  before: Paint[][]
  after: Paint[][]
}

function Half({ side, kind, look, old }: { side?: Side; kind: 'same' | 'added' | 'removed'; look: Look; old: boolean }) {
  if (!side)
    return (
      <>
        <span className="no nil" />
        <span className="ln nil" />
      </>
    )
  const paints = (old ? look.before : look.after)[side.n - 1]
  return (
    <>
      {look.name && !old ? (
        <span className={`no ${kind}`}>
          <Link to={sourcePath(look.name, [side.n, side.n])}>{side.n}</Link>
        </span>
      ) : (
        <span className={`no ${kind}`}>{side.n}</span>
      )}
      <span className={`ln ${kind}`}>
        {kind !== 'same' && <i>{kind === 'added' ? '+' : '−'}</i>}
        <Text side={side} paints={paints} />
      </span>
    </>
  )
}

/** In one column: what went, then what came. */
function stack(rows: Row[], look: Look): ReactNode {
  const gone = rows.filter((r) => r.a).map((r) => <Half key={`a${r.a!.n}`} side={r.a} kind="removed" look={look} old />)
  const come = rows.filter((r) => r.b).map((r) => <Half key={`b${r.b!.n}`} side={r.b} kind="added" look={look} old={false} />)
  return (
    <>
      {gone}
      {come}
    </>
  )
}

function Rows({ rows, look }: { rows: Row[]; look: Look }) {
  if (!look.split && !rows[0]?.same) return stack(rows, look)
  return rows.map((r, i) => (
    <Fragment key={i}>
      {look.split && <Half side={r.a} kind={r.same ? 'same' : 'removed'} look={look} old />}
      <Half side={r.b} kind={r.same ? 'same' : 'added'} look={look} old={false} />
    </Fragment>
  ))
}

function Part({ block, look }: { block: Block; look: Look }) {
  const [open, setOpen] = useState(false)
  if (block.kind === 'gap' && !open)
    return (
      <button type="button" className="gap" onClick={() => setOpen(true)}>
        {block.rows.length} unchanged lines
      </button>
    )
  return (
    <div className={block.kind === 'change' ? 'part change' : 'part'}>
      <Rows rows={block.rows} look={look} />
    </div>
  )
}

const Body = memo(function Body({ of, before, after, name, split }: { of: Diff; before: string; after: string; name?: string; split: boolean }) {
  const colors = useMemo(() => ({ before: paint(before, name), after: paint(after, name) }), [before, after, name])
  const look = { split, name, ...colors }
  const digits = Math.max(2, String(Math.max(lines(before).length, lines(after).length)).length)
  // the side that does not exist takes no room
  const both = split && !!before && !!after
  return (
    <div className={both ? 'df split' : 'df'} style={{ '--no': `${digits}ch` } as CSSProperties}>
      {of.blocks.map((b) => {
        const r = b.rows[0]
        return <Part key={`${b.kind} ${r.a?.n} ${r.b?.n}`} block={b} look={{ ...look, split: both }} />
      })}
    </div>
  )
})

/** What changed in a text, in one column. */
export function Source({ before, after, name }: { before: string; after: string; name?: string }) {
  const of = useMemo(() => diff(before, after), [before, after])
  return (
    <div className="dfbox">
      <Body of={of} before={before} after={after} name={name} split={false} />
    </div>
  )
}

// ── All files ────────────────────────────────────────────────────────────────

function Count({ of }: { of: { added: number; removed: number } }) {
  return (
    <span className="cnt tn">
      {of.added > 0 && <span className="added">+{of.added}</span>}
      {of.removed > 0 && <span className="removed">−{of.removed}</span>}
    </span>
  )
}

const compared = (files: Draft['files']) =>
  Object.entries(files)
    .map(([name, f]) => ({ name, ...f, diff: diff(f.before, f.after) }))
    .sort((a, b) => a.name.localeCompare(b.name))

const total = (files: ReturnType<typeof compared>) => ({
  added: files.reduce((n, f) => n + f.diff.added, 0),
  removed: files.reduce((n, f) => n + f.diff.removed, 0),
})

/** The changed files, as a way to all of them. */
export function SourceLink({ files }: { files: Draft['files'] }) {
  const all = useMemo(() => compared(files), [files])
  return (
    <Link to="/changes/source" className="row">
      <Icon name="code" />
      <div>
        <b>Compare the source</b>
        <span className="m">{all.length === 1 ? all[0].name : `${all.length} files`}</span>
      </div>
      <Count of={total(all)} />
    </Link>
  )
}

function Name({ of }: { of: string }) {
  const folder = parent(of)
  return (
    <span className="fn">
      <b>{base(of)}</b>
      {folder && <span className="m"> {folder}</span>}
    </span>
  )
}

/** Enough room for two columns. */
const WIDE = 720

function useWidth(el: RefObject<HTMLElement | null>): number {
  const [width, setWidth] = useState(0)
  useEffect(() => {
    const e = el.current
    if (!e) return
    const o = new ResizeObserver(() => setWidth(e.clientWidth))
    o.observe(e)
    return () => o.disconnect()
  }, [el])
  return width
}

/** Every change of the source, at a glance. */
export function ComparePage({ draft }: { draft?: Draft }) {
  const files = useMemo(() => compared(draft?.files ?? {}), [draft?.files])
  const [inline, setInline] = useState(stored('compare') === 'inline')
  const [closed, setClosed] = useState<string[]>([])
  const el = useRef<HTMLDivElement>(null)
  const wide = useWidth(el) >= WIDE
  const choose = (on: boolean) => {
    stored('compare', on ? 'inline' : 'split')
    setInline(on)
  }
  const fold = (name: string) => setClosed((c) => (c.includes(name) ? c.filter((x) => x !== name) : [...c, name]))
  /** To the next change, or the one before. */
  const step = (by: 1 | -1) => {
    const e = el.current
    if (!e) return
    // below the bar of the file
    const line = e.getBoundingClientRect().top + 60
    const tops = [...e.querySelectorAll('.part.change')].map((p) => p.getBoundingClientRect().top - line)
    const next = by > 0 ? tops.find((y) => y > 4) : tops.findLast((y) => y < -4)
    if (next !== undefined) e.scrollBy({ top: next, behavior: 'smooth' })
  }
  const keys = useRef(step)
  keys.current = step
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key !== 'F7') return
      e.preventDefault()
      keys.current(e.shiftKey ? -1 : 1)
    }
    addEventListener('keydown', key)
    return () => removeEventListener('keydown', key)
  }, [])
  const show = (name: string) => {
    setClosed((c) => c.filter((x) => x !== name))
    el.current?.querySelector(`[data-file="${CSS.escape(name)}"]`)?.scrollIntoView()
  }
  return (
    <div className="cmp">
      {files.length > 0 && (
        <div className="cmpb">
          <span className="cmpt">{files.length === 1 ? '1 file' : `${files.length} files`}</span>
          <Count of={total(files)} />
          <span className="sp" />
          {wide && (
            <div className="seg" role="group" aria-label="Layout">
              <button type="button" className={inline ? '' : 'on'} aria-pressed={!inline} onClick={() => choose(false)}>
                Side by side
              </button>
              <button type="button" className={inline ? 'on' : ''} aria-pressed={inline} onClick={() => choose(true)}>
                Inline
              </button>
            </div>
          )}
          <button type="button" className="ib flip" aria-label="Previous change" title="Previous change (Shift+F7)" onClick={() => step(-1)}>
            <Icon name="down" />
          </button>
          <button type="button" className="ib" aria-label="Next change" title="Next change (F7)" onClick={() => step(1)}>
            <Icon name="down" />
          </button>
        </div>
      )}
      <div className="cmpm">
        {files.length > 1 && (
          <nav className="cmpl" aria-label="Changed files">
            {files.map((f) => (
              <button type="button" key={f.name} onClick={() => show(f.name)} title={f.name}>
                <Name of={f.name} />
                <Count of={f.diff} />
              </button>
            ))}
          </nav>
        )}
        <div className="cmps" ref={el} tabIndex={0} role="region" aria-label="Changes of the source">
          {draft && !files.length && <p className="m cmpn">The source has no unsaved changes.</p>}
          {files.map((f) => {
            const open = !closed.includes(f.name)
            return (
              <section key={f.name} data-file={f.name}>
                <header>
                  <button type="button" aria-expanded={open} onClick={() => fold(f.name)}>
                    <Icon name="down" />
                    <Name of={f.name} />
                    <Count of={f.diff} />
                  </button>
                  <Link to={sourcePath(f.name, firstChange(f.diff))} className="lk">
                    Edit
                  </Link>
                </header>
                {open && <Body of={f.diff} before={f.before} after={f.after} name={f.name} split={wide && !inline} />}
              </section>
            )
          })}
        </div>
      </div>
    </div>
  )
}

/** The first line that is different, in the new text. */
function firstChange(d: Diff): Span | undefined {
  const i = d.blocks.findIndex((b) => b.kind === 'change')
  if (i < 0) return
  const n = d.blocks[i].rows.find((r) => r.b)?.b?.n ?? d.blocks[i - 1]?.rows.at(-1)?.b?.n ?? 1
  return [n, n]
}
