import { useSyncExternalStore } from 'react'

const changed = 'lox:navigate'

export function go(path: string) {
  if (path === location.pathname) return
  history.pushState(null, '', path)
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
  const path = useSyncExternalStore(subscribe, () => location.pathname)
  return path.split('/').filter(Boolean).map(decode)
}

function decode(s: string): string {
  try {
    return decodeURIComponent(s)
  } catch {
    return s
  }
}
