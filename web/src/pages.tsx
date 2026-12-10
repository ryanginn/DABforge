import { useEffect, useState } from 'react'
import { Thumb } from './Lightbox'
import { CuMap, subchColor } from './CuMap'
import type { LiveService, MuxStats, MuxView, OutputView, ServiceState, SourceStats } from './types'
import { ago, clock, Dls, hex, HLS_WARNING, InputRows, isHls, Meter, Switch } from './ui'

export interface EventItem {
  at: number
  kind: string
  text: string
}

export interface Data {
  monitors: MuxView[]
  muxes: MuxStats[]
  sources: SourceStats[]
  outputs: OutputView[]
  events: EventItem[]
}

const STATE_TEXT: Record<ServiceState, string> = { starting: 'starting', ok: 'OK', unstable: 'errors', silence: 'silence', no_data: 'no data' }

function Head({ title, sub, children }: { title: string; sub?: string; children?: React.ReactNode }) {
  return (
    <div className="page-head">
      <h1>{title}</h1>
      {sub && <span className="sub">{sub}</span>}
      <span className="grow" />
      {children}
    </div>
  )
}

/* ---------------------------------------------------------------- overview */

export function Overview({ d, go }: { d: Data; go: (p: string) => void }) {
  const problems = d.monitors.reduce((n, m) => n + (m.onAir ? m.services.filter((s) => s.state !== 'ok').length : 1), 0)
  const silent = d.sources.filter((s) => !s.connected || s.silentS >= 10 || s.noiseS >= 10).length
  return (
    <>
      <Head title="Overview" sub="what goes on air now" />
      <div className="grid tiles">
        <div className="card tile">
          <div className="k">Muxes on air</div>
          <div className="v">
            {d.monitors.filter((m) => m.onAir).length} <small>of {d.monitors.length} watched</small>
          </div>
        </div>
        <div className="card tile">
          <div className="k">Services with a problem</div>
          <div className="v" style={{ color: problems ? 'var(--bad)' : 'var(--ok)' }}>{problems}</div>
        </div>
        <div className="card tile">
          <div className="k">Sources</div>
          <div className="v">
            {d.sources.length - silent} <small>of {d.sources.length} with audio</small>
          </div>
        </div>
        <div className="card tile">
          <div className="k">Muxes sent by DABforge</div>
          <div className="v">
            {d.muxes.length} <small>{d.muxes.reduce((n, m) => n + m.clients.length, 0)} EDI clients</small>
          </div>
        </div>
      </div>
      <div className="grid">
        {d.monitors.map((m) => (
          <div key={m.id} className="card" style={{ cursor: 'pointer' }} onClick={() => go('muxes')}>
            <div className="card-head">
              <span className="card-title">{m.label || m.id}</span>
              <span className={'pill ' + (m.onAir ? 'ok' : 'bad')}>{m.onAir ? 'on air' : d.muxes.find((x) => x.id === m.configMux)?.held ? 'held by the silence guard' : m.lastError || 'no EDI'}</span>
            </div>
            <div className="hint">
              EId {m.eid !== null ? hex(m.eid, 4) : '?'}, {m.services.length} services, {m.usedCu} CU
            </div>
            <div style={{ marginTop: 10 }}>
              {m.services
                .filter((s) => s.kind !== 'data')
                .map((s) => (
                  <div key={s.sid} className="svc-row">
                    <span className="name">{s.label}</span>
                    <Meter level={s.levelDb} peak={s.peakDb} />
                    <span className={'state ' + s.state}>{STATE_TEXT[s.state]}</span>
                  </div>
                ))}
            </div>
          </div>
        ))}
      </div>
      {d.events.length > 0 && (
        <div className="card">
          <div className="card-head">
            <span className="card-title">Latest events</span>
            <span className="grow" />
            <button className="link" onClick={() => go('events')}>
              all
            </button>
          </div>
          <EventList items={d.events.slice(0, 6)} />
        </div>
      )}
    </>
  )
}

/* ---------------------------------------------------------------- monitor */

export function MonitoredMux({ m }: { m: MuxView }) {
  const [sel, setSel] = useState<number | null>(null)
  const color = subchColor(m.subchannels)
  const services = [...m.services].sort((a, b) => (a.kind === 'data' ? 1 : 0) - (b.kind === 'data' ? 1 : 0) || a.label.localeCompare(b.label))
  const slideUrl = (s: LiveService) => `./api/mux/${encodeURIComponent(m.id)}/slide/${hex(s.sid, 4)}?t=${s.slide?.at}`
  return (
    <>
      <div className="card">
        <div className="card-head">
          <span className="card-title" style={{ fontSize: 17 }}>
            {m.label || m.id}
          </span>
          {m.eid !== null && <span className="hint mono">EId {hex(m.eid, 4)}</span>}
          <span className={'pill ' + (m.onAir ? 'ok' : 'bad')}>{m.onAir ? 'on air' : m.lastError || 'no EDI'}</span>
          <span className="grow" />
          <span className="hint mono">
            EDI {m.edi}, {m.frames} frames{m.droppedFrames ? `, ${m.droppedFrames} dropped` : ''}
          </span>
          {m.previewUrl && (
            <a className="button ghost" href={m.previewUrl} target="_blank" rel="noreferrer">
              Listen in MagicDAB
            </a>
          )}
        </div>
        <CuMap subchannels={m.subchannels} planned={m.plannedCu} sel={sel} onPick={(id) => setSel(sel === id ? null : id)} />
      </div>
      {m.diff.length > 0 && (
        <div className="card diff">
          <span className="card-title">Differs from the config ({m.configMux})</span>
          <ul>
            {m.diff.map((x, i) => (
              <li key={i}>{x}</li>
            ))}
          </ul>
        </div>
      )}
      <div className="card">
        <table className="services">
          <thead>
            <tr>
              <th>Service</th>
              <th>Sub-channel</th>
              <th>Audio</th>
              <th>Level</th>
              <th>State</th>
              <th>DLS</th>
              <th>Slide</th>
            </tr>
          </thead>
          <tbody>
            {services.map((s) => (
              <tr key={s.sid} className={sel !== null && s.subch === sel ? 'sel' : ''} onClick={() => setSel(s.subch)}>
                <td>
                  <b>{s.label}</b>
                  <div className="hint mono">
                    {hex(s.sid, s.kind === 'data' ? 8 : 4)} {s.shortLabel !== s.label ? s.shortLabel : ''}
                  </div>
                </td>
                <td style={{ whiteSpace: 'nowrap' }}>
                  <span className="dot" style={{ background: color(s.subch) }} />
                  {s.subch !== null ? `${s.subch}: ${s.bitrate} kbps` : ''}
                  <div className="hint">{s.protection}</div>
                </td>
                <td>
                  {s.kind}
                  <div className="hint">{s.audioFormat ?? (s.kind === 'data' ? `${s.dataObjects} objects` : '')}</div>
                </td>
                <td>{s.kind !== 'data' && <Meter level={s.levelDb} peak={s.peakDb} />}</td>
                <td>
                  <span className={'state ' + s.state}>{STATE_TEXT[s.state]}</span>
                  {s.auErrors > 0 && <div className="hint">{s.auErrors} AU errors</div>}
                </td>
                <td>{s.kind !== 'data' && <Dls s={s} />}</td>
                <td>
                  {s.slide ? (
                    <Thumb className="thumb" src={slideUrl(s)} caption={`${s.label}: ${s.slide.name}, ${(s.slide.bytes / 1024).toFixed(1)} kB, ${ago(s.slide.at)}`} />
                  ) : (
                    <span className="hint">{s.kind === 'data' ? '' : 'no slide'}</span>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  )
}

export function Monitor({ d }: { d: Data }) {
  const [i, setI] = useState(0)
  const m = d.monitors[Math.min(i, d.monitors.length - 1)]
  return (
    <>
      <Head title="On air" sub="decoded from the EDI of every mux">
        {d.monitors.length > 1 && (
          <div className="tabs">
            {d.monitors.map((x, k) => (
              <button key={x.id} className={k === i ? 'on' : ''} onClick={() => setI(k)}>
                {x.label || x.id}
              </button>
            ))}
          </div>
        )}
      </Head>
      {m ? <MonitoredMux m={m} /> : <p className="hint">No monitors in the config.</p>}
    </>
  )
}

/* ---------------------------------------------------------------- sources */

export function Sources({ d }: { d: Data }) {
  return (
    <>
      <Head title="Sources" sub="streams encoded by DABforge" />
      {d.sources.length === 0 && <p className="hint">No source is encoded here.</p>}
      <div className="grid">
        {d.sources.map((s) => (
          <div key={s.id} className="card">
            <div className="card-head">
              <span className="card-title">{s.id}</span>
              <span className={'pill ' + (!s.connected || isHls(s.url, s.codec) ? 'bad' : s.silentS >= 10 || s.noiseS >= 10 || s.backup ? 'warn' : 'ok')} title={isHls(s.url, s.codec) ? HLS_WARNING : undefined}>
                {!s.connected ? 'stream down' : s.noiseS >= 10 ? 'noise' : s.silentS >= 10 ? `silent ${s.silentS} s` : s.backup ? 'on backup' : s.codec}
              </span>
            </div>
            {s.backup && <div className="hint warn-text">{s.backup}</div>}
            {(s.inputs?.length ?? 0) > 1 && (
              <div className="aside-rows" style={{ marginTop: 10 }}>
                <InputRows s={s} />
              </div>
            )}
            <div className="hint mono" style={{ wordBreak: 'break-all' }}>
              {s.error ?? s.url}
            </div>
            <div style={{ margin: '14px 0 10px' }}>
              <Meter level={s.levelDb} peak={s.peakDb} big />
            </div>
            <div className="row hint">
              <span>delay {(s.fillMs / 1000).toFixed(1)} s</span>
              {s.lufsS !== null && <span>{s.lufsS.toFixed(1)} LUFS (S)</span>}
              {s.lufsI !== null && <span>{s.lufsI.toFixed(1)} LUFS (I)</span>}
              {s.truePeakDb !== null && <span>{s.truePeakDb.toFixed(1)} dBTP</span>}
              {s.autoState && s.autoState !== 'off' && (
                <span className="num-steady">
                  auto {(s.autoGainDb ?? 0) >= 0 ? '+' : ''}
                  {(s.autoGainDb ?? 0).toFixed(1)} dB
                </span>
              )}
              {s.reconnects > 0 && <span>{s.reconnects} reconnects</span>}
            </div>
            {s.title && <div style={{ marginTop: 10 }}>{s.title}</div>}
          </div>
        ))}
      </div>
    </>
  )
}

/* ---------------------------------------------------------------- running muxes */

async function switchService(mux: string, id: string, enabled: boolean) {
  await fetch(`./api/mux/${encodeURIComponent(mux)}/service/${encodeURIComponent(id)}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ enabled }),
  })
}

export function Muxes({ d }: { d: Data }) {
  return (
    <>
      <Head title="Muxes" sub="sent by DABforge" />
      {d.muxes.length === 0 && <p className="hint">No mux runs here (set active = true in the config).</p>}
      {d.muxes.map((m) => (
        <div key={m.id} className="card">
          <div className="card-head">
            <span className="card-title" style={{ fontSize: 17 }}>
              {m.id}
            </span>
            <span className="hint">
              {m.frames} frames{m.late ? `, ${m.late} late` : ''}
            </span>
            <span className="grow" />
            <span className="hint mono">EDI clients: {m.clients.length ? m.clients.map((c) => c.addr).join(', ') : 'none'}</span>
          </div>
          <table className="table">
            <thead>
              <tr>
                <th>Service</th>
                <th>On the list</th>
                <th>Audio</th>
                <th style={{ textAlign: 'right' }}>On</th>
              </tr>
            </thead>
            <tbody>
              {m.services.map((s) => (
                <tr key={s.id}>
                  <td>
                    <b>{s.label}</b>
                    <div className="hint mono">{hex(s.sid, 4)}</div>
                  </td>
                  <td>
                    <span className={'pill ' + (s.signalled ? 'ok' : s.reason === 'off' ? 'warn' : 'bad')}>{s.signalled ? 'yes' : s.reason}</span>
                  </td>
                  <td className="hint">
                    {s.noAudioS !== null ? `no audio for ${s.noAudioS} s` : 'audio'}
                    {s.hideWhenSilentS !== null && <div>off the list after {s.hideWhenSilentS} s without audio</div>}
                  </td>
                  <td style={{ textAlign: 'right' }}>
                    <Switch on={s.enabled} onChange={() => switchService(m.id, s.id, !s.enabled)} title={s.enabled ? 'take it off the service list' : 'put it on the service list'} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <table className="table" style={{ marginTop: 14 }}>
            <thead>
              <tr>
                <th>Sub-channel</th>
                <th>Buffer</th>
                <th>Underruns</th>
              </tr>
            </thead>
            <tbody>
              {m.subs.map((s) => (
                <tr key={s.id}>
                  <td>
                    {s.subchId}: {s.id}
                  </td>
                  <td className="mono">{s.buffered} frames</td>
                  <td className={s.underruns ? 'state unstable' : ''}>{s.underruns}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ))}
    </>
  )
}

/* ---------------------------------------------------------------- PAD */

interface History {
  labels: [number, string][]
  slides: [number, string, number][]
}

function PadCard({ o }: { o: OutputView }) {
  const [h, setH] = useState<History | null>(null)
  const base = `./api/output/${encodeURIComponent(o.source)}/${encodeURIComponent(o.output)}`
  useEffect(() => {
    let stop = false
    const load = async () => {
      const r = await fetch(`${base}/history`)
      if (r.ok && !stop) setH(await r.json())
    }
    load()
    return () => {
      stop = true
    }
    // reloaded when the label or the slide of the output changes (live data)
  }, [base, o.label, o.slideKind, o.slideBytes, o.title])
  return (
    <div className="card">
      <div className="card-head">
        <span className="card-title" style={{ fontSize: 17 }}>
          {o.source}/{o.output}
        </span>
        {o.padSocket && <span className="hint mono">PAD socket {o.padSocket}</span>}
      </div>
      <div className="now">
        {o.slideBytes > 0 ? <img className="slide-big" src={`${base}/slide?b=${o.slideBytes}`} alt="" /> : <div className="slide-big" />}
        <div className="meta">
          <div className="hint">Now playing</div>
          <div className="big">{o.artist ? `${o.artist} - ${o.title}` : o.title || '—'}</div>
          <div className="hint" style={{ marginTop: 12 }}>
            Label
          </div>
          <div>{o.label}</div>
          <div className="tags">
            <span className={'tag ' + (o.labelRunning ? 'run' : 'stop')}>{o.labelRunning ? 'item running' : 'stop'}</span>
            <span className="tag">
              slide: {o.slideKind || 'none'}, {(o.slideBytes / 1024).toFixed(1)} kB
            </span>
            {o.coverFound && <span className="tag">cover found</span>}
          </div>
          {o.nextSlide && (
            <div className="hint" style={{ marginTop: 8 }}>
              Next: {o.nextArtist} - {o.nextTitle}.{' '}
              {o.nextSlide === 'ready'
                ? 'Its slide is on the radios but for its end, it shows when the song starts.'
                : o.nextSlide === 'sending'
                  ? 'Its slide is on its way, to show when the song starts.'
                  : 'Its slide goes ahead in time to show when the song starts.'}
            </div>
          )}
          {o.aheadS != null && (
            <div className="hint">
              {o.aheadS >= 0
                ? `The last slide sent ahead was ready ${o.aheadS.toFixed(1)} s before its song and showed when it started.`
                : `The last slide sent ahead was ${(-o.aheadS).toFixed(1)} s late: the song started earlier than the playout said.`}
              {o.airAfterS != null && ` Songs start on air ${o.airAfterS.toFixed(1)} s after the playout.`}
            </div>
          )}
        </div>
      </div>
      {h && h.slides.length > 0 && (
        <>
          <div className="hint" style={{ margin: '16px 0 6px' }}>
            Slides sent
          </div>
          <div className="history">
            {h.slides.slice(0, 12).map(([t, kind], i) => (
              <Thumb key={`${t}-${i}`} className="" src={`${base}/history/${i}?t=${t}`} caption={`${kind}, ${clock(t)}`} />
            ))}
          </div>
        </>
      )}
      {h && h.labels.length > 0 && (
        <>
          <div className="hint" style={{ margin: '14px 0 6px' }}>
            Labels sent
          </div>
          <ul className="events">
            {h.labels.slice(0, 8).map(([t, text], i) => (
              <li key={`${t}-${i}`}>
                <span className="t">{clock(t)}</span>
                <span>{text}</span>
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  )
}

export function Pad({ d }: { d: Data }) {
  return (
    <>
      <Head title="PAD" sub="DLS and slides of every output" />
      {d.outputs.length === 0 && <p className="hint">No output sends PAD from here.</p>}
      {d.outputs.map((o) => (
        <PadCard key={`${o.source}/${o.output}`} o={o} />
      ))}
    </>
  )
}

/* ---------------------------------------------------------------- events */

function EventList({ items }: { items: EventItem[] }) {
  return (
    <ul className="events">
      {items.map((e, i) => (
        <li key={`${e.at}-${i}`}>
          <span className="t">{clock(e.at)}</span>
          <span className="k">{e.kind}</span>
          <span>{e.text}</span>
        </li>
      ))}
    </ul>
  )
}

export function Events({ d }: { d: Data }) {
  return (
    <>
      <Head title="Events" sub="switches, announcements, guards, saves" />
      <div className="card">{d.events.length ? <EventList items={d.events} /> : <span className="hint">Nothing happened yet.</span>}</div>
    </>
  )
}
