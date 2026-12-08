import { useAtlas } from './atlas'
import { useState } from 'react'
import { useLoad } from './api'
import {
  alerts,
  byName,
  cause,
  closed,
  color,
  inRoom,
  isOn,
  kindOf,
  rooms,
  state,
  temperature,
  type Activity,
  type Block,
  type Control,
  type Device,
  type House,
  type Why,
} from './model'
import { Moods } from './moods'
import { Settings } from './settings'
import { RoomSwitches } from './switches'
import { clock, day, when } from './time'
import { BlindTile, ControlRow, Icon, Lamp, Link, Row, Section, Wait, Window, type IconName, Mark } from './ui'

interface Page {
  house: House
  /** Changes with every new activity */
  fresh: number
  /** Changes with the draft */
  draft: number
  /** A save is running */
  busy: boolean
}

// ── Activity ──────────────────────────────────────────────────────────────────

const causeIcon = (a: Activity): IconName =>
  a.triggerType === 'user' ? 'user' : a.triggerType === 'logic' || a.triggerType === 'rule' ? 'activity' : 'tap'

function Events({ list, house, named }: { list: Activity[]; house: House; named: boolean }) {
  return (
    <div className="card">
      {list.map((a) => {
        const c = house.controls.find((c) => c.uuid === a.control)
        const what = [a.what, ...(a.impacts ?? [])].join('. ')
        return (
          <Row
            key={`${a.control} ${a.ts} ${a.what} ${a.trigger}`}
            className="ev"
            to={named && c ? `/control/${c.uuid}` : undefined}
            lead={<Icon name={causeIcon(a)} />}
            title={named ? (c?.name ?? 'Removed control') : what}
            sub={named ? `${what}. ${cause(a)}` : cause(a)}
            end={<span className="m tn">{clock(a.ts)}</span>}
          />
        )
      })}
    </div>
  )
}

export function ActivityPage({ house, fresh, room }: Page & { room?: string }) {
  const { data, error } = useLoad<Activity[]>(`activity${room ? `?room=${encodeURIComponent(room)}` : ''}`, fresh)
  const days = [...new Set((data ?? []).map((a) => day(a.ts)))]
  const withHistory = new Set(house.controls.filter((c) => c.history).map((c) => c.room))
  return (
    <>
      <div>
        <h1>Activity</h1>
        <p className="m">What switched, and what caused it</p>
      </div>
      <div className="chips">
        <Link to="/activity" className={`chip ${room ? '' : 'on'}`}>
          Everything
        </Link>
        {rooms(house)
          .filter((r) => withHistory.has(r.uuid))
          .map((r) => (
            <Link key={r.uuid} to={`/activity/${r.uuid}`} className={`chip ${r.uuid === room ? 'on' : ''}`}>
              {r.name}
            </Link>
          ))}
      </div>
      {!data ? (
        <Wait error={error} />
      ) : data.length ? (
        days.map((d) => (
          <Section key={d} title={d}>
            <Events list={data.filter((a) => day(a.ts) === d)} house={house} named />
          </Section>
        ))
      ) : (
        <p className="m">Nothing yet. loxli records from the moment it runs.</p>
      )}
    </>
  )
}

// ── Home ──────────────────────────────────────────────────────────────────────

function lights(house: House, room: string): string {
  const all = inRoom(house, room).filter((c) => kindOf(c) === 'light')
  const on = all.filter((c) => isOn(c, house.values)).length
  if (!all.length) return ''
  return on ? `${on} light${on > 1 ? 's' : ''} on` : 'Lights off'
}

export function Home({ house }: Page) {
  const devices = useLoad<Device[]>('devices').data?.filter((d) => d.status !== 'ok')
  const found = alerts(house)
  const atlas = useAtlas()
  const name = new Map(house.rooms.map((r) => [r.uuid, r.name]))
  return (
    <>
      <h1>{house.name || 'Home'}</h1>
      {found.length + (devices?.length ?? 0) > 0 && (
        <Section title="Worth a look">
          <div className="card look">
            {found.map((a) => (
              <Row
                key={a.control}
                to={`/control/${a.control}`}
                lead={<Icon name="look" />}
                title={a.title}
                sub={name.get(a.room ?? '')}
              />
            ))}
            {!!devices?.length && (
              <Row
                to="/devices"
                lead={<Icon name="look" />}
                title={devices.length === 1 ? '1 device has a problem' : `${devices.length} devices have problems`}
                sub={devices
                  .slice(0, 3)
                  .map((d) => d.name)
                  .join(', ')}
              />
            )}
          </div>
        </Section>
      )}
      <Section title="Rooms">
        <div className="rooms">
          {rooms(house).map((r) => {
            const lit = inRoom(house, r.uuid).find((c) => kindOf(c) === 'light' && isOn(c, house.values))
            return (
              <Link key={r.uuid} to={`/room/${r.uuid}`} className="card room">
                {lit && <i style={{ '--c': color(lit, house.values) } as React.CSSProperties} />}
                <b>
                  {r.name}
                  {atlas?.changedIn(r.uuid) && <Mark />}
                </b>
                <span className="m rl">
                  <span>{lights(house, r.uuid)}</span>
                  <span className="tn">{temperature(house, r.uuid)}</span>
                </span>
              </Link>
            )
          })}
        </div>
      </Section>
      <div className="card only-small">
        <Row to="/activity" lead={<Icon name="activity" />} title="Activity" sub="What switched, and why" />
        <Row to="/switches" lead={<Icon name="switch" />} title="Wall switches" sub="What each key does" />
        <Row to="/automations" lead={<Icon name="clock" />} title="Automations" sub="What the house does by itself" />
        <Row to="/devices" lead={<Icon name="device" />} title="Devices" />
        <Row to="/logic" lead={<Icon name="logic" />} title="Logic" sub="The pages of Loxone Config" />
        <Row to="/changes" lead={<Icon name="check" />} title="Changes" sub="What you changed, and undo" />
      </div>
    </>
  )
}

// ── Room ──────────────────────────────────────────────────────────────────────

export function RoomPage({ house, fresh, draft, busy, room }: Page & { room: string }) {
  const { data } = useLoad<Activity[]>(`activity?limit=4&room=${encodeURIComponent(room)}`, fresh)
  const r = house.rooms.find((r) => r.uuid === room)
  if (!r) return <p className="m">This room does not exist.</p>
  const of = (...kinds: string[]) =>
    inRoom(house, room)
      .filter((c) => kinds.includes(kindOf(c)))
      .sort(byName)
  const group = (title: string, cs: Control[]) =>
    cs.length > 0 && (
      <Section title={title}>
        <div className="card">
          {cs.map((c) => (
            <ControlRow key={c.uuid} c={c} house={house} />
          ))}
        </div>
      </Section>
    )
  const blinds = of('blind')
  return (
    <>
      <h1>{r.name}</h1>
      <div className="cols">
        {group('Lights', of('light'))}
        {blinds.length > 0 && (
          <Section title="Blinds">
            <div className="card wins">
              {blinds.map((c) => (
                <BlindTile key={c.uuid} c={c} house={house} />
              ))}
            </div>
          </Section>
        )}
        <RoomSwitches room={r.name} draft={draft} busy={busy} />
        {group('Climate and sensors', of('climate', 'sensor'))}
        {group('Switches', of('switch'))}
        {!!data?.length && (
          <Section
            title="Lately"
            end={
              <Link to={`/activity/${room}`} className="lk">
                All
              </Link>
            }
          >
            <Events list={data} house={house} named />
          </Section>
        )}
        {group('Energy', of('energy'))}
        {group('More', of('other'))}
      </div>
    </>
  )
}

// ── Control ───────────────────────────────────────────────────────────────────

/** Where a block is, in words. */
const place = (b: Block) => [b.device, b.room ?? b.page].filter((x) => x && x !== b.title).join(', ')

function Blocks({ title, wires }: { title: string; wires: { key: string; block: Block }[] }) {
  if (!wires.length) return null
  return (
    <Section title={title}>
      <div className="card">
        {wires.map((w, i) => (
          <Row
            key={i}
            lead={<Icon name={w.block.device ? 'device' : 'other'} />}
            title={w.block.title || w.block.type}
            sub={place(w.block)}
            end={<span className="m s">{w.key}</span>}
          />
        ))}
      </div>
    </Section>
  )
}

function Because({ a, why }: { a: Activity; why?: Why }) {
  const trigger = a.triggerUuid ? why?.triggers[a.triggerUuid] : undefined
  const steps: [IconName, string][] = [
    [causeIcon(a), cause(a, trigger)],
    ['activity', a.what],
    ...(a.impacts ?? []).map((i): [IconName, string] => ['light', i]),
  ]
  return (
    <div className="card pad">
      <ol className="chain">
        {steps.map(([icon, text], i) => (
          <li key={i}>
            <Icon name={icon} />
            <div>
              <b>{text}</b>
            </div>
            {i === 0 && <span className="m tn">{when(a.ts)}</span>}
          </li>
        ))}
      </ol>
    </div>
  )
}

export function ControlPage({ house, fresh, draft, busy, uuid }: Page & { uuid: string }) {
  const c = house.controls.find((c) => c.uuid === uuid)
  const activity = useLoad<Activity[]>(c?.history ? `activity?limit=20&control=${encodeURIComponent(uuid)}` : null, fresh)
  const changed = useAtlas()?.changed(uuid)
  const why = useLoad<Why>(c ? `why/${uuid}` : null, fresh)
  if (!c) return <p className="m">This control does not exist.</p>
  const room = house.rooms.find((r) => r.uuid === c.room)
  const kind = kindOf(c)
  const last = activity.data?.[0]
  return (
    <>
      <div>
        <h1>{c.name}</h1>
        {room && (
          <Link to={`/room/${room.uuid}`} className="m sub">
            {room.name}
          </Link>
        )}
        {changed && (
          <Link to="/changes" className="uns">
            <Mark />
            Changed, not saved yet
          </Link>
        )}
      </div>
      <div className="card nowc">
        {kind === 'light' ? (
          <Lamp c={c} house={house} />
        ) : kind === 'blind' ? (
          <Window at={closed(c, house.values) ?? 0} />
        ) : (
          <Icon name={kind} />
        )}
        <div>
          <b>{state(c, house.values) || 'No value'}</b>
          {last && <span className="m">Last event {when(last.ts)}</span>}
        </div>
      </div>
      {c.type === 'LightControllerV2' && <Moods light={c} online={house.online && !house.restarting} draft={draft} busy={busy} />}
      {(c.type === 'LightControllerV2' || c.type === 'Jalousie') && <Settings uuid={uuid} blind={kind === 'blind'} draft={draft} busy={busy} />}
      {c.history && (
        <Section title="Why?">
          {last ? (
            <Because a={last} why={why.data} />
          ) : activity.data ? (
            <p className="m">Nothing has happened since loxli started recording.</p>
          ) : (
            <Wait error={activity.error} />
          )}
        </Section>
      )}
      <div className="cols">
        {(activity.data?.length ?? 0) > 1 && (
          <Section title="Before that">
            <Earlier list={activity.data!.slice(1)} house={house} />
          </Section>
        )}
        {why.data?.wiring && (
          <>
            <Blocks title="Can switch it" wires={why.data.wiring.inputs} />
            <Blocks title="It switches" wires={why.data.wiring.outputs} />
            {why.data.wiring.params.length > 0 && (
              <Section title="Settings in Loxone Config">
                <div className="card">
                  {why.data.wiring.params.map((p) => (
                    <div className="kv" key={p.key}>
                      <span className="m">{p.key}</span>
                      <span>{p.text}</span>
                    </div>
                  ))}
                </div>
              </Section>
            )}
          </>
        )}
      </div>
      {!why.data && <Wait error={why.error} />}
    </>
  )
}

function Earlier({ list, house }: { list: Activity[]; house: House }) {
  const [all, setAll] = useState(false)
  return (
    <>
      <Events list={all ? list : list.slice(0, 4)} house={house} named={false} />
      {!all && list.length > 4 && (
        <button className="lk" onClick={() => setAll(true)}>
          Show {list.length - 4} more
        </button>
      )}
    </>
  )
}

// ── Devices ───────────────────────────────────────────────────────────────────

const PROBLEM: Record<Device['status'], string> = {
  ok: '',
  offline: 'not reachable',
  missing: 'the Miniserver does not find it',
  'not-in-program': 'not in the program',
  'serial-changed': 'replaced by another device',
}

export function Devices() {
  const { data, error } = useLoad<Device[]>('devices')
  const row = (d: Device, i: number) => (
    <Row
      key={i}
      className={d.status === 'ok' ? 'dv' : 'dv off'}
      lead={<Icon name="device" />}
      title={d.name}
      sub={[d.type, d.status !== 'ok' && d.place, PROBLEM[d.status], d.firmware && `firmware ${d.firmware}`].filter(Boolean).join(', ')}
    />
  )
  const bad = data?.filter((d) => d.status !== 'ok') ?? []
  const places = [...new Set(data?.filter((d) => d.status === 'ok').map((d) => d.place ?? ''))].sort((a, b) => Number(!a) - Number(!b) || a.localeCompare(b))
  return (
    <>
      <div>
        <h1>Devices</h1>
        {data && (
          <p className="m">
            {data.length - bad.length} working{bad.length > 0 && `, ${bad.length} with problems`}
          </p>
        )}
      </div>
      {!data && <Wait error={error} />}
      {bad.length > 0 && (
        <Section title="Problems">
          <div className="card">{bad.map(row)}</div>
        </Section>
      )}
      <div className="cols">
        {places.map((p) => (
          <Section key={p} title={p || 'No room'}>
            <div className="card">{data?.filter((d) => d.status === 'ok' && (d.place ?? '') === p).map(row)}</div>
          </Section>
        ))}
      </div>
    </>
  )
}
