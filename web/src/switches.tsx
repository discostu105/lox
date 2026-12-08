import { useState } from 'react'
import { load, send, useLoad } from './api'
import { Dialog } from './dialog'
import { sourcePath, type Lines } from './files'
import { full, inUse, lines, pick, upper, type Key, type Panel, type Switches, type Target } from './keys'
import { go } from './router'
import { Icon, Section, Wait } from './ui'

interface Props {
  draft: number
  busy: boolean
}

interface Editing {
  panel: Panel
  key: Key
}

export function Panels({ panels, targets, busy }: { panels: Panel[]; targets: Target[]; busy: boolean }) {
  const [open, setOpen] = useState<Editing>()
  return (
    <>
      {panels.map((p) => (
        <div className="card" key={p.id}>
          <div className="pn">
            <Icon name="switch" />
            <b>{p.name}</b>
          </div>
          {p.keys.map((k) => (
            <button key={k.uuid} className="row ky" disabled={busy} onClick={() => setOpen({ panel: p, key: k })}>
              <div>
                <b>{k.name}</b>
                {lines(k, p.room).map((l, i) => (
                  <span className={l === 'Nothing' ? 'm nil' : 'm'} key={i}>
                    {l}
                  </span>
                ))}
              </div>
              <Icon name="pen" />
            </button>
          ))}
        </div>
      ))}
      {open && <KeyEditor key={open.key.uuid} panel={open.panel} k={open.key} targets={targets} close={() => setOpen(undefined)} />}
    </>
  )
}

/** The wall switches of the house. */
export function SwitchesPage({ draft, busy }: Props) {
  const { data, error } = useLoad<Switches>('switches', draft)
  const used = data?.panels.filter(inUse) ?? []
  const free = data?.panels.filter((p) => !inUse(p)) ?? []
  const rooms = [...new Set(used.map((p) => p.room ?? ''))]
  return (
    <>
      <div>
        <h1>Wall switches</h1>
        <p className="m">What each key does. Tap one to change it.</p>
      </div>
      {!data && <Wait error={error} />}
      {data && !used.length && <p className="m">No wall switch is in use.</p>}
      <div className="cols">
        {rooms.map((r) => (
          <Section key={r} title={r || 'No room'}>
            <Panels panels={used.filter((p) => (p.room ?? '') === r)} targets={data!.targets} busy={busy} />
          </Section>
        ))}
      </div>
      {free.length > 0 && (
        <details className="fold">
          <summary>Not in use ({free.length})</summary>
          <div className="cols">
            {free.map((p) => (
              <Section key={p.id} title={p.room ?? 'No room'}>
                <Panels panels={[p]} targets={data!.targets} busy={busy} />
              </Section>
            ))}
          </div>
        </details>
      )}
    </>
  )
}

/** The wall switches of a room. */
export function RoomSwitches({ room, draft, busy }: Props & { room: string }) {
  const { data } = useLoad<Switches>('switches', draft)
  const here = data?.panels.filter((p) => p.room === room && inUse(p)) ?? []
  if (!data || !here.length) return null
  return (
    <Section title="Wall switches">
      <Panels panels={here} targets={data.targets} busy={busy} />
    </Section>
  )
}

/** Open the source of an object. */
async function showSource(uuid: string): Promise<void> {
  const { place } = await load<{ place: { file: string; ranges: Lines[] } | null }>(`source/${uuid}`)
  if (!place) throw new Error('The source does not mention this.')
  go(sourcePath(place.file, place.ranges[0]))
}

interface Chosen {
  target: string
  action: string
  editable: boolean
  does: string
  name: string
}

export function KeyEditor({ panel, k, targets, close }: { panel: Panel; k: Key; targets: Target[]; close: () => void }) {
  const [acts, setActs] = useState<Chosen[]>(k.acts.map((a) => ({ ...a, name: full(a, panel.room) })))
  const [adding, setAdding] = useState(false)
  const [query, setQuery] = useState('')
  const [lost, setLost] = useState('')
  const find = (uuid: string) => targets.find((t) => t.uuid === uuid)
  const set = (i: number, action: string) => setActs(acts.map((a, n) => (n === i ? { ...a, action } : a)))
  const add = (t: Target) => {
    const free = t.actions.find((a) => !acts.some((x) => x.target === t.uuid && x.action === a.id))
    if (free) setActs([...acts, { target: t.uuid, action: free.id, editable: true, does: free.does, name: full(t, panel.room) }])
    setAdding(false)
    setQuery('')
  }
  if (adding)
    return (
      <Dialog key="pick" title="What should it control?" close={() => setAdding(false)}>
        <input className="field" value={query} placeholder="Find a light or blind" aria-label="Find a light or blind" onChange={(e) => setQuery(e.target.value)} />
        <div className="card">
          {pick(targets, query, panel.room).map((t) => (
            <button type="button" className="row" key={t.uuid} onClick={() => add(t)}>
              <Icon name={t.kind === 'central' ? 'room' : t.kind} />
              <div>
                <b>{t.name}</b>
                {t.room && <span className="m">{t.room}</span>}
              </div>
              <Icon name="plus" />
            </button>
          ))}
        </div>
      </Dialog>
    )
  return (
    <Dialog title={`${panel.name}, ${k.name}`} close={close} done={() => send('PUT', `switches/${k.uuid}`, acts.map(({ target, action }) => ({ target, action })))}>
      <div className="card">
        {acts.map((a, i) => {
          const t = find(a.target)
          const now = t?.actions.find((x) => x.id === a.action)
          return (
            <div className="ctl" key={`${a.target} ${i}`}>
              <div className="lh">
                <Icon name={!t || t.kind === 'central' ? 'room' : t.kind} />
                <b>{a.name}</b>
                {a.editable && (
                  <button type="button" className="ib" aria-label={`Remove ${a.name}`} onClick={() => setActs(acts.toSpliced(i, 1))}>
                    <Icon name="close" />
                  </button>
                )}
              </div>
              {a.editable && t ? (
                <select className="field" value={a.action} aria-label={`What ${a.name} does`} onChange={(e) => set(i, e.target.value)}>
                  {!now && <option value={a.action}>{a.does}</option>}
                  {t.actions.map((x) => (
                    <option key={x.id} value={x.id} disabled={x.id !== a.action && acts.some((y) => y.target === a.target && y.action === x.id)}>
                      {upper(x.does)}
                    </option>
                  ))}
                </select>
              ) : (
                <p className="m s">{upper(a.does)}. Connected in Loxone Config or through logic, so it cannot change here.</p>
              )}
              {now?.also.map(([when, does]) => (
                <p className="m s" key={when}>
                  {when}: {does}
                </p>
              ))}
            </div>
          )
        })}
        {!acts.length && <p className="m none">This key controls nothing.</p>}
      </div>
      <button type="button" className="btn" onClick={() => setAdding(true)}>
        <Icon name="plus" />
        Add something
      </button>
      {k.logic.length > 0 && (
        <div className="card">
          <p className="m s none">Also goes through logic. Change this in the source.</p>
          {k.logic.map((l, i) => (
            <button type="button" className="row" key={i} onClick={() => showSource(l.uuid).then(close, (e: Error) => setLost(e.message))}>
              <Icon name="code" />
              <div>
                <b>{l.name}</b>
              </div>
            </button>
          ))}
        </div>
      )}
      {lost && <p className="err">{lost}</p>}
    </Dialog>
  )
}
