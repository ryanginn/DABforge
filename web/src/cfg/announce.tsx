// Announcements on air: started and stopped by hand, one button for each type of each cluster.

import { CircleStop, Siren, X } from 'lucide-react'
import { useState } from 'react'
import { useEd, type J } from '../cfgkit'
import type { MuxStats } from '../types'
import { ANN_TYPES, svcLabel } from './model'
import { Card, Row } from './ui'

const LASTS: [number, string][] = [
  [30, '30 s'],
  [60, '1 min'],
  [120, '2 min'],
  [300, '5 min'],
  [600, '10 min'],
  [1800, '30 min'],
]

const clock = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`

/** POST to the API: null when it went through, else what it answered. */
async function post(url: string, body: object): Promise<string | null> {
  try {
    const r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) })
    return r.ok ? null : (await r.text()) || `HTTP ${r.status}`
  } catch (e) {
    return String(e)
  }
}

export function AnnounceNow({ m, live }: { m: J; live: MuxStats }) {
  const { cfg } = useEd()
  const svcs: [string, string][] = ((m.service ?? []) as J[]).map((s) => [s.id || s.station || s.take, svcLabel(cfg, s)])
  const clusters: J[] = m.announcement ?? []
  const [service, setService] = useState<string>(clusters[0]?.services?.[0] ?? svcs[0]?.[0] ?? '')
  const [seconds, setSeconds] = useState(120)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const base = `./api/mux/${encodeURIComponent(m.id)}/announce`
  const on = live.announcing ?? []
  const name = (id: string) => svcs.find(([k]) => k === id)?.[1] ?? id
  const typeName = (t: string) => ANN_TYPES.find(([k]) => k === t)?.[1] ?? t
  const run = async (call: () => Promise<string | null>) => {
    setBusy(true)
    setError(await call())
    setBusy(false)
  }
  const start = (cluster: number, type: string, confirm?: string) => {
    // the types of a cluster run on one station: another station takes the cluster over
    const elsewhere = on.filter((x) => x.cluster === cluster && x.service !== service)
    if (elsewhere.length && !window.confirm(`Cluster ${cluster} is on air on ${name(elsewhere[0].service)} (${elsewhere.map((x) => typeName(x.type)).join(', ')}).\n\nMove it to ${name(service)}? What runs there now ends.`)) return
    void run(() => post(base, { service, cluster, type, seconds, confirm }))
  }
  const stop = (body: object) => run(() => post(`${base}/stop`, body))
  const alarm = on.find((a) => a.type === 'alarm')
  const lasts = LASTS.find(([k]) => k === seconds)?.[1] ?? `${seconds} s`
  return (
    <Card
      id="announce-now"
      title="On air now"
      note="Switches radios to the station that carries the announcement. Click a type to start it, click it again to stop it; it also ends by itself."
      right={
        on.length > 0 && (
          <button className="btn" disabled={busy} onClick={() => void stop({})}>
            <CircleStop size={14} /> Stop all
          </button>
        )
      }
    >
      <Row label="Station that carries it" hint="for what you start now: radios switch to its audio">
        <select value={service} onChange={(e) => setService(e.target.value)}>
          {svcs.map(([k, l]) => (
            <option key={k} value={k}>
              {l}
            </option>
          ))}
        </select>
      </Row>
      <Row label="Ends by itself after">
        <select value={seconds} onChange={(e) => setSeconds(Number(e.target.value))}>
          {LASTS.map(([k, l]) => (
            <option key={k} value={k}>
              {l}
            </option>
          ))}
        </select>
      </Row>
      {clusters.length === 0 && <Row label="No cluster yet" hint="add one under Announcements: it says which stations take which announcements" />}
      {clusters.map((c) => {
        const takers: string[] = (c.services ?? []).map(name)
        const carrier = on.find((x) => x.cluster === c.cluster)?.service
        const hint = (carrier ? `On air on ${name(carrier)}. ` : '') + (takers.length ? `Radios on ${takers.join(', ')} switch.` : 'No station takes them yet.')
        return (
          <Row key={c.cluster} label={`Cluster ${c.cluster}`} hint={hint} wide>
            <div className="chips">
              {((c.types ?? []) as string[]).map((t) => {
                const a = on.find((x) => x.cluster === c.cluster && x.type === t)
                return (
                  <button
                    key={t}
                    type="button"
                    className={'chip big' + (a ? ' on' : '')}
                    disabled={busy}
                    title={a ? `on air on ${name(a.service)}: click to stop it` : `start it on ${name(service)} for ${lasts}`}
                    onClick={() => (a ? void stop({ cluster: c.cluster, type: t }) : start(c.cluster, t))}
                  >
                    {typeName(t)}
                    {a && (
                      <>
                        {' '}
                        <span className="mono">{clock(a.leftS)}</span> <X size={12} style={{ verticalAlign: '-2px' }} />
                      </>
                    )}
                  </button>
                )
              })}
            </div>
          </Row>
        )
      })}
      {m.alarm && (
        <Row label="Alarm" hint={alarm ? `On air on ${name(alarm.service)}. Every radio on the mux switches and listeners cannot cancel it.` : 'Every radio on the mux switches and listeners cannot cancel it.'}>
          {alarm ? (
            <button className="btn danger" disabled={busy} onClick={() => void stop({ type: 'alarm' })}>
              <CircleStop size={14} /> Stop the alarm <span className="mono">{clock(alarm.leftS)}</span>
            </button>
          ) : (
            <button
              className="btn danger"
              disabled={busy}
              onClick={() => {
                if (window.confirm(`Send an ALARM on ${m.label || m.id}?\n\nEvery radio on the mux switches to ${name(service)} for ${lasts}, and listeners cannot cancel it.`)) start(255, 'alarm', 'ALARM')
              }}
            >
              <Siren size={14} /> Send an alarm
            </button>
          )}
        </Row>
      )}
      {error && <div className="banner bad">{error}</div>}
    </Card>
  )
}
