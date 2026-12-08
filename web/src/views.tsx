import { useEffect } from 'react'
import { useAtlas, type Atlas, type View, type Ways } from './atlas'
import { sourcePath } from './files'
import { Pages } from './logic'
import { go } from './router'
import { Icon, Link, Row } from './ui'

/** The same thing as a control, on its page, or in the source. */
export function Views({ ways, view }: { ways?: Ways; view: View }) {
  const tabs: [View, string, string | undefined][] = [
    ['control', ways?.isRoom ? 'Room' : ways?.isDevice ? 'Device' : 'Control', ways?.control],
    ['logic', 'Logic', ways?.logic],
    ['source', 'Source', ways?.source],
  ]
  return (
    <nav className="seg views" aria-label="View">
      {tabs.map(([v, label, to]) =>
        v === view ? (
          <span key={v} className="on" aria-current="page">
            {label}
          </span>
        ) : to ? (
          <Link key={v} to={to} replace>
            {label}
          </Link>
        ) : (
          <span key={v} aria-disabled="true">
            {label}
          </span>
        ),
      )}
    </nav>
  )
}

/** Changes in words, or in the source. */
export function ChangesViews({ source }: { source: boolean }) {
  const tab = (label: string, to: string, on: boolean) =>
    on ? (
      <span className="on" aria-current="page">
        {label}
      </span>
    ) : (
      <Link to={to} replace>
        {label}
      </Link>
    )
  return (
    <nav className="seg views" aria-label="View">
      {tab('Summary', '/changes', !source)}
      {tab('Source', '/changes/source', source)}
    </nav>
  )
}

/** The ways to a block in Loxone Config and in the source. */
export function Places({ of }: { of?: string | null }) {
  const ways = useAtlas()?.ways({ kind: 'thing', id: of ?? '' })
  if (!ways?.logic && !ways?.source) return null
  return (
    <span className="pls">
      {ways.logic && (
        <Link to={ways.logic} className="lk">
          Logic
        </Link>
      )}
      {ways.source && (
        <Link to={ways.source} className="lk">
          Source
        </Link>
      )}
    </span>
  )
}

/** Where the blocks of a room are. With only one place, it opens. */
export function RoomPlaces({ atlas, room, name, what, again }: { atlas: Atlas; room: string; name: string; what: 'logic' | 'source'; again: unknown }) {
  const list = what === 'logic' ? atlas.pagesOf(room) : atlas.filesOf(room)
  const to = (c: (typeof list)[0]) => (what === 'logic' ? `/logic/${c.id}` : sourcePath(c.id, c.line ? [c.line, c.line] : undefined))
  const only = list.length === 1 ? to(list[0]) : undefined
  useEffect(() => {
    if (only) go(only, true)
  }, [only])
  if (only) return null
  return (
    <>
      <div>
        <h1>{name}</h1>
        <p className="m sub">{what === 'logic' ? 'Pages with blocks of this room' : 'Files with blocks of this room'}</p>
      </div>
      {!list.length ? (
        <p className="m">There are none.</p>
      ) : what === 'logic' ? (
        <Pages again={again} only={list} />
      ) : (
        <div className="card">
          {list.map((c) => (
            <Row key={c.id} to={to(c)} lead={<Icon name="file" />} title={c.title} sub={c.blocks === 1 ? '1 block' : `${c.blocks} blocks`} />
          ))}
        </div>
      )}
    </>
  )
}
