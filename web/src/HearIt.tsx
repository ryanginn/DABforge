// A station played here, from the receiver beside DABforge: its sound as a radio gets it.
import { useEffect, useRef, useState } from 'react'
import { Play, Square } from 'lucide-react'
import { tuneListen } from './listen'

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms))

export function HearIt({ channel, sid }: { channel?: string; sid: string }) {
  const audio = useRef<HTMLAudioElement>(null)
  const [state, setState] = useState<'off' | 'wait' | 'on' | 'fail'>('off')
  const run = useRef(0)
  // whether a sound was asked for and not stopped: an error of the element counts only then
  const wanted = useRef(false)

  const stop = () => {
    run.current++
    wanted.current = false
    const a = audio.current
    if (a) {
      a.pause()
      a.removeAttribute('src')
      a.load()
    }
    setState('off')
  }
  // another station or mux: the sound of the one before ends
  useEffect(() => stop, [channel, sid])

  const start = async () => {
    const mine = ++run.current
    wanted.current = true
    setState('wait')
    await tuneListen(channel)
    // the receiver needs a moment on a mux it was not on
    for (let i = 0; i < 10 && mine === run.current; i++) {
      const r = await fetch(`./listen/api/v1/services/${sid}`).catch(() => null)
      if (r?.ok) break
      await wait(700)
    }
    const a = audio.current
    if (!a || mine !== run.current) return
    a.src = `./listen/stream/${sid}.opus?t=${Date.now()}`
    a.play().then(
      () => mine === run.current && setState('on'),
      () => mine === run.current && setState('fail'),
    )
  }

  const playing = state === 'on' || state === 'wait'
  return (
    <>
      <button type="button" className={'btn' + (state === 'on' ? ' primary' : '')} onClick={playing ? stop : start} title={state === 'fail' ? 'No sound came from the receiver. Try again.' : undefined}>
        {playing ? <Square size={14} /> : <Play size={14} />}
        {state === 'wait' ? 'Tuning…' : state === 'on' ? 'Stop' : state === 'fail' ? 'Try again' : 'Play'}
      </button>
      <audio ref={audio} onError={() => wanted.current && setState('fail')} onEnded={stop} />
    </>
  )
}
