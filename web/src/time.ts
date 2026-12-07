export const clock = (ts: number) => new Date(ts * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })

export function day(ts: number): string {
  const d = new Date(ts * 1000)
  const today = new Date()
  const days = Math.round((new Date(today).setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 86_400_000)
  if (days === 0) return 'Today'
  if (days === 1) return 'Yesterday'
  return d.toLocaleDateString([], { weekday: 'long', day: 'numeric', month: 'long' })
}

export const when = (ts: number) => (day(ts) === 'Today' ? clock(ts) : `${day(ts)}, ${clock(ts)}`)
