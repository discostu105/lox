import { expect, test } from 'vitest'
import { blocks, spans } from './markdown'

test('bold, italics and code', () => {
  expect(spans('The **hall** is *warm*, `x_y_z` and hall_light_2')).toEqual([
    { kind: 'text', text: 'The ' },
    { kind: 'bold', text: 'hall' },
    { kind: 'text', text: ' is ' },
    { kind: 'italic', text: 'warm' },
    { kind: 'text', text: ', ' },
    { kind: 'code', text: 'x_y_z' },
    { kind: 'text', text: ' and hall_light_2' },
  ])
  // half of it while it comes in
  expect(spans('The **ha')).toEqual([{ kind: 'text', text: 'The **ha' }])
})

test('links and HTML are only text', () => {
  expect(spans('[here](javascript:alert(1)')[0].text).not.toContain('<')
  expect(spans('[here](https://example.com)')).toEqual([{ kind: 'text', text: 'here' }])
  expect(blocks('<img src=x onerror=alert(1)>')).toEqual([
    { kind: 'p', lines: [[{ kind: 'text', text: '<img src=x onerror=alert(1)>' }]] },
  ])
})

test('paragraphs, lists and code', () => {
  const md = '# Moods\nOne\ntwo\n\n- a\n  more\n- b\n\n1. x\n\n2. y\n```\n**raw**\n```\nend'
  expect(blocks(md).map((b) => [b.kind, b.lines.length])).toEqual([
    ['b', 1],
    ['p', 1],
    ['ul', 2],
    ['ol', 2],
    ['pre', 1],
    ['p', 1],
  ])
  expect(blocks('```\nopen')[0].lines[0][0].text).toBe('open')
})
