// Building blocks of the config editor: paths into the config JSON, fields, lists, option lists.
import { ArrowDown, ArrowUp, ChevronDown, ChevronRight, Copy, Eye, EyeOff, Plus, Trash2 } from 'lucide-react'
import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { sizeCu } from './cu'
import type { LiveSubchannel } from './types'
import { Switch } from './ui'

// The config JSON exactly as the server sends it (serde names); the server checks it.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type J = any
export type Path = (string | number)[]
export interface Issue {
  level: 'error' | 'warning'
  place: string
  message: string
}

export const getAt = (o: J, p: Path): J => p.reduce((x: J, k) => (x == null ? undefined : x[k]), o)

/** Copy of `o` with the value at `p` replaced; undefined removes the key. */
export function setAt(o: J, p: Path, v: J): J {
  const root = structuredClone(o ?? {})
  let x = root
  for (let i = 0; i < p.length - 1; i++) {
    const k = p[i]
    if (x[k] == null) x[k] = typeof p[i + 1] === 'number' ? [] : {}
    x = x[k]
  }
  const last = p[p.length - 1]
  if (v === undefined && !Array.isArray(x)) delete x[last]
  else x[last] = v
  return root
}

/** `base`, or `base-2`, `base-3`… when taken. */
export function freshId(base: string, items: J[], key = 'id') {
  const taken = new Set(items.map((x) => x?.[key]))
  if (!taken.has(base)) return base
  let n = 2
  while (taken.has(`${base}-${n}`)) n++
  return `${base}-${n}`
}

export const randomHex = (bytes: number) => Array.from(crypto.getRandomValues(new Uint8Array(bytes)), (b) => b.toString(16).padStart(2, '0')).join('')

export interface Ed {
  cfg: J
  orig: J
  set: (p: Path, v: J) => void
  /** several changes as one step: `f` changes a copy of the config; the same `key` within a moment
   * (typing) is one undo step */
  apply: (f: (c: J) => void, key?: string) => void
}
export const EdCtx = createContext<Ed>(null!)
export const useEd = () => useContext(EdCtx)

/* ---------- fields ---------- */

export type Kind = 'text' | 'num' | 'bool' | 'hex' | 'sel' | 'nsel' | 'lines' | 'csv' | 'checks' | 'color' | 'secret'
export interface FD {
  k: string
  l: string
  t: Kind
  /** may be left out: an empty value removes the key */
  opt?: boolean
  o?: readonly string[]
  no?: readonly (readonly [number, string])[]
  /** what the server takes when the key is left out */
  def?: J
  ph?: string
  max?: number
  min?: number
  step?: number
  wide?: boolean
  /** two columns wide */
  w2?: boolean
  tip?: string
  /** labels of the options of sel / checks */
  ol?: Record<string, string>
  /** a line of help under the field */
  help?: string
}
export type X = Partial<FD>
export const tx = (k: string, l: string, x?: X): FD => ({ k, l, t: 'text', ...x })
export const nm = (k: string, l: string, x?: X): FD => ({ k, l, t: 'num', ...x })
export const bo = (k: string, l: string, x?: X): FD => ({ k, l, t: 'bool', ...x })
export const hx = (k: string, l: string, x?: X): FD => ({ k, l, t: 'hex', ...x })
export const se = (k: string, l: string, o: readonly string[], x?: X): FD => ({ k, l, t: 'sel', o, ...x })
export const ln = (k: string, l: string, x?: X): FD => ({ k, l, t: 'lines', wide: true, ...x })
export const cs = (k: string, l: string, x?: X): FD => ({ k, l, t: 'csv', ...x })
export const ch = (k: string, l: string, o: readonly string[], x?: X): FD => ({ k, l, t: 'checks', o, wide: true, ...x })
export const co = (k: string, l: string, x?: X): FD => ({ k, l, t: 'color', opt: true, ...x })
export const sc = (k: string, l: string, x?: X): FD => ({ k, l, t: 'secret', ...x })

/** Text list edited as lines or comma separated; keeps what is typed until it parses differently. */
export function TextList({ value, sep, onChange, ph }: { value: string[]; sep: '\n' | ','; onChange: (v: string[]) => void; ph?: string }) {
  const join = (a: string[]) => a.join(sep === ',' ? ', ' : '\n')
  const parse = (t: string) =>
    t
      .split(sep)
      .map((s) => s.trim())
      .filter(Boolean)
  const [text, setText] = useState(join(value))
  const key = JSON.stringify(value)
  useEffect(() => {
    if (JSON.stringify(parse(text)) !== key) setText(join(value))
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key])
  const change = (t: string) => {
    setText(t)
    onChange(parse(t))
  }
  if (sep === ',') return <input value={text} placeholder={ph} onChange={(e) => change(e.target.value)} />
  return <textarea rows={Math.min(10, Math.max(1, text.split('\n').length))} value={text} placeholder={ph} onChange={(e) => change(e.target.value)} />
}

export function Checks({ value, opts, labels, onChange }: { value: string[]; opts: readonly string[]; labels?: Record<string, string>; onChange: (v: string[]) => void }) {
  const all = [...opts, ...value.filter((v) => !opts.includes(v))]
  return (
    <div className="chips">
      {all.map((o) => {
        const on = value.includes(o)
        return (
          <button key={o} type="button" title={o} className={'chip' + (on ? ' on' : '')} onClick={() => onChange(on ? value.filter((v) => v !== o) : [...value, o])}>
            {labels?.[o] ?? o}
          </button>
        )
      })}
      {all.length === 0 && <span className="hint">nothing to choose yet</span>}
    </div>
  )
}

export function Secret({ p, d }: { p: Path; d: FD }) {
  const { cfg, orig, set } = useEd()
  const [show, setShow] = useState(false)
  const v = getAt(cfg, p)
  const saved = getAt(orig, p) === '***'
  const masked = v === '***'
  return (
    <span className="secret">
      <input
        type={show ? 'text' : 'password'}
        autoComplete="new-password"
        value={masked ? '' : (v ?? '')}
        placeholder={masked ? 'saved, type to replace' : d.ph}
        onChange={(e) => set(p, e.target.value === '' ? (saved ? '***' : d.opt ? undefined : '') : e.target.value)}
      />
      <button type="button" className="icon" title={show ? 'Hide' : 'Show'} onClick={() => setShow(!show)}>
        {show ? <EyeOff size={14} /> : <Eye size={14} />}
      </button>
      {d.opt && v != null && (
        <button type="button" className="icon bad" title="Remove" onClick={() => set(p, undefined)}>
          <Trash2 size={14} />
        </button>
      )}
    </span>
  )
}

export function Field({ p, d }: { p: Path; d: FD }) {
  const { cfg, set } = useEd()
  const v = getAt(cfg, p)
  const put = (x: J) => set(p, x)
  const str = (s: string) => put(d.opt && s === '' ? undefined : s)
  let input: ReactNode
  switch (d.t) {
    case 'text':
      input = <input value={v ?? ''} maxLength={d.max} placeholder={d.ph} onChange={(e) => str(e.target.value)} />
      break
    case 'hex':
      input = <input className="mono" value={v ?? ''} placeholder={d.ph ?? '0x…'} onChange={(e) => str(e.target.value)} />
      break
    case 'num':
      input = (
        <input
          type="number"
          value={v ?? ''}
          min={d.min}
          max={d.max}
          step={d.step ?? 'any'}
          placeholder={d.ph ?? (d.def !== undefined ? String(d.def) : '')}
          onChange={(e) => put(e.target.value === '' ? undefined : Number(e.target.value))}
        />
      )
      break
    case 'bool': {
      const on = Boolean(v ?? d.def ?? false)
      input = <Switch on={on} onChange={() => put(!on)} />
      break
    }
    case 'sel': {
      const opts = d.o ?? []
      // with a default among the options: shown as chosen, and choosing it leaves the key out
      const hasDef = d.def !== undefined && opts.includes(d.def)
      input = (
        <select
          value={v ?? (hasDef ? d.def : '')}
          onChange={(e) => put(e.target.value === '' || (hasDef && e.target.value === d.def) ? undefined : e.target.value)}
        >
          {!hasDef && (d.opt || v == null) && <option value="">{d.ph ?? (d.opt ? 'none' : 'choose')}</option>}
          {v != null && v !== '' && !opts.includes(v) && <option value={v}>{v}</option>}
          {opts.map((o) => (
            <option key={o} value={o}>
              {d.ol?.[o] ?? o}
            </option>
          ))}
        </select>
      )
      break
    }
    case 'nsel':
      input = (
        <select value={v ?? ''} onChange={(e) => put(e.target.value === '' ? undefined : Number(e.target.value))}>
          <option value="">{d.ph ?? 'none'}</option>
          {(d.no ?? []).map(([n, l]) => (
            <option key={n} value={n}>
              {n} {l}
            </option>
          ))}
        </select>
      )
      break
    case 'lines':
    case 'csv':
      input = <TextList value={v ?? []} sep={d.t === 'lines' ? '\n' : ','} ph={d.ph} onChange={(a) => put(d.opt && a.length === 0 ? undefined : a)} />
      break
    case 'checks':
      input = <Checks value={v ?? []} opts={d.o ?? []} labels={d.ol} onChange={put} />
      break
    case 'color':
      input = (
        <span className="color">
          <input type="color" value={/^#[0-9a-f]{6}$/i.test(v ?? '') ? v : '#ffffff'} onChange={(e) => put(e.target.value)} />
          <input value={v ?? ''} placeholder={d.ph ?? 'default'} onChange={(e) => str(e.target.value)} />
        </span>
      )
      break
    case 'secret':
      input = <Secret p={p} d={d} />
      break
  }
  return (
    <div className={'f' + (d.wide ? ' wide' : d.w2 ? ' w2' : '')} title={d.tip}>
      <span>{d.l}</span>
      {input}
      {d.help && <small className="help">{d.help}</small>}
    </div>
  )
}

export function Fields({ p, f, children }: { p: Path; f: FD[]; children?: ReactNode }) {
  return (
    <div className="fields">
      {f.map((d) => (
        <Field key={d.k} p={[...p, d.k]} d={d} />
      ))}
      {children}
    </div>
  )
}

export interface Variant {
  label: string
  make: () => J
  f: FD[]
}

/** An object tagged with `kind`: choosing another kind starts it anew. */
export function VariantFields({ p, l, variants, none, lead }: { p: Path; l: string; variants: Record<string, Variant>; none?: string; lead?: ReactNode }) {
  const { cfg, set } = useEd()
  const v = getAt(cfg, p)
  const kind: string = v?.kind ?? ''
  const cur = variants[kind]
  return (
    <div className="fields">
      {lead}
      <div className="f">
        <span>{l}</span>
        <select
          value={kind}
          onChange={(e) => {
            const k = e.target.value
            set(p, k === '' ? undefined : { kind: k, ...variants[k].make() })
          }}
        >
          {(none !== undefined || !cur) && <option value="">{none ?? 'choose'}</option>}
          {Object.entries(variants).map(([k, x]) => (
            <option key={k} value={k}>
              {x.label}
            </option>
          ))}
        </select>
      </div>
      {cur?.f.map((d) => (
        <Field key={kind + d.k} p={[...p, d.k]} d={d} />
      ))}
    </div>
  )
}

/** A section that may be left out of the config. */
export function Opt({
  p,
  title,
  make,
  tip,
  also,
  children,
}: {
  p: Path
  title: string
  make: () => J
  tip?: string
  /** further changes when switched (on: switched on), in the same step */
  also?: (on: boolean, c: J) => void
  children: ReactNode
}) {
  const { cfg, set, apply } = useEd()
  const on = getAt(cfg, p) != null
  const toggle = () => {
    if (!also) return set(p, on ? undefined : make())
    apply((c) => {
      const parent = getAt(c, p.slice(0, -1))
      const k = p[p.length - 1]
      if (on) delete parent[k]
      else parent[k] = make()
      also(!on, c)
    })
  }
  return (
    <div className={'opt' + (on ? ' on' : '')}>
      <div className="opt-head">
        <Switch on={on} onChange={toggle} />
        <b>{title}</b>
        {tip && <span className="hint">{tip}</span>}
      </div>
      {on && <div className="opt-body">{children}</div>}
    </div>
  )
}

/** Items of an array: add, duplicate, move, remove. Folded with a summary line, or `flat`. */
export function List({
  p,
  make,
  head,
  body,
  add,
  flat,
  empty,
  initialOpen,
  focus,
  onOpen,
}: {
  p: Path
  make: (items: J[]) => J
  head?: (it: J, i: number) => ReactNode
  body: (ip: Path, it: J, i: number) => ReactNode
  add: string
  flat?: boolean
  empty?: string
  initialOpen?: number
  /** open, show and mark item `i`; a new `seq` repeats it */
  focus?: { i: number; seq: number } | null
  onOpen?: (i: number) => void
}) {
  const { cfg, set } = useEd()
  const items: J[] = getAt(cfg, p) ?? []
  const [open, setOpen] = useState<Set<number>>(() => new Set(initialOpen !== undefined && !Number.isNaN(initialOpen) ? [initialOpen] : []))
  const refs = useRef<(HTMLDivElement | null)[]>([])
  useEffect(() => {
    if (!focus) return
    setOpen((s) => new Set(s).add(focus.i))
    requestAnimationFrame(() => refs.current[focus.i]?.scrollIntoView({ behavior: 'smooth', block: 'start' }))
  }, [focus?.seq])
  const toggle = (i: number) => {
    if (!open.has(i)) onOpen?.(i)
    setOpen((s) => {
      const n = new Set(s)
      if (n.has(i)) n.delete(i)
      else n.add(i)
      return n
    })
  }
  const move = (i: number, d: number) => {
    const a = [...items]
    const [x] = a.splice(i, 1)
    a.splice(i + d, 0, x)
    set(p, a)
  }
  const copy = (i: number) => {
    const x = structuredClone(items[i])
    if (typeof x?.id === 'string') x.id = freshId(x.id, items)
    else if (typeof x?.name === 'string') x.name = freshId(x.name, items, 'name')
    set(p, [...items.slice(0, i + 1), x, ...items.slice(i + 1)])
  }
  const tools = (i: number) => (
    <span className="item-tools" onClick={(e) => e.stopPropagation()}>
      <button className="icon" title="Move up" disabled={i === 0} onClick={() => move(i, -1)}>
        <ArrowUp size={14} />
      </button>
      <button className="icon" title="Move down" disabled={i === items.length - 1} onClick={() => move(i, 1)}>
        <ArrowDown size={14} />
      </button>
      <button className="icon" title="Duplicate" onClick={() => copy(i)}>
        <Copy size={14} />
      </button>
      <button className="icon bad" title="Remove" onClick={() => set(p, items.filter((_, j) => j !== i))}>
        <Trash2 size={14} />
      </button>
    </span>
  )
  return (
    <div className="list">
      {items.length === 0 && <p className="hint">{empty ?? 'None.'}</p>}
      {items.map((it, i) =>
        flat ? (
          <div key={i} className="item flat">
            <div className="item-body">{body([...p, i], it, i)}</div>
            {tools(i)}
          </div>
        ) : (
          <div key={i} ref={(e) => void (refs.current[i] = e)} className={'item' + (open.has(i) ? ' open' : '') + (focus?.i === i ? ' focus' : '')}>
            <div className="item-head" onClick={() => toggle(i)}>
              {open.has(i) ? <ChevronDown size={16} /> : <ChevronRight size={16} />}
              <span className="item-sum">{head?.(it, i)}</span>
              <span className="grow" />
              {tools(i)}
            </div>
            {open.has(i) && <div className="item-body">{body([...p, i], it, i)}</div>}
          </div>
        ),
      )}
      <button
        className="link add"
        onClick={() => {
          set(p, [...items, make(items)])
          setOpen((s) => new Set(s).add(items.length))
        }}
      >
        <Plus size={14} /> {add}
      </button>
    </div>
  )
}

/** Chips to pick one of the muxes / sources, with add, duplicate and remove. */
export function Picker({ p, names, sel, onSel, make, what }: { p: Path; names: string[]; sel: number; onSel: (i: number) => void; make: (items: J[]) => J; what: string }) {
  const { cfg, set } = useEd()
  const items: J[] = getAt(cfg, p) ?? []
  return (
    <div className="picker">
      {names.map((n, k) => (
        <button key={k} className={'chip big' + (k === sel ? ' on' : '')} onClick={() => onSel(k)}>
          {n}
        </button>
      ))}
      <button
        className="link add"
        onClick={() => {
          set(p, [...items, make(items)])
          onSel(items.length)
        }}
      >
        <Plus size={14} /> New {what}
      </button>
      <span className="grow" />
      {items.length > 0 && (
        <>
          <button
            className="link add"
            onClick={() => {
              const x = structuredClone(items[sel])
              x.id = freshId(x.id, items)
              set(p, [...items, x])
              onSel(items.length)
            }}
          >
            <Copy size={14} /> Duplicate
          </button>
          <button
            className="link add bad"
            onClick={() => {
              if (!confirm(`Remove ${what} "${names[sel]}" from the config?`)) return
              set(
                p,
                items.filter((_, j) => j !== sel),
              )
              onSel(Math.max(0, sel - 1))
            }}
          >
            <Trash2 size={14} /> Remove
          </button>
        </>
      )}
    </div>
  )
}

/* ---------- option lists ---------- */

export const KINDS = ['dabplus', 'dab', 'packet', 'enhanced_packet', 'data']
export const PROTECTIONS = ['1-A', '2-A', '3-A', '4-A', '1-B', '2-B', '3-B', '4-B', 'UEP-1', 'UEP-2', 'UEP-3', 'UEP-4', 'UEP-5']
export const USER_APPS = ['slideshow', 'spi', 'journaline', 'website', 'tpeg']
export const ANN_TYPES = ['traffic', 'transport', 'warning', 'news', 'weather', 'event', 'special', 'programme', 'sport', 'finance']
export const CODECS = ['auto', 'aac_lc', 'he_aac_v1', 'he_aac_v2', 'mp2']
export const FILTERS = ['explicit', 'radio_edit', 'caps']
export const LINK_KINDS = ['fm', 'dab', 'drm', 'amss']
export const PTY = [
  'None', 'News', 'Current Affairs', 'Information', 'Sport', 'Education', 'Drama', 'Culture', 'Science', 'Varied', 'Pop Music', 'Rock Music', 'Easy Listening',
  'Light Classical', 'Serious Classical', 'Other Music', 'Weather', 'Finance', "Children's", 'Social Affairs', 'Religion', 'Phone In', 'Travel', 'Leisure',
  'Jazz Music', 'Country Music', 'National Music', 'Oldies Music', 'Folk Music', 'Documentary',
].map((l, n) => [n, l] as const)

export const OUTPUTS: Record<string, Variant> = {
  edi_tcp: {
    label: 'EDI, modulators connect to us (TCP)',
    make: () => ({ listen: '0.0.0.0:13000' }),
    f: [tx('listen', 'Address and port', { ph: '0.0.0.0:13000', help: 'odr-dabmod / transmitter: input edi, source tcp://<this host>:13000' })],
  },
  edi_udp: {
    label: 'EDI, we send to an address (UDP)',
    make: () => ({ destination: '', pft: true }),
    f: [
      tx('destination', 'Send to', { ph: '239.1.2.3:9000', help: 'unicast or multicast host:port' }),
      nm('source_port', 'From port', { opt: true, ph: 'any' }),
      bo('pft', 'PFT (fragments + FEC)', { help: 'needed for FEC; most transmitters take it' }),
      nm('fec', 'FEC', { opt: true, min: 0, max: 5, ph: 'none' }),
    ],
  },
  eti_tcp: { label: 'ETI, connect to us (TCP)', make: () => ({ listen: '0.0.0.0:9201' }), f: [tx('listen', 'Address and port', { ph: '0.0.0.0:9201' })] },
  zmq: { label: 'ZMQ (not supported yet, use EDI)', make: () => ({ bind: 'tcp://*:9100' }), f: [tx('bind', 'Bind')] },
  file: { label: 'ETI recording to a file', make: () => ({ path: '/data/mux.eti' }), f: [tx('path', 'File', { wide: true })] },
}

export const NOW_PLAYING: Record<string, Variant> = {
  icy: { label: 'ICY title of the stream', make: () => ({}), f: [] },
  file: { label: 'file "Artist - Title"', make: () => ({ path: '' }), f: [tx('path', 'File', { w2: true })] },
  http: {
    label: 'JSON over HTTP',
    make: () => ({ url: '', interval_s: 5, artist: 'artist', title: 'title' }),
    f: [
      tx('url', 'URL', { w2: true, ph: 'http://playout.example/now.json' }),
      nm('interval_s', 'Every s', { min: 1 }),
      tx('artist', 'Artist key', { tip: 'path like data.0.artist; "a|b" takes b when a is empty' }),
      tx('title', 'Title key'),
      tx('cover', 'Cover key', { opt: true }),
      tx('duration', 'Duration key', { opt: true, tip: 'seconds; the item ends after it' }),
    ],
  },
  push: { label: 'pushed by the playout (POST /api/nowplaying)', make: () => ({}), f: [] },
}

export function plannedMap(m: J): LiveSubchannel[] {
  let start = 0
  return (m.subchannel ?? []).map((s: J) => {
    const size = sizeCu(s.bitrate, s.protection ?? '') ?? 0
    const out: LiveSubchannel = {
      id: s.subch_id,
      start,
      size,
      bitrate: s.bitrate,
      protection: s.protection,
      audio: s.kind === 'dabplus' || s.kind === 'dab',
      services: (m.service ?? []).filter((v: J) => (v.component ?? []).some((c: J) => c.subchannel === s.id)).map((v: J) => v.label),
    }
    start += size
    return out
  })
}

export function inputSummary(i: J): string {
  if (!i) return 'no input'
  switch (i.kind) {
    case 'encoder':
      return `encoder ${i.output}`
    case 'zmq':
    case 'edi':
      return `${i.kind} ${i.uri}`
    case 'file':
      return `file ${i.path}`
    case 'take':
      return `from a partner: ${i.take}`
    case 'journaline':
      return `Journaline, ${(i.feeds ?? []).length} feeds`
  }
  return i.kind
}


/** A free SId for a new service of mux `m`: after the highest one of the config, else from the EId. */
export function nextSid(m: J, cfg: J): string {
  const all = (cfg.mux ?? []).flatMap((x: J) => (x.service ?? []).map((s: J) => parseInt(String(s.sid), 16))).filter((n: number) => n > 0 && n <= 0xffff)
  const own = (m.service ?? []).map((s: J) => parseInt(String(s.sid), 16)).filter((n: number) => n > 0 && n <= 0xffff)
  let n = own.length ? Math.max(...own) + 1 : ((parseInt(String(m.eid), 16) >> 12) << 12) + 1
  while (all.includes(n)) n++
  return `0x${n.toString(16).toUpperCase().padStart(4, '0')}`
}

export const ids = (a: J[] | undefined) => (a ?? []).map((x) => x.id as string)
export const encoderOutputs = (cfg: J): string[] => (cfg.source ?? []).flatMap((s: J) => (s.output ?? []).map((o: J) => `${s.id}/${o.id}`))


/** Names of the sources for people: the station labels that use them (in mux `m` first). */
export function sourceLabels(cfg: J, m?: J): Record<string, string> {
  const out: Record<string, string> = {}
  const muxes: J[] = m ? [m, ...(cfg.mux ?? []).filter((x: J) => x !== m)] : (cfg.mux ?? [])
  for (const mx of muxes)
    for (const svc of mx.service ?? []) {
      const sub = (mx.subchannel ?? []).find((x: J) => x.id === svc.component?.[0]?.subchannel)
      const src = sub?.input?.kind === 'encoder' ? String(sub.input.output).split('/')[0] : null
      if (src && !out[src]) out[src] = svc.label
    }
  for (const s of cfg.source ?? []) if (!out[s.id]) out[s.id] = s.id
  return out
}

/** The silence guard of a mux: stations watched, all / any, times. */
export function GuardOpt({ p, mux }: { p: Path; mux: J }) {
  const { cfg } = useEd()
  const labels = sourceLabels(cfg, mux)
  // stations of this mux first
  const mine = (mux.subchannel ?? []).filter((x: J) => x.input?.kind === 'encoder').map((x: J) => String(x.input.output).split('/')[0])
  const opts = [...new Set([...mine, ...ids(cfg.source)])]
  return (
    <Opt p={p} title="Silence guard" tip="switch the mux output off while the chosen stations are silent" make={() => ({ sources: mine.slice(0, 1), stop_after_s: 300, start_after_s: 10 })}>
      <Fields
        p={p}
        f={[
          ch('sources', 'Stations watched', opts, { ol: labels }),
          se('when', 'Off when', ['all', 'any'], { opt: true, def: 'all', ol: { all: 'all of them are silent', any: 'any one of them is silent' } }),
          nm('stop_after_s', 'Silent for s', { min: 1, help: 'then the output stops' }),
          nm('start_after_s', 'Sound again for s', { min: 1, help: 'then it starts again' }),
        ]}
      />
    </Opt>
  )
}

export function TemplateNote({ p, what }: { p: Path; what: string }) {
  const { cfg, set } = useEd()
  const t = getAt(cfg, p)
  return (
    <div className="f w2">
      <span>{what}</span>
      <div className="row tight">
        {t ? <span>designed in the slide editor, {(t.layer ?? []).length} layers</span> : <span className="hint">from the style above</span>}
        <a href="#slides">open the slide editor</a>
        {t && (
          <button className="link bad" onClick={() => set(p, undefined)}>
            back to the style
          </button>
        )}
      </div>
    </div>
  )
}

/** Where a sub-channel can get its data from. */
export function inputVariants(cfg: J): Record<string, Variant> {
  const outs = encoderOutputs(cfg)
  const takes = ids((cfg.partner ?? []).flatMap((p: J) => p.take ?? []))
  return {
    encoder: {
      label: 'our encoder (audio source)',
      make: () => ({ output: outs[0] ?? '' }),
      f: [
        se('output', 'Encoder output', outs, { help: 'source/output from the Audio sources tab' }),
        tx('external_zmq', 'External odr-audioenc', { opt: true, ph: 'tcp://*:9001', help: 'only while the old odr-audioenc still encodes it' }),
      ],
    },
    zmq: {
      label: 'odr-audioenc over ZMQ',
      make: () => ({ uri: 'tcp://*:9001' }),
      f: [
        tx('uri', 'Listen on', { ph: 'tcp://*:9001', help: 'odr-audioenc ... -o tcp://<this host>:9001' }),
        nm('buffer', 'Buffer frames', { opt: true, ph: '42' }),
        nm('prebuffer', 'Prebuffer frames', { opt: true, ph: '21' }),
      ],
    },
    edi: { label: 'an encoder over EDI', make: () => ({ uri: 'tcp://0.0.0.0:9001' }), f: [tx('uri', 'Listen on', { ph: 'tcp://0.0.0.0:9001', help: 'odr-audioenc ... -e tcp://<this host>:9001' })] },
    file: {
      label: 'packet data file (SPI, EPG)',
      make: () => ({ path: '' }),
      f: [tx('path', 'File', { wide: true, ph: '/data/spi.dat', help: 'written by the SPI / EPG generator' }), bo('load_entire_file', 'Load whole file')],
    },
    take: {
      label: 'station of a partner',
      make: () => ({ take: takes[0] ?? '' }),
      f: [se('take', 'Station', takes, { help: 'stations of partners are set up in Exchange' })],
    },
    journaline: {
      label: 'Journaline from RSS',
      make: () => ({ title: 'News', feeds: [], refresh_s: 600, address: 1, packet_len: 96 }),
      f: [tx('title', 'Title'), nm('refresh_s', 'Refresh s', { min: 30 }), nm('address', 'Packet address', { min: 1, max: 1023 }), nm('packet_len', 'Packet length')],
    },
  }
}

export const newMux = (items: J[]): J => ({ id: freshId('mux', items), active: true, eid: '0x1000', ecc: '0xE2', label: 'New mux', short_label: 'New' })

/** "Name" and "Short name" together: the short one follows the name until it is edited by hand. */
export const autoShort = (s: string) => s.trim().slice(0, 8).trim()

export function NameFields({ p, what = 'Name on radios' }: { p: Path; what?: string }) {
  const { cfg, apply } = useEd()
  const o = getAt(cfg, p) ?? {}
  const key = JSON.stringify(p)
  return (
    <>
      <div className="f">
        <span>{what} (16)</span>
        <input
          value={o.label ?? ''}
          maxLength={16}
          onChange={(e) => {
            const v = e.target.value
            apply((c) => {
              const x = getAt(c, p)
              const follows = !x.short_label || x.short_label === autoShort(x.label ?? '')
              x.label = v
              if (follows) x.short_label = autoShort(v)
            }, key + 'label')
          }}
        />
      </div>
      <div className="f" title="letters of the name, in order">
        <span>Short name (8)</span>
        <input value={o.short_label ?? ''} maxLength={8} onChange={(e) => apply((c) => void (getAt(c, p).short_label = e.target.value), key + 'short')} />
      </div>
    </>
  )
}

/** "source/output" to its two parts. */
export const splitOut = (o: string): [string, string] => {
  const i = String(o).indexOf('/')
  return i < 0 ? [String(o), ''] : [String(o).slice(0, i), String(o).slice(i + 1)]
}

export const slug = (s: string) =>
  s
    .toLowerCase()
    .replace(/ł/g, 'l')
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
