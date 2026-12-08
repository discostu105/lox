import { useCallback, useEffect, useId, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react'
import { ApiError, load, send, useLoad } from './api'
import type { Draft, Saving } from './changes'
import { blocks, type Span } from './markdown'
import { Source } from './compare'
import { Confirm, List, MoodList } from './outside'
import { go } from './router'
import { stored } from './stored'
import { when } from './time'
import { Icon } from './ui'
import { useVoice } from './voice'

export interface Message {
  role: 'user' | 'assistant'
  ts: number
  parts: { kind: 'text' | 'step'; text: string }[]
  status: 'running' | 'done' | 'stopped' | 'failed'
  note: string | null
  change: {
    changes: NonNullable<Draft['changes']>
    /** It touches doors, alarms and the like */
    careful: boolean
    undone: boolean
    /** The Miniserver runs it */
    applied?: boolean
    /** The save that applied it */
    commit?: string | null
    can_undo: boolean
  } | null
}

interface Conversation {
  id: string
  messages: Message[]
}

export interface Overview {
  on: boolean
  /** It understands speech */
  speech?: boolean
  running: string | null
  chats: { id: string; title: string; updated: number }[]
}

/** Something new in a conversation: a message, or only that there is something. */
export interface News {
  chat: string
  n?: number
  message?: Message
}

/** A conversation with a message put in its place; undefined if one is missing. */
export function patch(c: Conversation, n: number, m: Message): Conversation | undefined {
  if (n > c.messages.length) return undefined
  const messages = [...c.messages]
  messages[n] = m
  return { ...c, messages }
}

/** The message whose change waits to be applied: the last one that does. */
export const waiting = (messages: Message[]): number => messages.findLastIndex((m) => m.change?.can_undo)

/** Why the server wants a yes */
interface Doubt {
  text: string
  lines: string[]
}

/** The server's answer to undoing something delicate */
const UNSURE = 'This needs a confirmation.'

/** Whether something typed into the search is for the assistant, not a name. */
export function isWish(query: string, found: number): boolean {
  const words = query.trim().split(/\s+/).filter(Boolean)
  return /\?$/.test(query.trim()) || words.length >= 4 || (!found && words.length >= 2)
}

const Spans = ({ of }: { of: Span[] }): ReactNode =>
  of.map((s, i) =>
    s.kind === 'bold' ? (
      <b key={i}>{s.text}</b>
    ) : s.kind === 'italic' ? (
      <i key={i}>{s.text}</i>
    ) : s.kind === 'code' ? (
      <code key={i}>{s.text}</code>
    ) : (
      s.text
    ),
  )

const Markdown = ({ text }: { text: string }): ReactNode =>
  blocks(text).map((b, i) => {
    const items = b.lines.map((l, n) => (
      <li key={n}>
        <Spans of={l} />
      </li>
    ))
    if (b.kind === 'ul') return <ul key={i}>{items}</ul>
    if (b.kind === 'ol')
      return (
        <ol key={i} start={b.start}>
          {items}
        </ol>
      )
    if (b.kind === 'pre') return <pre key={i}>{b.lines[0][0]?.text}</pre>
    return (
      <p key={i} className={b.kind === 'b' ? 'b' : undefined}>
        <Spans of={b.lines[0]} />
      </p>
    )
  })

/** The source of a change, loaded when somebody looks. */
function ChangeSource({ path }: { path: string }) {
  const [open, setOpen] = useState(false)
  const got = useLoad<Draft['files']>(open ? path : null)
  return (
    <details className="ch" onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>Show the source</summary>
      {got.error && <p className="err">{got.error}</p>}
      {Object.entries(got.data ?? {}).map(([name, f]) => (
        <div key={name}>
          <span className="m s">{name}</span>
          <Source before={f.before} after={f.after} />
        </div>
      ))}
    </details>
  )
}

function ChangeCard({
  of,
  chat,
  n,
  last,
  saving,
  undo,
  review,
  busy,
}: {
  of: NonNullable<Message['change']>
  chat: string
  /** Its message */
  n: number
  /** Nothing after it waits to be applied */
  last: boolean
  saving?: Saving
  undo: () => void
  review: () => void
  busy: boolean
}) {
  const [doubts, setDoubts] = useState<Doubt[]>()
  const [unsure, setUnsure] = useState(false)
  const [error, setError] = useState('')
  // how an earlier save ended is not about this change
  const [saw, setSaw] = useState(false)
  useEffect(() => {
    if (saving?.running) setSaw(true)
  }, [saving?.running])
  const here = last && of.can_undo
  const problem = error || (here && saw && !saving?.running && saving?.error) || ''
  const post = (path: string, confirmed: boolean) => {
    setError('')
    setDoubts(undefined)
    setUnsure(false)
    return send('POST', path, { confirmed })
  }
  const apply = (confirmed: boolean) =>
    post(`ai/chats/${chat}/apply`, confirmed)
      .then((r) => setDoubts((r as { confirm?: Doubt[] }).confirm))
      .catch((e: Error) => setError(e.message))
  const takeBack = (confirmed: boolean) =>
    post(`saves/${of.commit}/undo`, confirmed).catch((e: Error) => (e.message === UNSURE ? setUnsure(true) : setError(e.message)))
  return (
    <div className={`card cc ${of.undone ? 'gone' : ''}`}>
      {of.changes.lights.map((l) => (
        <div className="ch" key={l.uuid}>
          <b className="b">{l.title}</b>
          <MoodList of={l.moods} />
        </div>
      ))}
      {of.changes.groups?.map((g, i) => (
        <div className="ch" key={i}>
          <b className="b">{g.title}</b>
          <ul>
            {g.lines.map((l, n) => (
              <li key={n}>{l}</li>
            ))}
          </ul>
        </div>
      ))}
      {!!of.changes.other.length && (
        <div className="ch">
          {!!(of.changes.lights.length || of.changes.groups?.length) && <b className="b">Also</b>}
          <ul>
            {of.changes.other.map((o, i) => (
              <li key={i}>{o}</li>
            ))}
          </ul>
        </div>
      )}
      {!of.changes.other.length && !of.changes.lights.length && !of.changes.groups?.length && <div className="ch">Only the source changes, not the house.</div>}
      {of.careful && !of.undone && (
        <div className="ch err">
          <span>This may be about a door, an alarm or the heating. Look closely.</span>
        </div>
      )}
      {!of.undone && <ChangeSource path={`ai/chats/${chat}/source/${n}`} />}
      {problem && (
        <div className="ch err" role="alert">
          <span>{problem}</span>
        </div>
      )}
      {of.undone ? (
        <p className="ch m s">Undone</p>
      ) : of.applied ? (
        <div className="ch">
          {unsure ? (
            <Confirm yes="Undo" done={() => takeBack(true)} cancel={() => setUnsure(false)}>
              <b>This may be about doors, alarms or heating. Undo it?</b>
            </Confirm>
          ) : (
            <div className="acts">
              <span className="done" role="status">
                <Icon name="check" />
                Applied
              </span>
              {of.commit && (
                <button className="btn sm" disabled={busy} onClick={() => takeBack(false)}>
                  Undo
                </button>
              )}
            </div>
          )}
          {saw && saving?.warning && <p className="err">{saving.warning}</p>}
        </div>
      ) : of.can_undo && here && saving?.running ? (
        <p className="ch st m" role="status">
          {saving.step}
        </p>
      ) : of.can_undo && here && doubts?.length ? (
        <div className="ch">
          <Confirm yes="Apply" done={() => apply(true)} cancel={() => setDoubts(undefined)}>
            {doubts.map((d) => (
              <div key={d.text}>
                <b>{d.text}</b>
                {!!d.lines.length && <List of={d.lines} />}
              </div>
            ))}
          </Confirm>
        </div>
      ) : of.can_undo ? (
        <div className="ch">
          <div className="acts">
            <button className="btn sm" disabled={busy} onClick={undo}>
              Undo
            </button>
            <button className="btn sm" onClick={review}>
              Review
            </button>
            {here && (
              <button className="btn sm pri sp" disabled={busy} onClick={() => apply(false)}>
                Apply
              </button>
            )}
          </div>
        </div>
      ) : null}
    </div>
  )
}

function Answer({ m, children }: { m: Message; children: ReactNode }) {
  return (
    <div className="an">
      {m.parts.map((p, i) =>
        p.kind === 'step' ? (
          <p className="stp" key={i}>
            <Icon name="check" />
            {p.text}
          </p>
        ) : (
          <div className="md" key={i}>
            <Markdown text={p.text} />
          </div>
        ),
      )}
      {m.status === 'running' && (
        <p className="st m" role="status">
          {m.parts.at(-1)?.kind === 'text' ? '' : 'Working on it'}
        </p>
      )}
      {m.note && !m.change?.applied && (
        <p className="note" role="alert">
          {m.note}
        </p>
      )}
      {children}
    </div>
  )
}

/** What the user looks at. */
export interface About {
  title: string
  /** The page that shows it */
  page: string
  block?: string
}

const ABOUT = ['What does this do?', 'What can switch this?', 'Change this: ']
const EXAMPLES = ['Make the evening light warmer', 'What does this switch do?', 'Why did the light go on?']

export interface Chat {
  open: boolean
  show: () => void
  hide: () => void
  /** Open it and say something */
  ask: (text: string) => void
  /** Open it and listen */
  speak: () => void
  /** Without a text: to be spoken */
  asked?: { text?: string; n: number; fresh: boolean }
}

/** The last question from the search that was sent on. */
let answered = 0

const narrow = () => matchMedia('(max-width: 899px)').matches

/** It opened in this entry of the browser's history. */
const pushed = () => !!(history.state as { chat?: boolean } | null)?.chat

/** Whether the panel is open. On the phone, going back closes it. */
export function useChat(): Chat {
  const [open, setOpen] = useState(narrow() ? pushed() : stored('chat') === 'open')
  const [asked, setAsked] = useState<Chat['asked']>()
  useEffect(() => {
    const back = () => {
      if (narrow()) setOpen(false)
    }
    addEventListener('popstate', back)
    return () => removeEventListener('popstate', back)
  }, [])
  const show = useCallback(() => {
    setOpen((o) => {
      if (!o && narrow()) history.pushState({ ...history.state, chat: true }, '')
      return true
    })
    stored('chat', 'open')
  }, [])
  const hide = useCallback(() => {
    stored('chat', 'closed')
    setOpen(false)
    if (pushed()) history.back()
  }, [])
  const ask = useCallback(
    (text?: string) => {
      show()
      // a closed panel starts a new conversation
      setAsked((a) => ({ text, n: (a?.n ?? 0) + 1, fresh: !open }))
    },
    [show, open],
  )
  const speak = useCallback(() => ask(), [ask])
  return { open, show, hide, ask, speak, asked }
}

export function ChatPanel(p: {
  chat: Chat
  news?: News
  /** Counts up when everything may have changed */
  fresh: number
  saving?: Saving
  about?: About
  /** It understands speech */
  speech: boolean
}) {
  const [left, setLeft] = useState<string>()
  // the cross takes it out, until the user looks at something else
  const about = p.about && `${p.about.page} ${p.about.block}` !== left ? p.about : undefined
  const [id, setId] = useState(stored('chat-id') || null)
  const [conv, setConv] = useState<Conversation>()
  const [list, setList] = useState(false)
  const [text, setText] = useState(stored('chat-text') ?? '')
  const [atOnce, setAtOnce] = useState(stored('chat-apply') === 'on')
  const atOnceId = useId()
  const [error, setError] = useState('')
  const [sending, setSending] = useState(false)
  const [again, setAgain] = useState(0)
  const overview = useLoad<Overview>(list ? 'ai' : null, again).data
  const body = useRef<HTMLDivElement>(null)
  const field = useRef<HTMLTextAreaElement>(null)
  const follow = useRef(true)
  const { chat, news } = p

  const pick = (id: string | null) => {
    stored('chat-id', id ?? '')
    setId(id)
    setConv(undefined)
    setList(false)
    setError('')
    follow.current = true
  }

  useEffect(() => {
    if (!id) return
    let gone = false
    load<Conversation>(`ai/chats/${id}`).then(
      (c) => gone || setConv(c),
      (e: ApiError) => {
        if (gone) return
        if (e.status === 404) pick(null)
        else setError(e.message)
      },
    )
    return () => {
      gone = true
    }
  }, [id, again, p.fresh])

  useEffect(() => {
    if (!news || news.chat !== id) return
    const { n, message } = news
    const next = conv && n !== undefined && message ? patch(conv, n, message) : undefined
    if (next) setConv(next)
    else setAgain((a) => a + 1)
  }, [news])

  const messages = conv?.id === id ? conv.messages : []
  const running = messages.at(-1)?.status === 'running'
  const last = waiting(messages)

  // keep the end in sight, unless somebody scrolled up
  useEffect(() => {
    const b = body.current
    if (b && follow.current) b.scrollTop = b.scrollHeight
  }, [conv, list])

  const say = (words: string, to = id) => {
    const t = words.trim()
    if (!t || sending) return
    setSending(true)
    setError('')
    follow.current = true
    send('POST', 'ai/chats', { chat: to, text: t, page: p.about ? about?.page : location.pathname, about: about?.block, at_once: atOnce })
      .then((r) => {
        const got = (r as { chat: string }).chat
        stored('chat-id', got)
        stored('chat-text', '')
        setText('')
        setId(got)
        setList(false)
        setAgain((a) => a + 1)
      })
      .catch((e: Error) => {
        setText(t)
        setError(e.message)
      })
      .finally(() => setSending(false))
  }

  const voice = useVoice((words) => {
    // what is there already goes first
    if (running || text.trim()) setText(text.trim() ? `${text.trim()} ${words}` : words)
    else say(words)
  }, setError)
  const speak = () => {
    setError('')
    voice.start()
  }

  // asked from the search, once
  useEffect(() => {
    const a = chat.asked
    if (!a || a.n <= answered) return
    answered = a.n
    if (a.fresh) pick(null)
    if (a.text === undefined) voice.start()
    else say(a.text, a.fresh ? null : id)
  }, [chat.asked])

  useEffect(() => {
    const f = field.current
    if (!f) return
    f.style.height = 'auto'
    f.style.height = `${Math.min(f.scrollHeight, 160)}px`
  }, [text, list])

  useEffect(() => {
    if (!narrow()) field.current?.focus()
    const root = document.documentElement
    root.classList.add('chatting')
    return () => root.classList.remove('chatting')
  }, [])

  const key = (e: KeyboardEvent) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing && !narrow()) {
      e.preventDefault()
      if (!running) say(text)
    }
  }
  const review = () => {
    if (narrow()) {
      stored('chat', 'closed')
      chat.hide()
      // after the step back
      setTimeout(() => go('/changes'), 60)
    } else go('/changes')
  }
  const undo = (n: number) => {
    setError('')
    send('POST', `ai/chats/${id}/undo/${n}`).catch((e: Error) => setError(e.message))
  }
  const forget = (c: string) => {
    send('DELETE', `ai/chats/${c}`)
      .then(() => {
        if (c === id) {
          stored('chat-id', '')
          setId(null)
          setConv(undefined)
        }
        setAgain((a) => a + 1)
      })
      .catch((e: Error) => setError(e.message))
  }

  return (
    <aside className="chat" aria-label="Assistant" onKeyDown={(e) => e.key === 'Escape' && chat.hide()}>
      <header>
        <button className="ib" aria-label="Earlier conversations" aria-pressed={list} onClick={() => setList(!list)}>
          <Icon name="list" />
        </button>
        <b>{list ? 'Conversations' : 'Assistant'}</b>
        <span className="sp" />
        <button className="ib" aria-label="New conversation" onClick={() => pick(null)}>
          <Icon name="plus" />
        </button>
        <button className="ib" aria-label="Close" onClick={chat.hide}>
          <Icon name="close" />
        </button>
      </header>
      {list ? (
        <div className="cb">
          {overview?.chats.map((c) => (
            <div className="cl" key={c.id}>
              <button className="plain" onClick={() => pick(c.id)} aria-current={c.id === id}>
                {c.title}
                <span className="m s">{when(c.updated)}</span>
              </button>
              <button className="ib" aria-label={`Delete ${c.title}`} onClick={() => forget(c.id)}>
                <Icon name="close" />
              </button>
            </div>
          ))}
          {overview && !overview.chats.length && <p className="m">No conversations yet.</p>}
          {error && <p className="note">{error}</p>}
        </div>
      ) : (
        <div
          className="cb"
          ref={body}
          onScroll={(e) => {
            const b = e.currentTarget
            follow.current = b.scrollHeight - b.scrollTop - b.clientHeight < 60
          }}
        >
          {!id && !sending && (
            <div className="hi">
              <p>What should be different in the house? You can also ask about it.</p>
              {(about ? ABOUT : EXAMPLES).map((e) => (
                <button
                  key={e}
                  className="chip"
                  onClick={() => {
                    // it goes on
                    if (e.endsWith(' ')) {
                      setText(e)
                      field.current?.focus()
                    } else say(e)
                  }}
                >
                  {e}
                </button>
              ))}
              <p className="m s">The assistant switches things at once. Changes take effect when you apply them.</p>
            </div>
          )}
          {messages.map((m, n) =>
            m.role === 'user' ? (
              <p className="me" key={n}>
                {m.parts[0]?.text}
              </p>
            ) : (
              <Answer m={m} key={n}>
                {m.change && <ChangeCard of={m.change} chat={id ?? ''} n={n} last={n === last} saving={p.saving} undo={() => undo(n)} review={review} busy={running || !!p.saving?.running} />}
              </Answer>
            ),
          )}
          {error && (
            <p className="note" role="alert">
              {error}
            </p>
          )}
        </div>
      )}
      {!list && (
        <form
          className="cf"
          onSubmit={(e) => {
            e.preventDefault()
            if (voice.state === 'listening') voice.finish()
            else if (voice.state === 'off') say(text)
          }}
        >
          {about && (
            <p className="abt">
              <span>About {about.title}</span>
              <button type="button" className="ib" aria-label={`Not about ${about.title}`} onClick={() => setLeft(`${about.page} ${about.block}`)}>
                <Icon name="close" />
              </button>
            </p>
          )}
          <p className="now">
            <input
              type="checkbox"
              id={atOnceId}
              checked={atOnce}
              onChange={(e) => {
                stored('chat-apply', e.target.checked ? 'on' : 'off')
                setAtOnce(e.target.checked)
              }}
            />
            <label htmlFor={atOnceId}>Apply at once</label>
          </p>
          {voice.state !== 'off' && (
            <>
              <button type="button" className="ib" aria-label="Cancel" onClick={voice.cancel}>
                <Icon name="close" />
              </button>
              <span className={`vc ${voice.state}`} style={{ '--v': voice.loud } as CSSProperties} role="status">
                {voice.state === 'listening' ? 'Listening' : 'Writing it down'}
              </span>
            </>
          )}
          <textarea
            hidden={voice.state !== 'off'}
            ref={field}
            rows={1}
            maxLength={4000}
            value={text}
            placeholder="Say what you wish for"
            aria-label="Message"
            onChange={(e) => {
              stored('chat-text', e.target.value)
              setText(e.target.value)
            }}
            onKeyDown={key}
          />
          {voice.state !== 'off' ? (
            <button className="sb2" aria-label="Done" disabled={voice.state === 'writing'}>
              <Icon name="check" />
            </button>
          ) : running ? (
            <button type="button" className="sb2" aria-label="Stop" onClick={() => send('POST', 'ai/stop').catch((e: Error) => setError(e.message))}>
              <Icon name="stop" />
            </button>
          ) : p.speech && !text.trim() && !sending ? (
            <button type="button" className="sb2" aria-label="Speak" onClick={speak}>
              <Icon name="mic" />
            </button>
          ) : (
            <button className="sb2" aria-label="Send" disabled={!text.trim() || sending}>
              <Icon name="send" />
            </button>
          )}
        </form>
      )}
    </aside>
  )
}
