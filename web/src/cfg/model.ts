// What the config pages need to know about the config: stations, how a mux carries them, its
// capacity, the option lists.
import { sizeCu } from '../cu'
import type { LiveSubchannel } from '../types'
import type { J } from '../cfgkit'

export const AAC_RATES = [24, 32, 40, 48, 56, 64, 72, 80, 88, 96, 104, 112, 120, 128, 136, 144, 152, 160, 168, 176, 184, 192]
export const MP2_RATES = [32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384]

export const PROTECTIONS: [string, string][] = [
  ['1-A', '1-A strongest'],
  ['2-A', '2-A strong'],
  ['3-A', '3-A standard'],
  ['4-A', '4-A light'],
  ['1-B', '1-B'],
  ['2-B', '2-B'],
  ['3-B', '3-B'],
  ['4-B', '4-B'],
  ['UEP-1', 'UEP-1'],
  ['UEP-2', 'UEP-2'],
  ['UEP-3', 'UEP-3'],
  ['UEP-4', 'UEP-4'],
  ['UEP-5', 'UEP-5'],
]
export const CODECS: [string, string][] = [
  ['auto', 'auto (from the bitrate)'],
  ['aac_lc', 'AAC-LC'],
  ['he_aac_v1', 'HE-AAC v1'],
  ['he_aac_v2', 'HE-AAC v2'],
  ['mp2', 'MP2 (old DAB)'],
]
export const PTYS: [number, string][] = [
  'None', 'News', 'Current Affairs', 'Information', 'Sport', 'Education', 'Drama', 'Culture', 'Science', 'Varied', 'Pop Music', 'Rock Music', 'Easy Listening',
  'Light Classical', 'Serious Classical', 'Other Music', 'Weather', 'Finance', "Children's", 'Social Affairs', 'Religion', 'Phone In', 'Travel', 'Leisure',
  'Jazz Music', 'Country Music', 'National Music', 'Oldies Music', 'Folk Music', 'Documentary',
].map((l, n) => [n, `${n} ${l}`])
export const COVERS: [string, string][] = [
  ['itunes', 'iTunes'],
  ['deezer', 'Deezer'],
  ['off', 'None'],
]
export const FILTERS: [string, string][] = [
  ['explicit', 'drop [Explicit]'],
  ['radio_edit', 'drop (Radio Edit)'],
  ['caps', 'ALL CAPS to Title Case'],
  ['join_artists', '"A; B" to "A & B"'],
]
export const USER_APPS: [string, string][] = [
  ['slideshow', 'Slides'],
  ['spi', 'EPG (SPI)'],
  ['journaline', 'Journaline'],
  ['website', 'Website'],
  ['tpeg', 'TPEG'],
]
export const ANN_TYPES: [string, string][] = [
  ['traffic', 'Traffic'],
  ['transport', 'Transport'],
  ['warning', 'Warning'],
  ['news', 'News'],
  ['weather', 'Weather'],
  ['event', 'Event'],
  ['special', 'Special event'],
  ['programme', 'Programme'],
  ['sport', 'Sport'],
  ['finance', 'Finance'],
]
export const DATA_KINDS: [string, string][] = [
  ['packet', 'Packet mode'],
  ['enhanced_packet', 'Packet mode with FEC'],
  ['data', 'Stream data'],
  ['dabplus', 'DAB+ audio'],
  ['dab', 'DAB audio (MP2)'],
]

/** Band III channels. */
export const CHANNELS = ['5', '6', '7', '8', '9', '10', '11', '12'].flatMap((n) => ['A', 'B', 'C', 'D'].map((l) => n + l)).concat(['13A', '13B', '13C', '13D', '13E', '13F'])

export const stationOf = (cfg: J, id?: string): J | undefined => (id ? (cfg.station ?? []).find((s: J) => s.id === id) : undefined)

/** A station taken from a partner, by the id muxes take it by. */
export const takeOf = (cfg: J, id?: string): J | undefined => (id ? ((cfg.partner ?? []) as J[]).flatMap((p) => (p.take ?? []) as J[]).find((t) => t.id === id) : undefined)

/** The partner a taken station comes from. */
export const partnerOfTake = (cfg: J, id?: string): J | undefined => (id ? ((cfg.partner ?? []) as J[]).find((p) => ((p.take ?? []) as J[]).some((t) => t.id === id)) : undefined)

/** The name of a service on radios (its own, else its station's). */
export const svcLabel = (cfg: J, svc: J): string => svc.label || stationOf(cfg, svc.station)?.label || takeOf(cfg, svc.take)?.label || svc.id || svc.station || svc.take || '?'

export const isAudioKind = (k: string) => k === 'dabplus' || k === 'dab'

export interface Entry {
  key: string
  subch: number
  bitrate: number
  protection: string
  label: string
  audio: boolean
  /** a station service: its index in mux.service */
  si?: number
  /** a written-out sub-channel: its index in mux.subchannel */
  xi?: number
}

/** What a mux carries, in the order the mux sends it: stations first, then the other sub-channels
 * (as the runtime does it), with the sub-channel numbers it will get. */
export function planOf(m: J, cfg: J): Entry[] {
  const subs: J[] = m.subchannel ?? []
  const svcs: J[] = m.service ?? []
  const taken = new Set<number>([...subs.map((x) => x.subch_id), ...svcs.filter((s) => (s.station || s.take) && s.subch_id != null).map((s) => s.subch_id)])
  const out: Entry[] = []
  svcs.forEach((s, si) => {
    if (!s.station) return
    let n: number = s.subch_id
    if (n == null) {
      n = 0
      while (taken.has(n)) n++
      taken.add(n)
    }
    out.push({ key: `s${si}`, subch: n, bitrate: s.bitrate ?? 96, protection: s.protection ?? '3-A', label: svcLabel(cfg, s), audio: true, si })
  })
  subs.forEach((x, xi) => {
    const users = svcs.filter((s) => !s.station && (s.component ?? []).some((c: J) => c.subchannel === x.id)).map((s) => s.label)
    out.push({ key: `x${xi}`, subch: x.subch_id, bitrate: x.bitrate, protection: x.protection, label: users.join(', ') || x.id, audio: isAudioKind(x.kind), xi })
  })
  // stations of partners: after the others, at the bitrate they come at
  svcs.forEach((s, si) => {
    if (!s.take) return
    let n: number = s.subch_id
    if (n == null) {
      n = 0
      while (taken.has(n)) n++
      taken.add(n)
    }
    out.push({ key: `t${si}`, subch: n, bitrate: takeOf(cfg, s.take)?.bitrate ?? 96, protection: s.protection ?? '3-A', label: svcLabel(cfg, s), audio: true })
  })
  // the programme guide DABforge makes: a sub-channel of its own, numbered from the top
  if (m.spi) {
    let n: number = m.spi.subch_id
    if (n == null || taken.has(n)) {
      n = 63
      while (taken.has(n)) n--
    }
    out.push({ key: 'spi', subch: n, bitrate: m.spi.bitrate ?? 16, protection: m.spi.protection ?? '3-A', label: 'EPG', audio: false })
  }
  return out
}

export const cuOf = (e: { bitrate: number; protection: string }) => sizeCu(e.bitrate, e.protection ?? '') ?? 0

/** The plan as the capacity map shows it. */
export function mapOf(plan: Entry[]): LiveSubchannel[] {
  let start = 0
  return plan.map((e) => {
    const size = cuOf(e)
    const s: LiveSubchannel = { id: e.subch, start, size, bitrate: e.bitrate, protection: e.protection, audio: e.audio, services: [e.label] }
    start += size
    return s
  })
}

/** The written-out services and sub-channels of a mux (data, or audio not from a station). */
export function dataOf(m: J): { xi: number; sub: J; si: number; svc?: J }[] {
  const svcs: J[] = m.service ?? []
  return (m.subchannel ?? []).map((sub: J, xi: number) => {
    const si = svcs.findIndex((s) => !s.station && (s.component ?? []).some((c: J) => c.subchannel === sub.id))
    return { xi, sub, si, svc: si >= 0 ? svcs[si] : undefined }
  })
}

/** A free SId for a new station: after the highest one of the config. */
export function nextSid(cfg: J): string {
  const all: number[] = [
    ...(cfg.station ?? []).map((s: J) => parseInt(String(s.sid ?? '0'), 16)),
    ...(cfg.mux ?? []).flatMap((m: J) => (m.service ?? []).map((s: J) => parseInt(String(s.sid ?? '0'), 16))),
  ].filter((n) => n > 0 && n <= 0xffff)
  let n = all.length ? Math.max(...all) + 1 : 0x1001
  while (all.includes(n)) n++
  return `0x${n.toString(16).toUpperCase().padStart(4, '0')}`
}

/** The lowest sub-channel number a mux does not use. */
export function nextSubch(m: J, cfg: J): number {
  const used = new Set(planOf(m, cfg).map((e) => e.subch))
  let n = 0
  while (used.has(n)) n++
  return n
}

export const host = (url?: string) => {
  if (!url) return null
  try {
    return new URL(url).host
  } catch {
    return url
  }
}

/** Where in the web UI a problem can be put right, from the place the check names ("station X",
 *  "mux X / service Y", ...); null when there is no page for it. */
export function placeRoute(cfg: J, place: string): string | null {
  const [head, ...rest] = place.split(' / ')
  const tail = rest.join(' / ')
  const after = (text: string, word: string) => (text.startsWith(word + ' ') ? text.slice(word.length + 1).trim() : null)
  const station = after(head, 'station')
  if (station !== null) {
    const i = ((cfg.station ?? []) as J[]).findIndex((s) => s.label === station || s.id === station)
    return i >= 0 ? `stations/${i}` : 'stations'
  }
  const source = after(head, 'source')
  if (source !== null) {
    const i = ((cfg.station ?? []) as J[]).findIndex((s) => s.id === source)
    return i >= 0 ? `stations/${i}` : null
  }
  if (head.startsWith('partner ')) return 'exchange'
  if (head.startsWith('monitor ') || head === 'listening') return 'monitoring'
  const mux = after(head, 'mux')
  if (mux === null) return null
  // the mux by its id or its label; what follows it in the same part ("mux X management") is left out
  const muxes = (cfg.mux ?? []) as J[]
  let mi = muxes.findIndex((m) => m.id === mux || m.label === mux)
  if (mi < 0) mi = muxes.findIndex((m) => mux.startsWith(m.id + ' ') || mux.startsWith((m.label ?? '\u0000') + ' '))
  if (mi < 0) return 'muxes'
  const svcs = (muxes[mi].service ?? []) as J[]
  const name = after(tail, 'service') ?? after(tail, 'station') ?? after(tail, 'subchannel')
  if (name !== null) {
    const si = svcs.findIndex((s) => (s.id || s.station || s.take) === name || s.station === name)
    if (si >= 0 && svcs[si].station) return `muxes/${mi}/svc/${si}`
    if (si >= 0 && svcs[si].take) return `muxes/${mi}`
    return tail.startsWith('subchannel') || si >= 0 ? `muxes/${mi}/epg` : `muxes/${mi}`
  }
  if (tail.startsWith('linkage set')) return `muxes/${mi}/linking`
  return `muxes/${mi}`
}
