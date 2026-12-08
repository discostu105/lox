import { useEffect, useState, type ReactNode } from 'react'
import { send } from './api'
import { diff } from './diff'
import { words, type Level } from './level'
import { Section } from './ui'

export interface Clash {
  name: string
  before: string
  mine: string
  /** null: they deleted it */
  theirs: string | null
}

export interface MoodChange {
  name: string
  what: 'added' | 'removed' | 'changed'
  was?: string
  levels: { circuit: string; from: Level; to: Level }[]
}

export const MoodList = ({ of }: { of: MoodChange[] }) => (
  <ul>
    {of.map((m) => (
      <li key={m.name}>
        <b>{m.name}</b>
        {m.what === 'removed' ? ' is removed' : m.what === 'added' ? ' is new' : m.was ? ` was called ${m.was}` : ''}
        {m.levels.map((x) => (
          <span className="m" key={x.circuit}>
            {x.circuit}: {m.what === 'added' ? words(x.to) : `${words(x.from)}, now ${words(x.to)}`}
          </span>
        ))}
      </li>
    ))}
  </ul>
)

/** Something the Miniserver and the source disagree about. */
export interface Conflict {
  uuid: string
  title: string
  lines: string[]
  moods: MoodChange[]
  can_take: boolean
}

/** Something changed in the app. */
export interface AppChange {
  title: string
  /** Each starts with +, - or ~ */
  lines: string[]
  can_take: boolean
}

/** What changed outside lox, as the last check found it. */
export interface Outside {
  checked: number | null
  blocked: string[]
  brought: string[]
  files: Clash[]
  /** Changed in the app, which a save would delete */
  app: AppChange[]
  changes: string[]
  conflicts: Conflict[]
  /** The program comes from another version of Loxone Config */
  version: { from: string; to: string; tested: boolean } | null
  /** The changes touch doors, alarms and the like */
  careful: boolean
  warning: string | null
  error: string | null
  /** What the next save overwrites on the Miniserver */
  kept: string[]
  /** There is a project to check */
  project: boolean
}

export type Side = 'keep' | 'take'

/** Whether something stops a save. */
export const open = (o: Outside | undefined) => !!o && (!!o.version || [o.blocked, o.files, o.app, o.changes, o.conflicts].some((l) => l.length))

/** Lines that start with +, - or ~. */
const Signed = ({ of }: { of: string[] }) => (
  <pre>
    {of.map((l, i) => (
      <span key={i} className={{ '+': 'added', '-': 'removed' }[l[0]]}>
        {l}
        {'\n'}
      </span>
    ))}
  </pre>
)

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

/** Something to say yes to. */
// outside of Confirm: it scrolls once, when the question appears
const show = (el: HTMLElement | null) => el?.scrollIntoView({ block: 'end' })

export function Confirm({ yes, done, cancel, children }: { yes: string; done: () => void; cancel: () => void; children: ReactNode }) {
  return (
    <div className="note ask2" ref={show} role="alertdialog" aria-label={yes}>
      {children}
      <div className="acts">
        <button className="btn" autoFocus onClick={cancel}>
          Cancel
        </button>
        <button className="btn warn sp" onClick={done}>
          {yes}
        </button>
      </div>
    </div>
  )
}

export const List = ({ of }: { of: string[] }) => (
  <ul>
    {of.map((l, i) => (
      <li key={i}>{l}</li>
    ))}
  </ul>
)

function FileClash({ f, children }: { f: Clash; children: ReactNode }) {
  return (
    <div className="ch">
      <b className="b">{f.name}</b>
      <p className="m s">
        {f.theirs === null ? 'You changed this file, and somebody else deleted it.' : 'You and somebody else changed the same lines.'}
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
      {children}
    </div>
  )
}

export function OutsideChanges({ outside, busy, draft, delicate }: { outside: Outside; busy: boolean; draft: boolean; delicate: string[] }) {
  const [choices, setChoices] = useState<Record<string, Side>>({})
  const [error, setError] = useState('')
  const [sending, setSending] = useState(false)
  const [ask, setAsk] = useState(false)
  // a new check can mean something else by the same name
  useEffect(() => {
    setChoices({})
    setAsk(false)
  }, [outside.checked])
  if (!open(outside)) return null
  const pick = (id: string, label: string, take: boolean, keep: boolean) => (
    <Choice label={label} value={choices[id]} set={(s) => setChoices({ ...choices, [id]: s })} take={take} keep={keep} />
  )
  const stuck = outside.blocked.length > 0
  // what the app changed comes last: taking it over saves
  const rest = outside.changes.length + outside.conflicts.length + outside.files.length > 0 || !!outside.version
  const takeApp = !stuck && !rest && outside.app.length > 0 && outside.app.every((a) => a.can_take)
  const hopeless = outside.app.some((a) => !a.can_take)
  const ids = [...outside.files.map((f) => f.name), ...outside.conflicts.map((c) => c.uuid)]
  const ready = !stuck && ids.every((id) => choices[id])
  const overwritten = outside.conflicts.filter((c) => choices[c.uuid] === 'keep')
  const settle = (confirmed: boolean) => {
    setAsk(false)
    setError('')
    setSending(true)
    send('POST', takeApp ? 'outside/app' : 'outside', { checked: outside.checked, choices, confirmed })
      .catch((e: Error) => setError(e.message))
      .finally(() => setSending(false))
  }
  return (
    <Section title="Something changed outside loxli">
      <p className="m s">You can save again once this is settled.</p>
      {outside.blocked.map((b) => (
        <p className="note wrap" key={b}>
          {b}
        </p>
      ))}
      {outside.version && (
        <div className="note">
          <b>New version of Loxone Config</b>
          <p>
            Somebody saved the program with {outside.version.to}. Your project knows {outside.version.from}.
            {!outside.version.tested && ' loxli was not tested with the new version. Check the house after your next save.'}
          </p>
        </div>
      )}
      {outside.app.length > 0 && <p className="m s">Changed in the Loxone app:</p>}
      {outside.app.length > 0 && (
        <div className="card">
          {outside.app.map((a) => (
            <div className="ch" key={a.title}>
              <b className="b">{a.title}</b>
              <Signed of={a.lines} />
              {!a.can_take && <p className="m s">loxli cannot take this over yet.</p>}
            </div>
          ))}
          {hopeless && (
            <div className="ch">
              <p className="m s">
                Saving would delete what loxli cannot take over. To keep it, open Loxone Config, load the project from the
                Miniserver and save it. Then tap Check.
              </p>
            </div>
          )}
        </div>
      )}
      {outside.changes.length + outside.conflicts.length > 0 && (
        <div className="card">
          {outside.changes.length > 0 && (
            <div className="ch">
              <b className="b">On the Miniserver</b>
              <List of={outside.changes} />
            </div>
          )}
          {outside.conflicts.map((c) => (
            <div className="ch" key={c.uuid}>
              <b className="b">{c.title}</b>
              <MoodList of={c.moods} />
              <List of={c.lines} />
              <p className="m s">
                {c.can_take
                  ? 'Your project says something else.'
                  : 'Your project says something else, and loxli cannot take this over. To keep the change, edit the source by hand.'}
              </p>
              {!stuck && pick(c.uuid, c.title, c.can_take, true)}
            </div>
          ))}
        </div>
      )}
      {outside.files.length > 0 && (
        <div className="card">
          {outside.files.map((f) => (
            <FileClash f={f} key={f.name}>
              {pick(f.name, f.name, true, f.theirs !== null)}
            </FileClash>
          ))}
        </div>
      )}
      {error && (
        <p className="note wrap" role="alert">
          {error}
        </p>
      )}
      {!stuck &&
        (rest || takeApp) &&
        (ask ? (
          <Confirm yes={overwritten.length ? 'Keep mine' : 'Take over'} done={() => settle(true)} cancel={() => setAsk(false)}>
            {overwritten.length > 0 && (
              <>
                <b>Your next save overwrites this on the Miniserver:</b>
                <List of={overwritten.map((c) => c.title)} />
              </>
            )}
            {takeApp && (
              <p>
                {draft ? 'This saves your other changes too. ' : ''}The program of the Miniserver restarts, which takes a few
                seconds.
              </p>
            )}
            {takeApp && delicate.length > 0 && (
              <>
                <b>Your changes may be about doors, alarms or heating, or overwrite something:</b>
                <List of={delicate} />
              </>
            )}
            {outside.version && <p>Your project switches to Loxone Config {outside.version.to}.</p>}
            {outside.careful && <p>Look closely. This may be about doors, alarms, users or the heating.</p>}
          </Confirm>
        ) : (
          <button
            className="btn pri full"
            disabled={!ready || busy || sending}
            onClick={() => (takeApp || outside.careful || outside.version || overwritten.length ? setAsk(true) : settle(false))}
          >
            {ids.length ? 'Continue' : 'Take over'}
          </button>
        ))}
    </Section>
  )
}
