import { useSyncExternalStore } from 'react'

const changed = 'loxli:navigate'

/** The page is new, not one to come back to. */
let began = true
// not in the tests
globalThis.addEventListener?.('popstate', () => (began = false))
export const isNew = () => began

export function go(path: string, replace = false) {
  if (path === location.pathname + location.hash) return
  // how many pages of loxli are behind this one
  const depth = pages() + (replace ? 0 : 1)
  history[replace ? 'replaceState' : 'pushState']({ depth }, '', path)
  began = !replace
  dispatchEvent(new Event(changed))
}

const pages = (): number => history.state?.depth ?? 0

/** Back to the page before, or to `path` if that was not one of lox. */
export function back(path: string) {
  if (pages() > 0) history.back()
  else go(path)
}

const subscribe = (f: () => void) => {
  addEventListener('popstate', f)
  addEventListener(changed, f)
  return () => {
    removeEventListener('popstate', f)
    removeEventListener(changed, f)
  }
}

/** The path in parts, decoded: `/room/x` is `['room', 'x']`. */
export function usePath(): string[] {
  return usePathname().split('/').filter(Boolean).map(decode)
}

export const usePathname = () => useSyncExternalStore(subscribe, () => location.pathname)

export const useHash = () => useSyncExternalStore(subscribe, () => location.hash)

function decode(s: string): string {
  try {
    return decodeURIComponent(s)
  } catch {
    return s
  }
}
