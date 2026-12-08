import { StrictMode, useEffect, useMemo, useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent } from 'react'
import { createRoot } from 'react-dom/client'
import { load, useLive, useLoad } from './api'
import { ChatPanel, isWish, useChat, type About, type Overview } from './chat'
import { ComparePage } from './compare'
import { ChangesPage, count, DraftBar, type Draft } from './changes'
import { AutomationsPage } from './rules'
import { SwitchesPage } from './switches'
import { SourcePage } from './ide'
import { LogicPages, LogicPageView } from './logic'
import { Atlas, AtlasContext, type Subject, type View, type Ways, type WorldMap } from './atlas'
import { useCursor } from './cursor'
import { loadFiles } from './language'
import { color, inRoom, isOn, kindOf, rooms, temperature, type House, type SourceFile } from './model'
import { ActivityPage, ControlPage, Home, RoomPage } from './pages'
import { DevicePage, Devices } from './devices'
import type { Outside } from './outside'
import { back, go, useHash, usePath } from './router'
import { Scroll, useKeyboard } from './scroll'
import { stored } from './stored'
import './style.css'
import { Icon, Link, Wait, type IconName } from './ui'
import { ChangesViews, RoomPlaces, Views } from './views'
import { canRecord } from './voice'

function Login({ done }: { done: () => void }) {
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const submit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault()
    // from the form: password managers may fill it in without an event React sees
    const password = new FormData(e.currentTarget).get('password')
    setError('')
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
    <form className="login card" method="post" action="/login" onSubmit={submit}>
      <span className="logo">loxli</span>
      {/* Password managers look for a user name, and for a tap: no autoFocus, which comes before they are ready */}
      <label htmlFor="username">
        User
        <input id="username" name="username" type="text" autoComplete="username" autoCapitalize="none" spellCheck={false} defaultValue="loxli" />
      </label>
      <label htmlFor="password">
        Password
        <input id="password" name="password" type="password" autoComplete="current-password" required />
      </label>
      {error && (
        <p className="err" role="alert">
          {error === 'wrong password' ? 'That password is wrong.' : error}
        </p>
      )}
      <button type="submit" className="btn pri full" disabled={busy}>
        Log in
      </button>
    </form>
  )
}

/** `ask` and `chat` are there if there is an assistant. */
function Search(p: { house: House; atlas: Atlas; view?: View; again: unknown; ask?: (text: string) => void; chat?: () => void; speak?: () => void }) {
  const { house, atlas, view, again, ask, chat, speak } = p
  const [query, setQuery] = useState('')
  const [pick, setPick] = useState<number>()
  const input = useRef<HTMLInputElement>(null)
  const [files, setFiles] = useState<SourceFile[]>([])
  const using = !!query
  useEffect(() => {
    let gone = false
    // without them, it finds the rest
    if (using) loadFiles().then((f) => f && !gone && setFiles(f.files), () => {})
    return () => {
      gone = true
    }
  }, [using, again])
  const found = useMemo(() => atlas.find(house, files, query, view), [atlas, house, files, query, view])
  const rows = found.length + (ask ? 1 : 0)
  const at = pick ?? (ask && isWish(query, found.length) ? found.length : 0)
  const label = ask ? 'Find or ask something' : 'Find something'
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
  const tell = () => {
    if (!ask) return
    ask(query)
    setQuery('')
    input.current?.blur()
  }
  const key = (e: KeyboardEvent) => {
    if (e.key === 'Escape') setQuery('')
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key]
    if (step && rows) {
      e.preventDefault()
      setPick((at + step + rows) % rows)
    }
  }
  return (
    <form
      className="ask"
      role="search"
      onSubmit={(e) => {
        e.preventDefault()
        if (!query.trim()) return
        if (found[at]) open(found[at].path)
        else tell()
      }}
    >
      {query.trim() && (
        <div className="card srl">
          {found.map((f, i) => (
            <button type="button" key={f.path} ref={i === pick ? seen : undefined} className={`row ${i === at ? 'pk' : ''} ${f.kind === 'code' ? 'cd' : ''}`} onClick={() => open(f.path)}>
              <Icon name={f.kind} />
              <div>
                <b>{f.title}</b>
                <span className="m">{f.sub}</span>
              </div>
            </button>
          ))}
          {ask ? (
            <button type="button" className={`row asks ${at === found.length ? 'pk' : ''}`} onClick={tell}>
              <Icon name="chat" />
              <div>
                <b>Ask the assistant</b>
                <span className="m">{query}</span>
              </div>
            </button>
          ) : (
            !found.length && <p className="m none">Nothing found</p>
          )}
        </div>
      )}
      <Icon name="find" />
      <input
        ref={input}
        value={query}
        placeholder={label}
        aria-label={label}
        autoComplete="off"
        onChange={(e) => {
          setQuery(e.target.value)
          setPick(undefined)
        }}
        onKeyDown={key}
      />
      {speak && !query && (
        <button type="button" className="ib" aria-label="Speak to the assistant" onClick={speak}>
          <Icon name="mic" />
        </button>
      )}
      {chat && (
        <button type="button" className="ib" aria-label="Assistant" onClick={chat}>
          <Icon name="chat" />
        </button>
      )}
    </form>
  )
}

/** Keep what the arrow keys picked in sight. */
const seen = (el: HTMLElement | null) => el?.scrollIntoView({ block: 'nearest' })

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
        <span>loxli</span>
      </Link>
      <div className="rb">
        {NAV.map(([to, icon, title]) => {
          // the room is marked, however it is shown
          const on = (to === p.page || (to === 'devices' && p.page === 'device')) && !(to === 'activity' && p.id) && !(p.room && (to === 'logic' || to === 'source'))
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
  ['logic', 'logic', 'Logic'],
  ['source', 'code', 'Source'],
]

/** What the user looks at, for the assistant. */
function seenAs({ kind, id }: Subject, ways: Ways): About | undefined {
  if (kind === 'thing') return ways.title ? { title: ways.title, page: ways.control ?? '', block: id } : undefined
  if (kind === 'room') return { title: ways.title, page: `/room/${id}` }
  const file = ways.source?.split('#')[0]
  return file ? { title: ways.title || decodeURIComponent(file.slice('/source/'.length)), page: file } : undefined
}

function App() {
  const [open, setOpen] = useState<boolean>()
  const [theme, setTheme] = useState(stored('theme') ?? 'dark')
  const live = useLive(open === true)
  useKeyboard()
  const draft = useLoad<Draft>(open && live.house ? 'draft' : null, live.draft).data
  const outside = useLoad<Outside>(open && live.house ? 'outside' : null, live.outside).data
  const overview = useLoad<Overview>(open && live.house ? 'ai' : null).data
  const ai = overview?.on ?? false
  const speech = canRecord && (overview?.speech ?? false)
  const chat = useChat()
  const talking = ai && chat.open
  const path = usePath()
  const [page = '', id, sub] = path
  const hash = useHash()
  const cursor = useCursor()
  const house = live.house
  const again = `${live.draft} ${live.outside} ${live.saving?.running}`
  const { data: map, error: mapError } = useLoad<WorldMap>(open && house ? 'map' : null, again)
  const { rooms: houseRooms, controls: houseControls } = house ?? {}
  const atlas = useMemo(
    () => houseRooms && houseControls && new Atlas(map ?? { things: [], refs: {}, pages: [] }, { rooms: houseRooms, controls: houseControls }),
    [map, houseRooms, houseControls],
  )
  const file = path.slice(1).join('/')
  const at = atlas?.at(path, hash, page === 'source' && cursor?.file === file ? cursor.line : undefined)
  const ways = at && atlas?.ways(at.subject)
  const about = at && ways && seenAs(at.subject, ways)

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
  const room = page === 'activity' ? id : ways?.room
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
  // it scrolls by itself
  const comparing = page === 'changes' && id === 'source'
  const full = comparing || page === 'source' || (page === 'logic' && !!id)
  const props = house && { house, fresh: live.activity, draft: live.draft, busy: live.saving?.running ?? false }
  const up = page === 'control' && control?.room ? `/room/${control.room}` : page === 'activity' && id ? `/room/${id}` : page === 'device' ? '/devices' : page === 'logic' ? '/logic' : page === 'source' ? '/source' : comparing ? '/changes' : '/'
  const body = !props ? (
    <Wait error={live.error} />
  ) : page === '' ? (
    <Home {...props} />
  ) : page === 'room' && atlas && id && (sub === 'logic' || sub === 'source') ? (
    map ? (
      <RoomPlaces atlas={atlas} room={id} name={ways?.title ?? ''} what={sub} again={again} />
    ) : (
      <Wait error={mapError} />
    )
  ) : page === 'room' ? (
    <RoomPage {...props} room={id ?? ''} />
  ) : page === 'control' ? (
    <ControlPage key={id} {...props} uuid={id ?? ''} />
  ) : page === 'activity' ? (
    <ActivityPage {...props} room={id} />
  ) : page === 'automations' ? (
    <AutomationsPage {...props} />
  ) : page === 'switches' ? (
    <SwitchesPage {...props} />
  ) : page === 'devices' ? (
    <Devices />
  ) : page === 'device' ? (
    <DevicePage key={id} {...props} uuid={id ?? ''} />
  ) : comparing ? (
    <ComparePage draft={draft} />
  ) : page === 'changes' ? (
    <ChangesPage draft={draft} saving={live.saving} fresh={live.draft} outside={outside} />
  ) : page === 'source' ? (
    <SourcePage again={again} />
  ) : page === 'logic' ? (
    !id ? (
      <LogicPages again={again} />
    ) : (
      <LogicPageView house={props.house} uuid={id} again={again} draft={live.draft} />
    )
  ) : (
    <p className="m">This page does not exist.</p>
  )
  return (
    <AtlasContext value={atlas}>
      <div className={talking ? 'frame talk' : 'frame'}>
        <Rail house={house} page={page} id={id} room={room} unsaved={count(draft)} theme={theme} flip={flip} />
        <main className="app">
          <div className={page ? 'top' : 'top home'}>
            {page ? (
              <button className="ib" aria-label="Back" onClick={() => back(up)}>
                <Icon name="back" />
              </button>
            ) : (
              <span className="logo">loxli</span>
            )}
            {at ? (
              <>
                <Views ways={ways} view={at.view} />
                {full && <span className="m vt">{ways?.title}</span>}
              </>
            ) : page === 'changes' && (comparing || count(draft) > 0) ? (
              <ChangesViews source={comparing} />
            ) : (
              <>
                <span className="sp" />
                <span className="only-small">
                  <Link to="/source" className="ib">
                    <Icon name="code" />
                    <span className="vh">Source</span>
                  </Link>
                </span>
              </>
            )}
            <span className="only-small">
              <button className="ib" aria-label="Switch between light and dark" onClick={flip}>
                <Icon name="theme" />
              </button>
            </span>
          </div>
          {house && (live.error || !house.online) && (
            <p className="note" role="status">
              {live.error ??
                (house.restarting
                  ? 'The Miniserver restarts its program. Live values come back in about a minute.'
                  : 'The Miniserver is not connected. Values may be old.')}
            </p>
          )}
          {full ? (
            body
          ) : (
            <Scroll key={path.join('/')} path={path.join('/')}>
              {body}
            </Scroll>
          )}
        </main>
        {house && (
          <div className="dock">
            {(page !== 'changes' || comparing) && <DraftBar draft={draft} saving={live.saving} outside={outside} review={comparing ? 'Save or discard' : undefined} />}
            {atlas && <Search house={house} atlas={atlas} view={at?.view} again={live.draft} ask={ai ? chat.ask : undefined} chat={ai ? (chat.open ? chat.hide : chat.show) : undefined} speak={speech ? chat.speak : undefined} />}
          </div>
        )}
        {talking && <ChatPanel chat={chat} news={live.news} fresh={live.again + live.draft} saving={live.saving} about={about} speech={speech} />}
      </div>
    </AtlasContext>
  )
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
