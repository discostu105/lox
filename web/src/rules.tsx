import { useEffect, useState } from 'react'
import { send, useLoad } from './api'
import {
  DAYS,
  dayName,
  dayText,
  doText,
  condText,
  hm,
  minutes,
  short,
  SUN,
  thenText,
  timesText,
  week,
  whenText,
  type Automations,
  type Cond,
  type Do,
  type Line,
  type Rule,
  type RuleTarget,
  type Schedule,
} from './autos'
import { Dialog } from './dialog'
import { full, pick, upper } from './keys'
import { go, useHash } from './router'
import { SettingEditor } from './settings'
import { Icon, Row, Section, Wait } from './ui'

interface Props {
  draft: number
  busy: boolean
}

const NEW: Rule = { id: null, title: '', active: true, groups: [[]], then: [], unclear: null, own: true }

/** What the house does by itself. */
export function AutomationsPage({ draft, busy }: Props) {
  const { data, error } = useLoad<Automations>('automations', draft)
  const [rule, setRule] = useState<Rule>()
  const [schedule, setSchedule] = useState<Schedule>()
  const [pulse, setPulse] = useState<Automations['pulses'][0]>()
  const [failed, setFailed] = useState('')
  // a link may ask for one
  const wanted = useHash().slice(1)
  useEffect(() => {
    if (!data || !wanted) return
    const r = data.rules.find((r) => r.uuid === wanted)
    if (r?.id && !r.unclear && !busy) setRule(r)
    if (data.editable && !busy) setPulse(data.pulses.find((p) => p.uuid === wanted))
    go('/automations', true)
  }, [data, wanted, busy])
  const own = data?.rules.filter((r) => r.id) ?? []
  const app = data?.rules.filter((r) => !r.id) ?? []
  const flip = ({ id, title, active, groups, then }: Rule) => {
    setFailed('')
    send('PUT', `automations/${id}`, { title, active: !active, groups, then }).catch((e: Error) => setFailed(e.message))
  }
  const words = (r: Rule) =>
    r.unclear ? (
      <span className="m">Only the Loxone app can show this one.</span>
    ) : (
      <>
        <span className="m">{whenText(r, data!)}</span>
        <span className="m">{thenText(r, data!)}</span>
      </>
    )
  return (
    <>
      <div>
        <h1>Automations</h1>
        <p className="m">What the house does by itself.</p>
      </div>
      {!data && <Wait error={error} />}
      {failed && (
        <p className="err" role="alert">
          {failed}
        </p>
      )}
      {data?.editable && (
        <div>
          <button className="btn" disabled={busy} onClick={() => setRule(NEW)}>
            New automation
          </button>
        </div>
      )}
      {own.length > 0 && (
        <div className="card">
          {own.map((r) => (
            <div className={r.active ? 'au' : 'au off'} key={r.id}>
              <button className="row ky" disabled={busy || !!r.unclear} onClick={() => setRule(r)}>
                <div>
                  <b>{r.title}</b>
                  {words(r)}
                </div>
              </button>
              <button className="tgl" role="switch" aria-checked={r.active} aria-label={`${r.title} on`} disabled={busy || !!r.unclear} onClick={() => flip(r)}>
                <i />
              </button>
            </div>
          ))}
        </div>
      )}
      {app.length > 0 && (
        <Section title="Made in the Loxone app">
          <p className="m">Change these in the app.</p>
          <div className="card">
            {app.map((r) => (
              <div className={r.active ? 'row ky' : 'row ky offr'} key={r.title}>
                <div>
                  <b>{r.title}</b>
                  {words(r)}
                </div>
                <span className="m s">{r.active ? 'On' : 'Off'}</span>
              </div>
            ))}
          </div>
        </Section>
      )}
      <div className="cols">
        {data && data.schedules.length > 0 && (
          <Section title="Schedules">
            <div className="card">
              {data.schedules.map((s) => (
                <button className="row ky" key={s.id} disabled={busy} onClick={() => setSchedule(s)}>
                  <div>
                    <b>{s.timers.join(', ') || s.id}</b>
                    {s.lines.map((l, i) => (
                      <span className="m" key={i}>
                        {dayText(l.days)}: {timesText(l)}
                      </span>
                    ))}
                  </div>
                  <Icon name="pen" />
                </button>
              ))}
            </div>
          </Section>
        )}
        {data && data.pulses.length > 0 && (
          <Section title="Once a day">
            <div className="card">
              {data.pulses.map((p) => (
                <button className="row ky" key={p.uuid} disabled={busy || !data.editable} onClick={() => setPulse(p)}>
                  <Icon name="clock" />
                  <div>
                    <b>{p.name}</b>
                    {p.at !== null && <span className="m">At {hm(p.at)}</span>}
                  </div>
                  <Icon name="pen" />
                </button>
              ))}
            </div>
          </Section>
        )}
        {data && data.timers.length > 0 && (
          <Section title="Timers set in the Loxone app">
            <div className="card">
              {data.timers.map((t, i) => (
                <Row key={i} lead={<Icon name="clock" />} title={t} />
              ))}
            </div>
          </Section>
        )}
        {data && data.modes.length > 0 && (
          <Section title="Operating modes">
            <p className="m">Automations can ask for these and switch them: {data.modes.join(', ')}.</p>
          </Section>
        )}
      </div>
      {rule && <RuleEditor a={data!} rule={rule} close={() => setRule(undefined)} />}
      {schedule && <ScheduleEditor s={schedule} close={() => setSchedule(undefined)} />}
      {pulse && (
        <SettingEditor
          uuid={pulse.uuid}
          what="things"
          s={{ key: 'At', name: pulse.name, help: '', unit: 'clock', min: 0, max: 1439, step: 1, flag: false, choices: [], advanced: false, value: pulse.at, shared: 1, connected: false }}
          close={() => setPulse(undefined)}
        />
      )}
    </>
  )
}

function Days({ days, set }: { days: string[]; set: (d: string[]) => void }) {
  return (
    <div className="days">
      {DAYS.map((d) => (
        <button type="button" key={d} aria-pressed={days.includes(d)} onClick={() => set(DAYS.filter((x) => (x === d) !== days.includes(x)))}>
          {dayName(d)}
        </button>
      ))}
    </div>
  )
}

const Time = ({ at, set, label }: { at: number; set: (m: number) => void; label: string }) => (
  <input
    className="field"
    type="time"
    aria-label={label}
    value={hm(at % 1440)}
    onChange={(e) => {
      const m = minutes(e.target.value)
      if (m !== undefined) set(m)
    }}
  />
)

const Choice = ({ value, set, of, label }: { value: string; set: (v: string) => void; of: [string, string][]; label: string }) => (
  <select className="field" aria-label={label} value={value} onChange={(e) => set(e.target.value)}>
    {!of.some(([v]) => v === value) && <option value={value}>{value}</option>}
    {of.map(([v, t]) => (
      <option key={v} value={v}>
        {t}
      </option>
    ))}
  </select>
)

function CondField({ c, set, a }: { c: Cond; set: (c: Cond) => void; a: Automations }) {
  const onOff = (on: boolean, put: (on: boolean) => void, yes: string, no: string) => (
    <Choice label="State" value={on ? 'y' : 'n'} set={(v) => put(v === 'y')} of={[['y', yes], ['n', no]]} />
  )
  switch (c.kind) {
    case 'time':
      return <Time label="Time" at={c.at} set={(at) => set({ ...c, at })} />
    case 'weekday':
      return <Days days={c.days} set={(days) => set({ ...c, days })} />
    case 'sun':
      return <Choice label="Sun" value={c.what} set={(what) => set({ ...c, what })} of={SUN} />
    case 'daylight':
      return onOff(c.on, (on) => set({ ...c, on }), 'By day', 'By night')
    case 'mode':
      return (
        <>
          <Choice label="Mode" value={c.mode} set={(mode) => set({ ...c, mode })} of={a.modes.map((m) => [m, m])} />
          {onOff(c.on, (on) => set({ ...c, on }), 'is on', 'is off')}
        </>
      )
    case 'switch':
      return (
        <>
          <Choice label="Switch" value={c.target} set={(target) => set({ ...c, target })} of={a.targets.filter((t) => t.asks).map((t) => [t.uuid, full(t)])} />
          {onOff(c.on, (on) => set({ ...c, on }), 'is on', 'is off')}
        </>
      )
    case 'weather':
      return (
        <>
          <Choice
            label="Weather"
            value={c.field}
            set={(field) => set({ ...c, field, op: field === 'sunshine' ? 'is' : c.op === 'below' ? 'below' : 'above', value: field === 'sunshine' ? 1 : field === 'wind' ? 50 : 25 })}
            of={[['sunshine', 'Sunshine'], ['temperature', 'Temperature outside'], ['wind', 'Wind']]}
          />
          {c.field === 'sunshine' ? (
            onOff(c.value !== 0, (on) => set({ ...c, value: on ? 1 : 0 }), 'The sun shines', 'The sun does not shine')
          ) : (
            <div className="pair">
              <Choice label="Above or below" value={c.op} set={(op) => set({ ...c, op })} of={[['above', 'Above'], ['below', 'Below']]} />
              <input className="field" type="number" aria-label="Value" value={c.value} onChange={(e) => set({ ...c, value: Number(e.target.value) })} />
            </div>
          )}
        </>
      )
    case 'other':
      return <p className="m">{c.text}</p>
  }
}

const LABEL: Record<Cond['kind'] | Do['kind'], string> = {
  time: 'Time of day',
  weekday: 'On these days',
  sun: 'Sunrise or sunset',
  daylight: 'Day or night',
  mode: 'Operating mode',
  switch: 'A switch',
  weather: 'Weather',
  other: 'Something else',
  control: 'Control',
  wait: 'Wait',
  notify: 'Message to the app',
}

function Remove({ what, go }: { what: string; go: () => void }) {
  return (
    <button type="button" className="ib" aria-label={`Remove ${what}`} onClick={go}>
      <Icon name="close" />
    </button>
  )
}

function RuleEditor({ a, rule, close }: { a: Automations; rule: Rule; close: () => void }) {
  const [title, setTitle] = useState(rule.title)
  const [active, setActive] = useState(rule.active)
  const [groups, setGroups] = useState(rule.groups)
  const [then, setThen] = useState(rule.then)
  const [adding, setAdding] = useState(false)
  const [query, setQuery] = useState('')
  const [sure, setSure] = useState(false)
  const body = { title, active, groups, then }
  const path = rule.id ? `automations/${rule.id}` : 'automations'
  const asks = a.targets.find((t) => t.asks)

  const fresh = (kind: string): Cond => {
    switch (kind) {
      case 'time':
        return { kind, at: 18 * 60 }
      case 'weekday':
        return { kind, days: DAYS.slice(0, 5) }
      case 'sun':
        return { kind, what: 'sunset' }
      case 'daylight':
        return { kind, on: false }
      case 'mode':
        return { kind, mode: a.modes[0], on: true }
      case 'switch':
        return { kind, target: asks!.uuid, on: true }
      default:
        return { kind: 'weather', field: 'sunshine', op: 'is', value: 1 }
    }
  }
  const kinds: Cond['kind'][] = ['time', 'sun', 'weekday', 'weather', 'daylight', ...(a.modes.length ? (['mode'] as const) : []), ...(asks ? (['switch'] as const) : [])]
  const setGroup = (n: number, g: Cond[]) => setGroups(g.length || groups.length === 1 ? groups.with(n, g) : groups.toSpliced(n, 1))
  const addTarget = (t: RuleTarget) => {
    if (t.commands[0]) setThen([...then, { kind: 'control', target: t.uuid, command: t.commands[0].id }])
    setAdding(false)
    setQuery('')
  }
  const doField = (d: Do, set: (d: Do) => void) => {
    switch (d.kind) {
      case 'control': {
        const t = a.targets.find((t) => t.uuid === d.target)
        return t ? (
          <Choice label={`What ${t.name} does`} value={d.command} set={(command) => set({ ...d, command })} of={t.commands.map((x) => [x.id, upper(x.does)])} />
        ) : (
          <p className="m">{doText(d, a)}</p>
        )
      }
      case 'mode':
        return (
          <>
            <Choice label="Mode" value={d.mode} set={(mode) => set({ ...d, mode })} of={a.modes.map((m) => [m, m])} />
            <Choice label="On or off" value={d.on ? 'y' : 'n'} set={(v) => set({ ...d, on: v === 'y' })} of={[['y', 'Switch on'], ['n', 'Switch off']]} />
          </>
        )
      case 'wait':
        return (
          <label className="num">
            <input className="field" type="number" min={1} aria-label="Seconds" value={d.seconds} onChange={(e) => set({ ...d, seconds: Math.max(0, Math.round(Number(e.target.value))) })} />
            <span className="m">seconds</span>
          </label>
        )
      case 'notify':
        return (
          <>
            <input className="field" placeholder="Subject" aria-label="Subject" value={d.subject} onChange={(e) => set({ ...d, subject: e.target.value })} />
            <input className="field" placeholder="Text" aria-label="Text" value={d.text} onChange={(e) => set({ ...d, text: e.target.value })} />
          </>
        )
      case 'other':
        return <p className="m">{d.text}</p>
    }
  }

  if (adding)
    return (
      <Dialog key="pick" title="What should it control?" close={() => setAdding(false)}>
        <input className="field" value={query} placeholder="Find a light or blind" aria-label="Find a light or blind" onChange={(e) => setQuery(e.target.value)} />
        <div className="card">
          {pick(a.targets, query, null).map((t) => (
            <button type="button" className="row" key={t.uuid} onClick={() => addTarget(t)}>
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
    <Dialog
      title={rule.id ? rule.title : 'New automation'}
      close={close}
      ready={sure || (!!title.trim() && then.length > 0 && groups.every((g) => g.length))}
      done={() => (sure ? send('DELETE', path) : send(rule.id ? 'PUT' : 'POST', path, body))}
      doneText={sure ? 'Yes, delete' : undefined}
      extra={
        rule.id &&
        rule.own && (
          <button type="button" className="btn" onClick={() => setSure(!sure)}>
            {sure ? 'Keep' : 'Delete'}
          </button>
        )
      }
    >
      <label className="lab">
        Name
        <input className="field" value={title} maxLength={60} disabled={!rule.own} onChange={(e) => setTitle(e.target.value)} />
      </label>
      <label className="chk">
        <input type="checkbox" checked={active} onChange={(e) => setActive(e.target.checked)} />
        Switched on
      </label>
      {groups.map((g, n) => (
        <div key={n}>
          <h3 className="lab">{n ? 'Or when' : 'When'}</h3>
          <div className="card">
            {g.map((c, i) => (
              <div className="ctl" key={i}>
                <div className="lh">
                  <b>{LABEL[c.kind]}</b>
                  <Remove what={condText(c, a)} go={() => setGroup(n, g.toSpliced(i, 1))} />
                </div>
                <CondField c={c} a={a} set={(x) => setGroup(n, g.with(i, x))} />
              </div>
            ))}
            <div className="ctl">
              <select className="field add" value="" aria-label="Add a condition" onChange={(e) => setGroup(n, [...g, fresh(e.target.value)])}>
                <option value="">{g.length ? 'And …' : 'Pick when …'}</option>
                {kinds.map((k) => (
                  <option key={k} value={k}>
                    {LABEL[k]}
                  </option>
                ))}
              </select>
            </div>
          </div>
        </div>
      ))}
      {groups.every((g) => g.length) && (
        <button type="button" className="btn" onClick={() => setGroups([...groups, []])}>
          Or when …
        </button>
      )}
      <div>
        <h3 className="lab">Then</h3>
        <div className="card">
          {then.map((d, i) => {
            const t = d.kind === 'control' ? a.targets.find((t) => t.uuid === d.target) : undefined
            return (
              <div className="ctl" key={i}>
                <div className="lh">
                  <b>{t ? full(t) : LABEL[d.kind]}</b>
                  <Remove what={doText(d, a)} go={() => setThen(then.toSpliced(i, 1))} />
                </div>
                {doField(d, (x) => setThen(then.with(i, x)))}
              </div>
            )
          })}
          <div className="ctl">
            <select
              className="field add"
              value=""
              aria-label="Add an action"
              onChange={(e) => {
                const k = e.target.value
                if (k === 'control') setAdding(true)
                else if (k === 'mode') setThen([...then, { kind: 'mode', mode: a.modes[0], on: true }])
                else if (k === 'wait') setThen([...then, { kind: 'wait', seconds: 30 }])
                else if (k === 'notify') setThen([...then, { kind: 'notify', subject: '', text: '' }])
              }}
            >
              <option value="">{then.length ? 'Then …' : 'Pick what happens …'}</option>
              <option value="control">Control a light, blind or switch</option>
              {a.modes.length > 0 && <option value="mode">Switch an operating mode</option>}
              <option value="wait">Wait</option>
              <option value="notify">Send a message to the app</option>
            </select>
          </div>
        </div>
      </div>
    </Dialog>
  )
}

function ScheduleEditor({ s, close }: { s: Schedule; close: () => void }) {
  const [lines, setLines] = useState<Line[]>(s.lines)
  const set = (i: number, l: Line) => setLines(lines.with(i, l))
  return (
    <Dialog title={s.timers.join(', ') || s.id} close={close} done={() => send('PUT', `schedules/${s.id}`, lines)}>
      {s.timers.length > 1 && <p className="m">{s.timers.length} timers follow these times.</p>}
      <div className="card">
        {lines.map((l, i) => {
          const { days, other } = week(l.days)
          return (
            <div className="ctl" key={i}>
              <div className="lh">
                <b>{dayText(l.days) || 'Pick days'}</b>
                <Remove what={dayText(l.days)} go={() => setLines(lines.toSpliced(i, 1))} />
              </div>
              <Days days={days} set={(d) => set(i, { ...l, days: [...short(d), ...other] })} />
              {l.times.map((t, n) => {
                const put = (x: Partial<typeof t>) => set(i, { ...l, times: l.times.with(n, { ...t, ...x }) })
                return (
                  <div className="pair" key={n}>
                    <Time label="From" at={t.from} set={(from) => put({ from })} />
                    {/* midnight ends the day */}
                    <Time label="To" at={t.to} set={(to) => put({ to: to || 1440 })} />
                    <Remove what={`${hm(t.from)} to ${hm(t.to)}`} go={() => set(i, { ...l, times: l.times.toSpliced(n, 1) })} />
                  </div>
                )
              })}
              <button
                type="button"
                className="btn"
                onClick={() => set(i, { ...l, times: [...l.times, { from: 18 * 60, to: 22 * 60, value: l.times[0]?.value ?? null, activate: false }] })}
              >
                Add a time
              </button>
            </div>
          )
        })}
      </div>
      <button type="button" className="btn" onClick={() => setLines([...lines, { days: [], times: [] }])}>
        Add days
      </button>
    </Dialog>
  )
}
