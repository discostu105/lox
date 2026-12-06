// A file while somebody edits it. It stores itself on the server after a pause
// in typing, and never loses a text: what the server does not have yet is also
// kept in the browser.

/** What became of a text sent to the server. */
export type Sent = 'stored' | { now: string } | { error: string }

export interface Copy {
  /** The server's text that the edit began from */
  stored: string
  text: string
}

export interface Server {
  send: (file: string, before: string, after: string) => Promise<Sent>
  /** Keep what is not stored yet, also when the page closes. */
  keep: (file: string, copy?: Copy) => void
  kept: (file: string) => Copy | undefined
}

const PAUSE = 900
const RETRY = 4000

export class Buffer {
  text: string
  /** Somebody else's text. Somebody has to choose. */
  theirs?: string
  /** Why the last text is not stored */
  error?: string
  /** Shows a text that did not come from the editor. */
  show?: (text: string) => void
  /** Counts the changes of everything here */
  version = 0
  private sending?: Promise<void>
  private timer?: ReturnType<typeof setTimeout>
  private watchers = new Set<() => void>()

  constructor(
    readonly name: string,
    /** What the server has */
    public stored: string,
    private server: Server,
  ) {
    this.text = stored
    const copy = server.kept(name)
    if (!copy) return
    if (copy.text === stored) server.keep(name)
    else {
      this.text = copy.text
      if (copy.stored === stored) this.later(PAUSE)
      else this.theirs = stored
    }
  }

  /** Not on the server yet. */
  get pending(): boolean {
    return this.text !== this.stored
  }

  watch = (f: () => void) => {
    this.watchers.add(f)
    return () => void this.watchers.delete(f)
  }

  snapshot = () => this.version

  /** Somebody typed. */
  edit(text: string) {
    if (text === this.text) return
    this.text = text
    this.save()
    if (this.theirs === undefined) this.later(PAUSE)
    this.changed()
  }

  /** Store it now. */
  flush = async (): Promise<void> => {
    clearTimeout(this.timer)
    while (this.sending) await this.sending
    if (!this.pending || this.theirs !== undefined) return
    this.sending = this.put()
    await this.sending
  }

  /** What the server has now. */
  incoming(text: string) {
    // the answer to what is under way says more
    if (this.sending || text === this.stored) return
    if (this.theirs !== undefined) {
      this.theirs = text
      // whoever wrote it took it back, or wrote the same
      if (text === this.text) this.settle(text)
    } else if (!this.pending) {
      this.stored = this.text = text
      this.show?.(text)
    } else if (text === this.text) this.settle(text)
    else this.theirs = text
    this.changed()
  }

  /** Overwrite what somebody else did. */
  async keepMine() {
    if (this.theirs === undefined) return
    this.stored = this.theirs
    this.theirs = undefined
    this.changed()
    await this.flush()
  }

  /** Drop what is typed here. The editor can undo that. */
  takeTheirs() {
    if (this.theirs === undefined) return
    const text = this.theirs
    this.text = text
    this.settle(text)
    this.show?.(text)
    this.changed()
  }

  private settle(text: string) {
    this.stored = text
    this.theirs = this.error = undefined
    this.save()
  }

  private async put() {
    const sent = this.text
    this.error = undefined
    this.changed()
    const r = await this.server.send(this.name, this.stored, sent).catch((e: Error): Sent => ({ error: e.message }))
    this.sending = undefined
    if (r === 'stored') {
      this.stored = sent
      if (this.pending) this.later(PAUSE)
    } else if ('now' in r) {
      // what was typed meanwhile may be what is there
      if (r.now === this.text) this.stored = r.now
      else this.theirs = r.now
    } else {
      this.error = r.error
      this.later(RETRY)
    }
    this.save()
    this.changed()
  }

  private later(ms: number) {
    clearTimeout(this.timer)
    this.timer = setTimeout(() => void this.flush(), ms)
  }

  private save() {
    this.server.keep(this.name, this.pending ? { stored: this.stored, text: this.text } : undefined)
  }

  private changed() {
    this.version++
    for (const f of this.watchers) f()
  }
}
