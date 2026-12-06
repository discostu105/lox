/** What this browser remembers. It does not matter if it blocks that. */
export const stored = (key: string, value?: string) => {
  try {
    if (value !== undefined) localStorage.setItem(key, value)
    return localStorage.getItem(key)
  } catch {
    return null
  }
}
