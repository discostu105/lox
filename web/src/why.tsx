import { useState, type ReactNode } from 'react'
import { useLoad } from './api'
import { useAtlas } from './atlas'
import type { Automations } from './autos'
import { causeIcon, leadsOf, sourcesOf, type KeyAt, type Lead } from './causes'
import type { Switches } from './keys'
import { cause, kindOf, type Activity, type Device, type End, type House, type Why } from './model'
import { KeyEditor } from './switches'
import { when } from './time'
import { Icon, Link, Row, Section, type IconName } from './ui'

/** The ways to change what switches a control. */
export interface Edit {
  switches?: Switches
  autos?: Automations
  busy: boolean
  open: (k: KeyAt) => void
  dialog: ReactNode
}

export function useWays(draft: number, busy: boolean): Edit {
  const { data: switches } = useLoad<Switches>('switches', draft)
  const { data: autos } = useLoad<Automations>('automations', draft)
  const [key, open] = useState<KeyAt>()
  const dialog = key && switches && <KeyEditor key={key.key.uuid} panel={key.panel} k={key.key} targets={switches.targets} close={() => open(undefined)} />
  return { switches, autos, busy, open, dialog }
}

function LeadTo({ lead, edit }: { lead: Lead; edit: Edit }) {
  if (lead.to)
    return (
      <Link to={lead.to} className="lk">
        {lead.label}
      </Link>
    )
  const go = () => (lead.key ? edit.open(lead.key) : document.getElementById('settings')?.scrollIntoView({ behavior: 'smooth' }))
  return (
    <button className="lk" disabled={!!lead.key && edit.busy} onClick={go}>
      {lead.label}
    </button>
  )
}

/** What happened last, and where to change it. */
export function Because({ a, why, uuid, settings, edit }: { a: Activity; why?: Why; uuid: string; settings: boolean; edit: Edit }) {
  const atlas = useAtlas()
  const trigger = a.triggerUuid ? why?.triggers[a.triggerUuid] : undefined
  const leads = leadsOf(a, uuid, trigger?.uuid ?? a.triggerUuid, why?.from ?? [], settings, edit.switches, edit.autos, atlas)
  const steps: [IconName, string][] = [
    [causeIcon(a), cause(a, trigger)],
    ['activity', a.what],
    ...(a.impacts ?? []).map((i): [IconName, string] => ['light', i]),
  ]
  return (
    <div className="card pad">
      <ol className="chain">
        {steps.map(([icon, text], i) => (
          <li key={i}>
            <Icon name={icon} />
            <div>
              <b>{text}</b>
              {i === 0 && <span className="m">{when(a.ts)}</span>}
              {i === 0 && leads.length > 0 && (
                <span className="leads">
                  {leads.map((l) => (
                    <LeadTo key={l.label} lead={l} edit={edit} />
                  ))}
                </span>
              )}
            </div>
          </li>
        ))}
      </ol>
    </div>
  )
}

/** Everything that can switch a control. */
export function SwitchedBy({ why, uuid, house, edit }: { why: Why; uuid: string; house: House; edit: Edit }) {
  const list = sourcesOf(uuid, why.from, house, edit.switches, edit.autos, useAtlas())
  if (!list.length) return null
  return (
    <Section title="What can switch it">
      <div className="card">
        {list.map((s) =>
          s.key ? (
            <button className="row" key={s.id} disabled={edit.busy} onClick={() => edit.open(s.key!)}>
              <Icon name={s.icon} />
              <div>
                <b>{s.title}</b>
                <span className="m">{s.lines.join('. ')}</span>
              </div>
              <span className="pn2">
                <Icon name="pen" />
              </span>
            </button>
          ) : (
            <Row key={s.id} to={s.to} lead={<Icon name={s.icon} />} title={s.title} sub={s.lines.join('. ')} />
          ),
        )}
      </div>
    </Section>
  )
}

const effects = (why: Why): End[] => why.to.filter((e, i, all) => all.findIndex((x) => x.block.uuid === e.block.uuid) === i)

/** What a control switches. */
export function Effects({ why, house }: { why: Why; house: House }) {
  const atlas = useAtlas()
  const list = effects(why)
  if (!list.length) return null
  return (
    <Section title="What it switches">
      <div className="card">
        {list.map(({ block }) => {
          const c = house.controls.find((c) => c.uuid === block.uuid)
          // a meter only counts
          if (c && kindOf(c) === 'energy') return null
          return (
            <Row
              key={block.uuid}
              to={atlas?.pageOf(block.uuid)}
              lead={<Icon name={c ? kindOf(c) : block.device ? 'device' : 'other'} />}
              title={c?.name ?? (block.title || block.type)}
              sub={[block.device, block.room ?? block.page].filter((x) => x && x !== block.title).join(', ')}
            />
          )
        })}
      </div>
    </Section>
  )
}

/** A device that this needs does not answer. */
export function Unreachable({ why }: { why?: Why }) {
  const atlas = useAtlas()
  const { data } = useLoad<Device[]>('devices')
  const used = new Set((why ? effects(why) : []).map((e) => atlas?.deviceOf(e.block.uuid)?.uuid))
  const bad = data?.filter((d) => d.uuid && used.has(d.uuid) && (d.status === 'offline' || d.status === 'missing')) ?? []
  return bad.map((d) => (
    <p className="note" key={d.uuid}>
      <Link to={`/device/${d.uuid}`}>{d.name}</Link> is not reachable, so this may not work.
    </p>
  ))
}
