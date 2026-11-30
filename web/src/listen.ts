// Whether the receiver beside DABforge (MagicDAB under ./listen/) is set up and answers.
import { useEffect, useState } from 'react'

export interface ListenStatus {
  set: boolean
  up: boolean
  /** mux id -> the channel it is on in the receiver */
  channels: Record<string, string>
}

let last: ListenStatus | null = null

export function useListen(): ListenStatus | null {
  const [s, setS] = useState<ListenStatus | null>(last)
  useEffect(() => {
    let live = true
    const ask = async () => {
      try {
        const r = await fetch('./api/listen/status')
        if (r.ok) {
          last = (await r.json()) as ListenStatus
          if (live) setS(last)
        }
      } catch {
        /* asked again soon */
      }
    }
    ask()
    const t = setInterval(ask, 20000)
    return () => {
      live = false
      clearInterval(t)
    }
  }, [])
  return s
}

/** Puts the receiver on a channel, and on a station of that mux (its SId in hex) when given. */
export async function tuneListen(channel: string | undefined, sid?: string): Promise<boolean> {
  if (!channel) return false
  const post = (body: object) =>
    fetch('./listen/api/v1/tune', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body), keepalive: true })
      .then((r) => r.ok)
      .catch(() => false)
  if (!(await post({ channel }))) return false
  return sid ? post({ sid }) : true
}
