import { useSyncExternalStore } from 'react'

/** The line of the cursor in the source. */
let cursor: { file: string; line: number } | undefined
const watchers = new Set<() => void>()

export function setCursor(file: string, line: number) {
  if (cursor?.file === file && cursor.line === line) return
  cursor = { file, line }
  for (const f of watchers) f()
}

const subscribe = (f: () => void) => {
  watchers.add(f)
  return () => void watchers.delete(f)
}

export const useCursor = () => useSyncExternalStore(subscribe, () => cursor)
