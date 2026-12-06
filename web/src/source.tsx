import { codeFolding, foldGutter, foldService, HighlightStyle, StreamLanguage, syntaxHighlighting } from '@codemirror/language'
import { EditorState, StateEffect, StateField, type Range, type Text } from '@codemirror/state'
import { Decoration, EditorView, lineNumbers, type BlockInfo, type DecorationSet } from '@codemirror/view'
import { tags as t } from '@lezer/highlight'
import { useEffect, useRef, useState } from 'react'
import { useLoad } from './api'
import { outline, sourcePath, type Lines } from './files'
import type { SourceFile } from './model'
import { Link, Wait } from './ui'

const KEYWORDS = new Set(
  'access all clock defaults device end expect extern let mirrors moods moved page recipients removed rule schedule step template test then tick tile tiles when'.split(
    ' ',
  ),
)

export const loxl = StreamLanguage.define({
  languageData: { commentTokens: { line: '#' }, closeBrackets: { brackets: ['(', '[', '"'] } },
  token(s) {
    if (s.eatSpace()) return null
    if (s.match(/#.*/)) return 'comment'
    if (s.match(/"(?:[^"\\]|\\.)*"?/)) return 'string'
    if (s.match(/\d+(?::\d+)+/) || s.match(/-?\d+(\.\d+)?(ms|min|s|h|%|K)?/)) return 'number'
    if (s.match(/\.[A-Za-z_]\w*/)) return 'propertyName'
    const word = s.match(/[\p{L}_][\p{L}\w]*/u)
    if (word && word !== true) {
      const rest = s.string.slice(s.pos)
      if (/^\s*:/.test(rest)) return 'propertyName'
      if (KEYWORDS.has(word[0])) return 'keyword'
      if (/^\s*\(/.test(rest)) return 'typeName'
      return 'variableName'
    }
    s.next()
    return null
  },
})

const C_KEYWORDS = new Set(
  'break case char const continue default do double else enum float for goto if int long return short sizeof static struct switch typedef union unsigned void while'.split(
    ' ',
  ),
)

/** The C of a Program block. */
export const c = StreamLanguage.define<{ comment: boolean }>({
  languageData: { commentTokens: { line: '//' }, closeBrackets: { brackets: ['(', '[', '{', '"'] } },
  startState: () => ({ comment: false }),
  token(s, state) {
    if (state.comment || s.match('/*')) {
      state.comment = !s.match(/.*?\*\//)
      if (state.comment) s.skipToEnd()
      return 'comment'
    }
    if (s.eatSpace()) return null
    if (s.match(/\/\/.*/)) return 'comment'
    if (s.sol() && s.match(/#\s*\w+/)) return 'keyword'
    if (s.match(/"(?:[^"\\]|\\.)*"?/) || s.match(/'(?:[^'\\]|\\.)*'?/)) return 'string'
    if (s.match(/0x[\da-f]+/i) || s.match(/\d+(\.\d+)?/)) return 'number'
    const word = s.match(/[A-Za-z_]\w*/)
    if (word && word !== true) {
      if (C_KEYWORDS.has(word[0])) return 'keyword'
      return /^\s*\(/.test(s.string.slice(s.pos)) ? 'typeName' : 'variableName'
    }
    s.next()
    return null
  },
})

/** Whether a file is a C program. */
export const isC = (name?: string) => !!name?.endsWith('.c')

export const colors = HighlightStyle.define([
  { tag: t.comment, color: 'var(--mute)', fontStyle: 'italic' },
  { tag: t.string, color: 'var(--str)' },
  { tag: t.number, color: 'var(--num)' },
  { tag: t.keyword, color: 'var(--kw)' },
  { tag: t.typeName, color: 'var(--typ)' },
  { tag: t.propertyName, color: 'var(--port)' },
])

/** Marks the lines a link is about. */
export const setMark = StateEffect.define<Lines | undefined>()
export const marked = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(old, tr) {
    let now = old.map(tr.changes)
    for (const e of tr.effects) if (e.is(setMark)) now = markLines(tr.state, e.value)
    return now
  },
  provide: (f) => EditorView.decorations.from(f),
})

function markLines(state: EditorState, lines?: Lines): DecorationSet {
  if (!lines) return Decoration.none
  const deco = Decoration.line({ class: 'cm-marked' })
  const last = Math.min(lines[1], state.doc.lines)
  const at: Range<Decoration>[] = []
  for (let n = Math.max(1, lines[0]); n <= last; n++) at.push(deco.range(state.doc.line(n).from))
  return Decoration.set(at)
}

const ends = new WeakMap<Text, Map<number, number>>()

/** Folds what the outline shows. */
export const folding = [
  foldService.of((state, from) => {
    const line = state.doc.lineAt(from)
    let all = ends.get(state.doc)
    if (!all) {
      all = new Map(outline(state.doc.toString()).map((e) => [e.lines[0], e.lines[1]]))
      ends.set(state.doc, all)
    }
    const end = all.get(line.number)
    return end && end > line.number && end <= state.doc.lines ? { from: line.to, to: state.doc.line(end).to } : null
  }),
  codeFolding(),
  foldGutter(),
]

/** Where an editor is scrolled to. */
export type Snapshot = ReturnType<EditorView['scrollSnapshot']>

interface CodeProps {
  text: string
  first?: number
  className?: string
  /** What a screen reader calls it */
  label?: string
  /** The lines to mark and scroll to */
  mark?: Lines
  /** Change it to scroll there again */
  jump?: number
  /** Keeps where each file was scrolled to */
  scrolled?: Map<string, Snapshot>
  /** A click on a line number */
  pick?: (line: number) => void
}

export function Code({ text, first = 1, className, label, mark, jump, scrolled, pick }: CodeProps) {
  const el = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView>(null)
  const picked = useRef(pick)
  const jumped = useRef('')
  const whole = !!pick
  useEffect(() => {
    picked.current = pick
  })
  useEffect(() => {
    if (!el.current) return
    const click = {
      mousedown: (v: EditorView, b: BlockInfo) => {
        picked.current?.(v.state.doc.lineAt(b.from).number)
        return whole
      },
    }
    const v = new EditorView({
      parent: el.current,
      scrollTo: label ? scrolled?.get(label) : undefined,
      state: EditorState.create({
        doc: text,
        extensions: [
          lineNumbers({ formatNumber: (n) => String(n + first - 1), domEventHandlers: click }),
          whole && !isC(label) ? folding : [],
          EditorState.readOnly.of(true),
          EditorView.editable.of(false),
          // so that the keyboard can scroll it
          label ? EditorView.contentAttributes.of({ tabindex: '0', 'aria-label': label }) : [],
          EditorView.domEventHandlers({
            scroll: (_, v) => {
              if (label) scrolled?.set(label, v.scrollSnapshot())
            },
          }),
          EditorState.tabSize.of(4),
          EditorView.lineWrapping,
          marked,
          isC(label) ? c : loxl,
          syntaxHighlighting(colors),
        ],
      }),
    })
    view.current = v
    return () => v.destroy()
  }, [text, first, label, scrolled, whole])
  const [from, to] = mark ?? []
  useEffect(() => {
    const v = view.current
    if (!v) return
    const doc = v.state.doc
    v.dispatch({ effects: setMark.of(from && to ? [from, to] : undefined) })
    const key = `${from} ${jump}`
    if (!from || key === jumped.current || from > doc.lines) return
    jumped.current = key
    const at = doc.line(Math.max(1, from)).from
    // the cursor opens a fold around it
    v.dispatch({ selection: { anchor: at }, effects: EditorView.scrollIntoView(at, { y: 'start', yMargin: 120 }) })
  }, [from, to, jump, text])
  return <div ref={el} className={className} />
}

/** The source of one control. */
export function ControlSource({ uuid, again }: { uuid: string; again: number }) {
  const { data, error } = useLoad<{
    place: { file: string; ranges: Lines[] } | null
    file: SourceFile | null
  }>(`source/${uuid}`, again)
  const [whole, setWhole] = useState(false)
  if (!data) return <Wait error={error} />
  if (!data.place || !data.file) return <p className="m">This control is not in the Lox Logic source.</p>
  const { file, place } = { file: data.file, place: data.place }
  const lines = file.text.split('\n')
  // the control itself, not its moods
  const start = place.ranges.find(([a]) => !lines[a - 1]?.startsWith('moods ')) ?? place.ranges[0]
  return (
    <div className="card code">
      <div className="chd">
        <b className="b">{file.name}</b>
        <span className="sp" />
        <Link to={sourcePath(file.name, start)} className="btn sm">
          Open in files
        </Link>
        <button className="btn sm" onClick={() => setWhole(!whole)}>
          {whole ? 'Only this' : 'Whole file'}
        </button>
      </div>
      {whole ? (
        <Code text={file.text} />
      ) : (
        place.ranges.map(([a, b]) => <Code key={a} text={lines.slice(a - 1, b).join('\n')} first={a} />)
      )}
    </div>
  )
}
