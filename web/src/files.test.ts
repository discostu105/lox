import { expect, test } from 'vitest'
import { entryAt, fileAt, grep, linesAt, outline, sourcePath, tabName, treeRows, foldEnd, unpaired } from './files'

const none = new Set<string>()

test('a link to a file and its lines leads back to them', () => {
  for (const name of ['hall.loxl', 'rooms/hall.loxl', 'Küche / Bad #1?', '100%', 'a//b']) {
    const url = new URL(sourcePath(name, [3, 5]), 'http://x')
    expect(fileAt(url.pathname)).toBe(name)
    expect(linesAt(url.hash)).toEqual([3, 5])
  }
  expect(sourcePath('a', [7, 7])).toBe('/source/a#L7')
  expect(fileAt('/source')).toBe('')
  expect(fileAt('/source/%')).toBe('%')
  expect(linesAt('#L9-L4')).toEqual([4, 9])
  expect(linesAt('#nope')).toBe(undefined)
})

test('folders come first and fold', () => {
  const names = ['z.loxl', 'a.loxl', 'rooms/up/bed.loxl', 'rooms/hall10.loxl', 'rooms/hall2.loxl']
  const show = (closed = none, q = '') => treeRows(names, true, closed, q).map((r) => `${r.level}${r.open ?? ''} ${r.path}`)
  expect(show()).toEqual([
    '1true rooms',
    '2true rooms/up',
    '3 rooms/up/bed.loxl',
    '2 rooms/hall2.loxl',
    '2 rooms/hall10.loxl',
    '1 a.loxl',
    '1 z.loxl',
  ])
  expect(show(new Set(['rooms']))).toEqual(['1false rooms', '1 a.loxl', '1 z.loxl'])
  expect(show(new Set(['rooms']), 'ROOMS bed')).toEqual(['1true rooms', '2true rooms/up', '3 rooms/up/bed.loxl'])
  expect(treeRows(names, true, none)[3]).toMatchObject({ at: 2, of: 3 })
})

test('a slash in the title of a page is no folder', () => {
  expect(treeRows(['Hall / Stairs'], false, none)).toEqual([{ path: 'Hall / Stairs', name: 'Hall / Stairs', level: 1, at: 1, of: 1 }])
})

test('tabs with the same name show their folder', () => {
  const tabs = ['up/hall.loxl', 'down/hall.loxl', 'up/bath.loxl']
  expect(tabs.map((t) => tabName(t, tabs))).toEqual(['up/hall.loxl', 'down/hall.loxl', 'bath.loxl'])
})

const TEXT = `page "Hall"

moods evening # "two" (
	"Bright": all on
	"Movie": AQ1 10% # dark
end

template Shade(blind: AutoJalousie, limit: number = 28) -> (Q: hot.Q)
	hot = Greater(
		In1: limit,
	)
	blind.Up <- hot.Q
end

extern lamp = LightController2(title: "Lamp (big)")
south = Shade("South",
	blind: b1)
dark = sun < 5 and
	not day
lamp.moods = evening
hall == 3

test "it is (dark)"
	dark = on
	expect dark == on
end
`

test('the outline', () => {
  expect(outline(TEXT).map((e) => `${e.inner ? '- ' : ''}${e.name}|${e.what}|${e.lines.join('-')}`)).toEqual([
    'evening|moods|3-6',
    '- Bright||4-4',
    '- Movie||5-5',
    'Shade|template|8-13',
    '- hot|Greater|9-11',
    'lamp|LightController2|15-15',
    'south|Shade|16-17',
    'dark|signal|18-18',
    'it is (dark)|test|23-26',
  ])
  expect(outline('')).toEqual([])
  // while it is typed
  expect(outline('moods a\n\t"B": all on')[0].lines).toEqual([1, 2])
  expect(entryAt(outline(TEXT), 10)?.name).toBe('hot')
  expect(entryAt(outline(TEXT), 12)?.name).toBe('Shade')
  expect(entryAt(outline(TEXT), 1)).toBe(undefined)
})

test('search finds text as it is written, in any case', () => {
  const files = [
    { name: 'a', text: 'one\n\tKüche.Q (x)\nküche.q' },
    { name: 'b', text: 'kücheXq' },
  ]
  expect(grep(files, 'KÜCHE.q')).toEqual({
    found: [
      {
        file: 'a',
        hits: [
          { line: 2, parts: ['', 'Küche.Q', ' (x)'] },
          { line: 3, parts: ['', 'küche.q', ''] },
        ],
      },
    ],
    more: false,
  })
  expect(grep(files, '(x').found[0].hits).toHaveLength(1)
  expect(grep(files, ' ')).toEqual({ found: [], more: false })
  expect(grep(files, 'q', 1)).toMatchObject({ found: [{ file: 'a' }], more: true })
})

test('finds the brackets of C that have no partner', () => {
  expect(unpaired('int f() { return a[1]; }')).toEqual([])
  expect(unpaired('f("}", \'{\'); // {\n/* ( */')).toEqual([])
  expect(unpaired('if (a) {\n  f(;\n}')).toEqual([7, 12, 15])
  expect(unpaired('}')).toEqual([0])
})

test('folds a block and a set', () => {
  const lines = 'a = And(\n\t"x (",\n)\nmoods m\n\t"x": all on\nend\nb = Not()\nc = Or('.split('\n')
  const end = (n: number) => foldEnd((i) => lines[i - 1], n, lines.length)
  expect([1, 2, 4, 7, 8].map(end)).toEqual([3, undefined, 6, undefined, undefined])
})
