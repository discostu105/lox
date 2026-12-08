import { expect, test } from 'vitest'
import { clash, faults, inner, nets, pathOf, plan, straight, thumbnail, type LogicPage, type PageBlock } from './plan'

const block = (title: string, x: number, y: number, more: Partial<PageBlock> = {}): PageBlock => ({
  uuid: title,
  type: 'Not',
  title,
  kind: 'small',
  color: '#8dff70',
  x,
  y,
  w: 1344,
  ports: [
    { key: 'I', right: false, row: 0 },
    { key: 'Q', right: true, row: 0 },
  ],
  ...more,
})
const tag = (title: string, x: number, y: number) =>
  block(title, x, y, { kind: 'tag', type: 'InputRef', w: 2112, ports: [{ key: 'AI', right: false, row: 0 }, { key: 'AQ', right: true, row: 0 }] })
const page = (blocks: PageBlock[], wires: [number, number, number, number][], far: LogicPage['far'] = []): LogicPage => ({
  uuid: 'p',
  title: 'P',
  blocks,
  wires: wires.map(([a, b, c, d]) => ({ from: [a, b], to: [c, d], source: 's', new: false })),
  far,
})
const other = (title: string) => ({ uuid: title, title, type: 'Or' })

test('a straight wire stays straight', () => {
  const p = plan(page([block('a', 0, 0), block('b', 4800, 0)], [[0, 1, 1, 0]]))
  expect(p.lines[0].points).toHaveLength(2)
  expect(faults(p)).toEqual([])
})

test('blocks on top of each other move apart', () => {
  const p = plan(page([block('a', 0, 0), block('b', 200, 100), block('c', 100, 200), tag('t', 0, 0)], []))
  expect(faults(p)).toEqual([])
  p.nodes.forEach((a, i) => p.nodes.slice(i + 1).forEach((b) => expect(clash(a, b)).toBe(false)))
})

test('wires run around blocks', () => {
  const p = plan(page([block('a', 0, 0), block('wall', 3000, -100), block('b', 6000, 0)], [[0, 1, 2, 0]]))
  expect(p.lines[0].points.length).toBeGreaterThan(3)
  expect(faults(p)).toEqual([])
})

test('a wire can go back', () => {
  const p = plan(page([block('a', 0, 0), block('b', 4800, 0)], [[0, 1, 1, 0], [1, 1, 0, 0]]))
  expect(faults(p)).toEqual([])
})

test('a tag goes in front of its connector', () => {
  const p = plan(page([block('a', 3000, 0), tag('t', 2500, 0)], [[1, 1, 0, 0]]))
  const [a, t] = p.nodes
  expect(t.x + t.w).toBeLessThan(a.x)
  expect(faults(p)).toEqual([])
})

test('blocks of other pages get a sign, many of them only one', () => {
  const far = (n: number) => Array.from({ length: n }, (_, i) => ({ at: [0, 1] as [number, number], block: other(`x${i}`), source: 's', new: false }))
  const signs = (n: number) => plan(page([block('a', 0, 0)], [], far(n))).nodes.filter((x) => x.far)
  expect(signs(2)).toHaveLength(2)
  expect(signs(9).map((s) => s.far!.length)).toEqual([9])
})

test('wires from one connector are a net', () => {
  const w = (a: number, b: number) => ({ from: [a, 0] as [number, number], to: [b, 0] as [number, number] })
  const [a, b, c, d] = nets([w(0, 5), w(0, 6), w(1, 7), w(2, 7)])
  expect(a).toBe(b)
  expect(c).toBe(d)
  expect(a).not.toBe(c)
  // what goes elsewhere, too, is not joined
  const [e, , g] = nets([w(0, 5), w(0, 6), w(1, 5)])
  expect(e).not.toBe(g)
})

test('a full page has no faults', () => {
  // random, but always the same
  let seed = 7
  const any = (n: number) => (seed = (seed * 16807) % 2147483647) % n
  for (let round = 0; round < 3; round++) {
    const blocks = Array.from({ length: 40 }, (_, i) => (i % 3 ? block(`b${i}`, any(24000), any(16000)) : tag(`t${i}`, any(24000), any(16000))))
    const wires = Array.from({ length: 35 }, (): [number, number, number, number] => [any(40), 1, any(40), 0]).filter((w) => w[0] !== w[2])
    const far = Array.from({ length: 6 }, (_, i) => ({ at: [any(40), any(2)] as [number, number], block: other(`x${i}`), source: 's', new: false }))
    const p = plan(page(blocks, wires, far))
    const through = faults(p).filter((f) => !f.includes('pieces'))
    expect(through).toEqual([])
    expect(p.squeezed).toBeLessThan(8)
  }
}, 30000)

test('an empty page', () => {
  expect(plan(page([], [])).nodes).toEqual([])
})

test('a thumbnail has no overlaps', () => {
  const b = (uuid: string) => ({ uuid, title: uuid, color: '#fff', tag: false, at: [0, 0, 2688, 900] as [number, number, number, number] })
  const t = thumbnail({ uuid: 'p', title: 'P', changes: 0, blocks: [b('a'), b('b')] })
  expect(t[0].y + t[0].h <= t[1].y || t[1].y + t[1].h <= t[0].y || t[0].x + t[0].w <= t[1].x || t[1].x + t[1].w <= t[0].x).toBe(true)
})

test('lines', () => {
  expect(straight([[0, 0], [1, 0], [2, 0], [2, 1]])).toEqual([[0, 0], [2, 0], [2, 1]])
  expect(pathOf([[0, 0], [1, 0]], 10)).toBe('M0 0L10 0')
  expect(inner([[0, 0], [10, 0]])).toEqual([[8, 0], [2, 0]])
  expect(inner([[0, 0], [3, 0]])).toEqual([])
})
