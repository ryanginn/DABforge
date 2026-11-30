// What goes on air now, next to the settings: a station's stream, levels, text and slides on every
// mux; a mux on air; the list of muxes, and muxes watched that the config does not describe.
import { Plus } from 'lucide-react'
import { Thumb } from '../Lightbox'
import { OtherMuxesCard } from './mux'
import { MonitoredMux, type Data } from '../pages'
import type { LiveService, MuxView } from '../types'
import { hex, Meter } from '../ui'
import { useEd, type J } from '../cfgkit'
import { stationOf, takeOf } from './model'
import { Card, Row } from './ui'

const STATE_TEXT: Record<string, string> = { starting: 'starting', ok: 'OK', unstable: 'errors', silence: 'silence', no_data: 'no data' }

const sidNum = (v: J) => (v == null || v === '' ? NaN : typeof v === 'number' ? v : parseInt(String(v), 16))

/** The monitor showing a mux of the config, and the live service of a station on it. */
export function liveOf(cfg: J, d: Data, m: J, svc: J): { mon?: MuxView; ls?: LiveService } {
  const mon = d.monitors.find((x) => x.configMux === m.id)
  const sid = sidNum(svc.sid || stationOf(cfg, svc.station)?.sid || takeOf(cfg, svc.take)?.sid)
  return { mon, ls: mon?.services.find((x) => x.sid === sid) }
}

const slideUrl = (mon: MuxView, s: LiveService) => `./api/mux/${encodeURIComponent(mon.id)}/slide/${hex(s.sid, 4)}?t=${s.slide?.at}`

/** A live service in a row: state, level, the text now, the slide. */
export function LiveBits({ mon, ls }: { mon?: MuxView; ls?: LiveService }) {
  if (!mon) return <span className="hint">not watched</span>
  if (!mon.onAir) return <span className="pill bad">mux off air</span>
  if (!ls) return <span className="pill warn">not on air</span>
  return (
    <span className="live-bits">
      <Meter level={ls.levelDb} peak={ls.peakDb} />
      <span className={'state ' + ls.state}>{STATE_TEXT[ls.state]}</span>
      {ls.slide && (
        <Thumb src={slideUrl(mon, ls)} caption={ls.label} />
      )}
    </span>
  )
}

export function MuxesListPage({ d, go }: { d: Data; go: (p: string) => void }) {
  const { cfg } = useEd()
  const muxes: J[] = cfg.mux ?? []
  const watchedOnly = d.monitors.filter((x) => !x.configMux || !muxes.some((m) => m.id === x.configMux))
  return (
    <>
      <div className="set-head">
        <div>
          <h2>Muxes</h2>
          <div className="hint">{muxes.filter((m) => m.active).length} run here, {d.monitors.length} watched on air</div>
        </div>
        <button className="btn primary" onClick={() => go('muxes/new')}>
          <Plus size={15} /> Add a mux
        </button>
      </div>
      <Card title="In the config">
        {muxes.map((m, mi) => {
          const mon = d.monitors.find((x) => x.configMux === m.id)
          const stations = (m.service ?? []).filter((s: J) => s.station).length
          return (
            <Row key={mi} onClick={() => go(`muxes/${mi}`)} label={m.label || m.id} hint={`${m.channel ? m.channel + ', ' : ''}EId ${m.eid}, ${stations} stations${m.active ? ', runs here' : ', only described'}`}>
              {mon ? <span className={'pill ' + (mon.onAir ? 'ok' : 'bad')}>{mon.onAir ? `on air, ${mon.services.length} services` : d.muxes.find((x) => x.id === m.id)?.held ? 'held by the silence guard' : mon.lastError || 'no EDI'}</span> : <span className="hint">not watched</span>}
            </Row>
          )
        })}
        {muxes.length === 0 && <Row label="No mux yet." />}
      </Card>
      <OtherMuxesCard />
      {watchedOnly.length > 0 && (
        <Card title="Only watched" note="Muxes on air that the config does not describe.">
          {watchedOnly.map((x) => (
            <Row key={x.id} onClick={() => go(`muxes/watched/${encodeURIComponent(x.id)}`)} label={x.label || x.id} hint={`EDI ${x.edi}`}>
              <span className={'pill ' + (x.onAir ? 'ok' : 'bad')}>{x.onAir ? `on air, ${x.services.length} services` : x.lastError || 'no EDI'}</span>
            </Row>
          ))}
        </Card>
      )}
    </>
  )
}

export function WatchedPage({ id, d, go }: { id: string; d: Data; go: (p: string) => void }) {
  const m = d.monitors.find((x) => x.id === id)
  return (
    <>
      <div className="set-head">
        <div>
          <button className="crumb" onClick={() => go('muxes')}>
            ‹ Muxes
          </button>
          <h2>{m?.label || id}</h2>
          <div className="hint">watched on air, not described in the config</div>
        </div>
      </div>
      {m ? <MonitoredMux m={m} /> : <p className="hint">Not watched any more.</p>}
    </>
  )
}
