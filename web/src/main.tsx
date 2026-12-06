import { StrictMode, useEffect, useRef, useState, type FormEvent, type KeyboardEvent } from 'react'
import { createRoot } from 'react-dom/client'
import { load, useLive, useLoad } from './api'
import { ChangesPage, DraftBar, type Draft } from './changes'
import { color, isOn, kindOf, rooms, search, type House } from './model'
import { ActivityPage, ControlPage, Devices, Home, RoomPage, SourcePage } from './pages'
import { go, usePath } from './router'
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

const NAV: [string, IconName, string][] = [
  ['', 'room', 'Home'],
  ['activity', 'activity', 'Activity'],
  ['devices', 'device', 'Devices'],
  ['changes', 'check', 'Changes'],
  ['source', 'code', 'Source'],
]

/** What can go wrong when the browser blocks storage does not matter here. */
const stored = (key: string, value?: string) => {
  try {
    if (value !== undefined) localStorage.setItem(key, value)
    return localStorage.getItem(key)
  } catch {
    return null
  }
}

function App() {
  const [open, setOpen] = useState<boolean>()
  const [theme, setTheme] = useState(stored('theme') ?? 'dark')
  const [source, setSource] = useState(false)
  const live = useLive(open === true)
  const draft = useLoad<Draft>(open && live.house ? 'draft' : null, live.draft).data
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

  const props = house && { house, fresh: live.activity, draft: live.draft, busy: live.saving?.running ?? false }
  const back = page === 'control' && control?.room ? `/room/${control.room}` : page === 'activity' && id ? `/room/${id}` : '/'
  return (
    <div className="frame">
      <nav className="rail" aria-label="Main">
        <span className="logo">lox</span>
        {NAV.map(([p, icon, title]) => (
          <Link key={p} to={`/${p}`} className={p === page && !(p === 'activity' && id) ? 'on' : ''}>
            <Icon name={icon} />
            {title}
          </Link>
        ))}
        <hr />
        {house &&
          rooms(house).map((r) => (
            <Link key={r.uuid} to={`/room/${r.uuid}`} className={r.uuid === room ? 'on' : ''}>
              {r.name}
            </Link>
          ))}
      </nav>
      <main className="app">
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
            page !== 'source' && (
              <span className="only-small">
                <Link to="/source" className="ib">
                  <Icon name="code" />
                  <span className="vh">Source</span>
                </Link>
              </span>
            )
          )}
          <button
            className="ib"
            aria-label="Switch between light and dark"
            onClick={() => setTheme(stored('theme', theme === 'dark' ? 'light' : 'dark') ?? (theme === 'dark' ? 'light' : 'dark'))}
          >
            <Icon name="theme" />
          </button>
        </div>
        {house && (live.error || !house.online) && (
          <p className="note" role="status">
            {live.error ?? 'The Miniserver is not connected. Values may be old.'}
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
        ) : page === 'devices' ? (
          <Devices />
        ) : page === 'changes' ? (
          <ChangesPage draft={draft} saving={live.saving} fresh={live.draft} />
        ) : page === 'source' ? (
          <SourcePage />
        ) : (
          <p className="m">This page does not exist.</p>
        )}
      </main>
      {house && (
        <div className="dock">
          {page !== 'changes' && <DraftBar draft={draft} saving={live.saving} />}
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
