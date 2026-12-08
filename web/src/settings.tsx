import { useState } from 'react'
import { shown, type Setting } from './autos'
import { send, useLoad } from './api'
import { Dialog } from './dialog'
import { hm, minutes } from './autos'
import { Icon, Section } from './ui'

interface View {
  settings: Setting[]
  facts: string[]
  editable: boolean
}

/** The settings of a blind or a light. */
export function Settings({ uuid, blind, draft, busy }: { uuid: string; blind: boolean; draft: number; busy: boolean }) {
  const { data } = useLoad<View>(`settings/${uuid}`, draft)
  const [open, setOpen] = useState<Setting>()
  const have = data?.settings.filter((s) => s.value !== null) ?? []
  if (!data || !have.length) return null
  const row = (s: Setting) => (
    <button key={s.key} className="row sg" disabled={busy || !data.editable || s.connected} onClick={() => setOpen(s)}>
      <div>
        <b>{s.name}</b>
        {s.connected ? <span className="m">Logic decides this</span> : s.help && <span className="m">{s.help}</span>}
      </div>
      <span className="lv">{s.connected ? '' : shown(s)}</span>
      {data.editable && !s.connected && <Icon name="pen" />}
    </button>
  )
  const more = have.filter((s) => s.advanced)
  return (
    <Section id="settings" title={blind ? 'Sun automatic and times' : 'Motion and times'}>
      {data.facts.map((f) => (
        <p className="m" key={f}>
          {f}
        </p>
      ))}
      <div className="card">{have.filter((s) => !s.advanced).map(row)}</div>
      {more.length > 0 && (
        <details className="fold">
          <summary>More settings ({more.length})</summary>
          <div className="card">{more.map(row)}</div>
        </details>
      )}
      {open && <SettingEditor key={open.key} uuid={uuid} s={open} what={blind ? 'blinds' : 'lights'} close={() => setOpen(undefined)} />}
    </Section>
  )
}

export function SettingEditor({ uuid, s, what, close }: { uuid: string; s: Setting; what: string; close: () => void }) {
  const [text, setText] = useState(String(s.value ?? 0))
  const [all, setAll] = useState<boolean>()
  const value = text.trim() === '' ? NaN : Number(text.replace(',', '.'))
  const ok = value >= s.min && value <= s.max
  return (
    <Dialog
      title={s.name}
      close={close}
      ready={ok && (s.shared < 2 || all !== undefined)}
      done={() => send('PUT', `settings/${uuid}`, [{ key: s.key, value, all: all ?? false }])}
    >
      {s.help && <p className="m">{s.help}</p>}
      {s.flag || s.choices.length ? (
        <select className="field" aria-label={s.name} value={text} onChange={(e) => setText(e.target.value)}>
          {(s.flag ? ['No', 'Yes'] : s.choices).map((c, i) => (
            <option key={c} value={i}>
              {c}
            </option>
          ))}
        </select>
      ) : s.unit === 'clock' ? (
        <input className="field" type="time" aria-label={s.name} value={hm(value || 0)} onChange={(e) => setText(String(minutes(e.target.value) ?? ''))} />
      ) : (
        <label className="num">
          {/* not type=number: phones would hide the minus */}
          <input className="field" inputMode={s.min < 0 ? 'text' : 'decimal'} aria-label={s.name} value={text} onChange={(e) => setText(e.target.value)} />
          <span className="m">{s.unit}</span>
        </label>
      )}
      {!ok && (
        <p className="m">
          From {s.min} to {s.max} {s.unit}
        </p>
      )}
      {s.shared > 1 && (
        <fieldset className="pickone">
          <legend className="m">
            {s.shared} {what} share this.
          </legend>
          <label>
            <input type="radio" name="all" checked={all === false} onChange={() => setAll(false)} />
            Change only this one
          </label>
          <label>
            <input type="radio" name="all" checked={all === true} onChange={() => setAll(true)} />
            Change all {s.shared}
          </label>
        </fieldset>
      )}
    </Dialog>
  )
}
