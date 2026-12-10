// Text and slides from SwiftLink (MPBNL): a station's SwiftLink makes its DLS (with DL Plus) and its
// slides for a multiplex. The station gives a pairing code; it is redeemed here once for a token,
// and DABforge then keeps one request open to the server for each circuit it takes.
import { useState } from 'react'
import { getAt, useEd, type J, type Path } from '../cfgkit'
import { Row, TextF, Toggle } from './ui'

export const SWIFTLINK_SERVER = 'https://streaming.mpbnl.nl'

interface Circuit {
  id: string
  name: string
  module: string
}

const WHAT: Record<string, string> = { dab_dls: 'text', dab_sls: 'slides' }

/** The SwiftLink circuit of a station's text (`module` dab_dls) or slides (dab_sls) at `p` (the
 * `dls` or `sls` of the station); `other` is the other one, which a pairing can fill as well. */
export function SwiftLinkRows({ p, module, other }: { p: Path; module: 'dab_dls' | 'dab_sls'; other?: Path }) {
  const { cfg, apply } = useEd()
  const link: J = getAt(cfg, [...p, 'swiftlink']) ?? {}
  const [server, setServer] = useState<string>(link.server || SWIFTLINK_SERVER)
  const [code, setCode] = useState('')
  const [busy, setBusy] = useState(false)
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null)
  const [found, setFound] = useState<{ token: string; server: string; station: string; circuits: Circuit[] } | null>(null)

  const use = (at: Path, c: Circuit, f: NonNullable<typeof found>) =>
    apply((x) => {
      let o = x
      for (const k of at) o = o[k] ??= {}
      o.swiftlink = { server: f.server, token: f.token, circuit: c.id, name: `${f.station} · ${c.name}` }
    })

  const pair = async () => {
    setBusy(true)
    setMsg(null)
    try {
      const r = await fetch('./api/swiftlink/redeem', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ server, code }) })
      const v = (await r.json()) as J
      if (!v.ok) {
        setMsg({ ok: false, text: v.error ?? 'the pairing failed' })
      } else {
        const f = { token: v.token as string, server: v.server as string, station: (v.station?.name as string) ?? 'Station', circuits: (v.circuits ?? []) as Circuit[] }
        setFound(f)
        setCode('')
        const mine = f.circuits.filter((c) => c.module === module)
        if (mine.length === 1) use(p, mine[0], f)
        const theirs = f.circuits.filter((c) => c.module !== module)
        if (other && theirs.length === 1 && !getAt(cfg, [...other, 'swiftlink'])) use(other, theirs[0], f)
        setMsg({ ok: true, text: `paired with ${f.station}` + (mine.length === 1 ? '' : ': choose a circuit below') })
      }
    } catch (e) {
      setMsg({ ok: false, text: String(e) })
    }
    setBusy(false)
  }

  return (
    <>
      {link.token ? (
        <Row label="From SwiftLink" hint={`the ${WHAT[module]} of ${link.name || `circuit ${link.circuit}`}, on ${link.server}, as SwiftLink sends it`}>
          <span className="set-inline">
            <span className="pill ok">paired</span>
            <button type="button" className="btn" onClick={() => apply((x) => void (getAt(x, [...p, 'swiftlink']).token = ''))}>
              Pair again
            </button>
          </span>
        </Row>
      ) : (
        <>
          <Row label="SwiftLink server" hint="where the station's SwiftLink runs">
            <input className="input" value={server} onChange={(e) => setServer(e.target.value)} placeholder={SWIFTLINK_SERVER} />
          </Row>
          <Row label="Pairing code" hint="the station makes it in SwiftLink (Circuits & slides, Multiplex links); it works once, within the hour">
            <span className="set-inline">
              <input className="input mono" value={code} onChange={(e) => setCode(e.target.value.toUpperCase())} placeholder="4F2A-9C11-B73E" />
              <button type="button" className="btn primary" disabled={busy || code.replace(/-/g, '').length !== 12} onClick={pair}>
                {busy ? 'Pairing…' : 'Pair'}
              </button>
            </span>
          </Row>
        </>
      )}
      {msg && (
        <Row label="" hint={<span className={msg.ok ? '' : 'bad-text'}>{msg.text}</span>}>
          <span />
        </Row>
      )}
      {found &&
        found.circuits.filter((c) => c.module === module).length > 1 &&
        found.circuits
          .filter((c) => c.module === module)
          .map((c) => (
            <Row key={c.id} label={c.name} hint={`a ${WHAT[module]} circuit of ${found.station}`}>
              <button type="button" className={'btn' + (link.circuit === c.id ? ' primary' : '')} onClick={() => use(p, c, found)}>
                {link.circuit === c.id ? 'In use' : 'Use this one'}
              </button>
            </Row>
          ))}
      {link.token && (
        <Row label="Circuit" hint="the id SwiftLink gives it">
          <TextF p={[...p, 'swiftlink', 'circuit']} mono />
        </Row>
      )}
    </>
  )
}

/** A switch for the slides of a station to come from SwiftLink instead of being drawn here. */
export function SwiftLinkSlidesToggle({ p }: { p: Path }) {
  const { cfg, apply } = useEd()
  const on = getAt(cfg, [...p, 'swiftlink']) != null
  return (
    <Row label="Slides from SwiftLink (MPBNL)" hint={on ? 'the slides SwiftLink makes go out as they come, with their category and link; the look below is not sent' : 'off: DABforge draws the slides'}>
      <Toggle
        on={on}
        label="Slides from SwiftLink"
        onChange={(b) =>
          apply((x) => {
            const s = getAt(x, p)
            if (b) s.swiftlink ??= { server: SWIFTLINK_SERVER, token: '', circuit: '' }
            else delete s.swiftlink
          })
        }
      />
    </Row>
  )
}
