import { useEffect, useState } from 'react'
import { ApiError, send, useLoad } from './api'
import { words, type Level } from './level'
import { open as unsettled, OutsideChanges, Source, type Outside } from './outside'
import { when } from './time'
import { Icon, Link, Section, Wait } from './ui'

export interface Draft {
  files: Record<string, { before: string; after: string }>
  changes: {
    lights: {
      uuid: string
      title: string
      moods: {
        name: string
        what: 'added' | 'removed' | 'changed'
        was?: string
        levels: { circuit: string; from: Level; to: Level }[]
      }[]
    }[]
    other: string[]
  } | null
  error: string | null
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
  const n = (d.changes?.lights.reduce((n, l) => n + l.moods.length, 0) ?? 0) + (d.changes?.other.length ?? 0)
  return Math.max(1, n)
}

function Pending({ draft }: { draft: Draft }) {
  return (
    <>
      <div className="card">
        {draft.changes?.lights.map((l) => (
          <div className="ch" key={l.uuid}>
            <Link to={`/control/${l.uuid}`} className="b">
              {l.title}
            </Link>
            <ul>
              {l.moods.map((m) => (
                <li key={m.name}>
                  {m.what === 'removed' ? (
                    <>
                      <b>{m.name}</b> is removed
                    </>
                  ) : (
                    <>
                      <b>{m.name}</b>
                      {m.what === 'added' ? ' is new' : m.was ? ` was called ${m.was}` : ''}
                    </>
                  )}
                  {m.levels.map((x) => (
                    <span className="m" key={x.circuit}>
                      {x.circuit}: {m.what === 'added' ? words(x.to) : `${words(x.from)}, now ${words(x.to)}`}
                    </span>
                  ))}
                </li>
              ))}
            </ul>
          </div>
        ))}
        {!!draft.changes?.other.length && (
          <div className="ch">
            <b className="b">Also</b>
            <ul>
              {draft.changes.other.map((o, i) => (
                <li key={i}>{o}</li>
              ))}
            </ul>
          </div>
        )}
        <details className="ch">
          <summary>Show the source</summary>
          {Object.entries(draft.files).map(([name, f]) => (
            <div key={name}>
              <p className="m s">{name}</p>
              <Source before={f.before} after={f.after} />
            </div>
          ))}
        </details>
      </div>
    </>
  )
}

/** Look for changes from outside. */
const check = (auto: boolean) => send('POST', 'outside/check', { auto })

export function ChangesPage({ draft, saving, fresh, outside }: { draft?: Draft; saving?: Saving; fresh: number; outside?: Outside }) {
  const saves = useLoad<Save[]>('saves', `${fresh} ${saving?.running}`)
  const [error, setError] = useState('')
  const run = (method: string, path: string) => {
    setError('')
    send(method, path).catch((e: Error) => setError(e.message))
  }
  const [checking, setChecking] = useState(false)
  const look = (auto: boolean) => {
    setChecking(true)
    if (!auto) setError('')
    check(auto)
      .catch((e: ApiError) => {
        // without a project there is nothing to check; while saving, the save checks
        if (!auto || (e.status !== 422 && e.status !== 409)) setError(e.message)
      })
      .finally(() => setChecking(false))
  }
  useEffect(() => look(true), [])
  const open = count(draft) > 0
  const running = saving?.running ?? false
  const problem = error || draft?.error || (!running && saving?.error) || ''
  return (
    <>
      <div className="hd">
        <h1>Changes</h1>
        <button className="btn sm" disabled={checking || running} onClick={() => look(false)}>
          Check
        </button>
      </div>
      {checking ? (
        <p className="m s" role="status">
          Looking for changes from outside…
        </p>
      ) : (
        outside?.checked && <p className="m s">Checked {when(outside.checked)}</p>
      )}
      {outside?.warning && <p className="note">{outside.warning}</p>}
      {outside && <OutsideChanges outside={outside} busy={checking || running} />}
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
      {!open && !running && saving?.step === 'Saved' && !saving.error && (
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
        </div>
      )}
      {open && draft && (
        <Section title="Not saved yet">
          <Pending draft={draft} />
          {!running && (
            <>
              <div className="acts">
                <button className="btn" onClick={() => run('DELETE', 'draft')}>
                  Discard
                </button>
                <button className="btn pri sp" disabled={!!draft.error || checking || unsettled(outside)} onClick={() => run('POST', 'save')}>
                  Save
                </button>
              </div>
              <p className="m s">Saving restarts the program of the Miniserver. That takes a few seconds.</p>
            </>
          )}
        </Section>
      )}
      {!open && !running && !saves.data?.length && <p className="m">Nothing changed yet. Open a light to change its moods.</p>}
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
                {s.can_undo && !open && !running && (
                  <button className="btn sm" onClick={() => run('POST', `saves/${s.commit}/undo`)} aria-label={`Undo ${s.subject}`}>
                    Undo
                  </button>
                )}
              </div>
            ))}
          </div>
        </Section>
      )}
    </>
  )
}

/** The bar above the search while something is unsaved. */
export function DraftBar({ draft, saving, outside }: { draft?: Draft; saving?: Saving; outside?: Outside }) {
  const n = count(draft)
  if (saving?.running)
    return (
      <Link to="/changes" className="draft">
        <span className="st">{saving.step}</span>
      </Link>
    )
  if (unsettled(outside))
    return (
      <Link to="/changes" className="draft out">
        Something changed outside of lox
        <span className="btn sm">Review</span>
      </Link>
    )
  if (!n) return null
  return (
    <Link to="/changes" className="draft">
      {n === 1 ? '1 change' : `${n} changes`} not saved
      <span className="btn sm">Review</span>
    </Link>
  )
}
