import { useEffect, useRef, useState, type CSSProperties } from 'react'
import { send, useLoad } from './api'
import { fresh, glow, isLit, toHsv, toRgb, warmth, words, type Circuit, type Level, type LightMoods, type Mood } from './level'
import { kelvin, type Control } from './model'
import { Tryout } from './tryout'
import { Icon, Section } from './ui'

/** A mood while it is edited. */
interface Open {
  /** Its place in the list; the end for a new one */
  at: number
  mood: Mood
  isNew: boolean
}

/** The moods of a light, to change. */
export function Moods({ light, online, draft, busy }: { light: Control; online: boolean; draft: number; busy: boolean }) {
  const uuid = light.uuid
  const { data, error } = useLoad<LightMoods>(`moods/${uuid}`, draft)
  const [open, setOpen] = useState<Open>()
  if (!data)
    return error ? (
      <Section title="Moods">
        <p className="m">{error}</p>
      </Section>
    ) : null
  const add = () =>
    setOpen({
      at: data.moods.length,
      isNew: true,
      mood: { name: '', fixed: false, levels: Object.fromEntries(data.circuits.map((c) => [c.n, fresh(c.kind)])) },
    })
  return (
    <Section title="Moods">
      <div className="moods">
        {data.moods.map((m, at) => (
          <button key={m.name} className="card mood" disabled={busy} onClick={() => setOpen({ at, mood: m, isNew: false })}>
            <Wash levels={Object.values(m.levels)} />
            <b>{m.name}</b>
            <span className="m">{summary(m, data.circuits)}</span>
          </button>
        ))}
        <button className="card mood add" disabled={busy} onClick={add}>
          <Icon name="plus" />
          <b>New mood</b>
        </button>
      </div>
      {open && <Editor key={open.at} uuid={uuid} lamps={light.subs.some((s) => s.uuid.startsWith(`${uuid}/AI`))} online={online} light={data} open={open} close={() => setOpen(undefined)} />}
    </Section>
  )
}

function summary(m: Mood, circuits: Circuit[]): string {
  const lit = circuits.filter((c) => isLit(m.levels[c.n]))
  if (!lit.length) return 'Everything off'
  if (circuits.length === 1) return words(m.levels[lit[0].n])
  return lit.length === circuits.length ? 'All lamps' : lit.map((c) => c.name).join(', ')
}

/** The light of a mood, spread over a card. */
function Wash({ levels }: { levels: Level[] }) {
  const lit = levels.map(glow).filter((g) => g.bright > 0)
  const spots = lit
    .slice(0, 4)
    .map((g, i, all) => {
      const x = all.length === 1 ? 80 : 15 + (70 * i) / (all.length - 1)
      return `radial-gradient(90% 120% at ${x}% -10%, color-mix(in srgb, ${g.color} ${Math.round(25 + 55 * g.bright)}%, transparent), transparent 70%)`
    })
    .join(', ')
  return <i className="wash" style={{ background: spots || 'none' }} />
}

function Editor({ uuid, lamps, online, light, open, close }: { uuid: string; lamps: boolean; online: boolean; light: LightMoods; open: Open; close: () => void }) {
  const ref = useRef<HTMLDialogElement>(null)
  const [name, setName] = useState(open.mood.name)
  const [levels, setLevels] = useState(open.mood.levels)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const tryout = useTryout(uuid, levels)
  useEffect(() => {
    if (ref.current?.open) return
    ref.current?.showModal()
    // the name would open the keyboard of a phone
    if (!open.isNew) ref.current?.focus()
  }, [open.isNew])

  const put = async (moods: { name: string; was: string | null; levels: Mood['levels'] }[]) => {
    setBusy(true)
    try {
      await send('PUT', `moods/${uuid}`, moods)
      close()
    } catch (e) {
      setError((e as Error).message)
      setBusy(false)
    }
  }
  const others = light.moods.map((m) => ({ name: m.name, was: m.name as string | null, levels: m.levels }))
  const done = () =>
    put(others.toSpliced(open.at, open.isNew ? 0 : 1, { name, was: open.isNew ? null : open.mood.name, levels }))
  const remove = () => put(others.toSpliced(open.at, 1))

  return (
    <dialog ref={ref} tabIndex={-1} onClose={close} aria-label={open.isNew ? 'New mood' : open.mood.name} onClick={(e) => e.target === ref.current && close()}>
      <form
        className="dlg"
        onSubmit={(e) => {
          e.preventDefault()
          done()
        }}
      >
        <Wash levels={Object.values(levels)} />
        <header>
          <span className="m">{open.isNew ? 'New mood' : 'Mood'}</span>
          <button type="button" className="ib" aria-label="Close" onClick={close}>
            <Icon name="close" />
          </button>
        </header>
        <label className="name">
          <span className="vh">Name</span>
          <input value={name} placeholder="Name of the mood" maxLength={60} onChange={(e) => setName(e.target.value)} />
        </label>
        {lamps && light.circuits.length > 0 && (
          <div className="try">
            <div className="lh">
              <b id="try">Try it on the lamps</b>
              <button
                type="button"
                role="switch"
                aria-checked={tryout.on}
                aria-labelledby="try"
                className={`sw ${tryout.on ? 'on' : ''}`}
                disabled={!online && !tryout.on}
                onClick={tryout.toggle}
              />
            </div>
            <p className="m s" role="status">
              {tryout.error || (online ? 'They follow what you set here, and go back when you close this.' : 'The Miniserver is not connected.')}
            </p>
          </div>
        )}
        <div className="card">
          {light.circuits.map((c) => (
            <Lamp key={c.n} circuit={c} level={levels[c.n] ?? { kind: 'off' }} set={(l) => setLevels((all) => ({ ...all, [c.n]: l }))} />
          ))}
          {!light.circuits.length && <p className="m none">This light has no lamps that can be set here.</p>}
        </div>
        {light.shared > 0 && (
          <p className="m s">
            {light.linked
              ? `${light.shared} more lights have these moods and change too.`
              : 'Other lights have the same moods. They stay as they are.'}
          </p>
        )}
        {error && (
          <p className="err" role="alert">
            {error}
          </p>
        )}
        <div className="acts">
          {!open.isNew && !open.mood.fixed && (
            <button type="button" className="btn" disabled={busy} onClick={remove}>
              Remove
            </button>
          )}
          <span className="sp" />
          <button type="button" className="btn" onClick={close}>
            Cancel
          </button>
          <button className="btn pri" disabled={busy || !name.trim()}>
            Done
          </button>
        </div>
      </form>
    </dialog>
  )
}

function useTryout(uuid: string, levels: Mood['levels']) {
  const run = useRef<Tryout>(undefined)
  const [on, setOn] = useState(false)
  const [error, setError] = useState('')
  const end = () => {
    run.current?.end()
    run.current = undefined
    setOn(false)
  }
  const toggle = () => {
    setError('')
    if (run.current) return end()
    run.current = new Tryout(uuid, (message) => {
      end()
      setError(message)
    })
    run.current.set(levels)
    setOn(true)
  }
  useEffect(() => run.current?.set(levels), [levels])
  useEffect(() => {
    addEventListener('pagehide', end)
    return () => {
      removeEventListener('pagehide', end)
      end()
    }
  }, [])
  return { on, error, toggle }
}

const WARM = `linear-gradient(90deg, ${[2000, 2700, 3500, 4700, 6500].map(kelvin).join(', ')})`
const RAINBOW = 'linear-gradient(90deg, #f00, #ff0, #0f0, #0ff, #00f, #f0f, #f00)'

function Slider(p: { label: string; value: number; min: number; max: number; step?: number; track?: string; text: string; set: (n: number) => void }) {
  return (
    <label className="slider">
      <span>
        {p.label}
        <output>{p.text}</output>
      </span>
      <input
        type="range"
        min={p.min}
        max={p.max}
        step={p.step ?? 1}
        value={p.value}
        aria-valuetext={p.text}
        style={p.track ? ({ '--trk': p.track } as CSSProperties) : undefined}
        onChange={(e) => p.set(Number(e.target.value))}
      />
    </label>
  )
}

function Lamp({ circuit, level, set }: { circuit: Circuit; level: Level; set: (l: Level) => void }) {
  // what it goes back to when switched on again
  const last = useRef<Level>(isLit(level) ? level : fresh(circuit.kind))
  const lit = isLit(level)
  const change = (l: Level) => {
    last.current = l
    set(l)
  }
  const g = glow(level)
  const id = `lamp${circuit.n}`
  return (
    <div className="ctl">
      <div className="lh">
        <span className={`orb ${lit ? 'on' : ''}`} style={{ '--c': g.color, opacity: lit ? 0.35 + 0.65 * g.bright : 1 } as CSSProperties} />
        <b id={id}>{circuit.name}</b>
        {level.kind === 'raw' ? (
          <span className="m s">Set in Loxone Config</span>
        ) : (
          <button
            type="button"
            role="switch"
            aria-checked={lit}
            aria-labelledby={id}
            className={`sw ${lit ? 'on' : ''}`}
            onClick={() => set(lit ? { kind: 'off' } : last.current)}
          />
        )}
      </div>
      {lit && (level.kind === 'dim' || (level.kind === 'on' && circuit.kind === 'dimmer')) && (
        <Brightness value={level.kind === 'dim' ? level.percent : 100} set={(percent) => change({ kind: 'dim', percent })} />
      )}
      {lit && circuit.kind === 'full' && (level.kind === 'white' || level.kind === 'color') && (
        <div className="seg" role="group" aria-label={`Light of ${circuit.name}`}>
          <button
            type="button"
            className={level.kind === 'white' ? 'on' : ''}
            aria-pressed={level.kind === 'white'}
            onClick={() => level.kind !== 'white' && change({ kind: 'white', percent: Math.max(1, Math.round(g.bright * 100)), kelvin: 2700 })}
          >
            White
          </button>
          <button
            type="button"
            className={level.kind === 'color' ? 'on' : ''}
            aria-pressed={level.kind === 'color'}
            onClick={() => level.kind !== 'color' && change({ kind: 'color', ...toRgb({ h: 30, s: 80, v: Math.max(1, Math.round(g.bright * 100)) }) })}
          >
            Color
          </button>
        </div>
      )}
      {lit && level.kind === 'white' && (
        <>
          <Brightness value={level.percent} set={(percent) => change({ ...level, percent })} />
          <Slider
            label="Warmth"
            min={2000}
            max={6500}
            step={50}
            value={level.kelvin}
            track={WARM}
            text={`${warmth(level.kelvin)}, ${level.kelvin} K`}
            set={(k) => change({ ...level, kelvin: k })}
          />
        </>
      )}
      {lit && level.kind === 'color' && <Color level={level} set={change} />}
    </div>
  )
}

const Brightness = ({ value, set }: { value: number; set: (n: number) => void }) => (
  <Slider label="Brightness" min={1} max={100} value={value} track="linear-gradient(90deg, #30363a, #fff)" text={`${value}%`} set={set} />
)

function Color({ level, set }: { level: Extract<Level, { kind: 'color' }>; set: (l: Level) => void }) {
  // A dark color has few steps, so the sliders remember where they are.
  const [hsv, setHsv] = useState(() => toHsv(level.r, level.g, level.b))
  const change = (part: Partial<typeof hsv>) => {
    const next = { ...hsv, ...part }
    setHsv(next)
    set({ kind: 'color', ...toRgb(next) })
  }
  const full = `hsl(${hsv.h} 100% 50%)`
  return (
    <>
      <Brightness value={hsv.v} set={(v) => change({ v })} />
      <Slider label="Color" min={0} max={359} value={hsv.h} track={RAINBOW} text="" set={(h) => change({ h, s: hsv.s || 100 })} />
      <Slider label="Strength" min={0} max={100} value={hsv.s} track={`linear-gradient(90deg, #fff, ${full})`} text={`${hsv.s}%`} set={(s) => change({ s })} />
    </>
  )
}

