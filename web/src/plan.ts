// Draws a page of Loxone Config: the blocks stay about where Config has them,
// but never on top of each other, and the wires run around them.
// Everything is on a grid: a row of connectors is two cells high.

import type { Block as Ref } from './model'

// ── As the server sends it ───────────────────────────────────────────────────

export type Status = 'new' | 'changed' | 'gone'
/** Block and connector, as an index */
export type End = [number, number]

export interface PageBlock {
  uuid: string
  type: string
  title: string
  kind: 'tag' | 'small' | 'large' | 'note'
  color: string
  x: number
  y: number
  w: number
  /** What a reference stands for */
  real?: Ref
  status?: Status
  ports: { key: string; right: boolean; row: number }[]
}

export interface LogicPage {
  uuid: string
  title: string
  blocks: PageBlock[]
  wires: { from: End; to: End; source: string; new: boolean }[]
  /** Wires to other pages */
  far: { at: End; block: Ref; source: string; new: boolean }[]
}

export interface PageSummary {
  uuid: string
  title: string
  changes: number
  blocks: { uuid: string; real?: string; title: string; color: string; tag: boolean; at: [number, number, number, number] }[]
}

// ── As it is drawn ───────────────────────────────────────────────────────────

export interface Rect {
  x: number
  y: number
  w: number
  h: number
}

export interface Pin {
  key: string
  right: boolean
  /** From the top of its block */
  y: number
  wired: boolean
}

export interface Node extends Rect {
  /** Empty for a sign to other pages */
  block?: PageBlock
  /** The blocks of other pages that a sign stands for */
  far?: Ref[]
  kind: PageBlock['kind'] | 'far'
  pins: Pin[]
}

export type Point = [number, number]

export interface Line {
  from: number
  to: number
  source: string
  new: boolean
  points: Point[]
  /** Lines with the same number are one net */
  net: number
  /** Where it leaves another line of its net */
  joint?: Point
}

export interface Plan extends Rect {
  nodes: Node[]
  lines: Line[]
  /** Pieces of lines that had to run on top of another: 0, unless something is very wrong */
  squeezed: number
}

/** Units of Loxone Config in a cell */
const UNIT = 96
/** Config is tight; wires need more room. */
const STRETCH = 1.3
const HEAD = { tag: 0, note: 0, far: 0, small: 3, large: 5 }
const FAR_W = 20
/** Room for wires beside a block, and above it */
const BESIDE = 5
const ABOVE = 3

const right = (r: Rect) => r.x + r.w
const bottom = (r: Rect) => r.y + r.h

const flat = (n: Node) => n.kind === 'tag' || n.kind === 'far'

/** Whether two nodes are too close. */
export function clash(a: Node, b: Node, spare = true): boolean {
  const mx = spare ? BESIDE : 0
  // tags stack like in Config
  const my = !spare || (flat(a) && flat(b)) ? 0 : ABOVE
  return a.x < right(b) + mx && b.x < right(a) + mx && a.y < bottom(b) + my && b.y < bottom(a) + my
}

// ── Where the blocks go ──────────────────────────────────────────────────────

function node(b: PageBlock, wired: Set<number>): Node {
  const head = HEAD[b.kind]
  const pins = b.ports.map((p, i) => ({ key: p.key, right: p.right, y: head + 2 * p.row + 1, wired: wired.has(i) }))
  const rows = Math.max(0, ...b.ports.map((p) => p.row + 1))
  const tag = b.kind === 'tag'
  return {
    block: b,
    kind: b.kind,
    x: Math.round((b.x * STRETCH) / UNIT),
    y: Math.round(b.y / UNIT),
    w: tag ? 22 : b.kind === 'note' ? 18 : b.kind === 'small' ? 18 : 28,
    h: tag ? 2 : b.kind === 'note' ? 4 : head + (rows ? 2 * rows + 1 : 0),
    pins,
  }
}

/** Moves away from a spot, the shortest first; up and down costs less. */
const MOVES: Point[] = (() => {
  const all: Point[] = []
  for (let x = -90; x <= 90; x++) for (let y = -160; y <= 160; y++) all.push([x, y])
  const cost = ([x, y]: Point) => Math.abs(x) * 1.7 + Math.abs(y) + (x < 0 ? 0.2 : 0) + (y < 0 ? 0.1 : 0)
  return all.sort((a, b) => cost(a) - cost(b))
})()

/** Put a node where nothing is. `side` keeps it left (-1) or right (1) of `edge`. */
function settle(n: Node, placed: Node[], side = 0, edge = 0) {
  const { x, y } = n
  for (const [dx, dy] of MOVES) {
    n.x = x + dx
    n.y = y + dy
    if (side < 0 && right(n) > edge) continue
    if (side > 0 && n.x < edge) continue
    if (!placed.some((p) => clash(n, p))) {
      placed.push(n)
      return
    }
  }
  // below everything
  n.x = x
  n.y = Math.max(...placed.map(bottom)) + ABOVE
  placed.push(n)
}

/** More blocks of other pages than this at one connector are one sign. */
const SIGNS = 2

interface Draft {
  nodes: Node[]
  wires: { from: End; to: End; source: string; new: boolean }[]
}

function arrange(p: LogicPage): Draft {
  const wired = p.blocks.map(() => new Set<number>())
  for (const w of p.wires) for (const [b, i] of [w.from, w.to]) wired[b].add(i)
  for (const f of p.far) wired[f.at[0]].add(f.at[1])
  const nodes = p.blocks.map((b, i) => node(b, wired[i]))
  const wires: Draft['wires'] = p.wires.map((w) => ({ ...w }))
  const placed: Node[] = []
  const order = nodes.map((_, i) => i).sort((a, b) => nodes[a].y - nodes[b].y || nodes[a].x - nodes[b].x)
  // what the draft removed goes where there is room in the end
  const gone = (i: number) => nodes[i].block?.status === 'gone'

  const shift = new Map<number, Point>()
  for (const i of order.filter((i) => !flat(nodes[i]) && !gone(i))) {
    const { x, y } = nodes[i]
    settle(nodes[i], placed)
    shift.set(i, [nodes[i].x - x, nodes[i].y - y])
  }
  for (const i of order.filter((i) => flat(nodes[i]) && !gone(i))) {
    const n = nodes[i]
    // a tag goes along with its block, straight in front of the connector
    let side = 0
    let edge = 0
    for (const w of p.wires) {
      const [own, other] = w.from[0] === i ? [w.from, w.to] : w.to[0] === i ? [w.to, w.from] : []
      if (!own || !other || flat(nodes[other[0]])) continue
      const [b, pin] = other
      const at = shift.get(b) ?? [0, 0]
      const port = nodes[b].pins[pin]
      n.x += at[0]
      n.y += at[1]
      const line = nodes[b].y + port.y - 1
      if (Math.abs(line - n.y) === 1) n.y = line
      // `Memory` can be between two blocks
      const ends = p.wires.filter((w) => w.from[0] === i || w.to[0] === i).map((w) => (w.from[0] === i ? w.to[0] : w.from[0]))
      if (new Set(ends).size > 1 && p.blocks[i].type === 'Memory') break
      if (port.right) [side, edge] = [1, right(nodes[b]) + BESIDE + 3]
      else [side, edge] = [-1, nodes[b].x - BESIDE - 3]
      if (ends.some((e) => e !== b && !(port.right ? right(nodes[e]) < n.x : nodes[e].x > right(n)))) side = 0
      break
    }
    settle(n, placed, side, edge)
  }

  const at = new Map<string, LogicPage['far']>()
  for (const f of p.far) {
    const key = f.at.join()
    at.set(key, [...(at.get(key) ?? []), f])
  }
  for (const all of at.values()) {
    const groups = all.length > SIGNS ? [all] : all.map((f) => [f])
    for (const g of groups) {
      const [b, pin] = g[0].at
      const port = nodes[b].pins[pin]
      const out = port.right
      const edge = out ? right(nodes[b]) + BESIDE : nodes[b].x - BESIDE
      const n: Node = {
        kind: 'far',
        far: g.map((f) => f.block),
        x: out ? edge + 2 : edge - 2 - FAR_W,
        y: nodes[b].y + port.y - 1,
        w: FAR_W,
        h: 2,
        pins: [{ key: '', right: !out, y: 1, wired: true }],
      }
      settle(n, placed, out ? 1 : -1, edge)
      const own: End = [nodes.length, 0]
      nodes.push(n)
      const [from, to]: [End, End] = out ? [[b, pin], own] : [own, [b, pin]]
      wires.push({ from, to, source: g[0].source, new: g.some((f) => f.new) })
    }
  }
  for (const i of order.filter(gone)) settle(nodes[i], placed)
  return { nodes, wires }
}

/** The blocks of a page for a small picture, in cells. */
export function thumbnail(page: PageSummary): (Rect & { color: string; tag: boolean; uuid: string })[] {
  const nodes = page.blocks.map((b) => ({
    ...b,
    kind: b.tag ? ('tag' as const) : ('large' as const),
    pins: [],
    x: Math.round((b.at[0] * STRETCH) / UNIT),
    y: Math.round(b.at[1] / UNIT),
    w: Math.ceil(b.at[2] / UNIT),
    h: Math.ceil(b.at[3] / UNIT),
  }))
  const placed: Node[] = []
  for (const tag of [false, true]) for (const n of nodes) if (n.tag === tag) settle(n, placed)
  return nodes
}

// ── Where the wires go ───────────────────────────────────────────────────────

const DX = [1, 0, -1, 0]
const DY = [0, 1, 0, -1]
const TURN = 5
const CROSS = 7
/** In front of a connector of another wire */
const FRONT = 25
/** On top of another wire, if nothing else is left */
const SQUEEZE = 400

/** A queue, the smallest first. */
class Heap {
  private keys: number[] = []
  private vals: number[] = []
  get size() {
    return this.keys.length
  }
  push(key: number, val: number) {
    const { keys, vals } = this
    let i = keys.length
    while (i > 0) {
      const p = (i - 1) >> 1
      if (keys[p] <= key) break
      keys[i] = keys[p]
      vals[i] = vals[p]
      i = p
    }
    keys[i] = key
    vals[i] = val
  }
  pop(): number {
    const { keys, vals } = this
    const top = vals[0]
    const key = keys.pop()!
    const val = vals.pop()!
    const n = keys.length
    if (n) {
      let i = 0
      for (;;) {
        let c = 2 * i + 1
        if (c >= n) break
        if (c + 1 < n && keys[c + 1] < keys[c]) c++
        if (keys[c] >= key) break
        keys[i] = keys[c]
        vals[i] = vals[c]
        i = c
      }
      keys[i] = key
      vals[i] = val
    }
    return top
  }
}

/** Wires that belong together: from the same connector, or only to the same one. */
export function nets(wires: { from: End; to: End }[]): number[] {
  const net = wires.map((_, i) => i)
  const find = (i: number): number => (net[i] === i ? i : find(net[i]))
  const from = new Map<string, number[]>()
  const to = new Map<string, number[]>()
  wires.forEach((w, i) => {
    from.set(w.from.join(), [...(from.get(w.from.join()) ?? []), i])
    to.set(w.to.join(), [...(to.get(w.to.join()) ?? []), i])
  })
  const join = (all: number[]) => all.forEach((i) => (net[find(i)] = find(all[0])))
  from.forEach(join)
  to.forEach((all) => join(all.filter((i) => from.get(wires[i].from.join())!.length === 1)))
  return net.map((_, i) => find(i))
}

function route({ nodes, wires }: Draft): Pick<Plan, 'lines' | 'squeezed'> {
  if (!wires.length) return { lines: [], squeezed: 0 }
  const pad = 14
  const x0 = Math.min(...nodes.map((n) => n.x)) - pad
  const y0 = Math.min(...nodes.map((n) => n.y)) - pad
  const W = Math.max(...nodes.map(right)) + pad - x0 + 1
  const H = Math.max(...nodes.map(bottom)) + pad - y0 + 1
  const id = (x: number, y: number) => (y - y0) * W + (x - x0)
  const point = (i: number): Point => [(i % W) + x0, Math.floor(i / W) + y0]

  const solid = new Uint8Array(W * H)
  for (const n of nodes) for (let y = n.y; y <= bottom(n); y++) solid.fill(1, id(n.x, y), id(right(n), y) + 1)

  const groups = nets(wires)
  const out = ([n, p]: End) => (nodes[n].pins[p].right ? 1 : -1)
  // in front of the connector, where its wire starts
  const front = (e: End) => {
    const n = nodes[e[0]]
    return id(n.pins[e[1]].right ? right(n) + 1 : n.x - 1, n.y + n.pins[e[1]].y)
  }
  const dock = (e: End): Point => {
    const n = nodes[e[0]]
    return [n.pins[e[1]].right ? right(n) : n.x, n.y + n.pins[e[1]].y]
  }
  // who may be in front of a connector: several nets can end there
  const reserved = new Map<number, Set<number>>()
  wires.forEach((w, i) => {
    for (const e of [w.from, w.to])
      for (const k of [0, 1]) {
        const at = front(e) + k * out(e)
        reserved.set(at, (reserved.get(at) ?? new Set()).add(groups[i]))
      }
  })

  // Which nets run along a point, and how: 1 across, 2 up and down
  const used: (Map<number, number> | undefined)[] = new Array(W * H)
  const cost = new Float64Array(W * H * 4)
  const came = new Int32Array(W * H * 4)
  let squeezed = 0

  /** From any of the starts (with their direction, or -1) to any of the goals. */
  const search = (net: number, starts: [number, number][], goals: Map<number, number>): number[] | null => {
    cost.fill(Infinity)
    const heap = new Heap()
    const targets = [...goals.keys()].slice(0, 40).map(point)
    const guess = (i: number) => {
      const [x, y] = point(i)
      let best = Infinity
      for (const [a, b] of targets) best = Math.min(best, Math.abs(a - x) + Math.abs(b - y))
      return best * 0.999
    }
    for (const [i, d] of starts)
      for (const dir of d < 0 ? [0, 1, 2, 3] : [d]) {
        cost[i * 4 + dir] = 0
        came[i * 4 + dir] = -1
        heap.push(guess(i), i * 4 + dir)
      }
    const closed = new Uint8Array(W * H * 4)
    while (heap.size) {
      const s = heap.pop()
      if (closed[s]) continue
      closed[s] = 1
      const i = s >> 2
      const d = s & 3
      const goal = goals.get(i)
      if (goal !== undefined && (goal < 0 || goal === d)) {
        const path = []
        for (let t = s; t >= 0; t = came[t]) path.push(t >> 2)
        return path.reverse()
      }
      const others = [...(used[i] ?? [])].some(([n]) => n !== net)
      for (let e = 0; e < 4; e++) {
        if (e === (d + 2) % 4) continue
        const x = (i % W) + DX[e]
        const y = Math.floor(i / W) + DY[e]
        if (x < 0 || y < 0 || x >= W || y >= H) continue
        const j = y * W + x
        if (solid[j]) continue
        let c = 1 + (e === d ? 0 : TURN)
        // a bend on another wire looks like a joint
        if (others && e !== d) c += SQUEEZE
        const way = e % 2 ? 2 : 1
        let crossings = 0
        for (const [n, how] of used[j] ?? []) if (n !== net) (how & way) || how === 3 ? (c += SQUEEZE) : crossings++
        c += crossings > 1 ? SQUEEZE : crossings * CROSS
        const r = reserved.get(j)
        if (r && !r.has(net)) c += FRONT
        const t = j * 4 + e
        if (cost[s] + c < cost[t]) {
          cost[t] = cost[s] + c
          came[t] = s
          heap.push(cost[t] + guess(j), t)
        }
      }
    }
    return null
  }

  const lines: Line[] = new Array(wires.length)
  // the points of each net, and the connectors it reaches
  const trees = new Map<number, { points: Set<number>; ends: Set<string> }>()
  const length = (w: { from: End; to: End }) => {
    const [a, b] = [dock(w.from), dock(w.to)]
    return Math.abs(a[0] - b[0]) + Math.abs(a[1] - b[1])
  }
  const order = wires.map((_, i) => i).sort((a, b) => length(wires[a]) - length(wires[b]))
  for (const i of order) {
    const w = wires[i]
    const net = groups[i]
    const tree = trees.get(net) ?? { points: new Set<number>(), ends: new Set<string>() }
    trees.set(net, tree)
    const leave: [number, number][] = [[front(w.from), out(w.from) > 0 ? 0 : 2]]
    const enter = new Map([[front(w.to), out(w.to) > 0 ? 2 : 0]])
    const hasFrom = tree.ends.has(w.from.join())
    const hasTo = tree.ends.has(w.to.join())
    const free = [...tree.points].filter((p) => used[p]!.size === 1)
    const path =
      hasFrom && !hasTo
        ? search(net, [...free.map((p): [number, number] => [p, -1]), ...leave], enter)
        : hasTo && !hasFrom
          ? search(net, leave, new Map([...free.map((p): [number, number] => [p, -1]), ...enter]))
          : search(net, leave, enter)
    // walled in: straight, rather than not at all
    const steps = path ?? [front(w.from), front(w.to)]
    if (!path) squeezed += 100
    const points = steps.map(point)
    let joint: Point | undefined
    if (hasFrom && !hasTo) {
      if (tree.points.has(steps[0]) && steps[0] !== front(w.from)) joint = points[0]
      else points.unshift(dock(w.from))
      points.push(dock(w.to))
    } else if (hasTo && !hasFrom) {
      if (tree.points.has(steps[steps.length - 1]) && steps[steps.length - 1] !== front(w.to)) joint = points[points.length - 1]
      else points.push(dock(w.to))
      points.unshift(dock(w.from))
    } else {
      points.unshift(dock(w.from))
      points.push(dock(w.to))
    }
    if (path)
      steps.forEach((s, k) => {
        const mark = used[s] ?? (used[s] = new Map())
        // the connectors at the ends are left and right of it
        for (const [a, b] of [
          [steps[k - 1], s],
          [s, steps[k + 1]],
        ]) {
          if (a === undefined || b === undefined) {
            if (!mark.has(net)) mark.set(net, 1)
            continue
          }
          mark.set(net, (mark.get(net) ?? 0) | (Math.abs(a - b) === 1 ? 1 : 2))
        }
        // two wires may only meet where both end
        const here = [...mark]
        const meeting = (reserved.get(s)?.size ?? 0) > 1
        if (here.length > 1 && !meeting && !(here.length === 2 && here[0][1] + here[1][1] === 3 && here[0][1] !== 3 && here[1][1] !== 3)) squeezed++
        tree.points.add(s)
      })
    tree.ends.add(w.from.join()).add(w.to.join())
    const corners = straight(points)
    const [a, b] = corners.slice(-2)
    // it joins another net right at the connector
    if (reserved.get(front(w.to))!.size > 1 && corners.length > 2 && Math.abs(a[0] - b[0]) <= 2) joint ??= a
    lines[i] = { from: w.from[0], to: w.to[0], source: w.source, new: w.new, points: corners, net, joint }
  }
  return { lines, squeezed }
}

/** Only the ends and corners. */
export function straight(points: Point[]): Point[] {
  return points.filter((p, i) => {
    const [a, b] = [points[i - 1], points[i + 1]]
    return !a || !b || !((a[0] === p[0] && p[0] === b[0]) || (a[1] === p[1] && p[1] === b[1]))
  })
}

/** An SVG path with round corners. */
export function pathOf(points: Point[], scale: number, r = 5): string {
  const p = points.map(([x, y]): Point => [x * scale, y * scale])
  let d = `M${p[0][0]} ${p[0][1]}`
  for (let i = 1; i < p.length - 1; i++) {
    const towards = ([x, y]: Point): Point => {
      const [dx, dy] = [x - p[i][0], y - p[i][1]]
      const l = Math.hypot(dx, dy) || 1
      const k = Math.min(r, l / 2) / l
      return [p[i][0] + dx * k, p[i][1] + dy * k]
    }
    const [a, b] = [towards(p[i - 1]), towards(p[i + 1])]
    d += `L${a[0]} ${a[1]}Q${p[i][0]} ${p[i][1]} ${b[0]} ${b[1]}`
  }
  const end = p[p.length - 1]
  return `${d}L${end[0]} ${end[1]}`
}

/** Without the pieces at both ends, where wires may meet. */
export function inner(points: Point[]): Point[] {
  const cut = ([a, b, ...rest]: Point[]): Point[] => {
    const l = Math.abs(a[0] - b[0]) + Math.abs(a[1] - b[1])
    if (l <= 2) return rest.length ? cut([b, ...rest]) : []
    return [[a[0] + (2 * (b[0] - a[0])) / l, a[1] + (2 * (b[1] - a[1])) / l], b, ...rest]
  }
  const start = cut(points)
  return start.length > 1 ? cut(start.reverse()) : []
}

export function plan(page: LogicPage): Plan {
  const draft = arrange(page)
  const routed = route(draft)
  const xs = [...draft.nodes.flatMap((n) => [n.x, right(n)]), ...routed.lines.flatMap((l) => l.points.map((p) => p[0]))]
  const ys = [...draft.nodes.flatMap((n) => [n.y, bottom(n)]), ...routed.lines.flatMap((l) => l.points.map((p) => p[1]))]
  if (!xs.length) return { nodes: [], ...routed, x: 0, y: 0, w: 1, h: 1 }
  const [x, y] = [Math.min(...xs), Math.min(...ys)]
  return { nodes: draft.nodes, ...routed, x, y, w: Math.max(...xs) - x, h: Math.max(...ys) - y }
}

/** The ways a plan could be hard to read: none, if all is well. */
export function faults(p: Plan): string[] {
  const out: string[] = []
  const name = (n: Node) => n.block?.title ?? `to ${n.far?.[0]?.title}`
  p.nodes.forEach((a, i) => p.nodes.slice(i + 1).forEach((b) => clash(a, b, false) && out.push(`${name(a)} is on ${name(b)}`)))
  for (const l of p.lines)
    l.points.slice(1).forEach((b, i) => {
      const a = l.points[i]
      const seg = { x: Math.min(a[0], b[0]), y: Math.min(a[1], b[1]), w: Math.abs(a[0] - b[0]), h: Math.abs(a[1] - b[1]) }
      for (const n of p.nodes)
        if (seg.x < right(n) && n.x < right(seg) + (seg.w ? 0 : 0.5) && seg.y < bottom(n) && n.y < bottom(seg) + (seg.h ? 0 : 0.5) && (seg.w || seg.x > n.x) && (seg.h || seg.y > n.y))
          out.push(`a wire runs through ${name(n)}`)
    })
  if (p.squeezed) out.push(`${p.squeezed} pieces of wires are on others`)
  return out
}
