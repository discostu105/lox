import { useAtlas } from './atlas'
import type { MouseEvent, ReactNode } from 'react'
import { color, isOn, kindOf, state, closed, type Control, type House, type Kind } from './model'
import { go } from './router'

const PATHS = {
  light: 'M9 18h6M10 21h4M12 3a6 6 0 0 0-3.6 10.8c.7.6 1.1 1.3 1.1 2.2h5c0-.9.4-1.6 1.1-2.2A6 6 0 0 0 12 3z',
  blind: 'M4 4h16M5 4v16M19 4v16M5 8h14M5 12h14M5 16h14',
  climate: 'M10 14V5a2 2 0 0 1 4 0v9a4 4 0 1 1-4 0z',
  sensor: 'M5 12a7 7 0 0 1 7-7M5 12a7 7 0 0 0 7 7M9 12a3 3 0 0 1 3-3M9 12a3 3 0 0 0 3 3M15 12h4',
  switch: 'M7 5h10v14H7zM12 8v3',
  energy: 'M13 3L5 14h6l-1 7 8-11h-6z',
  other: 'M6 6h12v12H6z',
  room: 'M4 11l8-7 8 7v9H4z',
  back: 'M15 5l-7 7 7 7',
  theme: 'M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM12 2v2M12 20v2M2 12h2M20 12h2',
  activity: 'M3 12h4l3-7 4 14 3-7h4',
  device: 'M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4',
  code: 'M8 7l-5 5 5 5M16 7l5 5-5 5',
  look: 'M12 8v5M12 16.500v.1M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z',
  find: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM16 16l4.500 4.500',
  tap: 'M9 11V6a2 2 0 0 1 4 0v5l4.500 1.200c1 .3 1.600 1.200 1.400 2.200L18 20h-8l-4-5c-.8-1.200.6-2.600 1.800-1.800L9 14z',
  down: 'M7 10l5 5 5-5',
  close: 'M6 6l12 12M18 6L6 18',
  panel: 'M4 5h16v14H4zM9.500 5v14M16 10l-2 2 2 2',
  pen: 'M5 19l1-4L16 5l3 3L9 18zM14 7l3 3',
  clock: 'M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM12 8v4l3 2',
  plus: 'M12 5v14M5 12h14',
  minus: 'M5 12h14',
  fit: 'M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5',
  logic: 'M3 4h7v6H3zM14 14h7v6h-7zM10 7h4.500v7',
  chat: 'M4 5h16v11H10l-5 4v-4H4z',
  mic: 'M12 3a3 3 0 0 0-3 3v5a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3zM6 11a6 6 0 0 0 12 0M12 17v4',
  send: 'M12 19V5M6 11l6-6 6 6',
  stop: 'M7 7h10v10H7z',
  file: 'M6 3h8l4 4v14H6zM14 3v4h4',
  list: 'M8 6h12M8 12h12M8 18h12M4 6v.1M4 12v.1M4 18v.1',
  check: 'M5 12.500l4.500 4.500L19 7.500',
  user: 'M12 4a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM4 20c1-4 4-6 8-6s7 2 8 6',
} satisfies Record<Kind | string, string>

export type IconName = keyof typeof PATHS

export const Icon = ({ name }: { name: IconName }) => (
  <svg className="i" viewBox="0 0 24 24" aria-hidden="true">
    <path d={PATHS[name]} />
  </svg>
)

/** Something here is not saved yet. */
export const Mark = () => (
  <i className="mk" title="Not saved">
    <span className="vh">not saved</span>
  </i>
)

/** Not a click that opens the link elsewhere. */
export const plainClick = (e: MouseEvent) => !(e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button)

export function Link(p: { to: string; className?: string; title?: string; current?: boolean; replace?: boolean; children: ReactNode }) {
  const click = (e: MouseEvent) => {
    if (!plainClick(e)) return
    e.preventDefault()
    go(p.to, p.replace)
  }
  return (
    <a href={p.to} className={p.className} title={p.title} aria-current={p.current ? 'page' : undefined} onClick={click}>
      {p.children}
    </a>
  )
}

export function Row(p: { to?: string; lead: ReactNode; title: string; sub?: string; end?: ReactNode; className?: string }) {
  const body = (
    <>
      {p.lead}
      <div>
        <b>{p.title}</b>
        {p.sub && <span className="m">{p.sub}</span>}
      </div>
      {p.end}
    </>
  )
  const cls = `row ${p.className ?? ''}`
  return p.to ? (
    <Link to={p.to} className={cls}>
      {body}
    </Link>
  ) : (
    <div className={cls}>{body}</div>
  )
}

export const Section = ({ title, id, end, children }: { title: string; id?: string; end?: ReactNode; children: ReactNode }) => (
  <section className="sec" id={id}>
    <h2>
      {title}
      {end}
    </h2>
    {children}
  </section>
)

export const Lamp = ({ c, house }: { c: Control; house: House }) => (
  <span
    className={`orb ${isOn(c, house.values) ? 'on' : ''}`}
    style={{ '--c': color(c, house.values) } as React.CSSProperties}
  />
)

export function Window({ at }: { at: number }) {
  const slats = Math.round(at * 9)
  return (
    <svg className="window" viewBox="0 0 48 56" aria-hidden="true">
      <rect x="2" y="2" width="44" height="52" rx="4" className="gl" />
      <path d="M24 5v46M5 28h38" className="fr" />
      {Array.from({ length: slats }, (_, i) => (
        <rect key={i} x="4" y={4 + i * 5.5} width="40" height="4" rx="1" className="sl" />
      ))}
    </svg>
  )
}

export function ControlRow({ c, house, sub }: { c: Control; house: House; sub?: string }) {
  const kind = kindOf(c)
  const atlas = useAtlas()
  return (
    <Row
      to={`/control/${c.uuid}`}
      lead={kind === 'light' ? <Lamp c={c} house={house} /> : <Icon name={kind} />}
      title={c.name}
      sub={sub}
      end={
        <>
          <span className={`lv ${(kind === 'light' || kind === 'switch') && isOn(c, house.values) ? 'on' : ''}`}>{state(c, house.values)}</span>
          {atlas?.changed(c.uuid) && <Mark />}
        </>
      }
    />
  )
}

export const BlindTile = ({ c, house }: { c: Control; house: House }) => (
  <Link to={`/control/${c.uuid}`} className="win">
    <Window at={closed(c, house.values) ?? 0} />
    <b>{c.name}</b>
    <span className="m">{state(c, house.values)}</span>
    {useAtlas()?.changed(c.uuid) && <Mark />}
  </Link>
)

export const Wait = ({ error }: { error?: string }) =>
  error ? (
    <p className="note" role="alert">
      {error}
    </p>
  ) : (
    <p className="m">Loading…</p>
  )
