import { useEffect, useLayoutEffect, useRef, type ReactNode } from 'react'
import { isNew } from './router'

const places = new Map<string, number>()

/** The part of a page that scrolls. It comes back where it was. */
export function Scroll({ path, children }: { path: string; children: ReactNode }) {
  const el = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const e = el.current
    if (!e) return
    if (!isNew()) e.scrollTop = places.get(path) ?? 0
    return () => void places.set(path, e.scrollTop)
  }, [path])
  return (
    <div className="page" ref={el}>
      {children}
    </div>
  )
}

/** The room that the keyboard of a phone leaves. */
export function useKeyboard() {
  useEffect(() => {
    const v = visualViewport
    const root = document.documentElement.style
    const fit = () => {
      const open = v && v.scale === 1 && innerHeight - v.height > 100
      if (open) root.setProperty('--room', `${Math.round(v.height)}px`)
      else root.removeProperty('--room')
      // Safari moves the page up instead
      if (open && v.offsetTop) scrollTo(0, 0)
    }
    v?.addEventListener('resize', fit)
    v?.addEventListener('scroll', fit)
    return () => {
      v?.removeEventListener('resize', fit)
      v?.removeEventListener('scroll', fit)
      root.removeProperty('--room')
    }
  }, [])
}
