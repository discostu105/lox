import { useState } from 'react'
import { send } from './api'
import { diff } from './diff'
import { Section } from './ui'

export interface Clash {
  name: string
  before: string
  mine: string
  /** null: they deleted it */
  theirs: string | null
}

/** What changed outside of lox, as the last check found it. */
export interface Outside {
  checked: number | null
  blocked: string[]
  brought: string[]
  files: Clash[]
  warning: string | null
}

export type Side = 'keep' | 'take'

/** Whether something stops a save. */
export const open = (o: Outside | undefined) => !!o && o.blocked.length + o.files.length > 0

export function Source({ before, after }: { before: string; after: string }) {
  return (
    <pre>
      {diff(before, after).map((l, i) => (
        <span key={i} className={l.kind}>
          {{ same: '  ', added: '+ ', removed: '- ', gap: '  ' }[l.kind]}
          {l.text}
          {'\n'}
        </span>
      ))}
    </pre>
  )
}

function Choice({ label, value, set, take, keep }: { label: string; value?: Side; set: (s: Side) => void; take: boolean; keep: boolean }) {
  const button = (side: Side, text: string) => (
    <button type="button" className={value === side ? 'on' : ''} aria-pressed={value === side} onClick={() => set(side)}>
      {text}
    </button>
  )
  return (
    <div className="seg pick" role="group" aria-label={label}>
      {take && button('take', 'Take over')}
      {keep && button('keep', 'Keep mine')}
    </div>
  )
}

export function OutsideChanges({ outside, busy }: { outside: Outside; busy: boolean }) {
  const [files, setFiles] = useState<Record<string, Side>>({})
  const [error, setError] = useState('')
  const [sending, setSending] = useState(false)
  if (!open(outside)) return null
  const ready = outside.files.every((f) => files[f.name])
  const settle = () => {
    setError('')
    setSending(true)
    send('POST', 'outside', { files })
      .catch((e: Error) => setError(e.message))
      .finally(() => setSending(false))
  }
  return (
    <Section title="Something changed outside of lox">
      <p className="m s">Settle this before you save.</p>
      {outside.blocked.map((b) => (
        <p className="note" key={b}>
          {b}
        </p>
      ))}
      {outside.files.length > 0 && (
        <>
          <div className="card">
            {outside.files.map((f) => (
              <div className="ch" key={f.name}>
                <b className="b">{f.name}</b>
                <p className="m s">
                  {f.theirs === null
                    ? 'You changed this file, and somebody else deleted it.'
                    : 'You and somebody else changed the same lines.'}
                </p>
                <details>
                  <summary>Compare</summary>
                  <p className="m s">Your change</p>
                  <Source before={f.before} after={f.mine} />
                  {f.theirs !== null && (
                    <>
                      <p className="m s">Their change</p>
                      <Source before={f.before} after={f.theirs} />
                    </>
                  )}
                </details>
                <Choice
                  label={f.name}
                  value={files[f.name]}
                  set={(s) => setFiles({ ...files, [f.name]: s })}
                  take
                  keep={f.theirs !== null}
                />
              </div>
            ))}
          </div>
          {error && (
            <p className="note" role="alert">
              {error}
            </p>
          )}
          <button className="btn pri full" disabled={!ready || busy || sending} onClick={settle}>
            Continue
          </button>
        </>
      )}
    </Section>
  )
}
