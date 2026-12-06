import { expect, test } from 'vitest'
import { full, inUse, lines, pick, type Key, type Target } from './keys'

const key = (k: Partial<Key>): Key => ({ uuid: 'k', name: 'Key 1', acts: [], logic: [], ...k })
const act = { target: 't', name: 'Table', room: 'Kitchen', action: 'NextMood', does: 'next mood', also: [['Double click', 'off']] as [string, string][], editable: true }

test('a key says what it does', () => {
  expect(lines(key({}))).toEqual(['Nothing'])
  expect(lines(key({ acts: [act] }), 'Kitchen')).toEqual(['Table: next mood; double click: off'])
  expect(lines(key({ acts: [act], logic: [{ uuid: 'x', name: 'Or' }] }), 'Hall')).toEqual(['Table, Kitchen: next mood; double click: off', 'Also goes through logic'])
  expect(inUse({ id: '', name: '', room: null, keys: [key({})] })).toBe(false)
})

test('a room is not said twice', () => {
  expect(full({ name: 'Kitchen table', room: 'Kitchen' })).toBe('Kitchen table')
})

test('the targets of the room come first', () => {
  const t = (name: string, room: string): Target => ({ uuid: name, name, room, kind: 'light', actions: [] })
  const all = [t('Attic light', 'Attic'), t('Table light', 'Kitchen'), t('Blind', 'Kitchen')]
  expect(pick(all, 'light', 'Kitchen').map((x) => x.name)).toEqual(['Table light', 'Attic light'])
  expect(pick(all, 'kitchen blind', null).map((x) => x.name)).toEqual(['Blind'])
})
