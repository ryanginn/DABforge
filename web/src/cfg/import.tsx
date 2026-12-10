// Taking in an existing ODR setup: the mux.conf of ODR-DabMux (and the compose file of its
// encoders) becomes a mux with its stations; the SI.xml of another programme-guide generator
// (ODR-SPI-Generator, hybridspi) gives the stations their descriptions, logos and streams. What
// comes in lands in the config being edited, to be looked over (point the stations at their
// streams) and applied like any change.
import { useState } from 'react'
import { useEditor } from '../Config'
import { Card, Row } from './ui'

function FileText({ label, hint, value, onChange, accept }: { label: string; hint: string; value: string; onChange: (t: string) => void; accept: string }) {
  return (
    <Row label={label} hint={hint} wide>
      <div className="file-texts">
        <input
          type="file"
          accept={accept}
          onChange={async (e) => {
            const f = e.target.files?.[0]
            if (f) onChange(await f.text())
          }}
        />
        <textarea className="input mono" rows={6} value={value} onChange={(e) => onChange(e.target.value)} placeholder="or paste it here" />
      </div>
    </Row>
  )
}

export function ImportPage() {
  const e = useEditor()
  const [mux, setMux] = useState('')
  const [compose, setCompose] = useState('')
  const [muxId, setMuxId] = useState('')
  const [si, setSi] = useState('')
  const [siUrl, setSiUrl] = useState('')
  const [busy, setBusy] = useState(false)
  const [out, setOut] = useState<{ ok: boolean; text: string; notes: string[] } | null>(null)

  const send = async (path: string, body: object, what: string) => {
    setBusy(true)
    setOut(null)
    try {
      const r = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ config: e.cfg, ...body }) })
      const v = await r.json()
      if (v.ok) {
        e.replace(v.config)
        setOut({ ok: true, text: `${what} taken in: look the stations over (their streams first), then apply.`, notes: v.notes ?? [] })
      } else setOut({ ok: false, text: v.error ?? `HTTP ${r.status}`, notes: [] })
    } catch (x) {
      setOut({ ok: false, text: String(x), notes: [] })
    }
    setBusy(false)
  }

  return (
    <>
      <Card id="import-mux" title="An ODR-DabMux setup" note="Its mux.conf becomes a mux of this config, its services stations; the compose file of its encoders (odr-audioenc, odr-padenc) gives them their streams, texts and slides.">
        <FileText label="mux.conf" hint="the config of ODR-DabMux (the info format)" value={mux} onChange={setMux} accept=".conf,.mux,.info,text/plain" />
        <FileText label="docker-compose.yml" hint="optional: the encoders of the stations" value={compose} onChange={setCompose} accept=".yml,.yaml" />
        <Row label="Id of the new mux" hint="optional; mux1, mux2… when left empty">
          <input className="input" value={muxId} onChange={(x) => setMuxId(x.target.value)} placeholder="main" />
        </Row>
        <Row label="" hint="Nothing is saved until you apply.">
          <button type="button" className="btn primary" disabled={busy || !mux.trim()} onClick={() => send('./api/import/mux', { mux_conf: mux, compose, mux_id: muxId }, 'The mux')}>
            {busy ? 'Taking in…' : 'Take in the mux'}
          </button>
        </Row>
      </Card>
      <Card id="import-si" title="The SI.xml of a programme guide" note="From ODR-SPI-Generator (MPBNL SPI WebFrontend), hybridspi or a RadioDNS server: each station of this config with the SId of a service there gets its description, logos and streams, where it has none yet.">
        <FileText label="SI.xml" hint="the document; logos it names by a relative path are looked for next to its address below" value={si} onChange={setSi} accept=".xml,text/xml" />
        <Row label="Or its address" hint="e.g. http://spi.example/radiodns/spi/3.1/SI.xml">
          <input className="input" value={siUrl} onChange={(x) => setSiUrl(x.target.value)} placeholder="https://…/SI.xml" />
        </Row>
        <Row label="" hint="Logos are saved next to the config; the rest waits until you apply.">
          <button type="button" className="btn primary" disabled={busy || (!si.trim() && !siUrl.trim())} onClick={() => send('./api/import/si', { xml: si, url: siUrl }, 'The guide')}>
            {busy ? 'Taking in…' : 'Take in the guide'}
          </button>
        </Row>
      </Card>
      {out && (
        <Card id="import-out" title={out.ok ? 'Taken in' : 'Not taken in'} note={out.text}>
          {out.notes.map((n, i) => (
            <div key={i} className="hint">
              {n}
            </div>
          ))}
        </Card>
      )}
    </>
  )
}
