import {
  acceptCompletion,
  autocompletion,
  closeBrackets,
  closeBracketsKeymap,
  completionKeymap,
  snippet,
  type Completion,
  type CompletionContext,
  type CompletionResult,
} from '@codemirror/autocomplete'
import { defaultKeymap, history, historyKeymap, indentLess, indentMore, insertTab, redo, toggleComment, undo } from '@codemirror/commands'
import { bracketMatching, indentService, indentUnit, syntaxHighlighting } from '@codemirror/language'
import { lintGutter, lintKeymap, setDiagnostics, type Diagnostic } from '@codemirror/lint'
import { highlightSelectionMatches, openSearchPanel, search, searchKeymap } from '@codemirror/search'
import { Annotation, EditorState, RangeSet, StateEffect, StateField, type Extension } from '@codemirror/state'
import { drawSelection, EditorView, gutter, GutterMarker, highlightActiveLine, hoverTooltip, keymap, lineNumbers, tooltips } from '@codemirror/view'
import { useEffect, useRef } from 'react'
import type { Buffer } from './buffer'
import { setCursor } from './cursor'
import { marks } from './diff'
import './editor.css'
import type { Lines } from './files'
import { ask, markdown, type Place, type Problem } from './language'
import { c, colors, folding, isC, loxl, marked, setMark, type Snapshot } from './source'

/** What the page does for the editor. */
export interface Hooks {
  typed: () => void
  open: (file: string, lines: Lines) => void
  uses: (name: string, places: Place[]) => void
  rename: () => void
  /** A click on a line number */
  pick: (line: number) => void
  say: (text: string) => void
}

/** The editors' states, so that a file goes on where it was left. */
const states = new Map<string, EditorState>()
const scrolled = new Map<string, Snapshot>()

/** The open editor, and the page around it. */
export const desk: { view?: EditorView; buffer?: Buffer; hooks?: Hooks } = {}

const remote = Annotation.define<boolean>()

/** Put another text into the editor, changing as little as possible. */
export function replace(view: EditorView, text: string, fromElsewhere = false) {
  const now = view.state.sliceDoc()
  if (now === text) return
  const doc = view.state.doc
  const next = view.state.toText(text)
  const [a, b] = [doc.toString(), next.toString()]
  let top = 0
  while (top < a.length && top < b.length && a[top] === b[top]) top++
  let end = 0
  while (end < a.length - top && end < b.length - top && a[a.length - 1 - end] === b[b.length - 1 - end]) end++
  view.dispatch({
    changes: { from: top, to: a.length - end, insert: next.slice(top, b.length - end) },
    annotations: fromElsewhere ? remote.of(true) : [],
    userEvent: 'input.replace',
  })
}

const tellCursor = (v: EditorView) => desk.buffer && setCursor(desk.buffer.name, v.state.doc.lineAt(v.state.selection.main.head).number)

// ── Language ─────────────────────────────────────────────────────────────────

const position = (state: EditorState, pos: number) => {
  const line = state.doc.lineAt(pos)
  return { line: line.number, column: pos - line.from }
}

/** A question about a place in the open file. */
const about = (state: EditorState, pos: number) => ({ file: desk.buffer!.name, text: state.sliceDoc(), ...position(state, pos) })

const KINDS: Record<string, string> = {
  port: 'property',
  type: 'class',
  template: 'class',
  keyword: 'keyword',
  value: 'constant',
  let: 'constant',
}

async function complete(ctx: CompletionContext): Promise<CompletionResult | null> {
  const word = ctx.matchBefore(/[A-Za-z_]\w*/)
  const starts = ctx.matchBefore(/\.|\b(?:room|category)\s*[:=]\s*"[^"]*|=\s+/)
  if (!ctx.explicit && !word && !starts) return null
  const line = ctx.state.doc.lineAt(ctx.pos)
  const got = await ask<{ from: number; items: { label: string; kind: string; detail: string | null }[] }>(
    'complete',
    about(ctx.state, ctx.pos),
  ).catch(() => null)
  if (!got?.items.length || ctx.aborted) return null
  const from = line.from + got.from
  const typed = ctx.state.sliceDoc(from, ctx.pos)
  const before = ctx.state.sliceDoc(from - 1, from)
  const after = ctx.state.sliceDoc(ctx.pos, line.to)
  return {
    from,
    // the server sends what fits the letters so far
    validFor: (text) => text.startsWith(typed) && /^\w*$/.test(text),
    options: got.items.map((i): Completion => {
      const [head, doc] = split(i)
      let apply: Completion['apply']
      if ((i.kind === 'type' || i.kind === 'template') && !/^\s*\(/.test(after)) apply = snippet(`${i.label}(\${})`)
      else if (i.kind === 'port' && before !== '.' && !/^\s*:/.test(after)) apply = `${i.label}: `
      return { label: i.label, type: KINDS[i.kind] ?? 'variable', detail: head, info: doc, apply }
    }),
  }
}

/** What to show next to a completion, and the rest. */
function split(i: { kind: string; detail: string | null }): [string | undefined, string | undefined] {
  if (!i.detail) return [undefined, undefined]
  const [head, ...rest] = i.detail.split(' — ')
  if (rest.length) return [head, rest.join(' — ')]
  return head.length > 24 ? [undefined, head] : [head, undefined]
}

const hover = hoverTooltip(
  async (view, pos) => {
    const line = view.state.doc.lineAt(pos)
    const got = await ask<{ text: string; place: Place } | null>('hover', about(view.state, pos)).catch(() => null)
    if (!got) return null
    return {
      pos: line.from + got.place.from,
      end: line.from + got.place.to,
      above: true,
      create: () => ({ dom: markdown(got.text) }),
    }
  },
  { hoverTime: 450 },
)

/** The docs of what is at the cursor. */
export const docsAt = (view: EditorView) =>
  ask<{ text: string } | null>('hover', about(view.state, view.state.selection.main.head)).then((d) => d?.text)

/** Go to where the name at a place comes from. */
export function define(view: EditorView, pos = view.state.selection.main.head): boolean {
  const line = view.state.doc.lineAt(pos)
  const column = pos - line.from
  // file("lamp.c")
  for (const m of line.text.matchAll(/\bfile\("([^"]+)"/g)) {
    if (column < m.index || column > m.index + m[0].length) continue
    const dir = desk.buffer!.name.split('/').slice(0, -1)
    desk.hooks?.open([...dir, m[1]].join('/'), [1, 1])
    return true
  }
  if (isC(desk.buffer?.name)) return false
  ask<Place | null>('definition', about(view.state, pos)).then(
    (p) => {
      if (!p) return desk.hooks?.say('This has no definition.')
      desk.hooks?.open(p.file, [p.line, p.line])
    },
    (e: Error) => desk.hooks?.say(e.message),
  )
  return true
}

export function uses(view: EditorView): boolean {
  if (isC(desk.buffer?.name)) return false
  ask<{ name: string | null; places: Place[] }>('references', about(view.state, view.state.selection.main.head)).then(
    (r) => (r.name ? desk.hooks?.uses(r.name, r.places) : desk.hooks?.say('Put the cursor on the name of a block.')),
    (e: Error) => desk.hooks?.say(e.message),
  )
  return true
}

export function format(view: EditorView): boolean {
  if (isC(desk.buffer?.name)) return false
  const text = view.state.sliceDoc()
  ask<{ text: string }>('format', { file: desk.buffer!.name, text }).then(
    (r) => {
      if (view.state.sliceDoc() !== text) return
      if (r.text === text) desk.hooks?.say('It is tidy already.')
      else replace(view, r.text)
    },
    (e: Error) => desk.hooks?.say(e.message),
  )
  return true
}

/** One step in after an open bracket, or after the head of a set. */
const indent = indentService.of((cx, pos) => {
  const doc = cx.state.doc
  let n = doc.lineAt(pos).number - 1
  // the line that Enter breaks
  if (cx.simulatedBreak !== null && cx.simulatedBreak <= pos) n = doc.lineAt(cx.simulatedBreak).number
  while (n > 0 && !doc.line(n).text.trim()) n--
  if (!n) return 0
  const line = doc.line(n)
  const head = cx.simulatedBreak !== null && line.number === doc.lineAt(cx.simulatedBreak).number ? line.text.slice(0, cx.simulatedBreak - line.from) : line.text
  const code = head.replace(/"(?:[^"\\]|\\.)*"?|#.*|\/\/.*/g, '').trimEnd()
  const depth = /^\t*/.exec(line.text)![0].length
  const inner = /[([{]$/.test(code) || /^(moods|rule|schedule|tiles|access|recipients|template|test)\s+[^=(.]/.test(code)
  const closes = /^\s*[)\]}]/.test(doc.sliceString(pos, doc.lineAt(pos).to))
  return Math.max(0, depth + (inner ? 1 : 0) - (closes && !inner ? 1 : 0)) * cx.unit
})

// ── Changed lines ────────────────────────────────────────────────────────────

class ChangeMarker extends GutterMarker {
  constructor(readonly kind: string) {
    super()
    this.elementClass = `cm-ch-${kind}`
  }
  eq(o: ChangeMarker) {
    return o.kind === this.kind
  }
}
const MARKERS = { added: new ChangeMarker('added'), changed: new ChangeMarker('changed'), removed: new ChangeMarker('removed') }

const setMarkers = StateEffect.define<RangeSet<GutterMarker>>()
const changedLines = StateField.define<RangeSet<GutterMarker>>({
  create: () => RangeSet.empty,
  update(old, tr) {
    let now = old.map(tr.changes)
    for (const e of tr.effects) if (e.is(setMarkers)) now = e.value
    return now
  },
})

const changeGutter = [changedLines, gutter({ class: 'cm-changes', markers: (v) => v.state.field(changedLines) })]

function showChanges(view: EditorView, before: string) {
  const doc = view.state.doc
  const all = marks(view.state.toText(before).toString(), doc.toString())
  view.dispatch({ effects: setMarkers.of(RangeSet.of(all.map(([n, kind]) => MARKERS[kind].range(doc.line(n).from)))) })
}

// ── The editor ───────────────────────────────────────────────────────────────

const tab = {
  key: 'Tab',
  run: (v: EditorView) => acceptCompletion(v) || (v.state.selection.ranges.some((r) => !r.empty) ? indentMore(v) : insertTab(v)),
  shift: indentLess,
}

/** The Tab of the toolbar. */
export const pressTab = (v: EditorView) => void tab.run(v)

const extensions = (name: string, text: string): Extension => [
  // a file keeps its line ends
  /\r\n/.test(text) && !/[^\r]\n/.test(text) ? EditorState.lineSeparator.of('\r\n') : [],
  lineNumbers({
    domEventHandlers: {
      mousedown: (v, b) => {
        desk.hooks?.pick(v.state.doc.lineAt(b.from).number)
        return true
      },
    },
  }),
  isC(name) ? c : [loxl, folding, hover, autocompletion({ override: [complete], icons: false, maxRenderedOptions: 60 })],
  isC(name) ? autocompletion({ override: [] }) : [],
  changeGutter,
  lintGutter(),
  history(),
  drawSelection(),
  highlightActiveLine(),
  highlightSelectionMatches(),
  bracketMatching(),
  closeBrackets(),
  indentUnit.of('\t'),
  EditorState.tabSize.of(4),
  indent,
  search({ top: true }),
  marked,
  syntaxHighlighting(colors),
  EditorView.lineWrapping,
  tooltips({ position: 'fixed' }),
  EditorView.contentAttributes.of({ 'aria-label': name, spellcheck: 'false', autocorrect: 'off', autocapitalize: 'off' }),
  keymap.of([
    { key: 'F12', run: (v) => define(v) },
    { key: 'Shift-F12', run: uses },
    { key: 'Shift-Alt-f', run: format },
    {
      key: 'F2',
      run: () => {
        desk.hooks?.rename()
        return true
      },
    },
    tab,
    ...closeBracketsKeymap,
    ...completionKeymap,
    ...searchKeymap,
    ...historyKeymap,
    ...lintKeymap,
    ...defaultKeymap,
  ]),
  EditorView.domEventHandlers({
    mousedown: (e, v) => {
      if (!(e.ctrlKey || e.metaKey) || e.button) return false
      const pos = v.posAtCoords({ x: e.clientX, y: e.clientY })
      if (pos === null) return false
      e.preventDefault()
      return define(v, pos)
    },
    scroll: (_, v) => void scrolled.set(name, v.scrollSnapshot()),
  }),
  EditorView.updateListener.of((u) => {
    if ((u.selectionSet || u.docChanged) && desk.view === u.view) tellCursor(u.view)
    if (!u.docChanged || u.transactions.every((t) => !t.docChanged || t.annotation(remote))) return
    desk.buffer?.edit(u.state.sliceDoc())
    desk.hooks?.typed()
  }),
]

/** One file to edit. */
export function Editor(p: {
  buffer: Buffer
  /** The text before the unsaved changes */
  before: string
  mark?: Lines
  /** Change it to show the marked lines again */
  jump: number
  problems: Problem[]
  hooks: Hooks
}) {
  const el = useRef<HTMLDivElement>(null)
  const jumped = useRef('')
  const { buffer, before, problems } = p
  useEffect(() => {
    desk.hooks = p.hooks
  })
  useEffect(() => {
    if (!el.current) return
    desk.buffer = buffer
    const v = new EditorView({
      parent: el.current,
      scrollTo: scrolled.get(buffer.name),
      state: states.get(buffer.name) ?? EditorState.create({ doc: buffer.text, extensions: extensions(buffer.name, buffer.text) }),
    })
    desk.view = v
    tellCursor(v)
    // it may have changed since
    replace(v, buffer.text, true)
    buffer.show = (text) => replace(v, text, true)
    // the keyboard of a phone must not cover the line
    const size = new ResizeObserver(() => {
      if (v.hasFocus) v.dispatch({ effects: EditorView.scrollIntoView(v.state.selection.main.head, { y: 'nearest', yMargin: 30 }) })
    })
    size.observe(el.current)
    return () => {
      size.disconnect()
      states.set(buffer.name, v.state)
      void buffer.flush()
      if (desk.view === v) desk.view = desk.buffer = undefined
      buffer.show = undefined
      v.destroy()
    }
  }, [buffer])

  useEffect(() => {
    const v = desk.view
    if (!v) return
    const t = setTimeout(() => desk.view === v && showChanges(v, before), 120)
    return () => clearTimeout(t)
  }, [buffer, before, buffer.version])

  useEffect(() => {
    const v = desk.view
    if (!v) return
    const doc = v.state.doc
    const list = problems.flatMap((x): Diagnostic[] => {
      if (x.line > doc.lines) return []
      const line = doc.line(Math.max(1, x.line))
      const from = Math.min(line.from + x.from, line.to)
      const to = Math.max(from, Math.min(line.from + x.to, line.to))
      const { fix } = x
      return [
        {
          from,
          to,
          severity: x.error ? 'error' : 'warning',
          message: x.message,
          actions: fix
            ? [{ name: `Change to ${fix}`, apply: (v, from, to) => v.dispatch({ changes: { from, to, insert: fix }, userEvent: 'input.fix' }) }]
            : [],
        },
      ]
    })
    v.dispatch(setDiagnostics(v.state, list.sort((a, b) => a.from - b.from)))
  }, [buffer, problems])

  const [from, to] = p.mark ?? []
  useEffect(() => {
    const v = desk.view
    if (!v) return
    const doc = v.state.doc
    v.dispatch({ effects: setMark.of(from && to ? [from, to] : undefined) })
    const key = `${from} ${p.jump}`
    if (!from || key === jumped.current || from > doc.lines) return
    jumped.current = key
    const at = doc.line(Math.max(1, from)).from
    v.dispatch({ selection: { anchor: at }, effects: EditorView.scrollIntoView(at, { y: 'start', yMargin: 120 }) })
  }, [buffer, from, to, p.jump])

  return <div ref={el} className="fill edit" />
}

// ── The toolbar ──────────────────────────────────────────────────────────────

/** Do something without taking the focus, which would close a phone's keyboard. */
export function Tool(p: { label: string; path: string; className?: string; run: (v: EditorView) => void }) {
  return (
    <button
      className={`tl ${p.className ?? ''}`}
      aria-label={p.label}
      title={p.label}
      onPointerDown={(e) => e.preventDefault()}
      onClick={() => desk.view && p.run(desk.view)}
    >
      <svg className="i" viewBox="0 0 24 24" aria-hidden="true">
        <path d={p.path} />
      </svg>
    </button>
  )
}

export const commands = { undo, redo, comment: toggleComment, find: openSearchPanel }
