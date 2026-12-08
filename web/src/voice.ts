import { useCallback, useEffect, useRef, useState } from 'react'
import { load } from './api'
import { Listener, RATE, wav } from './wav'

/** Whether this browser can record. Only with HTTPS, or on this computer. */
export const canRecord = typeof MediaRecorder !== 'undefined' && !!navigator.mediaDevices?.getUserMedia

export interface Voice {
  state: 'off' | 'listening' | 'writing'
  /** How loud it is, 0 to 1 */
  loud: number
  start: () => void
  /** That was all */
  finish: () => void
  cancel: () => void
}

/** Speak instead of typing. `said` gets the words, `failed` what went wrong. */
export function useVoice(said: (text: string) => void, failed: (why: string) => void): Voice {
  const [state, setState] = useState<Voice['state']>('off')
  const [loud, setLoud] = useState(0)
  const now = useRef<{ finish: () => void; cancel: () => void }>(undefined)
  const tell = useRef({ said, failed })
  useEffect(() => {
    tell.current = { said, failed }
  })

  const cancel = useCallback(() => {
    now.current?.cancel()
    now.current = undefined
    setState('off')
  }, [])
  const finish = useCallback(() => now.current?.finish(), [])
  const start = useCallback(() => {
    if (now.current) return
    let over = false
    let free = () => {}
    const me = {
      finish: () => {},
      cancel: () => {
        over = true
        free()
      },
    }
    now.current = me
    const end = (why?: string) => {
      free()
      if (over) return
      over = true
      now.current = undefined
      setState('off')
      if (why) tell.current.failed(why)
    }
    setState('listening')
    setLoud(0)
    // in the tap, or Safari keeps it silent
    const ctx = new AudioContext()
    free = () => void (ctx.state !== 'closed' && ctx.close())
    const run = async () => {
      const mic = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } })
      const rec = new MediaRecorder(mic)
      let timer: ReturnType<typeof setInterval> | undefined
      free = () => {
        clearInterval(timer)
        if (rec.state !== 'inactive') rec.stop()
        for (const t of mic.getTracks()) t.stop()
        if (ctx.state !== 'closed') void ctx.close()
      }
      // canceled while the browser asked
      if (over) return free()
      await ctx.resume()
      const meter = ctx.createAnalyser()
      meter.fftSize = 2048
      ctx.createMediaStreamSource(mic).connect(meter)
      const wave = new Float32Array(meter.fftSize)
      const chunks: Blob[] = []
      rec.ondataavailable = (e) => chunks.push(e.data)
      rec.onstop = () => {
        clearInterval(timer)
        for (const t of mic.getTracks()) t.stop()
        if (over) return
        setState('writing')
        write(ctx, new Blob(chunks, { type: rec.mimeType })).then(
          (text) => {
            if (over) return
            end()
            tell.current.said(text)
          },
          (e: Error) => end(e.message),
        )
      }
      me.finish = () => rec.state !== 'inactive' && rec.stop()
      const listener = new Listener()
      timer = setInterval(() => {
        meter.getFloatTimeDomainData(wave)
        const l = Math.sqrt(wave.reduce((s, x) => s + x * x, 0) / wave.length)
        setLoud(Math.min(1, l * 6))
        const is = listener.hear(performance.now(), l)
        if (is === 'done') me.finish()
        else if (is === 'nothing') end('loxli heard nothing.')
      }, 100)
      rec.start()
    }
    run().catch((e: Error) =>
      end(e.name === 'NotAllowedError' ? 'Allow this page to use the microphone, in the settings of the browser.' : e.name === 'NotFoundError' ? 'There is no microphone.' : 'The microphone does not work.'),
    )
  }, [])
  useEffect(() => cancel, [cancel])
  return { state, loud, start, finish, cancel }
}

/** What somebody says in a recording. */
async function write(ctx: AudioContext, recording: Blob): Promise<string> {
  const sound = await ctx.decodeAudioData(await recording.arrayBuffer()).catch(() => {
    throw new Error('The recording does not work in this browser.')
  })
  const small = new OfflineAudioContext(1, Math.max(1, Math.ceil(sound.duration * RATE)), RATE)
  const from = small.createBufferSource()
  from.buffer = sound
  from.connect(small.destination)
  from.start()
  const pcm = (await small.startRendering()).getChannelData(0)
  const { text } = await load<{ text: string }>('ai/speech', { method: 'POST', headers: { 'content-type': 'audio/wav' }, body: wav(pcm) })
  if (!text) throw new Error('loxli did not understand that.')
  return text
}
