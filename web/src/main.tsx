import { StrictMode, useEffect, useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent } from 'react'
import { createRoot } from 'react-dom/client'
import { load, useLive, useLoad } from './api'
import { ChangesPage, count, DraftBar, type Draft } from './changes'
import { AutomationsPage } from './rules'
import { SwitchesPage } from './switches'
import { SourcePage } from './ide'
import { color, inRoom, isOn, kindOf, rooms, search, temperature, type House } from './model'
import { ActivityPage, ControlPage, Devices, Home, RoomPage } from './pages'
import type { Outside } from './outside'
import { go, usePath } from './router'
import { stored } from './stored'
import './style.css'
import { Icon, Link, Wait, type IconName } from './ui'

function Login({ done }: { done: () => void }) {
  const [password, setPassword] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const submit = async (e: FormEvent) => {
    e.preventDefault()
    setBusy(true)
    try {
      await load('login', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ password }),
      })
      done()
    } catch (e) {
      setError((e as Error).message)
      setBusy(false)
    }
  }
  return (
    <form className="login card" onSubmit={submit}>
      <span className="logo">lox</span>
      <label>
        Password
        <input type="password" autoComplete="current-password" autoFocus value={password} onChange={(e) => setPassword(e.target.value)} />
      </label>
      {error && (
        <p className="err" role="alert">
          {error === 'wrong password' ? 'That password is wrong.' : error}
        </p>
      )}
      <button className="btn pri full" disabled={busy || !password}>
        Log in
      </button>
    </form>
  )
}

function Search({ house }: { house: House }) {
  const [query, setQuery] = useState('')
  const [pick, setPick] = useState(0)
  const input = useRef<HTMLInputElement>(null)
  const found = search(house, query)
  useEffect(() => {
    const key = (e: globalThis.KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === 'k') {
        e.preventDefault()
        input.current?.focus()
      }
    }
    addEventListener('keydown', key)
    return () => removeEventListener('keydown', key)
  }, [])
  const open = (path: string) => {
    setQuery('')
    input.current?.blur()
    go(path)
  }
  const key = (e: KeyboardEvent) => {
    if (e.key === 'Escape') setQuery('')
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key]
    if (step && found.length) {
      e.preventDefault()
      setPick((pick + step + found.length) % found.length)
    }
  }
  return (
    <form
      className="ask"
      role="search"
      onSubmit={(e) => {
        e.preventDefault()
        if (found[pick]) open(found[pick].path)
      }}
    >
      {query.trim() && (
        <div className="card srl">
          {found.map((f, i) => (
            <button type="button" key={f.path} className={`row ${i === pick ? 'pk' : ''}`} onClick={() => open(f.path)}>
              <Icon name={f.kind} />
              <div>
                <b>{f.title}</b>
                <span className="m">{f.sub}</span>
              </div>
            </button>
          ))}
          {!found.length && <p className="m none">Nothing found</p>}
        </div>
      )}
      <Icon name="find" />
      <input
        ref={input}
        value={query}
        placeholder="Find a room, light or blind"
        aria-label="Find a room, light or blind"
        autoComplete="off"
        onChange={(e) => {
          setQuery(e.target.value)
          setPick(0)
        }}
        onKeyDown={key}
      />
    </form>
  )
}

/** The sidebar of a wide screen. */
function Rail(p: { house?: House; page: string; id?: string; room?: string; unsaved: number; theme: string; flip: () => void }) {
  const [mini, setMini] = useState(stored('rail') === 'mini')
  const [folded, setFolded] = useState(stored('rooms') === 'folded')
  const resize = () => {
    stored('rail', mini ? 'full' : 'mini')
    setMini(!mini)
  }
  const fold = () => {
    stored('rooms', folded ? 'open' : 'folded')
    setFolded(!folded)
  }
  return (
    <nav className={mini ? 'rail mini' : 'rail'} aria-label="Main">
      <Link to="/" className="logo">
        <span>lox</span>
      </Link>
      <div className="rb">
        {NAV.map(([to, icon, title]) => {
          const on = to === p.page && !(to === 'activity' && p.id)
          return (
            <Link key={to} to={`/${to}`} className={on ? 'ri on' : 'ri'} title={mini ? title : undefined}>
              <Icon name={icon} />
              <span>{title}</span>
              {to === 'changes' && p.unsaved > 0 && <em aria-label={`${p.unsaved} not saved`}>{p.unsaved}</em>}
            </Link>
          )
        })}
        {p.house && !mini && (
          <>
            <button className="rh" aria-expanded={!folded} onClick={fold}>
              Rooms
              <Icon name="down" />
            </button>
            {rooms(p.house)
              .filter((r) => !folded || r.uuid === p.room)
              .map((r) => {
                const lit = inRoom(p.house!, r.uuid).find((c) => kindOf(c) === 'light' && isOn(c, p.house!.values))
                return (
                  <Link key={r.uuid} to={`/room/${r.uuid}`} className={r.uuid === p.room ? 'ri on' : 'ri'}>
                    <i className="dot" style={lit && ({ '--c': color(lit, p.house!.values) } as CSSProperties)} />
                    <span>{r.name}</span>
                    {lit && <small className="vh">light on</small>}
                    <small className="tn">{temperature(p.house!, r.uuid)}</small>
                  </Link>
                )
              })}
          </>
        )}
      </div>
      <div className="rf">
        <button className="ri" onClick={p.flip} aria-label="Switch between light and dark">
          <Icon name="theme" />
          <span>{p.theme === 'dark' ? 'Light' : 'Dark'}</span>
        </button>
        <button className="ri" onClick={resize} aria-label={mini ? 'Expand the sidebar' : 'Collapse the sidebar'}>
          <Icon name="panel" />
          <span>Collapse</span>
        </button>
      </div>
    </nav>
  )
}

const NAV: [string, IconName, string][] = [
  ['', 'room', 'Home'],
  ['activity', 'activity', 'Activity'],
  ['switches', 'switch', 'Wall switches'],
  ['automations', 'clock', 'Automations'],
  ['devices', 'device', 'Devices'],
  ['changes', 'check', 'Changes'],
  ['source', 'code', 'Source'],
]

function App() {
  const [open, setOpen] = useState<boolean>()
  const [theme, setTheme] = useState(stored('theme') ?? 'dark')
  const [source, setSource] = useState(false)
  const live = useLive(open === true)
  const draft = useLoad<Draft>(open && live.house ? 'draft' : null, live.draft).data
  const outside = useLoad<Outside>(open && live.house ? 'outside' : null, live.outside).data
  const [page = '', id] = usePath()
  const house = live.house

  useEffect(() => {
    load<{ ok: boolean }>('session').then(
      (s) => setOpen(s.ok),
      () => setOpen(true),
    )
  }, [])
  useEffect(() => {
    if (live.locked) setOpen(false)
  }, [live.locked])
  useEffect(() => {
    document.documentElement.dataset.theme = theme
  }, [theme])

  const control = page === 'control' ? house?.controls.find((c) => c.uuid === id) : undefined
  const room = page === 'room' || page === 'activity' ? id : control?.room
  // the page glows in the color of the light
  const lit =
    house &&
    (control ?? house.controls.find((c) => page === 'room' && c.room === id && kindOf(c) === 'light' && isOn(c, house.values)))
  const glow = house && lit && kindOf(lit) === 'light' && isOn(lit, house.values) ? color(lit, house.values) : '#69c350'
  useEffect(() => {
    document.documentElement.style.setProperty('--lamp', glow)
  }, [glow])

  if (open === undefined) return null
  if (!open) return <Login done={() => setOpen(true)} />

  const flip = () => {
    const next = theme === 'dark' ? 'light' : 'dark'
    stored('theme', next)
    setTheme(next)
  }
  const props = house && { house, fresh: live.activity, draft: live.draft, busy: live.saving?.running ?? false }
  const back = page === 'control' && control?.room ? `/room/${control.room}` : page === 'activity' && id ? `/room/${id}` : '/'
  return (
    <div className={page === 'source' ? 'frame src' : 'frame'}>
      <Rail house={house} page={page} id={id} room={room} unsaved={count(draft)} theme={theme} flip={flip} />
      <main className="app">
        {page !== 'source' && (
          <div className="top">
            {page ? (
              <button className="ib" aria-label="Back" onClick={() => go(back)}>
                <Icon name="back" />
              </button>
            ) : (
              <span className="logo">lox</span>
            )}
            <span className="sp" />
            {page === 'control' ? (
              <div className="seg vs" role="group" aria-label="View">
                <button className={source ? '' : 'on'} aria-pressed={!source} onClick={() => setSource(false)}>
                  Simple
                </button>
                <button className={source ? 'on' : ''} aria-pressed={source} onClick={() => setSource(true)}>
                  Source
                </button>
              </div>
            ) : (
              <span className="only-small">
                <Link to="/source" className="ib">
                  <Icon name="code" />
                  <span className="vh">Source</span>
                </Link>
              </span>
            )}
            <span className="only-small">
              <button className="ib" aria-label="Switch between light and dark" onClick={flip}>
                <Icon name="theme" />
              </button>
            </span>
          </div>
        )}
        {house && (live.error || !house.online) && (
          <p className="note" role="status">
            {live.error ??
              (house.restarting
                ? 'The Miniserver restarts its program. Live values come back in about a minute.'
                : 'The Miniserver is not connected. Values may be old.')}
          </p>
        )}
        {!props ? (
          <Wait error={live.error} />
        ) : page === '' ? (
          <Home {...props} />
        ) : page === 'room' ? (
          <RoomPage {...props} room={id ?? ''} />
        ) : page === 'control' ? (
          <ControlPage key={id} {...props} uuid={id ?? ''} source={source} />
        ) : page === 'activity' ? (
          <ActivityPage {...props} room={id} />
        ) : page === 'automations' ? (
          <AutomationsPage {...props} />
        ) : page === 'switches' ? (
          <SwitchesPage {...props} />
        ) : page === 'devices' ? (
          <Devices />
        ) : page === 'changes' ? (
          <ChangesPage draft={draft} saving={live.saving} fresh={live.draft} outside={outside} />
        ) : page === 'source' ? (
          <SourcePage draft={draft} again={live.draft} />
        ) : (
          <p className="m">This page does not exist.</p>
        )}
      </main>
      {house && (
        <div className="dock">
          {page !== 'changes' && <DraftBar draft={draft} saving={live.saving} outside={outside} />}
          <Search house={house} />
        </div>
      )}
    </div>
  )
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
