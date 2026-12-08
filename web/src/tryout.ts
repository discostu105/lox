// Trying a mood on the real lamps, see src/web/tryout.rs.

import { send } from './api'
import type { Level } from './level'

/** Between two changes of the lamps */
const GAP = 200
/** How often the server hears that somebody is still here */
const BEAT = 15_000

type Call = (method: string, path: string, body?: unknown) => Promise<unknown>
type Levels = Record<string, Level>

/** The lamps follow what is set, until the end. */
export class Tryout {
  private id?: string
  private levels?: Levels
  private due = false
  private running = false
  private over = false
  private beat = setInterval(() => this.touch(), BEAT)

  constructor(
    private light: string,
    private failed: (message: string) => void,
    private call: Call = send,
    private gap = GAP,
  ) {}

  set(levels: Levels) {
    this.levels = levels
    this.touch()
  }

  /** The lamps go back. */
  end() {
    if (this.over) return
    this.over = true
    clearInterval(this.beat)
    this.leave()
  }

  private leave() {
    // if this does not arrive, the server notices the silence
    if (this.id) this.call('DELETE', `try/${this.id}`).catch(() => {})
    this.id = undefined
  }

  private async touch() {
    this.due = true
    if (this.running || this.over) return
    this.running = true
    try {
      this.id = ((await this.call('POST', `try/${this.light}`)) as { id: string }).id
      // only the newest counts
      while (!this.over) {
        if (this.due) {
          this.due = false
          await this.call('PUT', `try/${this.id}`, { levels: this.levels })
        }
        await new Promise((r) => setTimeout(r, this.gap))
      }
      this.leave()
    } catch (e) {
      if (this.over) return this.leave()
      this.end()
      this.failed((e as Error).message)
    }
  }
}
