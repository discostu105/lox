/** What speech is sent as: 16 kHz, one channel. */
export const RATE = 16000

/** Sound as a WAV file, 16 bits. */
export function wav(sound: Float32Array): Uint8Array<ArrayBuffer> {
  const out = new DataView(new ArrayBuffer(44 + sound.length * 2))
  const word = (at: number, s: string) => [...s].forEach((c, i) => out.setUint8(at + i, c.charCodeAt(0)))
  word(0, 'RIFF')
  out.setUint32(4, 36 + sound.length * 2, true)
  word(8, 'WAVEfmt ')
  out.setUint32(16, 16, true)
  out.setUint16(20, 1, true)
  out.setUint16(22, 1, true)
  out.setUint32(24, RATE, true)
  out.setUint32(28, RATE * 2, true)
  out.setUint16(32, 2, true)
  out.setUint16(34, 16, true)
  word(36, 'data')
  out.setUint32(40, sound.length * 2, true)
  sound.forEach((x, i) => out.setInt16(44 + i * 2, Math.max(-1, Math.min(1, x)) * 0x7fff, true))
  return new Uint8Array(out.buffer)
}

/** A pause this long ends what somebody says, in ms. */
const PAUSE = 1800
const NOTHING = 8000
export const LONGEST = 55_000

/** Follows how loud it is, to tell when somebody is done. */
export class Listener {
  private floor = 1
  private last?: number
  private began?: number

  /** `loud`: 0 to 1. */
  hear(now: number, loud: number): 'go on' | 'done' | 'nothing' {
    this.began ??= now
    // the noise of the room
    this.floor = Math.min(this.floor * 1.01, Math.max(loud, 0.002))
    if (loud > Math.max(0.012, this.floor * 3)) this.last = now
    if (now - this.began > LONGEST) return 'done'
    if (this.last === undefined) return now - this.began > NOTHING ? 'nothing' : 'go on'
    return now - this.last > PAUSE ? 'done' : 'go on'
  }
}
