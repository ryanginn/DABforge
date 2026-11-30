// What is wrong on air now, in words: the number next to Monitoring in the menu counts these, and
// the Monitoring page lists them.
import type { Data } from './pages'

export interface Problem {
  /** the mux it is on */
  mux: string
  /** the station, when it is about one */
  station?: string
  what: string
  /** the page that shows more */
  page: string
}

const STATE: Record<string, string> = { silence: 'silent', no_data: 'no sound data comes', unstable: 'errors in the sound' }

export function problemsOf(d: Data, cfg?: { mux?: { id: string; label?: string }[] } | null): Problem[] {
  const out: Problem[] = []
  for (const m of d.monitors) {
    const mi = cfg?.mux?.findIndex((x) => x.id === m.configMux) ?? -1
    // a mux that is off air says no name itself: the one the config gives it
    const name = m.label || cfg?.mux?.[mi]?.label || m.configMux || m.id
    const page = mi >= 0 ? `muxes/${mi}` : `muxes/watched/${encodeURIComponent(m.id)}`
    if (!m.onAir) {
      out.push({ mux: name, what: `off air${m.lastError ? ` (${m.lastError})` : ''}`, page })
      continue
    }
    for (const s of m.services) {
      const what = STATE[s.state]
      if (what) out.push({ mux: name, station: s.label.trim() || s.sid.toString(16).toUpperCase(), what, page })
    }
    if (m.diff.length) out.push({ mux: name, what: `on air differs from the config (${m.diff.length} difference${m.diff.length === 1 ? '' : 's'})`, page })
  }
  return out
}

/** One line for a tooltip. */
export const problemLine = (p: Problem) => (p.station ? `${p.station} on ${p.mux}: ${p.what}` : `${p.mux}: ${p.what}`)
