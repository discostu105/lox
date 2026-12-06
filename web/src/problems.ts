import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react'
import type { Loaded } from './api'
import type { Buffer } from './buffer'
import { unpaired } from './files'
import { ask, loadFiles, reset, type Files, type Problem } from './language'
import { isC } from './source'

/** The source files, loaded again when `again` changes. */
export function useFiles(again: unknown): Loaded<Files> {
  const [got, set] = useState<Loaded<Files>>({})
  useEffect(() => {
    let gone = false
    loadFiles().then(
      (data) => gone || !data || set({ data }),
      (e: Error) => {
        // it may come back as another process
        reset()
        if (!gone) set((g) => ({ ...g, error: e.message }))
      },
    )
    return () => {
      gone = true
    }
  }, [again])
  return got
}

const QUICK = 350
const CLEAN: Problem[] = []

/** What is wrong with the project. It stays when another file opens. */
let known: Problem[] = CLEAN
const watchers = new Set<() => void>()
const watch = (f: () => void) => {
  watchers.add(f)
  return () => void watchers.delete(f)
}
const found = (problems: Problem[]) => {
  known = problems
  for (const f of watchers) f()
}

let linting = false
let again = false

/** Compile the draft, which takes seconds. */
async function lint(fits: () => boolean) {
  if (linting) {
    again = true
    return
  }
  linting = true
  do {
    again = false
    const r = await ask<{ problems: Problem[] }>('lint', {}).catch(() => undefined)
    if (r && fits() && !again) found(r.problems)
  } while (again)
  linting = false
}

const broken = (p: Problem[]) => p.some((x) => x.error)

/** What is wrong, while somebody edits a file. */
export function useProblems(file: { name: string; tag: string }, buffer: Buffer): { problems: Problem[]; typed: () => void } {
  const all = useSyncExternalStore(watch, () => known)
  const [brackets, setBrackets] = useState(() => (isC(buffer.name) ? check(buffer) : CLEAN))
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined)

  // mistakes show at once
  const typed = useCallback(() => {
    clearTimeout(timer.current)
    timer.current = setTimeout(async () => {
      if (isC(buffer.name)) return setBrackets(check(buffer))
      const text = buffer.text
      const r = await ask<{ problems: Problem[] }>('check', { file: buffer.name, text }).catch(() => undefined)
      if (!r || buffer.text !== text) return
      // the rest comes from the compile, which follows
      if (broken(r.problems) || broken(known)) found(r.problems)
    }, QUICK)
  }, [buffer])
  useEffect(() => () => clearTimeout(timer.current), [typed])

  const { stored, pending } = buffer
  useEffect(() => {
    if (pending) return
    const t = setTimeout(() => lint(() => !buffer.pending), 300)
    return () => clearTimeout(t)
  }, [buffer, stored, pending, file.tag])

  return { problems: isC(buffer.name) ? (brackets.length ? [...brackets, ...all] : all) : all, typed }
}

/** lox cannot compile C. */
function check(buffer: Buffer): Problem[] {
  const [at] = unpaired(buffer.text)
  if (at === undefined) return CLEAN
  const before = buffer.text.slice(0, at).split('\n')
  const from = before.at(-1)!.length
  return [
    { file: buffer.name, line: before.length, from, to: from + 1, error: false, message: 'This bracket has no partner.', fix: null },
  ]
}
