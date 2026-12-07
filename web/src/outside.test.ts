import { expect, test } from 'vitest'
import { open, type Outside } from './outside'

const nothing: Outside = {
  checked: 1,
  blocked: [],
  brought: [],
  files: [],
  app: [],
  changes: [],
  conflicts: [],
  careful: false,
  warning: null,
  error: null,
  kept: [],
  project: true,
}

test('only what needs a person stops a save', () => {
  expect(open(undefined)).toBe(false)
  expect(open({ ...nothing, brought: ['A commit'], warning: 'offline', kept: ['Light'] })).toBe(false)
  expect(open({ ...nothing, app: [{ title: 'Light', lines: ['~ Changed'], can_take: false }] })).toBe(true)
  expect(open({ ...nothing, conflicts: [{ uuid: 'u', title: 't', lines: [], moods: [], can_take: false }] })).toBe(true)
})
