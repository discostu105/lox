import { useSyncExternalStore } from 'react'

const changed = 'lox:navigate'

export function go(path: string, replace = false) {
  if (path === location.pathname + location.hash) return
  history[replace ? 'replaceState' : 'pushState'](null, '', path)
  dispatchEvent(new Event(changed))
  scrollTo(0, 0)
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
