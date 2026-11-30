import { useEffect, useRef, useState } from 'react'

type Layer = { kind: string; [k: string]: unknown }
interface Template {
  layer: Layer[]
}
interface OutputRef {
  source: string
  output: string
}

const SCALE = 2
const FONTS = ['montserrat-extrabold', 'montserrat-medium', 'anton', 'jost-extrabold']
const CHOICES: Record<string, string[]> = {
  source: ['cover_or_logo', 'cover', 'logo', 'logo_wide', 'file'],
  fit: ['cover', 'contain'],
  align: ['left', 'center', 'right'],
  field: ['main', 'second', 'artist', 'title', 'label', 'station', 'text', 'line1', 'line2', 'line3', 'line4', 'line5'],
  font: FONTS,
}
const NEW: Record<string, Layer> = {
  text: { kind: 'text', field: 'main', font: 'montserrat-extrabold', size: 20, min_size: 10, color: '#ffffff', x: 20, y: 120, w: 280, align: 'center', lines: 1, upper: false, spacing: 0 },
  image: { kind: 'image', source: 'cover_or_logo', x: 100, y: 20, w: 120, h: 120, radius: 12, shadow: true, fit: 'cover' },
  rect: { kind: 'rect', x: 20, y: 150, w: 280, h: 60, radius: 12, color: '#000000', opacity: 0.5 },
  fill: { kind: 'fill', color: '#12141a' },
  gradient: { kind: 'gradient', top: '#1e5aa0', bottom: '#12141a' },
  backdrop: { kind: 'backdrop', blur: 16, brightness: 0.42 },
}

function describe(l: Layer) {
  if (l.kind === 'text') return `text: ${l.field === 'text' ? `"${l.text ?? ''}"` : l.field}`
  if (l.kind === 'image') return `image: ${l.source}`
  return l.kind
}

/** Box of a layer on the slide (text: from the baseline up by its size). */
function box(l: Layer): [number, number, number, number] | null {
  const n = (k: string) => Number(l[k] ?? 0)
  if (l.kind === 'image' || l.kind === 'rect') return [n('x'), n('y'), n('w'), n('h')]
  if (l.kind === 'text') {
    const size = n('size')
    const lines = Math.max(1, n('lines'))
    return [n('x'), n('y') - size, n('w'), size * 1.15 * lines]
  }
  return null
}

export function SlideEditor() {
  const [outputs, setOutputs] = useState<OutputRef[]>([])
  const [sel, setSel] = useState<OutputRef | null>(null)
  const [notice, setNotice] = useState(false)
  const [tpl, setTpl] = useState<Template | null>(null)
  const [cur, setCur] = useState<number | null>(null)
  const [artist, setArtist] = useState('Artist Name')
  const [title, setTitle] = useState('Song Title')
  const [preview, setPreview] = useState<string | null>(null)
  const [msg, setMsg] = useState<string | null>(null)
  const drag = useRef<{ i: number; mode: 'move' | 'size'; mx: number; my: number; l: Layer } | null>(null)

  useEffect(() => {
    ;(async () => {
      const c = await (await fetch('./api/config')).json()
      // outputs sending slides now first
      const running: { source: string; output: string }[] = await (await fetch('./api/outputs')).json()
      const list: OutputRef[] = running.map((o) => ({ source: o.source, output: o.output }))
      for (const s of c.source ?? [])
        for (const o of s.output ?? []) if (!list.some((x) => x.source === s.id && x.output === o.id)) list.push({ source: s.id, output: o.id })
      setOutputs(list)
      if (list.length) setSel(list[0])
    })()
  }, [])

  // the template of the chosen output, else a starter
  useEffect(() => {
    if (!sel) return
    ;(async () => {
      const c = await (await fetch('./api/config')).json()
      const out = (c.source ?? []).find((s: { id: string }) => s.id === sel.source)?.output?.find((o: { id: string }) => o.id === sel.output)
      const saved = notice ? out?.sls?.notice_template : out?.sls?.template
      if (saved) setTpl(saved as Template)
      else {
        const style = notice ? 'notice' : (out?.sls?.style ?? '')
        setTpl((await (await fetch(`./api/slide/starter/${style}`)).json()) as Template)
      }
      setCur(null)
    })()
  }, [sel, notice])

  // preview, debounced
  useEffect(() => {
    if (!tpl || !sel) return
    const t = setTimeout(async () => {
      const r = await fetch('./api/slide/render', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ...sel, template: tpl, artist, title, notice }),
      })
      if (r.ok) {
        const url = URL.createObjectURL(await r.blob())
        setPreview((old) => {
          if (old) URL.revokeObjectURL(old)
          return url
        })
      }
    }, 250)
    return () => clearTimeout(t)
  }, [tpl, sel, artist, title, notice])

  const change = (i: number, f: (l: Layer) => void) => {
    if (!tpl) return
    const next: Template = JSON.parse(JSON.stringify(tpl))
    f(next.layer[i])
    setTpl(next)
    setMsg(null)
  }
  const move = (i: number, d: number) => {
    if (!tpl) return
    const next: Template = JSON.parse(JSON.stringify(tpl))
    const j = i + d
    if (j < 0 || j >= next.layer.length) return
    ;[next.layer[i], next.layer[j]] = [next.layer[j], next.layer[i]]
    setTpl(next)
    setCur(j)
  }

  useEffect(() => {
    const onMove = (e: MouseEvent) => {
      const d = drag.current
      if (!d) return
      const dx = Math.round((e.clientX - d.mx) / SCALE)
      const dy = Math.round((e.clientY - d.my) / SCALE)
      change(d.i, (l) => {
        if (d.mode === 'move') {
          l.x = Number(d.l.x) + dx
          l.y = Number(d.l.y) + dy
        } else {
          l.w = Math.max(4, Number(d.l.w) + dx)
          if (l.kind !== 'text') l.h = Math.max(4, Number(d.l.h) + dy)
          else l.size = Math.max(6, Number(d.l.size) + dy)
        }
      })
    }
    const onUp = () => (drag.current = null)
    window.addEventListener('mousemove', onMove)
    window.addEventListener('mouseup', onUp)
    return () => {
      window.removeEventListener('mousemove', onMove)
      window.removeEventListener('mouseup', onUp)
    }
  })

  const save = async () => {
    if (!sel || !tpl) return
    const c = await (await fetch('./api/config')).json()
    const out = c.source.find((s: { id: string }) => s.id === sel.source).output.find((o: { id: string }) => o.id === sel.output)
    out.sls = out.sls ?? {}
    out.sls[notice ? 'notice_template' : 'template'] = tpl
    const r = await fetch('./api/config', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(c) })
    setMsg(r.ok ? 'Saved. It takes effect at the next start.' : 'Not saved: the config has errors (see Config).')
  }

  if (!outputs.length) return <p className="hint">No encoder output with slides in the config.</p>
  const layer = cur !== null && tpl ? tpl.layer[cur] : null

  return (
    <section>
      <div className="page-head">
        <h1>Slide editor</h1>
        <select value={sel ? `${sel.source}/${sel.output}` : ''} onChange={(e) => setSel(outputs.find((o) => `${o.source}/${o.output}` === e.target.value) ?? null)}>
          {outputs.map((o) => (
            <option key={`${o.source}/${o.output}`}>{`${o.source}/${o.output}`}</option>
          ))}
        </select>
        <div className="tabs">
          <button className={!notice ? 'on' : ''} onClick={() => setNotice(false)}>
            Song slide
          </button>
          <button className={notice ? 'on' : ''} onClick={() => setNotice(true)}>
            Notice
          </button>
        </div>
        <span className="grow" />
        <button className="button" onClick={save}>
          Save
        </button>
        {msg && <span className="hint">{msg}</span>}
      </div>
      <div className="slide-editor">
        <div>
          <div className="slide-canvas" style={{ width: 320 * SCALE, height: 240 * SCALE }}>
            {preview && <img src={preview} alt="" width={320 * SCALE} height={240 * SCALE} draggable={false} />}
            {tpl?.layer.map((l, i) => {
              const b = box(l)
              if (!b) return null
              const [x, y, w, h] = b
              return (
                <div
                  key={i}
                  className={'slide-box' + (cur === i ? ' sel' : '')}
                  style={{ left: x * SCALE, top: y * SCALE, width: w * SCALE, height: h * SCALE }}
                  onMouseDown={(e) => {
                    e.preventDefault()
                    setCur(i)
                    drag.current = { i, mode: 'move', mx: e.clientX, my: e.clientY, l: { ...l } }
                  }}
                >
                  <span
                    className="slide-handle"
                    onMouseDown={(e) => {
                      e.preventDefault()
                      e.stopPropagation()
                      setCur(i)
                      drag.current = { i, mode: 'size', mx: e.clientX, my: e.clientY, l: { ...l } }
                    }}
                  />
                </div>
              )
            })}
          </div>
          {!notice && (
            <div className="row">
              <label>
                Artist <input value={artist} onChange={(e) => setArtist(e.target.value)} />
              </label>
              <label>
                Title <input value={title} onChange={(e) => setTitle(e.target.value)} />
              </label>
            </div>
          )}
          <p className="hint">Drag a box to move it, its corner to resize (text: the corner changes width and size). The cover is the one of the song on air now.</p>
        </div>
        <div className="card slide-side">
          <span className="card-title">Layers</span>
          <ul className="layers">
            {tpl?.layer.map((l, i) => (
              <li key={i} className={cur === i ? 'sel' : ''} onClick={() => setCur(i)}>
                <span>{describe(l)}</span>
                <span>
                  <button className="link" onClick={() => move(i, -1)}>
                    ↑
                  </button>
                  <button className="link" onClick={() => move(i, 1)}>
                    ↓
                  </button>
                  <button
                    className="link"
                    onClick={() => {
                      const next: Template = JSON.parse(JSON.stringify(tpl))
                      next.layer.splice(i, 1)
                      setTpl(next)
                      setCur(null)
                    }}
                  >
                    remove
                  </button>
                </span>
              </li>
            ))}
          </ul>
          <div className="row">
            {Object.keys(NEW).map((k) => (
              <button
                key={k}
                className="link"
                onClick={() => {
                  if (!tpl) return
                  const next: Template = JSON.parse(JSON.stringify(tpl))
                  next.layer.push({ ...NEW[k] })
                  setTpl(next)
                  setCur(next.layer.length - 1)
                }}
              >
                + {k}
              </button>
            ))}
          </div>
          {layer && cur !== null && (
            <div className="props">
              <span className="card-title">{describe(layer)}</span>
              {Object.entries(layer)
                .filter(([k]) => k !== 'kind')
                .concat(layer.kind === 'text' && layer.field === 'text' && layer.text === undefined ? [['text', '']] : [])
                .map(([k, v]) => (
                  <label key={k}>
                    <span>{k}</span>
                    {CHOICES[k] ? (
                      <select value={String(v)} onChange={(e) => change(cur, (l) => (l[k] = e.target.value))}>
                        {CHOICES[k].map((o) => (
                          <option key={o}>{o}</option>
                        ))}
                      </select>
                    ) : typeof v === 'boolean' ? (
                      <input type="checkbox" checked={v} onChange={(e) => change(cur, (l) => (l[k] = e.target.checked))} />
                    ) : typeof v === 'number' ? (
                      <input type="number" step={k === 'opacity' || k === 'brightness' ? 0.05 : 1} value={v} onChange={(e) => change(cur, (l) => (l[k] = Number(e.target.value)))} />
                    ) : (
                      <>
                        <input value={String(v ?? '')} onChange={(e) => change(cur, (l) => (l[k] = e.target.value))} />
                        {(k === 'color' || k === 'top' || k === 'bottom') && (
                          <input type="color" value={/^#[0-9a-f]{6}$/i.test(String(v)) ? String(v) : '#ffffff'} onChange={(e) => change(cur, (l) => (l[k] = e.target.value))} />
                        )}
                      </>
                    )}
                  </label>
                ))}
            </div>
          )}
        </div>
      </div>
    </section>
  )
}
