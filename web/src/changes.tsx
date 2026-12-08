import { useEffect, useState } from 'react'
import { ApiError, send, useLoad } from './api'
import { marks } from './diff'
import { base, sourcePath, type Lines } from './files'
import { Confirm, List, MoodList, open as unsettled, OutsideChanges, Source, type MoodChange, type Outside } from './outside'
import { when } from './time'
import { Icon, Link, Section, Wait } from './ui'
import { Places } from './views'

export interface Draft {
  files: Record<string, { before: string; after: string }>
  changes: {
    lights: {
      uuid: string
      title: string
      moods: MoodChange[]
    }[]
    /** `at`: its block */
    groups: { title: string; to?: string; at?: string; lines: string[] }[]
    other: string[]
    /** The block of each */
    other_at?: (string | null)[]
  } | null
  error: string | null
  /** Where the error is */
  place?: { file: string; line: number } | null
  /** What it changes about doors, alarms and the like */
  delicate?: string[]
}

export interface Saving {
  running: boolean
  step: string
  error: string | null
  warning: string | null
}

interface Save {
  commit: string
  ts: number
  subject: string
  can_undo: boolean
  undone: boolean
}

/** How many things a draft changes. */
export function count(d: Draft | undefined): number {
  if (!d || !Object.keys(d.files).length) return 0
  const n = (d.changes?.lights.reduce((n, l) => n + l.moods.length, 0) ?? 0) + (d.changes?.groups.reduce((n, g) => n + g.lines.length, 0) ?? 0) + (d.changes?.other.length ?? 0)
  return Math.max(1, n)
}

function Pending({ draft }: { draft: Draft }) {
  return (
    <>
      <div className="card">
        {draft.changes?.lights.map((l) => (
          <div className="ch" key={l.uuid}>
            <div className="cht">
              <Link to={`/control/${l.uuid}`} className="b">
                {l.title}
              </Link>
              <Places of={l.uuid} />
            </div>
            <MoodList of={l.moods} />
          </div>
        ))}
        {draft.changes?.groups.map((g, i) => (
          <div className="ch" key={i}>
            <div className="cht">
              {g.to ? (
                <Link to={g.to} className="b">
                  {g.title}
                </Link>
              ) : (
                <b className="b">{g.title}</b>
              )}
              <Places of={g.at} />
            </div>
            <List of={g.lines} />
          </div>
        ))}
        {!!draft.changes?.other.length && (
          <div className="ch">
            <b className="b">Also</b>
            <ul>
              {draft.changes.other.map((o, i) => (
                <li key={i} className="cht">
                  <span>{o}</span>
                  <Places of={draft.changes?.other_at?.[i]} />
                </li>
              ))}
            </ul>
          </div>
        )}
        <details className="ch">
          <summary>Show the source</summary>
          {Object.entries(draft.files).map(([name, f]) => (
            <div key={name}>
              <Link to={sourcePath(name, firstChange(f))} className="lk s">
                {name}
              </Link>
              <Source before={f.before} after={f.after} />
            </div>
          ))}
        </details>
      </div>
    </>
  )
}

/** The first line of a file that is different. */
function firstChange(f: { before: string; after: string }): Lines | undefined {
  const n = marks(f.before, f.after)[0]?.[0]
  return n ? [n, n] : undefined
}

/** The server's answer to something delicate */
const UNSURE = 'This needs a confirmation.'

/** Where to fix a mistake. */
const fixAt = (d?: Draft) => d?.error && d.place && sourcePath(d.place.file, [d.place.line, d.place.line])

/** Look for changes from outside. */
const check = (auto: boolean) => send('POST', 'outside/check', { auto })

export function ChangesPage({ draft, saving, fresh, outside }: { draft?: Draft; saving?: Saving; fresh: number; outside?: Outside }) {
  const saves = useLoad<Save[]>('saves', `${fresh} ${saving?.running}`)
  const [error, setError] = useState('')
  const [ask, setAsk] = useState(false)
  const [undoing, setUndoing] = useState<string>()
  const run = (method: string, path: string, body?: unknown) => {
    setError('')
    setAsk(false)
    setUndoing(undefined)
    return send(method, path, body).catch((e: Error) => setError(e.message))
  }
  const undo = (commit: string) => {
    setError('')
    send('POST', `saves/${commit}/undo`).catch((e: Error) => (e.message === UNSURE ? setUndoing(commit) : setError(e.message)))
  }
  const [checking, setChecking] = useState(false)
  const look = (auto: boolean) => {
    setChecking(true)
    if (!auto) setError('')
    check(auto)
      .catch((e: ApiError) => {
        // while saving, the save checks
        if (!auto || e.status !== 409) setError(e.message)
      })
      .finally(() => setChecking(false))
  }
  useEffect(() => look(true), [])
  const open = count(draft) > 0
  const kept = outside?.kept ?? []
  const delicate = (open && draft?.delicate) || []
  const save = () => (kept.length || delicate.length ? setAsk(true) : run('POST', 'save'))
  const running = saving?.running ?? false
  const problem = error || draft?.error || (!running && saving?.error) || ''
  return (
    <>
      <div className="hd">
        <h1>Changes</h1>
        {outside?.project && (
          <button className="btn sm" disabled={checking || running} onClick={() => look(false)}>
            Check
          </button>
        )}
      </div>
      {checking && outside?.project ? (
        <p className="m s" role="status">
          Looking for changes from outside…
        </p>
      ) : (
        !!outside?.checked && !outside.error && <p className="m s">Checked {when(outside.checked)}</p>
      )}
      {outside?.warning && <p className="note wrap">{outside.warning}</p>}
      {outside?.error && !checking && (
        <div className="note">
          <b>Could not look for changes from outside</b>
          <p>{outside.error}</p>
        </div>
      )}
      {outside && <OutsideChanges outside={outside} busy={checking || running} draft={open || kept.length > 0} delicate={[...kept, ...delicate]} />}
      {!!outside?.brought.length && (
        <Section title="New from another computer">
          <div className="card">
            {outside.brought.map((b, i) => (
              <div className="row" key={i}>
                <div>{b}</div>
              </div>
            ))}
          </div>
        </Section>
      )}
      {!open && !kept.length && !unsettled(outside) && !running && saving?.step === 'Saved' && !saving.error && (
        <div className="card pad okc" role="status">
          <Icon name="check" />
          <div>
            <b>Saved</b>
            <p className="m">The Miniserver runs your changes.</p>
            {saving.warning && <p className="err">{saving.warning}</p>}
          </div>
        </div>
      )}
      {running && (
        <div className="card pad" role="status">
          <p className="st">{saving?.step}</p>
          <p className="m s">This takes up to a minute. You can leave this page.</p>
        </div>
      )}
      {problem && (
        <div className="note" role="alert">
          <b>{error ? 'That did not work' : 'Not saved'}</b>
          <p>{problem}</p>
          {!error && draft?.place && fixAt(draft) && (
            <p>
              <Link to={fixAt(draft) || ''} className="lk">
                Fix it in {base(draft.place.file)}, line {draft.place.line}
              </Link>
            </p>
          )}
        </div>
      )}
      {((open && draft) || kept.length > 0) && (
        <Section title="Not saved yet">
          {kept.length > 0 && (
            <div className="card">
              <div className="ch">
                <b className="b">Yours instead of what the Miniserver has</b>
                <List of={kept} />
              </div>
            </div>
          )}
          {open && draft && <Pending draft={draft} />}
          {!running &&
            (ask ? (
              <Confirm yes="Save" done={() => run('POST', 'save', { confirmed: true })} cancel={() => setAsk(false)}>
                {kept.length > 0 && (
                  <>
                    <b>This overwrites what somebody changed on the Miniserver:</b>
                    <List of={kept} />
                  </>
                )}
                {delicate.length > 0 && (
                  <>
                    <b>This may be about doors, alarms or heating:</b>
                    <List of={delicate} />
                  </>
                )}
              </Confirm>
            ) : (
              <>
                <div className="acts">
                  {open && (
                    <button className="btn" onClick={() => run('DELETE', 'draft')}>
                      Discard
                    </button>
                  )}
                  <button className="btn pri sp" disabled={!!draft?.error || checking || unsettled(outside)} onClick={save}>
                    Save
                  </button>
                </div>
                <p className="m s">Saving restarts the program of the Miniserver. That takes a few seconds.</p>
              </>
            ))}
        </Section>
      )}
      {!open && !kept.length && !unsettled(outside) && !running && !saves.data?.length && <p className="m">Nothing changed yet. Open a light or a wall switch to change it.</p>}
      {saves.error && <Wait error={saves.error} />}
      {!!saves.data?.length && (
        <Section title="Saved">
          <div className="card">
            {saves.data.map((s) => (
              <div className="row" key={s.commit}>
                <div>
                  <b>{s.subject}</b>
                  <span className="m">{s.undone ? `${when(s.ts)}, undone` : when(s.ts)}</span>
                </div>
                {s.can_undo && !open && !kept.length && !running && (
                  <button className="btn sm" onClick={() => undo(s.commit)} aria-label={`Undo ${s.subject}`}>
                    Undo
                  </button>
                )}
              </div>
            ))}
          </div>
          {undoing && (
            <Confirm yes="Undo" done={() => run('POST', `saves/${undoing}/undo`, { confirmed: true })} cancel={() => setUndoing(undefined)}>
              <b>This may be about doors, alarms or heating. Undo it?</b>
            </Confirm>
          )}
        </Section>
      )}
    </>
  )
}

/** The bar above the search while something is unsaved. */
export function DraftBar({ draft, saving, outside }: { draft?: Draft; saving?: Saving; outside?: Outside }) {
  const n = count(draft) + (outside?.kept.length ?? 0)
  if (saving?.running)
    return (
      <Link to="/changes" className="draft">
        <span className="st">{saving.step}</span>
      </Link>
    )
  if (unsettled(outside))
    return (
      <Link to="/changes" className="draft out">
        Something changed outside loxli
        <span className="btn sm">Review</span>
      </Link>
    )
  if (!n) return null
  if (draft?.error)
    return (
      <Link to={fixAt(draft) || '/changes'} className="draft out">
        A mistake in the source
        <span className="btn sm">Fix</span>
      </Link>
    )
  return (
    <Link to="/changes" className="draft">
      {n === 1 ? '1 change' : `${n} changes`} not saved
      <span className="btn sm">Review</span>
    </Link>
  )
}
