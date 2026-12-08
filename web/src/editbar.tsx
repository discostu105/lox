import { useEffect, useRef, useState, type ReactNode } from 'react'
import { send } from './api'
import type { Buffer } from './buffer'
import { commands, define, desk, docsAt, format, pressTab, Tool, uses, type Hooks } from './editor'
import { base, sourcePath, type Lines } from './files'
import { ask, markdown, type Opened, type Place, type Problem } from './language'
import { Source } from './compare'
import { isC } from './source'
import { Icon, plainClick } from './ui'

/** What is open below the editor. */
export type Panel = { kind: 'problems' } | { kind: 'uses'; name: string; places: Place[] } | { kind: 'docs'; text: string } | undefined

const UNDO = 'M9 7L4 12l5 5M4 12h10a6 6 0 0 1 6 6'
const REDO = 'M15 7l5 5-5 5M20 12H10a6 6 0 0 0-6 6'
const TAB = 'M4 7v10M8 12h11M15 8l4 4-4 4'
const MORE = 'M5 12v.1M12 12v.1M19 12v.1'

/** In words for everyone: where the text is by now. */
function status(b: Buffer, drafted: boolean): [string, string] {
  if (b.theirs !== undefined) return ['Changed somewhere else', 'bad']
  if (b.error) return [`Not stored: ${b.error}`, 'bad']
  if (b.pending) return ['Storing…', '']
  return drafted ? ['Not saved yet', 'new'] : ['Saved', '']
}

const many = (n: number, one: string, more: string) => (n === 1 ? `1 ${one}` : `${n} ${more}`)

export function EditBar(p: {
  buffer: Buffer
  drafted: boolean
  problems: Problem[]
  said: string
  panel: Panel
  show: (panel: Panel) => void
  hooks: Hooks
  discard: () => void
}) {
  const [menu, setMenu] = useState(false)
  const bar = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!menu) return
    const away = (e: PointerEvent) => bar.current?.contains(e.target as Node) || setMenu(false)
    const key = (e: KeyboardEvent) => e.key === 'Escape' && setMenu(false)
    addEventListener('pointerdown', away)
    addEventListener('keydown', key)
    return () => {
      removeEventListener('pointerdown', away)
      removeEventListener('keydown', key)
    }
  }, [menu])
  const [words, kind] = status(p.buffer, p.drafted)
  const mistakes = p.problems.filter((x) => x.error).length
  const hints = p.problems.filter((x) => !x.error && x.file === p.buffer.name).length
  const c = isC(p.buffer.name)
  const item = (title: string, key: string, run: () => void, off = false) => (
    <button
      role="menuitem"
      disabled={off}
      onPointerDown={(e) => e.preventDefault()}
      onClick={() => {
        setMenu(false)
        run()
      }}
    >
      {title}
      <kbd>{key}</kbd>
    </button>
  )
  const on = (f: (v: NonNullable<typeof desk.view>) => unknown) => () => void (desk.view && f(desk.view))
  const docs = on((v) =>
    docsAt(v).then(
      (text) => (text ? p.show({ kind: 'docs', text }) : p.hooks.say('Put the cursor on a name.')),
      (e: Error) => p.hooks.say(e.message),
    ),
  )
  return (
    <div className="eb" ref={bar}>
      <span className={`es ${p.said ? '' : kind}`} role="status" title={p.said || words}>
        {p.said || words}
      </span>
      {(mistakes > 0 || hints > 0) && (
        <button
          className={mistakes ? 'pb bad' : 'pb'}
          aria-expanded={p.panel?.kind === 'problems'}
          onPointerDown={(e) => e.preventDefault()}
          onClick={() => p.show(p.panel?.kind === 'problems' ? undefined : { kind: 'problems' })}
        >
          {mistakes ? many(mistakes, 'mistake', 'mistakes') : many(hints, 'hint', 'hints')}
        </button>
      )}
      <span className="sp" />
      <Tool label="Tab" path={TAB} className="only-touch" run={pressTab} />
      <Tool label="Undo" path={UNDO} run={commands.undo} />
      <Tool label="Redo" path={REDO} run={commands.redo} />
      <button className="tl" aria-label="More" aria-haspopup="menu" aria-expanded={menu} onPointerDown={(e) => e.preventDefault()} onClick={() => setMenu(!menu)}>
        <svg className="i dots" viewBox="0 0 24 24" aria-hidden="true">
          <path d={MORE} />
        </svg>
      </button>
      {menu && (
        <div className="em" role="menu">
          {item('Find and replace', 'Ctrl+F', on(commands.find))}
          {item('Turn into a comment', 'Ctrl+/', on(commands.comment))}
          {!c && (
            <>
              {item('What is this?', '', docs)}
              {item('Go to where it comes from', 'F12', on((v) => define(v)))}
              {item('Find its uses', 'Shift+F12', on(uses))}
              {item('Rename', 'F2', p.hooks.rename)}
              {item('Tidy up the file', 'Shift+Alt+F', on(format))}
            </>
          )}
          {item('Discard the changes of this file', '', p.discard, !p.drafted && !p.buffer.pending)}
        </div>
      )}
    </div>
  )
}

/** A list, or docs, below the editor. */
export function Below(p: {
  panel: NonNullable<Panel>
  file: string
  files: Opened[]
  problems: Problem[]
  open: (file: string, lines: Lines) => void
  close: () => void
}) {
  const docs = useRef<HTMLDivElement>(null)
  const text = p.panel.kind === 'docs' ? p.panel.text : undefined
  useEffect(() => {
    if (text !== undefined) docs.current?.replaceChildren(markdown(text))
  }, [text])
  const lineOf = (x: Place) => p.files.find((f) => f.name === x.file)?.text.split('\n')[x.line - 1]?.trim() ?? ''
  const row = (x: Place, body: ReactNode, kind = '') => (
    <a
      key={`${x.file}:${x.line}:${x.from}:${kind}`}
      className={kind}
      href={sourcePath(x.file, [x.line, x.line])}
      onClick={(e) => {
        if (!plainClick(e)) return
        e.preventDefault()
        p.open(x.file, [x.line, x.line])
      }}
    >
      <span>{body}</span>
      <small>
        {base(x.file)} {x.line}
      </small>
    </a>
  )
  const list = p.problems.filter((x) => x.error || x.file === p.file).sort((a, b) => Number(b.error) - Number(a.error))
  return (
    <section className="bl" aria-label="Details">
      <header>
        <b>{p.panel.kind === 'problems' ? 'What loxli found' : p.panel.kind === 'uses' ? `Uses of ${p.panel.name}` : 'What is this?'}</b>
        <span className="sp" />
        <button className="tl" aria-label="Close" onClick={p.close}>
          <Icon name="close" />
        </button>
      </header>
      <div className="bb">
        {p.panel.kind === 'problems' && (list.length ? list.map((x, i) => <div key={i}>{row(x, x.message, x.error ? 'bad' : 'hint')}</div>) : <p className="m">Nothing.</p>)}
        {p.panel.kind === 'uses' && p.panel.places.map((x) => row(x, <code>{lineOf(x)}</code>))}
        {p.panel.kind === 'docs' && <div ref={docs} />}
      </div>
    </section>
  )
}

/** Two people edited the same file. */
export function Clash({ buffer, theirs }: { buffer: Buffer; theirs: string }) {
  return (
    <div className="clash" role="alert">
      <p>
        <b>Somebody else changed this file.</b> Your text is still here, and not stored.
      </p>
      <details>
        <summary>Show the difference</summary>
        <Source before={theirs} after={buffer.text} />
      </details>
      <div className="acts">
        <button className="btn sm" onClick={() => buffer.takeTheirs()}>
          Take theirs
        </button>
        <button className="btn sm" onClick={() => buffer.keepMine()}>
          Keep mine
        </button>
      </div>
    </div>
  )
}

function Dialog(p: { title: string; yes: string; done: () => Promise<unknown>; close: () => void; ready?: boolean; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  useEffect(() => {
    if (!ref.current?.open) ref.current?.showModal()
  }, [])
  return (
    <dialog ref={ref} aria-label={p.title} onClose={p.close} onClick={(e) => e.target === ref.current && p.close()}>
      <form
        className="dlg"
        onSubmit={(e) => {
          e.preventDefault()
          setBusy(true)
          p.done().then(p.close, (e: Error) => {
            setError(e.message)
            setBusy(false)
          })
        }}
      >
        <h2>{p.title}</h2>
        {p.children}
        {error && (
          <p className="err" role="alert">
            {error}
          </p>
        )}
        <div className="acts">
          <button type="button" className="btn" onClick={p.close}>
            Cancel
          </button>
          <button className="btn pri sp" disabled={busy || p.ready === false}>
            {busy ? 'Wait…' : p.yes}
          </button>
        </div>
      </form>
    </dialog>
  )
}

/** Everything that is typed is on the server. */
async function stored(b: Buffer) {
  await b.flush()
  if (b.pending) throw new Error(b.error ?? 'Somebody else changed this file. Settle that first.')
}

export function Rename({ buffer, close }: { buffer: Buffer; close: () => void }) {
  const [at] = useState(() => {
    const s = desk.view!.state
    const line = s.doc.lineAt(s.selection.main.head)
    const column = s.selection.main.head - line.from
    const word = [...line.text.matchAll(/\w+/g)].find((m) => m.index <= column && column <= m.index + m[0].length)
    return { line: line.number, column, name: word?.[0] ?? '' }
  })
  const [name, setName] = useState(at.name)
  const done = async () => {
    await stored(buffer)
    await ask('rename', { file: buffer.name, line: at.line, column: at.column, name })
  }
  return (
    <Dialog title={at.name ? `Rename ${at.name}` : 'Rename'} yes="Rename" done={done} close={close} ready={!!at.name && name !== at.name && /^\w+$/.test(name)}>
      {at.name ? (
        <label className="nm">
          New name
          <input value={name} autoFocus autoComplete="off" autoCapitalize="off" spellCheck={false} onFocus={(e) => e.target.select()} onChange={(e) => setName(e.target.value)} />
        </label>
      ) : (
        <p>Put the cursor on a name first.</p>
      )}
      <p className="m s">loxli changes it everywhere in the source. The program stays the same.</p>
    </Dialog>
  )
}

export function DiscardFile({ buffer, close }: { buffer: Buffer; close: () => void }) {
  const done = async () => {
    await stored(buffer)
    await send('DELETE', 'edit', { file: buffer.name, now: buffer.text })
  }
  return (
    <Dialog title="Discard the changes?" yes="Discard" done={done} close={close}>
      <p>{base(buffer.name)} becomes what the Miniserver runs. This includes what you changed on other pages.</p>
    </Dialog>
  )
}
