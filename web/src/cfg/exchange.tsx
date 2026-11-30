// Exchange: stations of ours for other operators' muxes and stations of theirs for ours. They go as
// the encoded sub-channel over EDI or ZeroMQ, the forms every DAB multiplexer reads, so the other
// side needs no DABforge. Every link shows how it is doing and the config the partner needs.
import { useEffect, useState } from 'react'
import { Check, Copy, Plus, Trash2 } from 'lucide-react'
import { freshId, useEd, type J, type Path } from '../cfgkit'
import { ago } from '../ui'
import { CHANNELS, CODECS, nextSid, nextSubch, stationOf } from './model'
import { OptionCards } from './station'
import { BitrateSel, Card, HexF, LinesF, Row, Seg, SelF, TextF } from './ui'

interface Link {
  partner: string
  station?: string
  id?: string
  carried?: number
  connected: boolean
  peer: string | null
  frames: number
  lost: number
  since: number | null
  last: number | null
  bitrate: number | null
  /** how old a frame is when it gets here, when the sender says its time */
  delay_ms?: number | null
  sender: string | null
  error: string | null
}

/** A programme service of their mux, as a look at its EDI found it. */
interface Seen {
  sid: number
  label: string
  short_label: string
  bitrate: number
  protection: string
  pty: number | null
  language: number | null
  dabplus: boolean
  slideshow: boolean
}

interface Look {
  connected: boolean
  error: string | null
  eid: number | null
  ecc: number | null
  label: string
  /** their mux sends a programme guide (SPI) */
  guide?: boolean
  services: Seen[]
}

interface Status {
  now: number
  gives: Link[]
  takes: Link[]
}

function useStatus(): Status | null {
  const [s, setS] = useState<Status | null>(null)
  useEffect(() => {
    let live = true
    const ask = async () => {
      try {
        const r = await fetch('./api/exchange/status')
        if (r.ok && live) setS((await r.json()) as Status)
      } catch {
        /* asked again soon */
      }
    }
    ask()
    const t = setInterval(ask, 4000)
    return () => {
      live = false
      clearInterval(t)
    }
  }, [])
  return s
}

const portOf = (addr?: string) => (addr ?? '').split(':').pop() || ''
const hex4 = (v: J) => `0x${String(v ?? '').replace(/^0x/i, '').toUpperCase().padStart(4, '0')}`
const slug = (s: string) =>
  s
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-|-$/g, '') || 'station'
const here = () => location.hostname || 'this-host'

/** Text to copy into another program's config. */
function Code({ text }: { text: string }) {
  const [done, setDone] = useState(false)
  return (
    <div className="code-block">
      <button
        type="button"
        className="btn quiet code-copy"
        onClick={() => {
          void navigator.clipboard?.writeText(text)
          setDone(true)
          setTimeout(() => setDone(false), 1500)
        }}
      >
        {done ? <Check size={14} /> : <Copy size={14} />} {done ? 'Copied' : 'Copy'}
      </button>
      <pre>{text}</pre>
    </div>
  )
}

/** What the partner puts into an ODR-DabMux config to carry a station of ours. */
function odrInput(st: J, g: J): string {
  const id = slug(st.short_label || st.label || st.id)
  const zmq = g.protocol === 'zmq'
  const port = portOf(g.to) || '9210'
  const input = zmq
    ? `        inputproto zmq
        inputuri "tcp://*:${port}"        ; your mux listens here, we connect
        zmq-buffer 40
        zmq-prebuffering 20`
    : `        inputproto edi
        inputuri "tcp://0.0.0.0:${port}"  ; your mux listens here, we connect
        buffer-management prebuffering
        buffer 40
        prebuffering 20`
  return `subchannels {
    sub-${id} {
        type dabplus
        bitrate ${g.bitrate ?? 96}
        id 20                             ; any sub-channel id that is free in your mux
        protection 3
${input}
    }
}
services {
    srv-${id} {
        id ${hex4(st.sid)}
        label "${st.label ?? ''}"
        shortlabel "${st.short_label ?? ''}"${st.pty != null ? `\n        pty ${st.pty}` : ''}
    }
}
components {
    comp-${id} {
        service srv-${id}
        subchannel sub-${id}
        user-applications {
            userapp "slideshow"
        }
    }
}`
}

/** The same for a partner who runs DABforge. */
function forgeTake(st: J, g: J, connect: string | null): string {
  return `[[partner]]
id = "us"                  # the name you give us

[[partner.take]]
id = "${slug(st.label || st.id)}"
label = "${st.label ?? ''}"
short_label = "${st.short_label ?? ''}"
sid = "${hex4(st.sid)}"
bitrate = ${g.bitrate ?? 96}${g.protocol === 'zmq' ? '\nprotocol = "zmq"' : ''}
${connect ? `connect = "${connect}"     # DABforge connects to us` : `listen = "0.0.0.0:${portOf(g.to) || '9210'}"   # we connect to you here`}`
}

/** What the partner does so that a station of theirs reaches us. */
function theirSide(t: J): [string, string][] {
  const kbps = t.bitrate ?? 96
  if (t.protocol === 'mux')
    return [
      [
        'ODR-DabMux',
        `; the mux needs an EDI output over TCP that we may connect to
outputs {
    edi {
        destinations {
            for-partners {
                protocol tcp
                listenport ${portOf(t.connect) || '9000'}
            }
        }
    }
}
; we take the service ${hex4(t.their_sid ?? t.sid)} out of it, as it is (${kbps} kbps)`,
      ],
    ]
  const port = portOf(t.listen ?? t.connect) || '9201'
  const out: [string, string][] = []
  if (t.listen) {
    out.push(['ODR-AudioEnc', `odr-audioenc <your input> -b ${kbps} ${t.protocol === 'zmq' ? '-o' : '-e'} tcp://${here()}:${port}`])
    out.push([
      'DABforge',
      `[[partner.give]]
station = "<your station>"
bitrate = ${kbps}${t.protocol === 'zmq' ? '\nprotocol = "zmq"' : ''}
to = "${here()}:${port}"`,
    ])
  } else {
    out.push([
      'DABforge',
      `[[partner.give]]
station = "<your station>"
bitrate = ${kbps}
listen = "0.0.0.0:${port}"       # we connect to you here`,
    ])
  }
  return out
}

function Pill({ l, now, kind }: { l?: Link; now: number; kind: 'give' | 'take' }) {
  if (!l) return <span className="pill off">not applied yet</span>
  if (kind === 'take' && l.carried === 0) return <span className="pill off">on no mux yet</span>
  const fresh = l.last != null && now - l.last < 5
  if (l.connected && fresh) return <span className="pill ok">{kind === 'give' ? 'sending' : `receiving${l.bitrate ? `, ${l.bitrate} kbps` : ''}`}</span>
  if (l.connected) return <span className="pill warn">connected, nothing {kind === 'give' ? 'goes out' : 'comes'}</span>
  return <span className="pill bad">not connected</span>
}

function LinkLine({ l, now }: { l?: Link; now: number }) {
  if (!l) return null
  const parts = [
    l.connected && l.peer ? `${l.peer}${l.since ? `, up ${ago(l.since).replace(' ago', '')}` : ''}` : '',
    l.sender ?? '',
    l.connected && l.delay_ms != null && Math.abs(l.delay_ms) < 60000 ? `${l.delay_ms} ms behind` : '',
    l.lost ? `${l.lost} frames lost` : '',
    l.error ?? '',
  ].filter(Boolean)
  void now
  return parts.length ? <div className={'hint' + (l.error && !l.connected ? ' warn-text' : '')}>{parts.join(', ')}</div> : null
}

/** What their mux carries, asked when the address is there and again on Look. */
function useLook(edi: string | undefined, on: boolean): [Look | null, boolean, () => void] {
  const [look, setLook] = useState<Look | null>(null)
  const [busy, setBusy] = useState(false)
  const [n, setN] = useState(0)
  useEffect(() => {
    const addr = (edi ?? '').trim()
    if (!on || !/:\d+$/.test(addr) || addr.startsWith('mux.example')) return setLook(null)
    let live = true
    // a moment after the last key, so that half an address is not asked for
    const t = setTimeout(async () => {
      setBusy(true)
      try {
        const r = await fetch('./api/exchange/look', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ edi: addr }) })
        if (live) setLook(r.ok ? ((await r.json()) as Look) : { connected: false, error: `the look failed (${r.status})`, eid: null, ecc: null, label: '', services: [] })
      } catch (e) {
        if (live) setLook({ connected: false, error: String(e), eid: null, ecc: null, label: '', services: [] })
      }
      if (live) setBusy(false)
    }, 700)
    return () => {
      live = false
      clearTimeout(t)
    }
  }, [edi, on, n])
  return [look, busy, () => setN((x) => x + 1)]
}

const hexOf = (n: number, digits = 4) => `0x${n.toString(16).toUpperCase().padStart(digits, '0')}`
const numOf = (v: J) => parseInt(String(v ?? '0').replace(/^0x/i, ''), 16)

/** A station cut out of their mux: chosen from what the mux carries; its name, SId and bitrate
 * come from there, and radios may be told that it is on their mux too. */
function FromTheirMux({ pp, k, t }: { pp: Path; k: number; t: J }) {
  const { cfg, apply } = useEd()
  const [look, busy, again] = useLook(t.connect, true)
  const pi = pp[1] as number
  const partner = cfg.partner[pi]
  const theirSid = numOf(t.their_sid ?? t.sid)
  const seen = look?.services.find((s) => s.sid === theirSid)
  const take = (s: Seen) =>
    apply((c) => {
      const x = c.partner[pi].take[k]
      x.label = s.label
      x.short_label = s.short_label || s.label.slice(0, 8)
      x.sid = hexOf(s.sid)
      delete x.their_sid
      x.bitrate = s.bitrate
      if (s.pty != null && s.pty > 0) x.pty = s.pty
      else delete x.pty
      if (s.slideshow) delete x.slideshow
      else x.slideshow = false
    })
  // their mux among the muxes of other operators: for the linking
  const linked: J | undefined = ((t.also_on ?? []) as J[])[0]
  const other: J | undefined = linked ? ((cfg.other_mux ?? []) as J[]).find((o) => o.id === linked.mux) : undefined
  const link = (on: boolean) =>
    apply((c) => {
      const x = c.partner[pi].take[k]
      if (!on) return void delete x.also_on
      if (look?.eid == null) return
      const eid = hexOf(look.eid)
      let o = ((c.other_mux ?? []) as J[]).find((m) => numOf(m.eid) === look.eid)
      if (!o) {
        o = { id: freshId(`${partner.id}-mux`, c.other_mux ?? []), label: look.label || partner.name || partner.id, eid, ...(look.ecc != null ? { ecc: hexOf(look.ecc, 2) } : {}) }
        c.other_mux = [...(c.other_mux ?? []), o]
      }
      x.also_on = [{ mux: o.id, ...(x.their_sid ? { sid: x.their_sid } : {}) }]
    })
  const audio = (look?.services ?? []).filter((s) => s.dabplus)
  return (
    <div className="xch-look">
      <div className="xch-look-line">
        {busy ? (
          <span className="hint busy">
            <span className="spin" aria-hidden="true" />
            Looking at their mux, a few seconds…
          </span>
        ) : look?.eid != null ? (
          <>
            <span>
              Their mux: <b>{look.label || 'no name'}</b>, {audio.length} station{audio.length === 1 ? '' : 's'}
            </span>
            <select value={seen ? String(seen.sid) : ''} onChange={(e) => audio.filter((s) => String(s.sid) === e.target.value).forEach(take)}>
              {!seen && <option value="">choose the station to take</option>}
              {audio.map((s) => (
                <option key={s.sid} value={s.sid}>
                  {s.label} ({s.sid.toString(16).toUpperCase()}, {s.bitrate} kbps)
                </option>
              ))}
            </select>
          </>
        ) : look ? (
          <span className="warn-text">{look.error || 'No mux was seen at that address.'}</span>
        ) : (
          <span className="hint">Enter the address of the EDI output of their mux: its stations are listed here.</span>
        )}
        <button type="button" className="btn quiet" disabled={busy} onClick={again}>
          Look again
        </button>
      </div>
      {seen && seen.bitrate !== (t.bitrate ?? 96) && (
        <div className="xch-look-line">
          <span className="warn-text">
            Their mux carries it at {seen.bitrate} kbps, {t.bitrate ?? 96} kbps is set here: nothing comes through.
          </span>
          <button type="button" className="btn" onClick={() => take(seen)}>
            Use {seen.bitrate} kbps
          </button>
        </div>
      )}
      {seen && seen.bitrate === (t.bitrate ?? 96) && seen.label !== t.label && (
        <div className="xch-look-line">
          <span className="hint">
            They name it "{seen.label}", here it is "{t.label}".
          </span>
          <button type="button" className="btn quiet" onClick={() => take(seen)}>
            Use their name
          </button>
        </div>
      )}
      {look?.eid != null && !seen && t.sid && audio.length > 0 && <div className="warn-text">No station with the SId {hex4(t.their_sid ?? t.sid).slice(2)} in their mux: choose one from the list.</div>}
      <div className="xch-look-line">
        <label className="tick">
          <input type="checkbox" checked={!!linked} disabled={!linked && look?.eid == null} onChange={(e) => link(e.target.checked)} />
          <span>
            Tell radios it is on their mux too
            <span className="hint"> they can follow the station from one mux to the other (linking)</span>
          </span>
        </label>
        {linked && other && (
          <span className="set-inline">
            <span className="hint">their mux is on channel</span>
            <select
              value={other.channel ?? ''}
              onChange={(e) =>
                apply((c) => {
                  const o = ((c.other_mux ?? []) as J[]).find((m) => m.id === other.id)
                  if (!o) return
                  if (e.target.value) o.channel = e.target.value
                  else delete o.channel
                })
              }
            >
              <option value="">not set</option>
              {CHANNELS.map((ch) => (
                <option key={ch} value={ch}>
                  {ch}
                </option>
              ))}
            </select>
          </span>
        )}
      </div>
      {linked && other && !other.channel && <div className="hint">Without the channel radios learn that the station is on {other.label || 'their mux'}, but not where to tune.</div>}
      <div className="xch-look-line">
        <label className="tick">
          <input
            type="checkbox"
            checked={!!t.spi}
            disabled={!t.spi && !look?.guide}
            onChange={(e) =>
              apply((c) => {
                const x = c.partner[pi].take[k]
                if (e.target.checked) x.spi = true
                else delete x.spi
              })
            }
          />
          <span>
            Take its description and logos from their mux too
            <span className="hint"> what their programme guide (SPI) says about the station goes into the guide of our muxes</span>
          </span>
        </label>
        {look?.eid != null && !look.guide && <span className="hint">their mux sends no programme guide</span>}
      </div>
    </div>
  )
}

function GiveItem({ pp, k, g, l, now }: { pp: Path; k: number; g: J; l?: Link; now: number }) {
  const { cfg, set, apply } = useEd()
  const [show, setShow] = useState(false)
  const [as, setAs] = useState('odr')
  const p: Path = [...pp, 'give', k]
  const st = stationOf(cfg, g.station)
  const way = g.listen ? 'listen' : 'to'
  return (
    <div className="xch-item">
      <div className="xch-head">
        <div className="set-label">
          <div className="set-name">{st?.label || g.station || 'Choose a station'}</div>
          <div className="hint">
            {g.bitrate ?? 96} kbps, {g.protocol === 'zmq' ? 'ZeroMQ' : 'EDI'}, {g.listen ? `they connect to ${g.listen}` : `to ${g.to || '?'}`}
          </div>
          <LinkLine l={l} now={now} />
        </div>
        <span className="set-inline">
          <Pill l={l} now={now} kind="give" />
          <button type="button" className="btn" onClick={() => setShow(!show)}>
            {show ? 'Hide' : 'Config for them'}
          </button>
          <button type="button" className="icon bad" title="Stop giving this station" onClick={() => apply((c) => void (c.partner[pp[1] as number].give as J[]).splice(k, 1))}>
            <Trash2 size={15} />
          </button>
        </span>
      </div>
      <div className="xch-fields">
        <label>
          <span>Station</span>
          <SelF p={[...p, 'station']} options={((cfg.station ?? []) as J[]).map((s) => [s.id, s.label || s.id])} />
        </label>
        <label>
          <span>Bitrate</span>
          <BitrateSel value={g.bitrate ?? 96} onChange={(n) => set([...p, 'bitrate'], n)} />
        </label>
        <label>
          <span>Codec</span>
          <SelF p={[...p, 'codec']} options={CODECS.filter(([c]) => c !== 'mp2')} def="auto" />
        </label>
        <label>
          <span>Sent as</span>
          <Seg
            value={g.protocol === 'zmq' ? 'zmq' : 'edi'}
            options={[
              ['edi', 'EDI'],
              ['zmq', 'ZeroMQ'],
            ]}
            onChange={(v) =>
              apply((c) => {
                const x = c.partner[pp[1] as number].give[k]
                if (v === 'zmq') {
                  x.protocol = 'zmq'
                  // ZeroMQ goes to a mux that listens
                  if (x.listen) {
                    x.to = `mux.example:${portOf(x.listen)}`
                    delete x.listen
                  }
                } else delete x.protocol
              })
            }
          />
        </label>
        <label>
          <span>Who connects</span>
          <Seg
            value={way}
            options={
              g.protocol === 'zmq'
                ? [['to', 'We, to their mux']]
                : [
                    ['to', 'We, to their mux'],
                    ['listen', 'They, to us'],
                  ]
            }
            onChange={(v) =>
              apply((c) => {
                const x = c.partner[pp[1] as number].give[k]
                const port = portOf(x.to ?? x.listen) || '9210'
                if (v === 'listen') {
                  x.listen = `0.0.0.0:${port}`
                  delete x.to
                } else {
                  x.to = `mux.example:${port}`
                  delete x.listen
                }
              })
            }
          />
        </label>
        <label>
          <span>{way === 'to' ? 'Their mux listens at' : 'We listen at'}</span>
          <TextF p={[...p, way]} mono ph={way === 'to' ? 'mux.example:9210' : '0.0.0.0:9210'} />
        </label>
      </div>
      {show && st && (
        <div className="xch-code">
          {way === 'to' ? (
            <>
              <Seg
                value={as}
                options={[
                  ['odr', 'ODR-DabMux'],
                  ['forge', 'DABforge'],
                ]}
                onChange={setAs}
              />
              <div className="hint">{as === 'odr' ? 'An input of their mux that listens, with the name and SId of the station. Their firewall lets only our address in.' : 'For a partner who runs DABforge too.'}</div>
              <Code text={as === 'odr' ? odrInput(st, g) : forgeTake(st, g, null)} />
            </>
          ) : (
            <>
              <div className="hint">A DABforge at their side connects to us and takes the station.</div>
              <Code text={forgeTake(st, g, `${here()}:${portOf(g.listen)}`)} />
            </>
          )}
        </div>
      )}
    </div>
  )
}

function TakeItem({ pp, k, t, l, now, go, marked }: { pp: Path; k: number; t: J; l?: Link; now: number; go: (p: string) => void; marked?: boolean }) {
  const { cfg, set, apply } = useEd()
  const [show, setShow] = useState(false)
  const p: Path = [...pp, 'take', k]
  const how = t.protocol === 'mux' ? 'mux' : t.connect ? 'connect' : 'listen'
  const muxes: J[] = cfg.mux ?? []
  const snippets = theirSide(t)
  const [tab, setTab] = useState(0)
  return (
    <div className={'xch-item' + (marked ? ' marked' : '')} id={`take-${t.id}`}>
      <div className="xch-head">
        <div className="set-label">
          <div className="set-name">{t.label || t.id}</div>
          <div className="hint">
            {t.bitrate ?? 96} kbps, {how === 'mux' ? `cut from their mux at ${t.connect || '?'}` : how === 'connect' ? `from their DABforge at ${t.connect || '?'}` : `their encoder connects to ${t.listen || '?'} (${t.protocol === 'zmq' ? 'ZeroMQ' : 'EDI'})`}
          </div>
          <LinkLine l={l} now={now} />
        </div>
        <span className="set-inline">
          <Pill l={l} now={now} kind="take" />
          <button type="button" className="btn" onClick={() => setShow(!show)}>
            {show ? 'Hide' : 'What they do'}
          </button>
          <button
            type="button"
            className="icon bad"
            title="Stop taking this station (it leaves the muxes too)"
            onClick={() =>
              apply((c) => {
                for (const m of (c.mux ?? []) as J[]) m.service = ((m.service ?? []) as J[]).filter((s) => s.take !== t.id)
                ;(c.partner[pp[1] as number].take as J[]).splice(k, 1)
              })
            }
          >
            <Trash2 size={15} />
          </button>
        </span>
      </div>
      <div className="set-row wide xch-how">
        <OptionCards
          value={how}
          options={[
            ['listen', 'Their encoder sends it', 'odr-audioenc or a DABforge connects to a port of ours and sends the station'],
            ['mux', 'Cut from their mux', 'we connect to the EDI output of their whole mux and take this one service out, as it is'],
            ['connect', 'We connect to their DABforge', 'their DABforge gives the station on a port, we fetch it'],
          ]}
          onChange={(v) =>
            apply((c) => {
              const x = c.partner[pp[1] as number].take[k]
              const port = portOf(x.listen ?? x.connect) || '9201'
              delete x.listen
              delete x.connect
              delete x.protocol
              delete x.their_sid
              if (v === 'listen') x.listen = `0.0.0.0:${port}`
              else x.connect = `mux.example:${v === 'mux' ? '9000' : port}`
              if (v === 'mux') x.protocol = 'mux'
            })
          }
        />
      </div>
      <div className="xch-fields">
        <label>
          <span>Name</span>
          <TextF p={[...p, 'label']} max={16} />
        </label>
        <label>
          <span>Short name</span>
          <TextF p={[...p, 'short_label']} max={8} />
        </label>
        <label>
          <span>SId</span>
          <HexF p={[...p, 'sid']} />
        </label>
        {how !== 'mux' && (
          <label>
            <span>Bitrate, as they send it</span>
            <BitrateSel value={t.bitrate ?? 96} onChange={(n) => set([...p, 'bitrate'], n)} />
          </label>
        )}
        {how === 'listen' && (
          <label>
            <span>Sent as</span>
            <Seg
              value={t.protocol === 'zmq' ? 'zmq' : 'edi'}
              options={[
                ['edi', 'EDI'],
                ['zmq', 'ZeroMQ'],
              ]}
              onChange={(v) => set([...p, 'protocol'], v === 'zmq' ? 'zmq' : undefined)}
            />
          </label>
        )}
        <label>
          <span>{how === 'listen' ? 'We listen at' : how === 'mux' ? 'EDI of their mux' : 'Their DABforge gives it at'}</span>
          <TextF p={[...p, how === 'listen' ? 'listen' : 'connect']} mono ph={how === 'listen' ? '0.0.0.0:9201' : 'mux.example:9000'} />
        </label>
        {how === 'mux' && (
          <label>
            <span>Bitrate</span>
            <span className="xch-fixed">{t.bitrate ?? 96} kbps, as in their mux</span>
          </label>
        )}
      </div>
      {how === 'mux' && <FromTheirMux pp={pp} k={k} t={t} />}
      <div className="set-row wide xch-muxes">
        <span className="hint">On our muxes</span>
        <div className="chips">
          {muxes.map((m, mi) => {
            const on = ((m.service ?? []) as J[]).some((s) => s.take === t.id)
            // only a mux that runs here can carry it
            if (!m.active && !on) return null
            return (
              <button
                key={m.id}
                type="button"
                className={'chip' + (on ? ' on' : '')}
                aria-pressed={on}
                onClick={() =>
                  apply((c) => {
                    const x = c.mux[mi]
                    if (on) x.service = ((x.service ?? []) as J[]).filter((s) => s.take !== t.id)
                    else x.service = [...(x.service ?? []), { take: t.id, protection: '3-A', subch_id: nextSubch(x, c) }]
                  })
                }
              >
                {m.label || m.id}
              </button>
            )
          })}
          {!muxes.some((m) => m.active) && (
            <button type="button" className="btn quiet" onClick={() => go('muxes/new')}>
              Make a mux first
            </button>
          )}
        </div>
      </div>
      {show && (
        <div className="xch-code">
          {snippets.length > 1 && <Seg value={String(Math.min(tab, snippets.length - 1))} options={snippets.map(([name], i) => [String(i), name])} onChange={(v) => setTab(Number(v))} />}
          <div className="hint">{how === 'mux' ? 'Their mux gives its EDI over TCP; nothing else changes at their side.' : how === 'listen' ? `Their encoder sends the station to us. Our port ${portOf(t.listen)} must be reachable for them.` : 'Their DABforge gives the station and waits for us.'}</div>
          <Code text={snippets[Math.min(tab, snippets.length - 1)][1]} />
        </div>
      )}
    </div>
  )
}

export function ExchangePage({ go, at }: { go: (p: string) => void; at?: string }) {
  const { cfg, apply } = useEd()
  const status = useStatus()
  // opened at a station taken (from the list of stations): it is brought into view
  useEffect(() => {
    if (!at) return
    const t = setTimeout(() => document.getElementById(`take-${at}`)?.scrollIntoView({ block: 'center' }), 150)
    return () => clearTimeout(t)
  }, [at])
  const now = status?.now ?? Math.floor(Date.now() / 1000)
  const partners: J[] = cfg.partner ?? []
  const stations: J[] = cfg.station ?? []
  return (
    <>
      <div className="set-head">
        <div>
          <div className="set-title">
            <h2>Exchange</h2>
          </div>
          <div className="hint">Your stations on other operators' muxes, theirs on yours. Sent already encoded over EDI or ZeroMQ: the other side needs no DABforge.</div>
        </div>
        <div className="set-head-right">
          <button
            type="button"
            className="btn primary"
            onClick={() =>
              apply((c) => {
                c.partner = [...(c.partner ?? []), { id: freshId('partner', c.partner ?? []), name: 'New partner' }]
              })
            }
          >
            <Plus size={15} /> Add a partner
          </button>
        </div>
      </div>
      {!partners.length && (
        <Card title="No partners yet" note="A partner is another operator: you give them stations for their mux, or take theirs into yours.">
          <Row label="How it goes" hint="Add a partner, choose a station to give or describe one to take, then send them the config shown next to it." />
        </Card>
      )}
      {partners.map((pt, pi) => {
        const pp: Path = ['partner', pi]
        const gives: J[] = pt.give ?? []
        const takes: J[] = pt.take ?? []
        return (
          <Card
            key={pi}
            id={`partner-${pi}`}
            title={pt.name || pt.id}
            right={
              <button
                type="button"
                className="icon bad"
                title="Remove the partner, with what is given and taken"
                onClick={() =>
                  apply((c) => {
                    const ids = new Set(((c.partner[pi].take ?? []) as J[]).map((t) => t.id))
                    for (const m of (c.mux ?? []) as J[]) m.service = ((m.service ?? []) as J[]).filter((s) => !ids.has(s.take))
                    c.partner.splice(pi, 1)
                  })
                }
              >
                <Trash2 size={15} />
              </button>
            }
          >
            <Row label="Name">
              <TextF p={[...pp, 'name']} />
            </Row>
            <Row label="Their addresses" hint="who may connect to what listens here for this partner, one a line (203.0.113.7 or 203.0.113.0/24); empty: any address">
              <LinesF p={[...pp, 'allow']} ph="any address" />
            </Row>
            <div className="set-row wide xch-group">
              <div className="xch-group-head">
                <b>We give them</b>
                <button
                  type="button"
                  className="btn"
                  disabled={!stations.length}
                  title={stations.length ? undefined : 'Make a station first'}
                  onClick={() =>
                    apply((c) => {
                      const x = c.partner[pi]
                      const free = ((c.station ?? []) as J[]).find((s) => !((x.give ?? []) as J[]).some((g) => g.station === s.id)) ?? c.station[0]
                      const used = ((c.partner ?? []) as J[]).flatMap((q) => [...(q.give ?? []), ...(q.take ?? [])] as J[]).map((g) => Number(portOf(g.to ?? g.listen ?? g.connect)))
                      let port = 9210
                      while (used.includes(port)) port++
                      x.give = [...(x.give ?? []), { station: free.id, bitrate: 96, to: `mux.example:${port}` }]
                    })
                  }
                >
                  <Plus size={15} /> Give a station
                </button>
              </div>
              {gives.map((g, k) => (
                <GiveItem key={k} pp={pp} k={k} g={g} now={now} l={status?.gives.find((x) => x.partner === pt.id && x.station === g.station)} />
              ))}
              {!gives.length && <div className="hint">Nothing yet. A station given gets an encoder of its own for the partner: their bitrate and codec, your text and slides inside.</div>}
            </div>
            <div className="set-row wide xch-group">
              <div className="xch-group-head">
                <b>We take from them</b>
                <button
                  type="button"
                  className="btn"
                  onClick={() =>
                    apply((c) => {
                      const x = c.partner[pi]
                      const all = ((c.partner ?? []) as J[]).flatMap((q) => (q.take ?? []) as J[])
                      const used = ((c.partner ?? []) as J[]).flatMap((q) => [...(q.give ?? []), ...(q.take ?? [])] as J[]).map((g) => Number(portOf(g.to ?? g.listen ?? g.connect)))
                      let port = 9201
                      while (used.includes(port)) port++
                      // a SId no station of ours and no station taken has
                      const taken = new Set(all.map((t) => parseInt(String(t.sid ?? '0'), 16)))
                      let sid = parseInt(nextSid(c), 16)
                      while (taken.has(sid)) sid++
                      x.take = [...(x.take ?? []), { id: freshId('guest', all), label: 'Guest Radio', short_label: 'Guest', sid: `0x${sid.toString(16).toUpperCase().padStart(4, '0')}`, bitrate: 96, listen: `0.0.0.0:${port}` }]
                    })
                  }
                >
                  <Plus size={15} /> Take a station
                </button>
              </div>
              {takes.map((t, k) => (
                <TakeItem key={k} pp={pp} k={k} t={t} now={now} go={go} marked={at === t.id} l={status?.takes.find((x) => x.id === t.id)} />
              ))}
              {!takes.length && <div className="hint">Nothing yet. A station taken comes as they encoded it, with their text and slides; you choose the muxes and the protection.</div>}
            </div>
          </Card>
        )
      })}
    </>
  )
}
