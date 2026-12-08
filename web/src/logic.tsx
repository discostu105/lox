import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent, type RefObject } from 'react'
import { useLoad } from './api'
import './logic.css'
import { state, type Block, type Control, type House, type Wiring } from './model'
import { inner, pathOf, plan, thumbnail, type LogicPage, type Node, type PageSummary, type Plan, type Point } from './plan'
import { go, useHash } from './router'
import { ControlSource } from './source'
import { Icon, Link, Wait } from './ui'

/** Pixels of a cell */
const CELL = 12
/** Below this, only titles are readable */
const FAR = 0.6
/** Below this, only those of blocks */
const TINY = 0.42

/** The way to a block, on the page where it is. */
export const toBlock = (uuid: string) => `/logic/at/${uuid}`

// ── All pages ────────────────────────────────────────────────────────────────

export function LogicPages({ again }: { again: unknown }) {
  const { data, error } = useLoad<PageSummary[]>('pages', again)
  return (
    <>
      <div>
        <h1>Logic</h1>
        <p className="m sub">The pages of Loxone Config</p>
      </div>
      {!data ? (
        <Wait error={error} />
      ) : (
        <div className="lgs">
          {data.map((p) => (
            <Link key={p.uuid} to={`/logic/${p.uuid}`} className="card lgc">
              <Picture page={p} />
              <b>{p.title}</b>
              <span className="m">
                {blocks(p)}
                {p.changes > 0 && <em>{p.changes} changed</em>}
              </span>
            </Link>
          ))}
        </div>
      )}
    </>
  )
}

const blocks = (p: PageSummary) => {
  const n = p.blocks.filter((b) => !b.tag).length
  return n === 1 ? '1 block' : `${n} blocks`
}

const tint = (color: string) => (color === '#000000' ? 'var(--mute)' : color)

/** A page, very small. */
function Picture({ page }: { page: PageSummary }) {
  const at = useMemo(() => thumbnail(page), [page])
  const x = Math.min(...at.map((a) => a.x))
  const y = Math.min(...at.map((a) => a.y))
  const w = Math.max(...at.map((a) => a.x + a.w)) - x
  const h = Math.max(...at.map((a) => a.y + a.h)) - y
  // a small page is not blown up
  const [vw, vh] = [Math.max(w, 110), Math.max(h, 60)]
  return (
    <svg className="lgp" viewBox={at.length ? `${x - (vw - w) / 2} ${y - (vh - h) / 2} ${vw} ${vh}` : '0 0 3 2'} aria-hidden="true">
      {at.map((b) => (
        <rect key={b.uuid} x={b.x} y={b.y + 0.2} width={b.w} height={b.h - 0.4} rx="1" style={{ fill: tint(b.color) }} className={b.tag ? 't' : ''} />
      ))}
    </svg>
  )
}

/** Goes to the page where a block is. */
export function FindBlock({ uuid, again }: { uuid: string; again: unknown }) {
  const { data, error } = useLoad<PageSummary[]>('pages', again)
  const at = data && where(data, uuid)
  useEffect(() => {
    if (at) go(at, true)
  }, [at])
  return data && !at ? <p className="m">This is on no page.</p> : <Wait error={error} />
}

function where(pages: PageSummary[], uuid: string): string | undefined {
  for (const is of [(b: PageSummary['blocks'][0]) => b.uuid === uuid, (b: PageSummary['blocks'][0]) => b.real === uuid])
    for (const p of pages) {
      const b = p.blocks.find(is)
      if (b) return `/logic/${p.uuid}#${b.uuid}`
    }
}

// ── One page ─────────────────────────────────────────────────────────────────

export function LogicPageView({ house, uuid, again, draft }: { house: House; uuid: string; again: unknown; draft: number }) {
  const pages = useLoad<PageSummary[]>('pages', again).data
  const { data, error } = useLoad<LogicPage>(`pages/${uuid}`, again)
  const drawn = useMemo(() => data && plan(data), [data])
  const picked = decodeURIComponent(useHash().slice(1))
  const pick = useCallback((id: string) => go(`/logic/${uuid}${id && `#${id}`}`, true), [uuid])
  const node = drawn?.nodes.find((n) => keyOf(n) === picked)
  const i = pages?.findIndex((p) => p.uuid === uuid) ?? -1
  const step = (d: number) => pages && go(`/logic/${pages[(i + d + pages.length) % pages.length].uuid}`, true)
  return (
    <div className="lg">
      <header className="lgh">
        <button className="ib" aria-label="All pages" onClick={() => go('/logic')}>
          <Icon name="back" />
        </button>
        <h1 className="vh">{data?.title ?? 'Logic'}</h1>
        <label className="lgt">
          <b>{data?.title ?? pages?.[i]?.title ?? ''}</b>
          <Icon name="down" />
          <select aria-label="Page" value={uuid} onChange={(e) => go(`/logic/${e.target.value}`, true)}>
            {pages?.map((p) => (
              <option key={p.uuid} value={p.uuid}>
                {p.title}
                {p.changes > 0 ? ` (${p.changes} changed)` : ''}
              </option>
            ))}
          </select>
        </label>
        <span className="sp" />
        {pages?.[i] && pages[i].changes > 0 && <span className="lgn">{pages[i].changes} changed</span>}
        <button className="ib" aria-label="Previous page" onClick={() => step(-1)}>
          <Icon name="back" />
        </button>
        <button className="ib nx" aria-label="Next page" onClick={() => step(1)}>
          <Icon name="back" />
        </button>
      </header>
      {drawn ? (
        <Canvas key={uuid} plan={drawn} house={house} picked={node ? picked : ''} pick={pick} />
      ) : (
        <div className="lgw">
          <Wait error={error} />
        </div>
      )}
      {node && <Details key={picked} node={node} house={house} pages={pages} again={draft} close={() => pick('')} />}
    </div>
  )
}

const keyOf = (n: Node) => n.block?.uuid ?? `${n.far?.[0]?.uuid} ${n.x} ${n.y}`

/** The app control that a block is, or stands for. */
const useControls = (house: House) => useMemo(() => new Map(house.controls.map((c) => [c.uuid, c])), [house.controls])

const controlOf = (n: Node, controls: Map<string, Control>) =>
  controls.get(n.block?.uuid ?? '') ?? controls.get(n.block?.real?.uuid ?? '') ?? (n.far?.length === 1 ? controls.get(n.far[0].uuid) : undefined)

function title(n: Node): string {
  if (n.far) return n.far.length > 1 ? `${n.far.length} blocks` : n.far[0].title
  const b = n.block!
  // all of them have this name
  return b.title === 'API Connector' && b.real?.device ? b.real.device : b.title
}

/** Where it is, if that is not here. */
function place(n: Node): string | undefined {
  if (n.far) return n.far.length > 1 ? 'on other pages' : (n.far[0].page ?? n.far[0].device)
  const r = n.block!.real
  const t = r?.device ?? r?.page
  return t === title(n) ? r?.room : t
}

interface View {
  x: number
  y: number
  k: number
}

/** Moves and zooms a page with fingers, mouse, wheel and keys. */
function useView(box: RefObject<HTMLDivElement | null>, sheet: RefObject<HTMLDivElement | null>, size: { w: number; h: number }) {
  const view = useRef<View>({ x: 0, y: 0, k: 1 })
  const [far, setFar] = useState('')
  const fingers = useRef(new Map<number, Point>())
  const moved = useRef(0)

  const show = useCallback(
    (v: View, smooth = false) => {
      const el = box.current
      if (!el || !sheet.current) return
      const k = Math.min(2.5, Math.max(0.08, v.k))
      // some of the page stays visible
      const keep = (at: number, room: number, length: number) => Math.min(room - 80, Math.max(80 - length * k, at))
      view.current = { k, x: keep(v.x, el.clientWidth, size.w), y: keep(v.y, el.clientHeight, size.h) }
      const s = sheet.current.style
      s.transition = smooth ? 'transform .25s ease-out' : ''
      s.transform = `translate(${view.current.x}px, ${view.current.y}px) scale(${k})`
      s.setProperty('--k', String(k))
      el.style.setProperty('--k', String(k))
      el.style.backgroundPosition = `${view.current.x}px ${view.current.y}px`
      setFar(k < TINY ? 'far tiny' : k < FAR ? 'far' : '')
    },
    [box, sheet, size.w, size.h],
  )
  const zoom = useCallback(
    (by: number, at?: Point, smooth = false) => {
      const el = box.current
      if (!el) return
      const [x, y] = at ?? [el.clientWidth / 2, el.clientHeight / 2]
      const v = view.current
      const k = Math.min(2.5, Math.max(0.08, v.k * by))
      show({ k, x: x - ((x - v.x) * k) / v.k, y: y - ((y - v.y) * k) / v.k }, smooth)
    },
    [box, show],
  )
  const fit = useCallback(
    (least = 0, smooth = false) => {
      const el = box.current
      if (!el) return
      const pad = 24
      // beside the buttons
      const left = el.clientWidth < 700 ? pad : 68
      const [w, h] = [el.clientWidth - left - pad, el.clientHeight - 2 * pad]
      const k = Math.max(least, Math.min(1, w / size.w, h / size.h))
      const mid = (room: number, length: number) => Math.max(0, (room - length * k) / 2)
      show({ k, x: left + mid(w, size.w), y: pad + mid(h, size.h) }, smooth)
    },
    [box, show, size.w, size.h],
  )

  useEffect(() => {
    const el = box.current
    if (!el) return
    const wheel = (e: WheelEvent) => {
      e.preventDefault()
      const r = el.getBoundingClientRect()
      const unit = e.deltaMode ? 30 : 1
      if (e.ctrlKey || e.metaKey) zoom(Math.exp(-e.deltaY * unit * 0.006), [e.clientX - r.left, e.clientY - r.top])
      else {
        const [dx, dy] = e.shiftKey && !e.deltaX ? [e.deltaY, 0] : [e.deltaX, e.deltaY]
        show({ ...view.current, x: view.current.x - dx * unit, y: view.current.y - dy * unit })
      }
    }
    el.addEventListener('wheel', wheel, { passive: false })
    return () => el.removeEventListener('wheel', wheel)
  }, [box, show, zoom])

  const spread = (p: Point[]) => Math.hypot(p[0][0] - p[1][0], p[0][1] - p[1][1])
  const middle = (p: Point[]): Point => [p.reduce((s, q) => s + q[0], 0) / p.length, p.reduce((s, q) => s + q[1], 0) / p.length]
  const up = (e: PointerEvent) => void fingers.current.delete(e.pointerId)
  const hands = {
    onPointerDown: (e: PointerEvent) => {
      if (e.button) return
      if (!fingers.current.size) moved.current = 0
      fingers.current.set(e.pointerId, [e.clientX, e.clientY])
    },
    onPointerMove: (e: PointerEvent) => {
      const old = fingers.current.get(e.pointerId)
      if (!old || !box.current) return
      const before = [...fingers.current.values()]
      fingers.current.set(e.pointerId, [e.clientX, e.clientY])
      const now = [...fingers.current.values()]
      const [a, b] = [middle(before), middle(now)]
      moved.current += Math.hypot(e.clientX - old[0], e.clientY - old[1])
      if (moved.current < 5) return
      if (!box.current.hasPointerCapture(e.pointerId)) box.current.setPointerCapture(e.pointerId)
      show({ ...view.current, x: view.current.x + b[0] - a[0], y: view.current.y + b[1] - a[1] })
      if (now.length === 2 && spread(before) > 0) {
        const r = box.current.getBoundingClientRect()
        zoom(spread(now) / spread(before), [b[0] - r.left, b[1] - r.top])
      }
    },
    onPointerUp: up,
    onPointerCancel: up,
    onKeyDown: (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return
      const go = { ArrowLeft: [80, 0], ArrowRight: [-80, 0], ArrowUp: [0, 80], ArrowDown: [0, -80] }[e.key]
      if (go) show({ ...view.current, x: view.current.x + go[0], y: view.current.y + go[1] })
      else if (e.key === '+' || e.key === '=') zoom(1.3)
      else if (e.key === '-') zoom(1 / 1.3)
      else if (e.key === '0') fit()
      else return
      e.preventDefault()
    },
  }
  return { far, show, zoom, fit, hands, view, dragged: () => moved.current >= 5 }
}

function Canvas({ plan: p, house, picked, pick }: { plan: Plan; house: House; picked: string; pick: (id: string) => void }) {
  const box = useRef<HTMLDivElement>(null)
  const sheet = useRef<HTMLDivElement>(null)
  const controls = useControls(house)
  const { far, show, zoom, fit, hands, view, dragged } = useView(box, sheet, { w: p.w * CELL, h: p.h * CELL })
  const ready = useRef(false)

  useLayoutEffect(() => {
    if (ready.current || !box.current) return
    ready.current = true
    fit(box.current.clientWidth < 700 ? 0.5 : 0.35)
  }, [fit])
  // what was picked elsewhere comes into view
  useEffect(() => {
    const n = p.nodes.find((n) => keyOf(n) === picked)
    const el = box.current
    if (!n || !el) return
    const v = view.current
    const [x, y] = [(n.x - p.x + n.w / 2) * CELL, (n.y - p.y + Math.min(n.h, 8) / 2) * CELL]
    const [sx, sy] = [v.x + x * v.k, v.y + y * v.k]
    // the details cover a part
    const small = el.clientWidth < 700
    const [w, h] = small ? [el.clientWidth, el.clientHeight * 0.5] : [el.clientWidth - 340, el.clientHeight]
    if (v.k >= 0.3 && sx > 40 && sx < w - 40 && sy > 30 && sy < h - 30) return
    const k = Math.max(v.k, 0.6)
    show({ k, x: w / 2 - x * k, y: h / 2 - y * k }, true)
  }, [picked, p, show, view])

  const at = p.nodes.findIndex((n) => keyOf(n) === picked)
  const near = useMemo(() => {
    if (at < 0) return null
    const lines = p.lines.filter((l) => l.from === at || l.to === at)
    return { lines: new Set(lines), nodes: new Set([at, ...lines.flatMap((l) => [l.from, l.to])]) }
  }, [p, at])

  return (
    <div className="lgb">
      <div
        ref={box}
        className={`lgv ${far} ${near ? 'focus' : ''}`}
        tabIndex={0}
        role="region"
        aria-label="The page. Move with the arrow keys, zoom with plus and minus."
        {...hands}
        // the keyboard goes to a block out of sight
        onFocus={(e) => {
          const t = e.target
          if (t === box.current || !t.matches(':focus-visible')) return
          const [r, v] = [t.getBoundingClientRect(), box.current!.getBoundingClientRect()]
          if (r.left >= v.left && r.right <= v.right && r.top >= v.top && r.bottom <= v.bottom) return
          const { x, y, k } = view.current
          show({ k, x: x + (v.left + v.right - r.left - r.right) / 2, y: y + (v.top + v.bottom - r.top - r.bottom) / 2 })
        }}
        onClick={(e) => {
          if (!dragged() && !(e.target as Element).closest('.nd')) pick('')
        }}
      >
        <div ref={sheet} className="lgq" style={{ width: p.w * CELL, height: p.h * CELL }}>
          <Wires plan={p} values={house.values} near={near?.lines} />
          {p.nodes.map((n, i) => {
            const c = controlOf(n, controls)
            return (
              <Box
                key={keyOf(n)}
                n={n}
                ox={p.x}
                oy={p.y}
                value={c ? state(c, house.values) : ''}
                on={i === at}
                dim={!!near && !near.nodes.has(i)}
                pick={(id, key) => (key || !dragged()) && pick(id)}
              />
            )
          })}
        </div>
        {!p.nodes.length && <p className="m lgw">This page is empty.</p>}
      </div>
      <div className="lgz">
        <button aria-label="Zoom in" onClick={() => zoom(1.4, undefined, true)}>
          <Icon name="plus" />
        </button>
        <button aria-label="Zoom out" onClick={() => zoom(1 / 1.4, undefined, true)}>
          <Icon name="minus" />
        </button>
        <button aria-label="Show the whole page" onClick={() => fit(0, true)}>
          <Icon name="fit" />
        </button>
      </div>
    </div>
  )
}

const Wires = memo(function Wires({ plan: p, values, near }: { plan: Plan; values: House['values']; near?: Set<Plan['lines'][0]> }) {
  const drawn = useMemo(() => {
    const groups = new Map<number, Plan['lines']>()
    for (const l of p.lines) groups.set(l.net, [...(groups.get(l.net) ?? []), l])
    return [...groups.values()].map((g) => g.map((line) => {
      const at = (points: Point[]) => pathOf(points.map(([x, y]): Point => [x - p.x, y - p.y]), CELL)
      const halo = inner(line.points)
      return { line, d: at(line.points), halo: halo.length > 1 ? at(halo) : '' }
    }))
  }, [p])
  const cls = (l: Plan['lines'][0]) => `${Number(values[l.source]) > 0 ? 'live' : ''} ${l.new ? 'new' : ''} ${near ? (near.has(l) ? 'near' : 'dim') : ''}`
  return (
    <svg className="wr" width={p.w * CELL} height={p.h * CELL} aria-hidden="true">
      {drawn.map((g, i) => (
        <g key={i}>
          {/* a wire that crosses another goes over it */}
          {g.map(({ halo }, j) => (
            <path key={j} d={halo} className="halo" />
          ))}
          {g.map(({ d, line }, j) => (
            <path key={j} d={d} className={cls(line)} />
          ))}
          {g.map(({ line }, j) => line.joint && <circle key={j} cx={(line.joint[0] - p.x) * CELL} cy={(line.joint[1] - p.y) * CELL} r="3.5" className={cls(line)} />)}
        </g>
      ))}
    </svg>
  )
})

const STATUS = { new: 'New', changed: 'Changed', gone: 'Removed' }

const Box = memo(
  function Box({ n, ox, oy, value, on, dim, pick }: { n: Node; ox: number; oy: number; value: string; on: boolean; dim: boolean; pick: (id: string, key: boolean) => void }) {
    const b = n.block
    const out = n.pins[0]?.right
    const name = title(n)
    const style = {
      left: (n.x - ox) * CELL,
      top: (n.y - oy) * CELL,
      width: n.w * CELL,
      height: n.h * CELL,
      ...(b && b.color !== '#000000' && { '--c': b.color }),
    } as CSSProperties
    const tag = n.kind === 'tag' || n.kind === 'far'
    return (
      <button
        className={`nd ${n.kind} ${on ? 'on' : ''} ${dim ? 'dim' : ''} ${b?.status ?? ''} ${tag ? (out ? 'from' : 'to') : ''}`}
        style={style}
        title={[name, place(n)].filter(Boolean).join(', ')}
        // with the keyboard, nothing was dragged
        onClick={(e) => pick(keyOf(n), e.detail === 0)}
      >
        {n.kind === 'note' ? (
          <span className="nt">{name}</span>
        ) : tag ? (
          <span className="tg">
            <b>{name}</b>
            {place(n) && <i>{place(n)}</i>}
            {value && <em>{value}</em>}
          </span>
        ) : (
          <>
            <span className="nh">
              <b>{name.split(/(?<=_)/).flatMap((t, i) => (i ? [<wbr key={i} />, t] : [t]))}</b>
              {n.kind === 'large' && (
                <i>
                  {b!.type}
                  {value && <em>{value}</em>}
                </i>
              )}
            </span>
            {n.pins.map((p, i) => (
              <span key={i} className={`pin ${p.right ? 'r' : 'l'} ${p.wired ? '' : 'idle'}`} style={{ top: (p.y - 1) * CELL }}>
                {p.key}
              </span>
            ))}
          </>
        )}
        {b?.status && <span className="vh">{STATUS[b.status]}</span>}
      </button>
    )
  },
  (a, b) => a.n === b.n && a.ox === b.ox && a.oy === b.oy && a.value === b.value && a.on === b.on && a.dim === b.dim,
)

// ── What a block is ──────────────────────────────────────────────────────────

function Details({ node: n, house, pages, again, close }: { node: Node; house: House; pages?: PageSummary[]; again: number; close: () => void }) {
  const [source, setSource] = useState(false)
  const controls = useControls(house)
  const b = n.block
  const one = b?.real ?? (n.far?.length === 1 ? n.far[0] : undefined)
  const uuid = one?.uuid ?? b?.uuid
  const gone = b?.status === 'gone'
  const { data, error } = useLoad<Wiring | null>(uuid && !gone ? `block/${uuid}` : null, again)
  const c = controlOf(n, controls)
  const here = (id: string) => pages && where(pages, id)
  const elsewhere = one && here(one.uuid)
  const value = c && state(c, house.values)
  return (
    <aside className="lgd" aria-label={title(n)}>
      <header>
        <div>
          <b>{title(n)}</b>
          <span className="m">{[one?.type ?? b?.type, one?.room, one?.device ?? (n.far ? one?.page : undefined)].filter(Boolean).join(', ')}</span>
        </div>
        <button className="ib" aria-label="Close" onClick={close}>
          <Icon name="close" />
        </button>
      </header>
      <div className="lgi">
        {b?.status && <p className={`st ${b.status}`}>{{ new: 'New, not saved yet', changed: 'Changed, not saved yet', gone: 'Removed, not saved yet' }[b.status]}</p>}
        {value && <p className="vl">{value}</p>}
        <div className="bt">
          {c && (
            <Link to={`/control/${c.uuid}`} className="btn sm">
              Open
            </Link>
          )}
          {elsewhere && !elsewhere.endsWith(`#${b?.uuid}`) && (
            <Link to={elsewhere} className="btn sm">
              Go there
            </Link>
          )}
          {uuid && !gone && (
            <button className="btn sm" aria-pressed={source} onClick={() => setSource(!source)}>
              {source ? 'Wires' : 'Source'}
            </button>
          )}
        </div>
        {source && uuid ? (
          <ControlSource uuid={uuid} again={again} />
        ) : n.far && n.far.length > 1 ? (
          <Ends title="Wired to" list={n.far.map((block) => ({ key: '', block }))} here={here} />
        ) : data ? (
          <>
            <Ends title="Gets" list={data.inputs.filter((w) => w.key !== 'OutputAPI')} here={here} />
            <Ends title="Goes to" list={data.outputs} here={here} />
            {data.params.length > 0 && (
              <section>
                <h2>Settings</h2>
                {data.params.map((p) => (
                  <div className="kv" key={p.key}>
                    <span className="m">{p.key}</span>
                    <span>{p.text}</span>
                  </div>
                ))}
              </section>
            )}
          </>
        ) : (
          data === undefined && uuid && !gone && <Wait error={error} />
        )}
      </div>
    </aside>
  )
}

function Ends({ title, list, here }: { title: string; list: { key: string; block: Block }[]; here: (id: string) => string | undefined }) {
  if (!list.length) return null
  return (
    <section>
      <h2>{title}</h2>
      {list.map(({ key, block }, i) => {
        const to = here(block.uuid)
        const body = (
          <>
            {key && <code>{key}</code>}
            <span>
              {block.title}
              <i className="m">{block.device ?? block.page}</i>
            </span>
          </>
        )
        return to ? (
          <Link key={i} to={to} className="en">
            {body}
          </Link>
        ) : (
          <div key={i} className="en">
            {body}
          </div>
        )
      })}
    </section>
  )
}
