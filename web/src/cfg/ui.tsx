// Building blocks of the config pages, as in the settings of MagicDAB: cards of rows (what it is and
// a hint on the left, its control on the right), switches, choices side by side; every control is
// bound to a place in the config.
import { Eye, EyeOff, Plus, Trash2 } from 'lucide-react'
import { useEffect, useState, type ReactNode } from 'react'
import { TextList, getAt, useEd, type J, type Path } from '../cfgkit'
import { sectionId } from '../layout'
import type { SourceStats } from '../types'
import { HLS_WARNING, HlsPill, inputName, inputState, isHls } from '../ui'
import { AAC_RATES, MP2_RATES, PROTECTIONS } from './model'

/** `id`: the name the page's list of sections jumps to. */
export function Card({ id, title, note, right, children }: { id?: string; title: ReactNode; note?: ReactNode; right?: ReactNode; children?: ReactNode }) {
  return (
    <section id={id && sectionId(id)} className="set-card">
      <h3>
        <span>{title}</span>
        {right && <span className="set-card-right">{right}</span>}
      </h3>
      {note && <div className="set-note">{note}</div>}
      {children && <div className="set-rows">{children}</div>}
    </section>
  )
}

export function Row({ label, hint, wide, onClick, children }: { label: ReactNode; hint?: ReactNode; wide?: boolean; onClick?: () => void; children?: ReactNode }) {
  return (
    <div
      className={'set-row' + (wide ? ' wide' : '') + (onClick ? ' click' : '')}
      onClick={onClick}
      role={onClick ? 'button' : undefined}
      tabIndex={onClick ? 0 : undefined}
      onKeyDown={onClick ? (e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), onClick()) : undefined}
    >
      <div className="set-label">
        <div className="set-name">{label}</div>
        {hint && <div className="hint">{hint}</div>}
      </div>
      {children !== undefined && <div className="set-control">{children}</div>}
    </div>
  )
}

export function Toggle({ on, onChange, label }: { on: boolean; onChange: (v: boolean) => void; label?: string }) {
  return (
    <label className="toggle">
      <input type="checkbox" role="switch" aria-label={label} checked={on} onChange={(e) => onChange(e.target.checked)} />
      <span />
    </label>
  )
}

/** One of a few choices as buttons side by side. */
export function Seg({ value, options, onChange }: { value: string; options: [string, string][]; onChange: (v: string) => void }) {
  return (
    <div className="seg set-seg">
      {options.map(([v, l]) => (
        <button key={v} type="button" className={v === value ? 'on' : ''} aria-pressed={v === value} onClick={() => onChange(v)}>
          {l}
        </button>
      ))}
    </div>
  )
}

/* ---------- controls bound to the config ---------- */

function useAt(p: Path): [J, (v: J) => void] {
  const { cfg, set } = useEd()
  return [getAt(cfg, p), (v: J) => set(p, v)]
}

/** Text; `opt`: empty leaves the key out. */
export function TextF({ p, ph, max, opt, mono, wide }: { p: Path; ph?: string; max?: number; opt?: boolean; mono?: boolean; wide?: boolean }) {
  const [v, set] = useAt(p)
  return (
    <input
      type="text"
      className={(mono ? 'mono ' : '') + (wide ? 'full' : '')}
      value={v ?? ''}
      maxLength={max}
      placeholder={ph}
      spellCheck={false}
      onChange={(e) => set(opt && e.target.value === '' ? undefined : e.target.value)}
    />
  )
}

/** A hex id with a fixed "0x": only hex digits can be typed, up to `digits`. */
export function HexF({ p, digits = 4, opt, ph }: { p: Path; digits?: number; opt?: boolean; ph?: string }) {
  const [v, set] = useAt(p)
  const shown = v == null ? '' : typeof v === 'number' ? v.toString(16) : String(v).replace(/^0x/i, '')
  return (
    <span className="hex">
      <span className="hex-pre">0x</span>
      <input
        type="text"
        className="mono"
        value={shown.toUpperCase()}
        maxLength={digits}
        size={digits + 1}
        placeholder={ph?.replace(/^0x/i, '').toUpperCase()}
        spellCheck={false}
        onChange={(e) => {
          const d = e.target.value.replace(/[^0-9a-f]/gi, '').toUpperCase().slice(0, digits)
          set(d === '' ? (opt ? undefined : '') : `0x${d}`)
        }}
      />
    </span>
  )
}

/** A number; empty leaves the key out (the default applies). */
export function NumF({ p, ph, unit, min, max, step }: { p: Path; ph?: string; unit?: string; min?: number; max?: number; step?: number }) {
  const [v, set] = useAt(p)
  return (
    <span className="set-inline">
      <input
        type="number"
        className="num"
        value={v ?? ''}
        min={min}
        max={max}
        step={step ?? 'any'}
        placeholder={ph}
        onChange={(e) => set(e.target.value === '' ? undefined : Number(e.target.value))}
      />
      {unit && <span className="unit">{unit}</span>}
    </span>
  )
}

/** A choice from a list; with `def` (the value taken when the key is left out) and `opt`, choosing
 * it leaves the key out. */
export function SelF({ p, options, def, opt, none, num }: { p: Path; options: [string | number, string][]; def?: string | number; opt?: boolean; none?: string; num?: boolean }) {
  const [v, set] = useAt(p)
  const cur = v ?? def ?? ''
  return (
    <select
      value={String(cur)}
      onChange={(e) => {
        const raw = e.target.value
        const x = num && raw !== '' ? Number(raw) : raw
        set(raw === '' ? undefined : opt && def !== undefined && x === def ? undefined : x)
      }}
    >
      {def === undefined && (none !== undefined || v == null) && <option value="">{none ?? 'choose'}</option>}
      {v != null && !options.some(([k]) => k === v) && <option value={String(v)}>{String(v)}</option>}
      {options.map(([k, l]) => (
        <option key={String(k)} value={String(k)}>
          {l}
        </option>
      ))}
    </select>
  )
}

export function SegF({ p, options, def, opt }: { p: Path; options: [string, string][]; def: string; opt?: boolean }) {
  const [v, set] = useAt(p)
  return <Seg value={v ?? def} options={options} onChange={(x) => set(opt && x === def ? undefined : x)} />
}

export function TogF({ p, def = false, invert }: { p: Path; def?: boolean; invert?: boolean }) {
  const [v, set] = useAt(p)
  const on = Boolean(v ?? def)
  return <Toggle on={invert ? !on : on} onChange={(b) => set(invert ? !b : b)} />
}

/** A list of texts, one per line (or comma separated with `csv`). */
export function LinesF({ p, ph, csv }: { p: Path; ph?: string; csv?: boolean }) {
  const [v, set] = useAt(p)
  return <TextList value={v ?? []} sep={csv ? ',' : '\n'} ph={ph} onChange={(a) => set(a)} />
}

/** The stream of a station and the ones that take over when it fails: one list in the config,
 *  the first address is the stream. An empty first field while there are backups leaves the
 *  backups as they are until something is typed. */
export function StreamRows({ p, src }: { p: Path; src?: SourceStats }) {
  const [v, set] = useAt(p)
  const saved: string[] = v ?? []
  // what is typed: an empty or half written field stays while it is worked on
  const [list, setList] = useState<string[]>(saved.length ? saved : [''])
  const kept = (l: string[]) => l.map((s) => s.trim()).filter(Boolean)
  // the config changed from elsewhere (undo, the text tab): show what it says
  const key = JSON.stringify(saved)
  useEffect(() => {
    if (JSON.stringify(kept(list)) !== key) setList(saved.length ? saved : [''])
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key])
  const put = (l: string[]) => {
    setList(l)
    set(kept(l))
  }
  return (
    <>
      {list.map((u, i) => {
        const st = inputState(src, i, u)
        const hls = isHls(u)
        const line = st?.line ?? (i === 0 ? 'Icecast or Shoutcast: MP3, AAC or FLAC (HLS too, not recommended)' : undefined)
        return (
          <Row
            key={i}
            wide
            label={
              <>
                {i === 0 ? 'Stream' : inputName(i)}
                {hls && <HlsPill />}
                {st && <span className={'pill ' + st.cls}>{st.word}</span>}
              </>
            }
            hint={
              hls ? (
                <>
                  <span className="bad-text">{HLS_WARNING}</span>
                  {st?.line && <span> {st.line}</span>}
                </>
              ) : (
                line
              )
            }
          >
            <span className="set-inline stream-line">
              <input type="text" value={u} placeholder={i === 0 ? 'http://stream.example:8000/radio' : 'http://backup.example:8000/radio'} spellCheck={false} onChange={(e) => put(list.map((x, k) => (k === i ? e.target.value : x)))} />
              {i > 0 && (
                <button type="button" className="icon bad" title="Remove" onClick={() => put(list.filter((_, k) => k !== i))}>
                  <Trash2 size={15} />
                </button>
              )}
            </span>
          </Row>
        )
      })}
      <Row label="" hint="A backup takes over when the stream in use fails or is silent for 20 s, the next one after it when that one does too. While a backup plays, the main stream is listened to every minute and takes over again once it has sound." wide>
        <span className="set-inline">
          <button type="button" className="btn" onClick={() => setList([...list, ''])}>
            <Plus size={15} /> Add a backup stream
          </button>
        </span>
      </Row>
    </>
  )
}

/** What a text of a station may name in braces, and what stands there on air. */
export const TEXT_VARS: [string, string][] = [
  ['channel', 'the channel of the mux, e.g. 11C'],
  ['frequency', 'the frequency of that channel in MHz, e.g. 220.352'],
  ['mux', 'the name of the mux'],
  ['mux_short', 'the short name of the mux'],
  ['eid', 'the ensemble id of the mux, e.g. 4ABC'],
  ['station', 'the name of the station on this mux'],
  ['station_short', 'its short name'],
  ['sid', 'the service id of the station, e.g. 4001'],
  ['bitrate', 'kbps of the station on this mux'],
]

/** The variables there are, to copy into a text: a click copies one. */
export function VarsRow({ into }: { into: string }) {
  const [copied, setCopied] = useState('')
  const copy = (name: string) => {
    const text = `{${name}}`
    if (navigator.clipboard) void navigator.clipboard.writeText(text)
    else {
      // a page served without TLS has no clipboard of its own: the way through a field
      const el = document.createElement('textarea')
      el.value = text
      el.style.position = 'fixed'
      el.style.opacity = '0'
      document.body.appendChild(el)
      el.select()
      try {
        document.execCommand('copy')
      } finally {
        el.remove()
      }
    }
    setCopied(name)
    setTimeout(() => setCopied(''), 1200)
  }
  return (
    <Row label="Variables" hint={`Written into ${into}, they stand for the mux the station is on: each mux says its own channel, and the text need not be changed when a mux moves.`} wide>
      <div className="vars">
        {TEXT_VARS.map(([name, about]) => (
          <button key={name} type="button" className={'var' + (copied === name ? ' done' : '')} title={copied === name ? 'copied' : `${about} (click to copy)`} onClick={() => copy(name)}>
            {`{${name}}`}
          </button>
        ))}
      </div>
    </Row>
  )
}

/** Several of a few choices. */
export function ChipsF({ p, options }: { p: Path; options: [string, string][] }) {
  const [v, set] = useAt(p)
  const value: string[] = v ?? []
  const all: [string, string][] = [...options, ...value.filter((x) => !options.some(([k]) => k === x)).map((x) => [x, x] as [string, string])]
  return (
    <div className="chips">
      {all.map(([k, l]) => {
        const on = value.includes(k)
        return (
          <button key={k} type="button" className={'chip' + (on ? ' on' : '')} aria-pressed={on} onClick={() => set(on ? value.filter((x) => x !== k) : [...value, k])}>
            {l}
          </button>
        )
      })}
      {all.length === 0 && <span className="hint">nothing to choose yet</span>}
    </div>
  )
}

export function ColorF({ p, ph }: { p: Path; ph?: string }) {
  const [v, set] = useAt(p)
  return (
    <span className="set-inline">
      <input type="color" value={/^#[0-9a-f]{6}$/i.test(v ?? '') ? v : '#ffffff'} onChange={(e) => set(e.target.value)} />
      <input type="text" className="mono short" value={v ?? ''} placeholder={ph ?? 'default'} onChange={(e) => set(e.target.value === '' ? undefined : e.target.value)} />
    </span>
  )
}

/** A secret: "***" from the server means saved; typing replaces it, emptying the field keeps it. */
export function SecretF({ p, ph, opt }: { p: Path; ph?: string; opt?: boolean }) {
  const { cfg, orig, set } = useEd()
  const [show, setShow] = useState(false)
  const v = getAt(cfg, p)
  const saved = getAt(orig, p) === '***'
  const masked = v === '***'
  return (
    <span className="set-inline">
      <input
        type={show ? 'text' : 'password'}
        autoComplete="new-password"
        value={masked ? '' : (v ?? '')}
        placeholder={masked ? 'saved, type to replace' : ph}
        onChange={(e) => set(p, e.target.value === '' ? (saved ? '***' : opt ? undefined : '') : e.target.value)}
      />
      <button type="button" className="icon" title={show ? 'Hide' : 'Show'} onClick={() => setShow(!show)}>
        {show ? <EyeOff size={15} /> : <Eye size={15} />}
      </button>
      {opt && v != null && (
        <button type="button" className="icon bad" title="Remove" onClick={() => set(p, undefined)}>
          <Trash2 size={15} />
        </button>
      )}
    </span>
  )
}

/** A switch that adds (with `make`) or takes out a part of the config. */
export function OptToggle({ p, make, also }: { p: Path; make: () => J; also?: (on: boolean, c: J) => void }) {
  const { cfg, apply } = useEd()
  const on = getAt(cfg, p) != null
  return (
    <Toggle
      on={on}
      onChange={(b) =>
        apply((c) => {
          const parent = getAt(c, p.slice(0, -1))
          const k = p[p.length - 1]
          if (b) parent[k] = make()
          else delete parent[k]
          also?.(b, c)
        })
      }
    />
  )
}

export function Danger({ label, hint, button, onClick }: { label: string; hint?: string; button: string; onClick: () => void }) {
  return (
    <Card title="Remove">
      <Row label={label} hint={hint}>
        <button className="btn danger" onClick={onClick}>
          <Trash2 size={15} /> {button}
        </button>
      </Row>
    </Card>
  )
}

/** Bitrate as a choice of the rates the codec allows. */
export function BitrateSel({ value, mp2, onChange }: { value: number; mp2?: boolean; onChange: (n: number) => void }) {
  const rates = mp2 ? MP2_RATES : AAC_RATES
  return (
    <select className="rate" value={value} onChange={(e) => onChange(Number(e.target.value))}>
      {!rates.includes(value) && <option value={value}>{value} kbps</option>}
      {rates.map((r) => (
        <option key={r} value={r}>
          {r} kbps
        </option>
      ))}
    </select>
  )
}

export const DEFAULT_PAD = 40

/** The codec an encoder takes for a bitrate (auto: as odr-audioenc chooses for stereo). */
export function codecFor(bitrate: number, codec?: string): string {
  if (codec && codec !== 'auto') return codec
  return bitrate <= 48 ? 'he_aac_v2' : bitrate <= 80 ? 'he_aac_v1' : 'aac_lc'
}

const CODEC_NAMES: Record<string, string> = { aac_lc: 'AAC-LC', he_aac_v1: 'HE-AAC v1', he_aac_v2: 'HE-AAC v2', mp2: 'MP2' }

export interface Carriage {
  /** kbps left for the sound */
  audio: number
  /** kbps of the PAD (text and slides) */
  pad: number
  /** kbps of error protection and headers (DAB+: Reed-Solomon, superframe header, AU checks) */
  overhead: number
  /** audio frames a second, each carrying the PAD */
  frames: number
  codec: string
}

/** What a sub-channel of `bitrate` kbps leaves for the sound: DAB+ loses about a twelfth to
 *  Reed-Solomon and headers, and every audio frame carries the PAD (AAC-LC 50 frames a second,
 *  HE-AAC 25, MP2 about 42), so the PAD costs AAC-LC twice what it costs HE-AAC. */
export function carriage(bitrate: number, codec: string | undefined, pad: number, sampleRate = 48000): Carriage {
  const c = codecFor(bitrate, codec)
  if (c === 'mp2') {
    const frames = 1000 / 24
    const padK = (pad * 8 * frames) / 1000
    const head = (4 * 8 * frames) / 1000
    return { audio: Math.max(0, bitrate - padK - head), pad: padK, overhead: head, frames, codec: c }
  }
  // audio frames (AUs) in a superframe of 120 ms
  const aus = c === 'aac_lc' ? sampleRate / 8000 : sampleRate / 16000
  const bytes = bitrate * 15
  const rs = bytes - (bytes * 110) / 120
  const head = 3 + (aus - 1) * 1.5 + 2 * aus
  // the PAD goes in a data element of its own in each AU: two bytes more
  const padB = pad > 0 ? aus * (pad + 2) : 0
  const k = (b: number) => (b * 8) / 120
  return { audio: Math.max(0, k(bytes - rs - head - padB)), pad: k(padB), overhead: k(rs + head), frames: aus / 0.12, codec: c }
}

/** What slides aim at for the rate of the PAD, as the server makes them (after the clearest
 *  broadcasters): 4 kbps quality 75 and 12 kB, 8 kbps 85 and 17 kB, 16 kbps and more 90 and 30 kB. */
export function slideAim(padLen: number, frames: number) {
  const k = (padLen * frames * 8) / 1000
  const [q, kb] = k <= 8 ? [75 + 2.5 * (k - 4), 12 + 1.25 * (k - 4)] : [85 + 0.625 * (k - 8), 17 + 1.625 * (k - 8)]
  return { quality: Math.min(90, Math.max(75, Math.round(q))), kb: Math.min(30, Math.max(12, kb)), kbps: k }
}

/** A line telling what is left for the sound, and the whole sum when pointed at. */
export function AudioLeft({ bitrate, codec, pad, sampleRate, short }: { bitrate: number; codec?: string; pad?: number; sampleRate?: number; short?: boolean }) {
  const padLen = pad ?? DEFAULT_PAD
  const c = carriage(bitrate, codec, padLen, sampleRate)
  const aim = slideAim(padLen, c.frames)
  // a slide's bytes in the PAD, less its headers and the share of the radio text
  const slideS = aim.kbps > 0 ? Math.round((aim.kb * 1000) / (Math.max(0, padLen - 4) * c.frames * 0.8)) : 0
  const why = [
    `${bitrate} kbps of the sub-channel:`,
    `  ${c.overhead.toFixed(1)} kbps error protection and headers`,
    `  ${c.pad.toFixed(1)} kbps text and slides (PAD ${padLen} bytes x ${Math.round(c.frames)} frames a second)`,
    `  ${c.audio.toFixed(1)} kbps the sound (${CODEC_NAMES[c.codec] ?? c.codec})`,
    padLen > 0 ? `Slides at JPEG quality ${aim.quality}, up to about ${Math.round(aim.kb)} kB: one goes out in about ${slideS} s.` : 'No PAD: no text, no slides.',
  ].join('\n')
  return (
    <span className="audio-left" title={why}>
      <b>{Math.round(c.audio)}</b> kbps of sound{short ? '' : `, ${CODEC_NAMES[c.codec] ?? c.codec}`}
    </span>
  )
}

/** PAD rates offered beside the bitrate, in kbps: made into bytes per audio frame for the codec. */
const PAD_RATES = [4, 8, 16]

/** Audio frames a second of a codec (resolved), each carrying the PAD. */
const framesOf = (codec: string, sampleRate = 48000) => (codec === 'mp2' ? sampleRate / 1152 : codec === 'aac_lc' ? sampleRate / 960 : sampleRate / 1920)

/** PAD bytes per audio frame of a station on a mux, as the server makes them: `pad_len`, else
 *  `pad_kbps` for its codec, else 40. */
export function padBytes(s: J): number {
  if (s.pad_len) return s.pad_len
  if (s.pad_kbps) return Math.min(196, Math.max(8, Math.round((s.pad_kbps * 125) / framesOf(codecFor(s.bitrate ?? 96, s.codec), s.sample_rate))))
  return DEFAULT_PAD
}

/** The PAD of a station on a mux: 4, 8 or 16 kbps (bytes for its codec), or bytes set by hand.
 *  Nothing set (40 bytes) shows as the rate that is the same for its codec. */
export function PadSel({ s, onChange }: { s: J; onChange: (v: { pad_len?: number; pad_kbps?: number }) => void }) {
  const frames = framesOf(codecFor(s.bitrate ?? 96, s.codec), s.sample_rate)
  const kbps = (bytes: number) => Math.round((bytes * frames * 8) / 100) / 10
  const bytesOf = (k: number) => Math.min(196, Math.max(8, Math.round((k * 125) / frames)))
  const same = PAD_RATES.find((k) => bytesOf(k) === DEFAULT_PAD)
  const value = s.pad_len ? `b${s.pad_len}` : s.pad_kbps ? `k${s.pad_kbps}` : same ? `k${same}` : ''
  return (
    <select
      className="pad"
      value={value}
      title="Text and slides (PAD), taken from the sound. AAC-LC has 50 audio frames a second, HE-AAC 25: the same bytes cost AAC-LC twice the rate, so the PAD is set as a rate and the bytes follow the codec. Less PAD: more sound, smaller slides."
      onChange={(e) => {
        const v = e.target.value
        onChange(v === '' ? {} : v[0] === 'k' ? { pad_kbps: Number(v.slice(1)) } : { pad_len: Number(v.slice(1)) })
      }}
    >
      {!same && <option value="">PAD {kbps(DEFAULT_PAD)} kbps (40 B)</option>}
      {PAD_RATES.map((k) => (
        <option key={k} value={`k${k}`}>
          PAD {k} kbps
        </option>
      ))}
      {s.pad_kbps && !PAD_RATES.includes(s.pad_kbps) && <option value={`k${s.pad_kbps}`}>PAD {s.pad_kbps} kbps</option>}
      {s.pad_len && (
        <option value={`b${s.pad_len}`}>
          PAD {kbps(s.pad_len)} kbps ({s.pad_len} B)
        </option>
      )}
    </select>
  )
}

/** The bitrate of a station on a mux with its PAD under it, and a bar of what the bitrate is
 *  spent on: the sound, the PAD, error protection and headers. */
export function RatePad({ s, bitrate, onRate, onPad }: { s: J; bitrate: number; onRate: (n: number) => void; onPad: (v: { pad_len?: number; pad_kbps?: number }) => void }) {
  const c = carriage(bitrate, s.codec, padBytes(s), s.sample_rate)
  const pc = (k: number) => `${Math.max(0, (k / bitrate) * 100)}%`
  return (
    <div className="ratepad">
      <div className="ratepad-sel">
        <BitrateSel value={bitrate} mp2={s.codec === 'mp2'} onChange={onRate} />
        <PadSel s={s} onChange={onPad} />
      </div>
      <div className="cbar" title={`${bitrate} kbps: ${Math.round(c.audio)} sound, ${c.pad.toFixed(1)} text and slides, ${c.overhead.toFixed(1)} error protection and headers`}>
        <span className="snd" style={{ width: pc(c.audio) }} />
        <span className="padp" style={{ width: pc(c.pad) }} />
      </div>
      <AudioLeft bitrate={bitrate} codec={s.codec} pad={padBytes(s)} sampleRate={s.sample_rate} />
    </div>
  )
}

/** Puts the PAD chosen with `PadSel` into a service of a mux. */
export function putPad(x: J, v: { pad_len?: number; pad_kbps?: number }) {
  delete x.pad_len
  delete x.pad_kbps
  Object.assign(x, v)
}

export function ProtSel({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  return (
    <select className="prot" value={value} onChange={(e) => onChange(e.target.value)}>
      {!PROTECTIONS.some(([k]) => k === value) && <option value={value}>{value}</option>}
      {PROTECTIONS.map(([k, l]) => (
        <option key={k} value={k}>
          {l}
        </option>
      ))}
    </select>
  )
}

/** Above 160 kbps the strongest protection is more than some radios take. */
export const riskyCarriage = (bitrate: number, protection: string, codec?: string) => codec !== 'mp2' && protection === '1-A' && bitrate > 160
