// A mux on tabs: the stations it carries with its capacity, its outputs as ready choices, the
// programme guide and data, linking, and the mux itself. And the page that makes a new mux in
// three steps: name and channel, stations, output.
import { ArrowDown, ArrowUp, Headphones, Plus, Trash2, TriangleAlert } from 'lucide-react'
import { useEffect, useState } from 'react'
import { CUS, CuMap, subchColor } from '../CuMap'
import { freshId, randomHex, useEd, type J, type Path } from '../cfgkit'
import { Detail, PageLayout, useDetails } from '../layout'
import { tuneListen, useListen } from '../listen'
import type { Data } from '../pages'
import type { LiveService, MuxView } from '../types'
import { AnnounceNow } from './announce'
import { liveOf } from './live'
import { CHANNELS, CODECS, DATA_KINDS, cuOf, dataOf, host, mapOf, nextSubch, partnerOfTake, planOf, stationOf, svcLabel, takeOf } from './model'
import { AddStationToMux, Gone, Head, LinkingByHand, NameRows, addData, type Go } from './pages'
import { OptionCards } from './station'
import { BitrateSel, Card, ChipsF, Danger, HexF, NumF, OptToggle, ProtSel, RatePad, Row, Seg, SegF, SelF, TextF, TogF, Toggle, putPad, riskyCarriage } from './ui'

export const MUX_TABS: [string, string][] = [
  ['stations', 'Stations'],
  ['mux', 'Mux'],
  ['outputs', 'Outputs'],
  ['epg', 'EPG and data'],
  ['linking', 'Linking'],
]

const hexText = (v: J) => (v == null || v === '' ? '' : typeof v === 'number' ? v.toString(16).toUpperCase() : String(v).replace(/^0x/i, '').toUpperCase())

/* ---------- outputs ---------- */

interface OutKind {
  kind: string
  name: string
  about: string
  make: (ports: Set<number>) => J
  /** what to set at the other end */
  how: (o: J) => string
  detail?: boolean
}

const freePort = (from: number, taken: Set<number>) => {
  let p = from
  while (taken.has(p)) p++
  return p
}
const portOf = (s?: string) => Number(String(s ?? '').match(/(\d+)\/?$/)?.[1] ?? NaN)
const here = () => location.hostname || 'this-host'

const OUTS: OutKind[] = [
  {
    kind: 'edi_tcp',
    name: 'odr-dabmod (EDI)',
    about: 'a modulator connects to DABforge and takes the mux as EDI over TCP',
    make: (t) => ({ listen: `0.0.0.0:${freePort(13000, t)}` }),
    how: (o) => `odr-dabmod: [input] transport=edi, source=tcp://${here()}:${portOf(o.listen)}`,
  },
  {
    kind: 'zmq',
    name: 'EasyDAB board (ZMQ)',
    about: 'ETI over ZeroMQ as ODR-DabMux sends it; the board or odr-dabmod connects',
    make: (t) => ({ bind: `tcp://*:${freePort(9100, t)}` }),
    how: (o) => `the board: TCP client to ${here()}, port ${portOf(o.bind)}, ZeroMQ on; odr-dabmod: source=zmq+tcp://${here()}:${portOf(o.bind)}`,
  },
  {
    kind: 'edi_udp',
    name: 'Modulator elsewhere (EDI over UDP)',
    about: 'DABforge sends EDI to an address, with PFT and FEC for a lossy link',
    make: () => ({ destination: '', pft: true, fec: 2 }),
    how: (o) => (o.destination ? `the receiver listens on UDP port ${portOf(o.destination)}` : 'type the address and port of the receiver'),
  },
  {
    kind: 'file',
    name: 'ETI recording',
    about: 'the mux written to a file on this server',
    make: () => ({ path: '/data/mux.eti' }),
    how: () => 'grows by about 0.25 MB a second',
  },
  {
    kind: 'eti_tcp',
    name: 'Raw ETI over TCP',
    about: 'for tools that take plain ETI frames',
    make: (t) => ({ listen: `0.0.0.0:${freePort(9201, t)}` }),
    how: (o) => `connect to ${here()}:${portOf(o.listen)}`,
    detail: true,
  },
]

const usedPorts = (cfg: J) => new Set<number>((cfg.mux ?? []).flatMap((m: J) => (m.output ?? []).map((o: J) => portOf(o.listen ?? o.bind))).filter((n: number) => !Number.isNaN(n)))

function OutputsTab({ p, m, d }: { p: Path; m: J; d: Data }) {
  const { cfg, set } = useEd()
  const running = d.muxes.find((x) => x.id === m.id)
  const details = useDetails()
  const outputs: J[] = m.output ?? []
  const stationSvcs = (m.service ?? []).filter((s: J) => s.station)
  const guardOptions: [string, string][] = stationSvcs.map((s: J) => [s.station, svcLabel(cfg, s)])
  return (
    <>
      <Card id="outputs" title="Outputs" note="Where the mux goes. Several can run at once.">
        {outputs.map((o, oi) => {
          const k = OUTS.find((x) => x.kind === o.kind)
          const op: Path = [...p, 'output', oi]
          return (
            <Row key={oi} label={k?.name ?? o.kind} hint={k?.how(o)}>
              <span className="set-inline">
                {(o.kind === 'edi_tcp' || o.kind === 'eti_tcp') && <TextF p={[...op, 'listen']} mono ph="0.0.0.0:13000" />}
                {o.kind === 'zmq' && <TextF p={[...op, 'bind']} mono ph="tcp://*:9100" />}
                {o.kind === 'zmq' && (
                  <label className="check" title="Time stamps for a single-frequency network (needs time stamps on, under Mux)">
                    SFN time <TogF p={[...op, 'metadata']} />
                  </label>
                )}
                {o.kind === 'edi_udp' && (
                  <>
                    <TextF p={[...op, 'destination']} mono ph="239.1.2.3:9000" />
                    <Detail>
                      <label className="check">
                        PFT <TogF p={[...op, 'pft']} />
                      </label>
                      <NumF p={[...op, 'fec']} ph="FEC" min={0} max={5} />
                    </Detail>
                  </>
                )}
                {o.kind === 'file' && <TextF p={[...op, 'path']} mono />}
                <button
                  className="icon bad"
                  title="Remove"
                  onClick={() =>
                    set(
                      [...p, 'output'],
                      outputs.filter((_, j) => j !== oi),
                    )
                  }
                >
                  <Trash2 size={15} />
                </button>
              </span>
            </Row>
          )
        })}
        {!outputs.length && <Row label="No output yet." hint={m.active ? 'The mux runs, but nothing receives it.' : undefined} />}
        {running && outputs.length > 0 && (
          <>
            {running.held && (
              <Row label="Nothing is sent: held by the silence guard" hint={`${heldNames(cfg, running.held.sources)} went silent; the outputs go on again after ${running.held.startAfterS} s of sound. Those connected wait, or give up and connect anew.`}>
                <span className="pill bad">held for {howLong(Math.max(0, Math.floor(Date.now() / 1000) - running.held.since))}</span>
              </Row>
            )}
            <Row label="Connected now" hint={running.clients.length ? 'who takes the TCP outputs' : 'nothing is connected to the TCP outputs'}>
              <span className={'pill ' + (running.clients.length && !running.held ? 'ok' : 'off')}>
                {running.clients.length} receiver{running.clients.length === 1 ? '' : 's'}
              </span>
            </Row>
            {running.clients.length > 0 && (
              <div className="set-row wide">
                <div className="tbl-wrap">
                  <table className="tbl clients-tbl">
                    <thead>
                      <tr>
                        <th>Address</th>
                        <th>Output</th>
                        <th>Connected for</th>
                        <th>Sent</th>
                      </tr>
                    </thead>
                    <tbody>
                      {[...running.clients]
                        .sort((a, b) => b.forS - a.forS)
                        .map((c) => {
                          const at = c.addr.lastIndexOf(':')
                          return (
                            <tr key={c.addr + c.output}>
                              <td className="mono" title={`from port ${c.addr.slice(at + 1)}`}>
                                {c.addr.slice(0, at)}
                                {/^(127\.|\[?::1)/.test(c.addr) && <span className="hint"> this machine</span>}
                              </td>
                              <td className="mono">{c.output.replace('0.0.0.0', '').replace('[::]', '')}</td>
                              <td className="num-steady">{howLong(c.forS)}</td>
                              <td className="num-steady">{megabytes(c.bytes)}</td>
                            </tr>
                          )
                        })}
                    </tbody>
                  </table>
                </div>
              </div>
            )}
          </>
        )}
        <div className="set-row wide">
          <div className="set-name">Add an output</div>
          <div className="opt-cards">
            {OUTS.filter((k) => !k.detail || details).map((k) => (
              <button key={k.kind} type="button" className="opt-card" onClick={() => set([...p, 'output'], [...outputs, { kind: k.kind, ...k.make(usedPorts(cfg)) }])}>
                <b>
                  <Plus size={14} /> {k.name}
                </b>
                <span>{k.about}</span>
              </button>
            ))}
          </div>
        </div>
      </Card>
      <Card id="guard" title="Silence guard" note="Stops the outputs of the whole mux while the stations are silent, e.g. when the studio link is down, and starts them again with the sound. To take only a silent station off the radios' list, set its time under Stations.">
        <Row label="Switch the outputs off when stations are silent">
          <OptToggle p={[...p, 'silence_guard']} make={() => ({ sources: stationSvcs.slice(0, 1).map((s: J) => s.station), stop_after_s: 300, start_after_s: 10 })} />
        </Row>
        {m.silence_guard && (
          <>
            <Row label="Stations watched" wide>
              <ChipsF p={[...p, 'silence_guard', 'sources']} options={guardOptions} />
            </Row>
            <Row label="Off when">
              <SegF
                p={[...p, 'silence_guard', 'when']}
                options={[
                  ['all', 'all are silent'],
                  ['any', 'any one is silent'],
                ]}
                def="all"
                opt
              />
            </Row>
            <div className="set-row wide">
              <div className="sentence">
                The outputs stop after <NumF p={[...p, 'silence_guard', 'stop_after_s']} min={1} /> s of silence and start again after <NumF p={[...p, 'silence_guard', 'start_after_s']} min={1} /> s of sound.
              </div>
            </div>
          </>
        )}
      </Card>
    </>
  )
}

/* ---------- stations ---------- */

const STATE: Record<string, [string, string]> = { starting: ['off', 'starting'], ok: ['ok', 'OK'], unstable: ['warn', 'errors'], silence: ['warn', 'silent'], no_data: ['bad', 'no data'] }

/** How a station is doing on the mux, in a word. */
function OnAir({ mon, ls }: { mon?: MuxView; ls?: LiveService }) {
  if (!mon) return <span className="hint">not watched</span>
  if (!mon.onAir) return <span className="pill bad">mux off air</span>
  if (!ls) return <span className="pill warn">not on air</span>
  const [kind, text] = STATE[ls.state] ?? ['off', ls.state]
  return (
    <span className={'pill ' + kind} title={ls.levelDb === null ? undefined : `level ${ls.levelDb.toFixed(0)} dB`}>
      {text}
    </span>
  )
}

/** A time that runs, said so that it does not change every second for long. */
/** The names of the stations a guard waits for. */
const heldNames = (cfg: J, ids: string[]) => ids.map((id) => ((cfg.station ?? []) as J[]).find((s) => s.id === id)?.label ?? id).join(', ')

const howLong = (s: number) => (s < 120 ? `${s} s` : s < 7200 ? `${Math.floor(s / 60)} min` : s < 172800 ? `${Math.floor(s / 3600)} h` : `${Math.floor(s / 86400)} days`)

/** An amount of data in whole megabytes, then gigabytes with one decimal. */
const megabytes = (b: number) => (b < 1e9 ? `${Math.floor(b / 1e6)} MB` : `${(b / 1e9).toFixed(1)} GB`)

function StationsTab({ mi, m, go, d }: { mi: number; m: J; go: Go; d: Data }) {
  const { cfg, set, apply } = useEd()
  const details = useDetails()
  const running = d.muxes.find((x) => x.id === m.id)
  // a station changes places with its neighbour: the place in the capacity and the sub-channel
  // number go with the place, not with the station
  const move = (a: number, b: number) =>
    apply((c) => {
      const list: J[] = c.mux[mi].service
      const ids = [list[a].subch_id, list[b].subch_id]
      ;[list[a], list[b]] = [list[b], list[a]]
      for (const [k, id] of [
        [a, ids[0]],
        [b, ids[1]],
      ] as [number, number | undefined][]) {
        if (id === undefined) delete list[k].subch_id
        else list[k].subch_id = id
      }
    })
  const p: Path = ['mux', mi]
  const plan = planOf(m, cfg)
  const map = mapOf(plan)
  const color = subchColor(map)
  const free = CUS - map.reduce((n, s) => n + s.size, 0)
  // what the mux carries: stations of ours, then those partners send (the order in the capacity)
  const carried: { s: J; si: number }[] = (m.service ?? []).map((s: J, si: number) => ({ s, si }))
  const own = carried.filter(({ s }) => s.station)
  const svcs = [...own, ...carried.filter(({ s }) => s.take)]
  const taken: J[] = ((cfg.partner ?? []) as J[]).flatMap((x) => (x.take ?? []) as J[])
  const freeTakes = taken.filter((t) => !svcs.some(({ s }) => s.take === t.id))
  const [pick, setPick] = useState('')
  const chosen = freeTakes.some((t) => t.id === pick) ? pick : freeTakes[0]?.id
  return (
    <>
      <Card id="capacity" title="Capacity" right={<span className="hint">{free >= 0 ? `room for ${Math.floor(free / 72)} more at 96 kbps, standard protection` : `${-free} CU too many`}</span>}>
        <div className="set-row wide">
          <CuMap
            subchannels={map}
            planned={null}
            sel={null}
            onPick={(id) => {
              const e = plan.find((x) => x.subch === id)
              if (e?.si !== undefined) go(`muxes/${mi}/svc/${e.si}`)
              else if (e?.xi !== undefined) go(`muxes/${mi}/data/${e.xi}`)
              else if (e?.key === 'spi') go(`muxes/${mi}/epg`)
              else if (e?.key.startsWith('t')) go('exchange')
            }}
          />
        </div>
      </Card>
      <Card
        id="stations"
        title="Stations"
        note={`What the mux carries: your stations, with their bitrate and protection set here for this mux${taken.length ? ', and stations of partners, which come encoded (their bitrate is theirs to set)' : ''}. Listed off takes a station off the radios' list and keeps its place in the mux; like every change here it goes on air with Apply.`}
      >
        <div className="set-row wide">
          <div className="tbl-wrap">
            <table className="tbl">
              <thead>
                <tr>
                  {details && <th title="The order in the capacity; a station that moves takes the sub-channel number of its new place">Place</th>}
                  <th>Station</th>
                  <th title="The bitrate of the sub-channel, and under it the rate of text and slides (PAD), which comes out of the sound. AAC-LC has 50 audio frames a second, HE-AAC 25, so the same PAD bytes cost AAC-LC twice as much; set in kbps, the bytes follow the codec. A smaller PAD: more sound, smaller slides of a lower quality.">Bitrate, PAD</th>
                  <th title="Protection of the sub-channel; under it whether radios list the station (off: no longer listed, its place in the mux stays reserved and its sound keeps going out).">Protection, listed</th>
                  {details && <th>Codec</th>}
                  <th title="Sub-channel number, 0..63, unique on the mux. Empty: the next free one, written down when the config is saved.">Sub-ch</th>
                  {details && <th>CU</th>}
                  <th title="Seconds without sound after which the station leaves the radios' list on its own (its place in the mux stays, the others play on); it comes back with its sound. For a station of a partner its sound is heard as it comes in.">Off if silent</th>
                  <th>On air</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {svcs.map(({ s, si }) => {
                  const sp: Path = [...p, 'service', si]
                  const e = plan.find((x) => (s.take ? x.key === `t${si}` : x.si === si))
                  const k = own.findIndex((x) => x.si === si)
                  const st = s.station ? stationOf(cfg, s.station) : undefined
                  const t = s.take ? takeOf(cfg, s.take) : undefined
                  const from = s.take ? partnerOfTake(cfg, s.take) : undefined
                  const bitrate = s.take ? (t?.bitrate ?? 0) : (s.bitrate ?? 96)
                  const risky = !s.take && riskyCarriage(bitrate, s.protection ?? '3-A', s.codec)
                  const key = s.id || s.station || s.take
                  const now = running?.services.find((x) => x.id === key)
                  return (
                    <tr key={si}>
                      {details && (
                        <td className="move-cell">
                          {k >= 0 && (
                            <>
                              <button type="button" className="icon" title="Earlier in the mux" disabled={k === 0} onClick={() => move(si, own[k - 1].si)}>
                                <ArrowUp size={15} />
                              </button>
                              <button type="button" className="icon" title="Later in the mux" disabled={k === own.length - 1} onClick={() => move(si, own[k + 1].si)}>
                                <ArrowDown size={15} />
                              </button>
                            </>
                          )}
                        </td>
                      )}
                      <td>
                        <button type="button" className="tbl-name" onClick={() => (s.take ? go('exchange') : st ? go(`stations/${(cfg.station ?? []).indexOf(st)}`) : undefined)}>
                          <span className="dot" style={{ background: color(e?.subch ?? null) }} />
                          <span className="nm" title={svcLabel(cfg, s)}>
                            {svcLabel(cfg, s)}
                          </span>
                        </button>
                        {s.take && t && (
                          <div className="tbl-under" title="Sent by a partner as they encoded it: their sound, text and slides. Set up in Exchange.">
                            <span className="badge">from {from?.name || from?.id}</span>
                          </div>
                        )}
                        {s.take && !t && (
                          <div className="tbl-under">
                            <span className="badge bad">no partner gives it any more</span>
                          </div>
                        )}
                        {s.station && !st && (
                          <div className="tbl-under">
                            <span className="badge bad">no such station</span>
                          </div>
                        )}
                        {details && st?.inputs?.[0] && <div className="hint">{host(st.inputs[0])}</div>}
                      </td>
                      <td>
                        {s.take ? (
                          <span className="set-value" title="As the partner sends it">
                            {bitrate} kbps
                          </span>
                        ) : (
                          <RatePad s={s} bitrate={bitrate} onRate={(n) => set([...sp, 'bitrate'], n)} onPad={(v) => apply((c) => putPad(c.mux[mi].service[si], v))} />
                        )}
                      </td>
                      <td className="prot-cell">
                        <div className="prot-listed">
                          <span>
                            <ProtSel value={s.protection ?? '3-A'} onChange={(v) => set([...sp, 'protection'], v)} />
                            {risky && (
                              <span className="warn-mark-icon" title="Above 160 kbps with protection 1-A some radios do not play the station.">
                                <TriangleAlert size={16} />
                              </span>
                            )}
                          </span>
                          <Toggle on={s.enabled !== false} label="On the radio list" onChange={(b) => set([...sp, 'enabled'], b ? undefined : false)} />
                        </div>
                      </td>
                      {details && <td>{s.take ? <span className="hint">as sent</span> : <SelF p={[...sp, 'codec']} options={CODECS} def="auto" opt />}</td>}
                      <td className="narrow-num">
                        <NumF p={[...sp, 'subch_id']} ph={e?.subch !== undefined && e?.subch !== null ? String(e.subch) : 'auto'} min={0} max={63} />
                      </td>
                      {details && <td className="num-cell">{e ? cuOf(e) : 0}</td>}
                      <td className="mid-num">
                        <NumF p={[...sp, 'hide_when_silent_s']} unit="s" ph="never" min={1} />
                      </td>
                      <td className="onair-cell">
                        <OnAir {...liveOf(cfg, d, m, s)} />
                        {now && !now.signalled && <div className="hint warn-text">off the list{now.reason === 'no audio' ? `: silent${now.noAudioS !== null ? ` ${howLong(now.noAudioS)}` : ''}` : now.reason && now.reason !== 'off' ? `: ${now.reason}` : ''}</div>}
                      </td>
                      <td className="row-tools">
                        {s.take ? (
                          <button className="btn" onClick={() => go('exchange')}>
                            Exchange
                          </button>
                        ) : (
                          <button className="btn" onClick={() => go(`muxes/${mi}/svc/${si}`)}>
                            More
                          </button>
                        )}
                        <button
                          className="icon bad"
                          title={s.take ? 'Take it off this mux (it stays set up in Exchange)' : 'Take the station off this mux (the station itself stays)'}
                          onClick={() =>
                            apply((c) => {
                              const x = c.mux[mi]
                              x.service.splice(si, 1)
                              if (s.station && x.silence_guard) x.silence_guard.sources = (x.silence_guard.sources ?? []).filter((v: string) => v !== s.station)
                            })
                          }
                        >
                          <Trash2 size={15} />
                        </button>
                      </td>
                    </tr>
                  )
                })}
              </tbody>
            </table>
          </div>
          {!svcs.length && <div className="hint">No station on this mux yet.</div>}
        </div>
        <Row label="Add a station">
          <AddStationToMux mi={mi} go={go} />
        </Row>
        {taken.length > 0 &&
          (freeTakes.length > 0 ? (
            <Row label="Add a station of a partner" hint="As they send it: their sound, text and slides. Set up in Exchange.">
              <span className="set-inline">
                <select value={chosen} onChange={(ev) => setPick(ev.target.value)}>
                  {freeTakes.map((t) => (
                    <option key={t.id} value={t.id}>
                      {t.label || t.id} ({t.bitrate} kbps)
                    </option>
                  ))}
                </select>
                <button type="button" className="btn primary" onClick={() => apply((c) => void (c.mux[mi].service = [...(c.mux[mi].service ?? []), { take: chosen, protection: '3-A', subch_id: nextSubch(c.mux[mi], c) }]))}>
                  <Plus size={15} /> Add
                </button>
              </span>
            </Row>
          ) : (
            <Row label="Every station of a partner is on this mux." hint="More are set up in Exchange.">
              <button type="button" className="btn" onClick={() => go('exchange')}>
                Exchange
              </button>
            </Row>
          ))}
      </Card>
    </>
  )
}

/* ---------- EPG and data ---------- */

interface GuidePreview {
  /** the document on the web */
  xml: string
  /** the document as it goes out on air */
  xmlAir?: string
  gaps: string[]
  stations: number
  radiodns?: { label: string; found: string | null }[]
  logos: { name: string; width: number; height: number; bytes: number }[]
  bytes: number
  round_s: number
}

/** XML with its tags, attribute names and values in colours. */
function XmlView({ xml }: { xml: string }) {
  const esc = xml.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  // one pass, so the marks put in are not marked again
  const html = esc.replace(/(&lt;\/?)([\w:?]+)|([\w:]+)=("[^"]*")/g, (_m, open, tag, attr, val) =>
    tag ? `${open}<span class="x-tag">${tag}</span>` : `<span class="x-attr">${attr}</span>=<span class="x-val">${val}</span>`,
  )
  return <pre className="xml-view" dangerouslySetInnerHTML={{ __html: html }} />
}

/** The programme guide DABforge makes from the stations of the mux. */
function GuideCard({ mi, m }: { mi: number; m: J }) {
  // which document is shown: the one on air, or the one on the web (it names a larger logo too)
  const [web, setWeb] = useState(false)
  const { cfg, set, apply } = useEd()
  const setAt2 = (path: Path, key: string, v: J) => set([...path, key], v)
  const p: Path = ['mux', mi, 'spi']
  const [pre, setPre] = useState<GuidePreview | null>(null)
  const body = m.spi ? JSON.stringify({ config: cfg, mux: m.id }) : ''
  useEffect(() => {
    if (!body) return setPre(null)
    const t = setTimeout(async () => {
      try {
        const r = await fetch('./api/spi/preview', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body })
        if (r.ok) setPre((await r.json()) as GuidePreview)
      } catch {
        /* the last preview stays */
      }
    }, 500)
    return () => clearTimeout(t)
  }, [body])
  const sizes = pre ? [...new Set(pre.logos.map((l) => `${l.width}x${l.height}`))] : []
  return (
    <Card
      id="guide"
      title="Service and Programme Information (SPI)"
      note="Names, descriptions and logos of the stations, for radios that show them."
      right={
        <Toggle
          on={!!m.spi}
          label="Service and Programme Information"
          onChange={(b) =>
            apply((c) => {
              const x = c.mux[mi]
              if (!b) {
                delete x.spi
                return
              }
              // a data service that carried a guide from a file gives its place, number and name
              const spi: J = { bitrate: 16 }
              const subs: J[] = x.subchannel ?? []
              const svcs: J[] = x.service ?? []
              const si = svcs.findIndex((v) => !v.station && (v.component ?? []).some((k: J) => (k.user_apps ?? []).includes('spi')))
              const sub = si >= 0 ? subs.find((u) => (svcs[si].component ?? []).some((k: J) => k.subchannel === u.id)) : undefined
              if (si >= 0 && sub && sub.input?.kind === 'file') {
                Object.assign(spi, {
                  bitrate: [8, 16, 24, 32, 48, 64].includes(sub.bitrate) ? sub.bitrate : 16,
                  subch_id: sub.subch_id,
                  ...(sub.protection && sub.protection !== '3-A' ? { protection: sub.protection } : {}),
                  ...(svcs[si].sid ? { sid: svcs[si].sid } : {}),
                  ...(svcs[si].label ? { label: svcs[si].label } : {}),
                  ...(svcs[si].short_label ? { short_label: svcs[si].short_label } : {}),
                })
                x.subchannel = subs.filter((u) => u !== sub)
                x.service = svcs.filter((_, k) => k !== si)
                if (!x.subchannel.length) delete x.subchannel
              }
              x.spi = spi
            })
          }
        />
      }
    >
      {m.spi ? (
        <>
          <div className="set-row wide">
            <OptionCards
              value={m.spi.source === 'radiodns' ? 'radiodns' : 'local'}
              options={[
                ['local', 'Local generator', 'DABforge makes it from what it knows: the names, descriptions and logos of its stations'],
                ['radiodns', 'From RadioDNS', 'what each station publishes for itself is looked up first; a station that publishes nothing gets the local data'],
              ]}
              onChange={(v) => setAt2(p, 'source', v === 'radiodns' ? 'radiodns' : undefined)}
            />
            {m.spi.source === 'radiodns' && pre?.radiodns && (
              <div className="guide-check guide-found">
                {pre.radiodns.map((r) => (
                  <div key={r.label}>
                    <span className={r.found ? 'ok-mark' : 'warn-mark'}>{r.found ? '✓' : '·'}</span>
                    {r.label}: {r.found ? `published at ${r.found}` : 'nothing published, the local data is sent'}
                  </div>
                ))}
              </div>
            )}
          </div>
          <Row label="Originator" hint="the name receivers show as the source of the guide">
            <TextF p={[...p, 'originator']} opt ph={m.label} max={64} />
          </Row>
          <Row
            label="Logo sizes"
            hint={
              m.spi.all_logos ? (
                <span className="warn-text">112x32 and 128x128 are sent too: some receivers have trouble with them</span>
              ) : (
                'on air: the two every receiver takes'
              )
            }
          >
            <Seg
              value={m.spi.all_logos ? 'all' : 'basic'}
              options={[
                ['basic', '32x32 and 320x240'],
                ['all', 'All four'],
              ]}
              onChange={(v) => setAt2(p, 'all_logos', v === 'all' ? true : undefined)}
            />
          </Row>
          <Row label="Data rate" hint={pre ? `one round of the guide (${Math.round(pre.bytes / 1024)} kB) takes about ${pre.round_s} s` : 'more sends the logos round faster'}>
            <SelF p={[...p, 'bitrate']} options={[8, 16, 24, 32, 48, 64].map((n) => [n, `${n} kbps`])} num />
          </Row>
          <Detail>
            <Row label="Language" hint="of the names and descriptions, e.g. en, de, pl">
              <TextF p={[...p, 'language']} opt ph="en" max={5} />
            </Row>
            <Row label="Protection">
              <SelF p={[...p, 'protection']} options={[['1-A', '1-A strongest'], ['2-A', '2-A strong'], ['3-A', '3-A standard'], ['4-A', '4-A light']]} def="3-A" opt />
            </Row>
            <Row label="Sub-channel number" hint="0..63; the highest free one when left out">
              <NumF p={[...p, 'subch_id']} ph="auto" min={0} max={63} />
            </Row>
            <Row label="Service id (SId)" hint="of the data service that carries the guide">
              <HexF p={[...p, 'sid']} opt ph="auto" />
            </Row>
            <Row label="Name of the data service" hint="as radios list it, and its short form">
              <span className="set-inline">
                <TextF p={[...p, 'label']} opt ph="Programme Guide" max={16} />
                <TextF p={[...p, 'short_label']} opt ph="Guide" max={8} />
              </span>
            </Row>
          </Detail>
          {pre && (
            <div className="set-row wide">
              <div className="guide-check">
                <div>
                  <span className="ok-mark">✓</span>
                  {pre.stations} station{pre.stations === 1 ? '' : 's'}, {pre.logos.length} logo{pre.logos.length === 1 ? '' : 's'}
                  {sizes.length ? ` in ${sizes.join(' and ')}` : ''}
                </div>
                {pre.gaps.map((g) => (
                  <div key={g}>
                    <span className="warn-mark">!</span>
                    {g}
                  </div>
                ))}
                <div className="hint">
                  Missing descriptions and logos are filled in at each station (Identity). On the web for radios with internet, once applied:{' '}
                  <a href={`./spi/${encodeURIComponent(m.id)}/SI.xml`} target="_blank" rel="noreferrer">
                    /spi/{m.id}/SI.xml
                  </a>
                </div>
              </div>
              <div className="xml-pick">
                <Seg
                  value={web ? 'web' : 'air'}
                  options={[
                    ['air', 'Sent on air'],
                    ['web', 'On the web'],
                  ]}
                  onChange={(v) => setWeb(v === 'web')}
                />
              </div>
              <XmlView xml={web ? pre.xml : (pre.xmlAir ?? pre.xml)} />
            </div>
          )}
        </>
      ) : (
        <Row label="Not sent." hint="Switch it on and radios show the logos and descriptions of the stations." />
      )}
    </Card>
  )
}

function EpgTab({ mi, m, go }: { mi: number; m: J; go: Go }) {
  const { apply } = useEd()
  const data = dataOf(m)
  return (
    <>
    <GuideCard mi={mi} m={m} />
    <Card id="data" title="Data services" note="Sub-channels that carry data: the Service and Programme Information made above, a guide from another generator, news from RSS feeds.">
      {m.spi && (
        <Row label={m.spi.label || 'Programme Guide'} hint={`made by DABforge (Service and Programme Information above), ${m.spi.bitrate ?? 16} kbps, packet mode`}>
          <span className="pill ok plain">set up by itself</span>
        </Row>
      )}
      {data.map(({ xi, sub, svc }) => (
        <Row key={xi} label={svc?.label ?? sub.id} hint={`${DATA_KINDS.find((k) => k[0] === sub.kind)?.[1] ?? sub.kind}, ${sub.bitrate} kbps, sub-channel ${sub.subch_id}${svc ? '' : ', no service'}`}>
          <button className="btn" onClick={() => go(`muxes/${mi}/data/${xi}`)}>
            Settings
          </button>
        </Row>
      ))}
      <div className="set-row wide">
        <div className="set-name">Add a data service</div>
        <div className="opt-cards">
          <button type="button" className="opt-card" onClick={() => addData(apply, mi, 'file', go)}>
            <b>
              <Plus size={14} /> Packet data from a file
            </b>
            <span>a programme guide (SPI) made by another generator</span>
          </button>
          <button type="button" className="opt-card" onClick={() => addData(apply, mi, 'journaline', go)}>
            <b>
              <Plus size={14} /> News (Journaline)
            </b>
            <span>text news from RSS feeds, for radios that show them</span>
          </button>
        </div>
      </div>
    </Card>
    </>
  )
}

/* ---------- linking ---------- */

function LinkingTab({ mi, m, go, d }: { mi: number; m: J; go: Go; d: Data }) {
  const { cfg } = useEd()
  const p: Path = ['mux', mi]
  // the mux as it runs here: announcements are started on it
  const live = d.muxes.find((x) => x.id === m.id)
  const rows = ((m.service ?? []) as J[])
    .filter((s) => s.station)
    .map((s) => {
      const st = stationOf(cfg, s.station)
      if (!st) return null
      const fm: string[] = (st.fm ?? []).map((f: J) => `${Number(f.mhz).toFixed(1)} MHz`)
      const own: string[] = ((cfg.mux ?? []) as J[]).filter((o) => o.id !== m.id && (o.service ?? []).some((x: J) => x.station === st.id)).map((o) => `${o.label || o.id}${o.channel ? ` (${o.channel})` : ', no channel set'}`)
      const others: string[] = ((st.also_on ?? []) as J[]).map((a) => {
        const o = ((cfg.other_mux ?? []) as J[]).find((x) => x.id === a.mux)
        return o ? `${o.label}${o.channel ? ` (${o.channel})` : ''}` : a.mux
      })
      return { st, fm, muxes: [...own, ...others] }
    })
    .filter((r): r is { st: J; fm: string[]; muxes: string[] } => r !== null)
  const linked = rows.filter((r) => r.fm.length || r.muxes.length)
  const manual = (m.linkage_set ?? []).length + (m.frequency_info ?? []).length + (m.other_service ?? []).length
  const { set } = useEd()
  const byHand = m.manual_linking === true
  // next to what comes from the stations: shown when there is some, or when asked for
  const [more, setMore] = useState(false)
  return (
    <>
      <Card id="linking" title="Linking" note="Radios are told where else each station is, so they can follow it when this mux fades.">
        <div className="set-row wide">
          <OptionCards
            value={byHand ? 'hand' : 'auto'}
            options={[
              ['auto', 'From the stations (recommended)', 'you enter FM and other muxes once at each station, DABforge fills the linking in for every mux'],
              ['hand', 'By hand', 'only what you write out here: linkage sets, frequency lists, services on other muxes'],
            ]}
            onChange={(v) => set([...p, 'manual_linking'], v === 'hand' ? true : undefined)}
          />
        </div>
        {!byHand && (
          <>
            {linked.map(({ st, fm, muxes }) => (
              <Row
                key={st.id}
                label={st.label || st.id}
                hint={[fm.length ? `FM ${fm.join(', ')}` : '', muxes.length ? `also on ${muxes.join(', ')}` : ''].filter(Boolean).join('; ')}
                onClick={() => go(`stations/${(cfg.station ?? []).indexOf(st)}`)}
              >
                <span className="hint">edit at the station</span>
              </Row>
            ))}
            {!linked.length && <Row label="No station of this mux has other frequencies yet." hint="Open a station, section Frequencies: FM, other muxes." />}
            <Row label="Other muxes do not point radios here" hint="a test mux: the other muxes that carry the same stations do not name this one; this one still names them">
              <TogF p={[...p, 'hidden_from_linking']} />
            </Row>
            <Detail>
              <Row label="More, written out by hand" hint="sent next to what comes from the stations (FIG 0/6, 0/21, 0/24)">
                <button className="btn" onClick={() => setMore(!more)}>
                  {more ? 'Hide' : `Show (${manual})`}
                </button>
              </Row>
            </Detail>
          </>
        )}
        {byHand && (
          <div className="set-row wide">
            <div className="hint">
              Easier: enter the frequencies at each station (Stations, section Frequencies) and choose "From the stations". Then every mux that carries a station gets its linking, and nothing has to be kept in step by hand.
            </div>
          </div>
        )}
        {byHand && !manual && <Row label="Nothing written out yet" hint="radios are told nothing until a linkage set or a frequency list is added below" />}
      </Card>
      {(byHand || more) && <LinkingByHand mi={mi} />}
      <Card id="announcements" title="Announcements" note="Traffic, news and other announcements that switch radios to the station that carries them.">
        <Row label="Announcement clusters" hint="which stations take which announcements (FIG 0/18)">
          <button className="btn" onClick={() => go(`muxes/${mi}/ann`)}>
            Edit ({(m.announcement ?? []).length})
          </button>
        </Row>
        <Row label="Alarm announcements possible" hint="radios may switch to an alarm on this mux">
          <TogF p={[...p, 'alarm']} />
        </Row>
      </Card>
      {live && <AnnounceNow m={m} live={live} />}
    </>
  )
}

/* ---------- the mux itself ---------- */

/** A mux that runs elsewhere: the EDI output it is watched at, compared with this config. */
function WatchedAt({ m }: { m: J }) {
  const { cfg, apply } = useEd()
  const mons: J[] = cfg.monitor ?? []
  const k = mons.findIndex((x) => x.mux === m.id)
  return (
    <Row label="Watched at" hint="host:port of its EDI over TCP output: what is on air there is compared with this page; empty: not watched">
      <input
        type="text"
        className="mono"
        value={k >= 0 ? (mons[k].edi ?? '') : ''}
        placeholder="host:port"
        spellCheck={false}
        onChange={(e) =>
          apply((c) => {
            const v = e.target.value.trim().replace(/^tcp:\/\//, '')
            const list: J[] = c.monitor ?? []
            const i = list.findIndex((x) => x.mux === m.id)
            if (!v) {
              if (i >= 0) list.splice(i, 1)
            } else if (i >= 0) list[i].edi = v
            else c.monitor = [...list, { id: freshId(m.id, list), edi: v, mux: m.id, decode_audio: true }]
          }, `watched-${m.id}`)
        }
      />
    </Row>
  )
}

function ChannelSel({ p }: { p: Path }) {
  return <SelF p={p} options={CHANNELS.map((c) => [c, c])} none="not set" />
}

function MuxTab({ mi, m, go }: { mi: number; m: J; go: Go }) {
  const { apply } = useEd()
  const p: Path = ['mux', mi]
  const remove = () => {
    if (!confirm(`Remove the mux "${m.label}" from the config? Its stations stay.`)) return
    apply((c) => void c.mux.splice(mi, 1))
    go('muxes')
  }
  return (
    <>
      <Card id="mux" title="Mux" note="How radios list the mux, and where it is on air.">
        <NameRows p={p} what="Mux name" />
        <Row label="Channel" hint="where it is transmitted; told to radios by the other muxes that carry the same stations">
          <ChannelSel p={[...p, 'channel']} />
        </Row>
        <Row label="Mux id (EId)" hint="4 hex digits, the first one is the country">
          <HexF p={[...p, 'eid']} />
        </Row>
        <Row label="Country code (ECC)" hint="with the first digit of the id it names the country">
          <HexF p={[...p, 'ecc']} digits={2} />
        </Row>
        <Row label="Run it here" hint="off: only described here, e.g. a mux run by other software and watched on air">
          <TogF p={[...p, 'active']} />
        </Row>
        {!m.active && <WatchedAt m={m} />}
        <Detail>
          <Row label="Local time" hint="auto, or hours ahead of UTC like +1">
            <TextF p={[...p, 'local_time_offset']} opt ph="auto" />
          </Row>
          <Row label="Time stamps (TIST)" hint="for a single-frequency network, or the same moment on several muxes">
            <TogF p={[...p, 'tist']} />
          </Row>
          <Row
            label="Countries of stations of other countries: carousel (experimental)"
            hint="off (standard): FIG 0/9 names the country of as many as fit (6 to 9), the others go as of this mux's country. On: all of them, in FIG 0/9 sent in turn. Not in EN 300 401 and not tested on radios: checked only with MagicDAB and libdabsdr (AbracaDABra), which gather the parts"
          >
            <TogF p={[...p, 'fig0_9_carousel']} />
          </Row>
          {m.tist && (
            <Row label="Time stamp offset">
              <NumF p={[...p, 'tist_offset_ms']} unit="ms" ph="0" />
            </Row>
          )}
          {m.tist && (
            <Row label="TAI - UTC" hint="37 since 2017; after a leap second one more, taken at the next start of the mux">
              <NumF p={[...p, 'tai_utc_s']} unit="s" ph="37" min={1} max={100} />
            </Row>
          )}
          <Row label="Management port" hint="the management port of an imported ODR-DabMux config: kept and checked against the other ports, nothing answers on it">
            <NumF p={[...p, 'management_port']} ph="off" min={1} max={65535} />
          </Row>
        </Detail>
      </Card>
      <Danger label="Remove the mux" hint="its stations stay" button="Remove" onClick={remove} />
    </>
  )
}

export function MuxPage({ mi, tab, go, d }: { mi: number; tab: string; go: Go; d: Data }) {
  const { cfg } = useEd()
  const listen = useListen()
  const m = cfg.mux?.[mi]
  if (!m) return <Gone go={go} />
  const cur = MUX_TABS.some(([k]) => k === tab) ? tab : 'stations'
  const mon = d.monitors.find((x) => x.configMux === m.id)
  const running = d.muxes.find((x) => x.id === m.id)
  const held = running?.held
  const stations = (m.service ?? []).filter((s: J) => s.station || s.take).length
  const used = mapOf(planOf(m, cfg)).reduce((n, s) => n + s.size, 0)
  const sections: Record<string, [string, string][]> = {
    stations: [
      ['capacity', 'Capacity'],
      ['stations', 'Stations'],
    ],
    outputs: [
      ['outputs', 'Outputs'],
      ['guard', 'Silence guard'],
    ],
    epg: [
      ['guide', 'Programme guide'],
      ['data', 'Data services'],
    ],
    linking: [
      ['linking', 'Linking'],
      ['announcements', 'Announcements'],
      ['announce-now', 'On air now'],
    ],
    mux: [['mux', 'Mux']],
  }
  return (
    <>
      <Head
        title={m.label || m.id}
        pills={
          <>
            {held ? (
              <span className="pill bad" title={`the silence guard holds the outputs: ${heldNames(cfg, held.sources)} went silent`}>
                Held: {heldNames(cfg, held.sources)} silent
              </span>
            ) : (
              mon && <span className={'pill ' + (mon.onAir ? 'ok' : 'bad')}>{mon.onAir ? 'On air' : 'Off air'}</span>
            )}
            {m.channel && <span className="pill off plain">{m.channel}</span>}
            <span className="pill off plain mono">EId {hexText(m.eid)}</span>
            <span className="pill off plain" title={running?.engine === 'odr' ? 'ODR-DabMux makes the multiplex; DABforge runs it and feeds it' : undefined}>
              {!m.active ? 'watched only' : running?.engine === 'odr' ? 'runs here, ODR-DabMux' : running?.engine === 'builtin' ? 'runs here, own mux' : 'runs here'}
            </span>
          </>
        }
        sub={`${stations} station${stations === 1 ? '' : 's'}, ${used} of ${CUS} CU`}
        back={['Muxes', () => go('muxes')]}
        right={
          listen?.set && (
            <a className="btn" href="./listen/" target="_blank" rel="noreferrer" onClick={() => void tuneListen(listen.channels[m.id])} title={listen.up ? `In the receiver beside DABforge${listen.channels[m.id] ? `: this mux is on channel ${listen.channels[m.id]}` : ''}` : 'The receiver does not answer yet'}>
              <Headphones size={15} /> Listen
            </a>
          )
        }
      />
      {mon && mon.diff.length > 0 && (
        <div className="banner warn">
          On air differs from this config (saved but not applied yet, or another mux at that address):
          <ul className="diff-list">
            {mon.diff.map((x, i) => (
              <li key={i}>{x}</li>
            ))}
          </ul>
        </div>
      )}
      <div className="tabs-line">
        <Seg value={cur} options={MUX_TABS} onChange={(k) => go(`muxes/${mi}/${k}`)} />
      </div>
      <PageLayout sections={sections[cur]}>
        {cur === 'stations' && <StationsTab mi={mi} m={m} go={go} d={d} />}
        {cur === 'outputs' && <OutputsTab p={['mux', mi]} m={m} d={d} />}
        {cur === 'epg' && <EpgTab mi={mi} m={m} go={go} />}
        {cur === 'linking' && <LinkingTab mi={mi} m={m} go={go} d={d} />}
        {cur === 'mux' && <MuxTab mi={mi} m={m} go={go} />}
      </PageLayout>
    </>
  )
}

/* ---------- a new mux in three steps ---------- */

export function NewMuxPage({ go }: { go: Go }) {
  const { cfg, apply } = useEd()
  const [label, setLabel] = useState('')
  const [channel, setChannel] = useState('')
  const [eid, setEid] = useState(() => randomHex(2).toUpperCase())
  const [picked, setPicked] = useState<Record<string, { bitrate: number; protection: string }>>({})
  const [out, setOut] = useState('edi_tcp')
  const stations: J[] = cfg.station ?? []
  const used = Object.values(picked).reduce((n, c) => n + cuOf(c), 0)
  const ok = label.trim() !== '' && eid.length === 4 && used <= CUS
  const create = () => {
    const mi = (cfg.mux ?? []).length
    apply((c) => {
      const k = OUTS.find((x) => x.kind === out)
      const m: J = {
        id: freshId(label.trim().toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'mux', c.mux ?? []),
        active: true,
        eid: `0x${eid}`,
        ecc: (c.mux ?? [])[0]?.ecc ?? '0xE1',
        label: label.trim().slice(0, 16),
        short_label: label.trim().slice(0, 8).trim(),
        ...(channel ? { channel } : {}),
        spi: { bitrate: 16 },
        service: [],
        output: k ? [{ kind: k.kind, ...k.make(usedPorts(c)) }] : [],
      }
      for (const [id, car] of Object.entries(picked)) m.service.push({ station: id, bitrate: car.bitrate, protection: car.protection, subch_id: nextSubch(m, c) })
      c.mux = [...(c.mux ?? []), m]
    })
    go(`muxes/${mi}`)
  }
  return (
    <>
      <Head title="New mux" sub="Three steps; everything can be changed afterwards." back={['Muxes', () => go('muxes')]} />
      <Card title="1. Name and channel">
        <Row label="Mux name" hint="up to 16 characters, as radios list it">
          <input type="text" value={label} maxLength={16} placeholder="City DAB" onChange={(e) => setLabel(e.target.value)} />
        </Row>
        <Row label="Channel" hint="where it will be transmitted; may be set later">
          <select value={channel} onChange={(e) => setChannel(e.target.value)}>
            <option value="">not set</option>
            {CHANNELS.map((c) => (
              <option key={c} value={c}>
                {c}
              </option>
            ))}
          </select>
        </Row>
        <Row label="Mux id (EId)" hint="4 hex digits given by your regulator; a made-up one is filled in">
          <span className="hex">
            <span className="hex-pre">0x</span>
            <input type="text" className="mono" value={eid} size={5} maxLength={4} onChange={(e) => setEid(e.target.value.replace(/[^0-9a-f]/gi, '').toUpperCase())} />
          </span>
        </Row>
      </Card>
      <Card title="2. Stations" right={<span className={'hint' + (used > CUS ? ' warn-text' : '')}>{used} of {CUS} CU</span>}>
        {stations.map((st) => {
          const car = picked[st.id]
          return (
            <div key={st.id} className="set-row freq-row">
              <label className="tick">
                <input
                  type="checkbox"
                  checked={!!car}
                  onChange={(e) => {
                    const next = { ...picked }
                    if (e.target.checked) next[st.id] = { bitrate: 96, protection: '3-A' }
                    else delete next[st.id]
                    setPicked(next)
                  }}
                />
                <span className="set-label">
                  <span className="set-name">{st.label || st.id}</span>
                  <span className="hint">{car ? `${cuOf(car)} CU` : host(st.inputs?.[0]) ?? 'no stream yet'}</span>
                </span>
              </label>
              {car && (
                <span className="set-inline">
                  <BitrateSel value={car.bitrate} onChange={(n) => setPicked({ ...picked, [st.id]: { ...car, bitrate: n } })} />
                  <ProtSel value={car.protection} onChange={(v) => setPicked({ ...picked, [st.id]: { ...car, protection: v } })} />
                </span>
              )}
            </div>
          )
        })}
        {!stations.length && <Row label="No station yet." hint="The mux can be made empty; add stations later." />}
      </Card>
      <Card title="3. Output" note="Where the mux goes first. More can be added later.">
        <div className="set-row wide">
          <div className="opt-cards">
            {[...OUTS.filter((k) => !k.detail), { kind: '', name: 'None yet', about: 'decide later' }].map((k) => (
              <button key={k.kind} type="button" role="radio" aria-checked={out === k.kind} className={'opt-card' + (out === k.kind ? ' on' : '')} onClick={() => setOut(k.kind)}>
                <b>{k.name}</b>
                <span>{k.about}</span>
              </button>
            ))}
          </div>
        </div>
      </Card>
      <div className="wizard-foot">
        <button className="btn quiet" onClick={() => go('muxes')}>
          Cancel
        </button>
        <button className="btn primary" disabled={!ok} onClick={create}>
          Make the mux
        </button>
      </div>
    </>
  )
}

/** Muxes of other operators the stations name: their name, channel and id in one place. */
export function OtherMuxesCard() {
  const { cfg, apply } = useEd()
  const all: J[] = cfg.other_mux ?? []
  if (!all.length) return null
  return (
    <Card title="Muxes of other operators" note="Named at the stations they carry (section Frequencies). Used for linking and the programme guide.">
      {all.map((o, i) => {
        const users = ((cfg.station ?? []) as J[]).filter((st) => (st.also_on ?? []).some((a: J) => a.mux === o.id)).length
        const p: Path = ['other_mux', i]
        return (
          <Row key={o.id} label={<TextF p={[...p, 'label']} max={32} />} hint={`${users} station${users === 1 ? '' : 's'}`}>
            <span className="set-inline">
              <ChannelSel p={[...p, 'channel']} />
              <HexF p={[...p, 'eid']} />
              <button
                className="icon bad"
                title="Remove"
                onClick={() => {
                  if (users && !confirm(`${users} station(s) are on "${o.label}". Remove it from them too?`)) return
                  apply((c) => {
                    c.other_mux.splice(i, 1)
                    if (!c.other_mux.length) delete c.other_mux
                    for (const st of c.station ?? []) {
                      if (st.also_on) st.also_on = st.also_on.filter((a: J) => a.mux !== o.id)
                      if (st.also_on && !st.also_on.length) delete st.also_on
                    }
                  })
                }}
              >
                <Trash2 size={15} />
              </button>
            </span>
          </Row>
        )
      })}
    </Card>
  )
}
