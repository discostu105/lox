import { HighlightStyle, StreamLanguage, syntaxHighlighting } from '@codemirror/language'
import { EditorState } from '@codemirror/state'
import { EditorView, lineNumbers } from '@codemirror/view'
import { tags as t } from '@lezer/highlight'
import { useEffect, useRef, useState } from 'react'
import { useLoad } from './api'
import type { SourceFile } from './model'
import { Icon, Row, Wait } from './ui'

const KEYWORDS = new Set(
  'access all clock defaults device end expect extern mirrors moods moved page recipients removed rule schedule step template test then tick tile tiles when'.split(
    ' ',
  ),
)

const loxl = StreamLanguage.define({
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

const colors = HighlightStyle.define([
  { tag: t.comment, color: 'var(--mute)', fontStyle: 'italic' },
  { tag: t.string, color: 'var(--str)' },
  { tag: t.number, color: 'var(--num)' },
  { tag: t.keyword, color: 'var(--kw)' },
  { tag: t.typeName, color: 'var(--typ)' },
  { tag: t.propertyName, color: 'var(--port)' },
])

function Code({ text, first = 1 }: { text: string; first?: number }) {
  const el = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!el.current) return
    const view = new EditorView({
      parent: el.current,
      state: EditorState.create({
        doc: text,
        extensions: [
          lineNumbers({ formatNumber: (n) => String(n + first - 1) }),
          EditorState.readOnly.of(true),
          EditorView.editable.of(false),
          EditorState.tabSize.of(4),
          EditorView.lineWrapping,
          loxl,
          syntaxHighlighting(colors),
        ],
      }),
    })
    return () => view.destroy()
  }, [text, first])
  return <div ref={el} />
}

/** The source of one control. */
export function ControlSource({ uuid, again }: { uuid: string; again: number }) {
  const { data, error } = useLoad<{
    place: { file: string; ranges: [number, number][] } | null
    file: SourceFile | null
  }>(`source/${uuid}`, again)
  const [whole, setWhole] = useState(false)
  if (!data) return <Wait error={error} />
  if (!data.place || !data.file) return <p className="m">This control is not in the Lox Logic source.</p>
  const { file, place } = { file: data.file, place: data.place }
  const lines = file.text.split('\n')
  return (
    <div className="card code">
      <div className="chd">
        <b className="b">{file.name}</b>
        <span className="sp" />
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

export function Files() {
  const { data, error } = useLoad<{ project: boolean; files: SourceFile[] }>('source')
  const [open, setOpen] = useState<string>()
  if (!data) return <Wait error={error} />
  const file = data.files.find((f) => f.name === open)
  if (file)
    return (
      <div className="card code">
        <div className="chd">
          <b className="b">{file.name}</b>
          <span className="sp" />
          <button className="btn sm" onClick={() => setOpen(undefined)}>
            All files
          </button>
        </div>
        <Code text={file.text} />
      </div>
    )
  return (
    <>
      <p className="m">{data.project ? 'The files of your project' : "Read from the Miniserver's program"}</p>
      <div className="card">
        {data.files.map((f) => (
          <button key={f.name} className="plain" onClick={() => setOpen(f.name)}>
            <Row lead={<Icon name="code" />} title={f.name} sub={`${f.text.split('\n').length} lines`} />
          </button>
        ))}
      </div>
    </>
  )
}
