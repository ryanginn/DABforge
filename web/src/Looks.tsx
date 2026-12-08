import { Copy, FileCode, FileImage, FilePlus, Lock, Plus, RotateCcw, Save, Trash2, TriangleAlert, Upload, X } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { useEditor } from './Config'
import type { J } from './cfgkit'
import type { CodeEditor } from './code'

interface FileInfo {
  path: string
  size: number
  text: boolean
  readonly: boolean
}
interface LookInfo {
  id: string
  name: string
  about: string
}
interface Listing {
  dir: boolean
  chromium?: boolean
  looks: LookInfo[]
  files: FileInfo[]
  /** the examples a new look may start from, the simplest first */
  examples?: LookInfo[]
}
interface Drawn {
  image?: string
  /** the slide as the page drew it, before the JPEG (PNG) */
  drawn?: string
  bytes?: number
  max_bytes?: number
  quality?: number
  aim_bytes?: number
  ms?: number
  error?: string
  none?: boolean
  console?: string[]
  /** what the page got (pictures shortened) */
  slide?: J
}
interface OpenFile {
  saved: string
  text: string
  readonly: boolean
}
interface Version {
  at: number
  size: number
}

const DABFORGE_DIRS = ['_fonts', '_lib']
const IMAGE = /\.(png|jpe?g|gif|webp)$/i
/** "(a/index.html:12:5)" at the end of an error or a console line */
const PLACE = /\(([\w\-./]+?):(\d+)(?::(\d+))?\)$/

const url = (path: string) => './api/looks/file/' + path.split('/').map(encodeURIComponent).join('/')
const top = (path: string) => path.split('/')[0]
const kb = (n: number) => (n < 1024 ? `${n} B` : `${(n / 1024).toFixed(1)} kB`)

async function call(u: string, init?: RequestInit): Promise<Response> {
  const r = await fetch(u, init)
  if (r.ok) return r
  if (r.status === 401) throw new Error('log in again')
  const text = await r.text()
  let m = text
  try {
    m = JSON.parse(text).error ?? text
  } catch {
    // plain text
  }
  if (r.status === 403 && m.startsWith('not allowed')) m = 'only an admin may change looks'
  throw new Error(m || `${r.status}`)
}

/** The stations that show the look `id`: as their look, as the look of their notices, or of one notice. */
function usedBy(cfg: J | null, id: string): J[] {
  return (cfg?.station ?? []).filter((s: J) => s.sls?.style === id || s.sls?.notice_look === id || (s.sls?.notice ?? []).some((n: J) => n.look === id))
}

const stationName = (s: J) => s.label || s.id

function Place({ line, go }: { line: string; go: (path: string, ln: number, col: number) => void }) {
  const m = PLACE.exec(line)
  if (!m) return <>{line}</>
  return (
    <>
      {line.slice(0, m.index)}
      <button type="button" className="link mono" onClick={() => go(m[1], Number(m[2]), Number(m[3] ?? 1))}>
        {m[1]}:{m[2]}
      </button>
    </>
  )
}

/** The looks made of a web page (docs/LOOKS.md), edited in the browser: their files, and a slide
 *  drawn by the server's Chromium from the files as they are being written. */
export function LooksEditor({ at }: { at: string[] }) {
  const e = useEditor()
  const cfg = e.orig
  // #slides/looks/<look>/<station>, or #slides/looks/new/<station>: a new look for that station
  const making0 = at[0] === 'new'
  const look = making0 ? '' : (at[0] ?? '')
  const forStation = at[1] ? decodeURIComponent(at[1]) : ''
  const [list, setList] = useState<Listing | null>(null)
  const [open, setOpen] = useState<Record<string, OpenFile>>({})
  const [tabs, setTabs] = useState<string[]>([])
  const [cur, setCur] = useState('')
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null)
  const [versions, setVersions] = useState<Version[]>([])
  const [making, setMaking] = useState<{ id: string; from: string } | null>(null)
  const [newFile, setNewFile] = useState<string | null>(null)
  const [opts, setOpts] = useState({ station: '', kind: 'song', artist: '', title: '', cover: true, notice: 0 })
  const [drawn, setDrawn] = useState<Drawn | null>(null)
  const [lastImage, setLastImage] = useState<string | null>(null)
  const [drawing, setDrawing] = useState(false)
  const [raw, setRaw] = useState(false)
  const [nonce, setNonce] = useState(0)
  const [redraw, setRedraw] = useState(0)
  const [ready, setReady] = useState(false)
  const host = useRef<HTMLDivElement>(null)
  const ed = useRef<CodeEditor | null>(null)
  const openRef = useRef(open)
  openRef.current = open
  const curRef = useRef(cur)
  curRef.current = cur
  const saveRef = useRef<(p: string) => void>(() => {})
  const goTo = useRef<{ path: string; line: number; col: number } | null>(null)
  const seq = useRef(0)
  const upload = useRef<HTMLInputElement>(null)

  const reload = async () => {
    try {
      setList(await (await call('./api/looks')).json())
    } catch (err) {
      setMsg({ ok: false, text: `Not loaded: ${(err as Error).message}` })
    }
  }
  useEffect(() => {
    reload()
  }, [])

  // the code editor, loaded with this page only
  useEffect(() => {
    let gone = false
    import('./code').then(({ CodeEditor }) => {
      if (gone || !host.current) return
      ed.current = new CodeEditor(
        host.current,
        (path, text) => setOpen((o) => (o[path] ? { ...o, [path]: { ...o[path], text } } : o)),
        () => saveRef.current(curRef.current),
      )
      setReady(true)
    })
    return () => {
      gone = true
      ed.current?.destroy()
      ed.current = null
    }
  }, [])

  // a page with changes not saved asks before it is left
  const dirty = Object.entries(open).filter(([, f]) => f.text !== f.saved)
  useEffect(() => {
    if (!dirty.length) return
    const ask = (ev: BeforeUnloadEvent) => ev.preventDefault()
    window.addEventListener('beforeunload', ask)
    return () => window.removeEventListener('beforeunload', ask)
  }, [dirty.length])

  // the look of the address, else the first one; "new": the form for a new look
  useEffect(() => {
    if (!list) return
    if (making0) {
      setMaking({ id: forStation ? `${forStation}-look` : '', from: `example:${list.examples?.[1]?.id ?? list.examples?.[0]?.id ?? ''}` })
      return
    }
    if (look || !list.looks.length) return
    location.replace(`#slides/looks/${list.looks[0].id}`)
  }, [list, look, making0])

  const files = list?.files ?? []
  const fileOf = (path: string) => files.find((f) => f.path === path)

  const openFile = async (path: string) => {
    const f = fileOf(path)
    if (!openRef.current[path] && (!f || f.text)) {
      try {
        const text = await (await call(url(path))).text()
        setOpen((o) => ({ ...o, [path]: { saved: text, text, readonly: !!f?.readonly } }))
      } catch (err) {
        setMsg({ ok: false, text: `${path}: ${(err as Error).message}` })
        return
      }
    }
    setTabs((t) => (t.includes(path) ? t : [...t, path]))
    setCur(path)
  }

  // a look chosen: its page open
  useEffect(() => {
    if (!look || !list) return
    if (fileOf(`${look}/index.html`)) openFile(`${look}/index.html`)
    const st = (cfg?.station ?? []) as J[]
    if (forStation && st.some((s) => s.id === forStation)) setOpts((o) => ({ ...o, station: forStation }))
    else setOpts((o) => (o.station && st.some((s) => s.id === o.station) ? o : { ...o, station: (usedBy(cfg, look)[0] ?? st[0])?.id ?? '' }))
  }, [look, !!list, !!cfg])

  // the file shown in the code editor
  const curFile = open[cur]
  useEffect(() => {
    const f = openRef.current[cur]
    if (!ready || !ed.current || !f) return
    ed.current.show(cur, f.text, f.readonly)
    const g = goTo.current
    if (g && g.path === cur) {
      goTo.current = null
      ed.current.goto(g.line, g.col)
    }
  }, [cur, ready, nonce, !!curFile])

  // the versions kept of it
  useEffect(() => {
    setVersions([])
    if (!cur || !fileOf(cur) || fileOf(cur)?.readonly) return
    call(`./api/looks/history?path=${encodeURIComponent(cur)}`)
      .then((r) => r.json())
      .then(setVersions)
      .catch(() => {})
  }, [cur, list])

  const save = async (path: string) => {
    const f = openRef.current[path]
    if (!f || f.readonly) return
    try {
      await call(url(path), { method: 'PUT', body: f.text })
      setOpen((o) => ({ ...o, [path]: { ...o[path], saved: f.text } }))
      const users = top(path).startsWith('_') ? [] : usedBy(cfg, top(path)).map(stationName)
      setMsg({ ok: true, text: `Saved ${path}.${users.length ? ` ${users.join(', ')}: the next slides are drawn with it.` : ''}` })
      reload()
    } catch (err) {
      setMsg({ ok: false, text: `Not saved: ${(err as Error).message}` })
    }
  }
  saveRef.current = save

  const close = (path: string) => {
    const f = open[path]
    if (f && f.text !== f.saved && !confirm(`${path} has changes that are not saved. Close it all the same?`)) return
    ed.current?.forget(path)
    setOpen((o) => {
      const n = { ...o }
      delete n[path]
      return n
    })
    const rest = tabs.filter((t) => t !== path)
    setTabs(rest)
    if (cur === path) setCur(rest[rest.length - 1] ?? '')
  }

  const setText = (path: string, text: string) => {
    setOpen((o) => ({ ...o, [path]: { ...o[path], text } }))
    setNonce((n) => n + 1)
  }

  const go = (path: string, line: number, col: number) => {
    goTo.current = { path, line, col }
    if (path === cur) setNonce((n) => n + 1)
    else openFile(path)
  }

  const removeFile = async (path: string) => {
    if (!confirm(`Take ${path} away? It is kept in the folder's .trash.`)) return
    try {
      await call(url(path), { method: 'DELETE' })
      ed.current?.forget(path)
      setOpen((o) => {
        const n = { ...o }
        delete n[path]
        return n
      })
      const rest = tabs.filter((t) => t !== path)
      setTabs(rest)
      if (cur === path) setCur(rest[rest.length - 1] ?? '')
      setMsg({ ok: true, text: `${path} taken away.` })
      reload()
    } catch (err) {
      setMsg({ ok: false, text: `Not taken away: ${(err as Error).message}` })
    }
  }

  const removeLook = async (id: string) => {
    const users = usedBy(cfg, id).map(stationName)
    const warn = users.length ? `\n\n${users.join(', ')} use it: their slides are then drawn by the built-in look of that name, or the first one.` : ''
    if (!confirm(`Take the look ${id} away? It is kept in the folder's .trash.${warn}`)) return
    try {
      await call(`./api/looks/folder/${encodeURIComponent(id)}`, { method: 'DELETE' })
      for (const p of tabs.filter((t) => top(t) === id)) ed.current?.forget(p)
      setOpen((o) => Object.fromEntries(Object.entries(o).filter(([p]) => top(p) !== id)))
      const rest = tabs.filter((t) => top(t) !== id)
      setTabs(rest)
      setCur(rest[rest.length - 1] ?? '')
      setMsg({ ok: true, text: `The look ${id} is taken away.` })
      location.replace('#slides/looks')
      reload()
    } catch (err) {
      setMsg({ ok: false, text: `Not taken away: ${(err as Error).message}` })
    }
  }

  const makeLook = async () => {
    if (!making) return
    try {
      await call('./api/looks/new', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(making) })
      setMaking(null)
      await reload()
      location.hash = `#slides/looks/${making.id}${forStation ? `/${encodeURIComponent(forStation)}` : ''}`
    } catch (err) {
      setMsg({ ok: false, text: `Not made: ${(err as Error).message}` })
    }
  }

  const makeFile = async () => {
    if (!newFile || !look) return
    const path = newFile.includes('/') ? newFile : `${look}/${newFile}`
    try {
      if (fileOf(path)) throw new Error(`${path} is there already`)
      await call(url(path), { method: 'PUT', body: '' })
      setNewFile(null)
      await reload()
      setOpen((o) => ({ ...o, [path]: { saved: '', text: '', readonly: false } }))
      setTabs((t) => (t.includes(path) ? t : [...t, path]))
      setCur(path)
    } catch (err) {
      setMsg({ ok: false, text: `Not made: ${(err as Error).message}` })
    }
  }

  const uploadFiles = async (list: FileList | null) => {
    if (!list || !look) return
    const done: string[] = []
    try {
      for (const f of Array.from(list)) {
        const name = f.name.replace(/[^A-Za-z0-9._-]+/g, '-').replace(/^[.-]+/, '')
        await call(url(`${look}/${name}`), { method: 'PUT', body: f })
        done.push(name)
      }
      setMsg({ ok: true, text: `Added to ${look}: ${done.join(', ')}.` })
    } catch (err) {
      setMsg({ ok: false, text: `Not added: ${(err as Error).message}` })
    }
    if (upload.current) upload.current.value = ''
    reload()
  }

  // the slide, drawn again a little after each change
  const drafts = useMemo(() => Object.fromEntries(Object.entries(open).filter(([, f]) => f.text !== f.saved && !f.readonly).map(([p, f]) => [p, f.text])), [open])
  useEffect(() => {
    if (!look || !list?.looks.some((l) => l.id === look)) return
    const n = ++seq.current
    const t = setTimeout(async () => {
      setDrawing(true)
      try {
        const r = await call('./api/looks/preview', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ look, files: drafts, ...opts }) })
        const d: Drawn = await r.json()
        if (n !== seq.current) return
        setDrawn(d)
        if (d.image) setLastImage(d.image)
      } catch (err) {
        if (n === seq.current) setDrawn({ error: (err as Error).message })
      } finally {
        if (n === seq.current) setDrawing(false)
      }
    }, 600)
    return () => clearTimeout(t)
  }, [look, drafts, opts, redraw, list])

  if (!list) return <p className="hint">{msg?.text ?? 'Loading the looks…'}</p>

  const stations = (cfg?.station ?? []) as J[]
  const st = stations.find((s) => s.id === opts.station)
  const notices = Math.max(st?.sls?.notice?.length ?? 0, st?.sls?.notice_lines?.length ?? 0)
  const users = look ? usedBy(cfg, look) : []
  const lookFiles = files.filter((f) => top(f.path) === look)
  const shared = [...new Set(files.map((f) => top(f.path)).filter((d) => d.startsWith('_') && !DABFORGE_DIRS.includes(d)))]
  const ours = files.filter((f) => DABFORGE_DIRS.includes(top(f.path)) && f.text)
  const others = [...new Set(files.map((f) => top(f.path)).filter((d) => !d.startsWith('_') && !list.looks.some((l) => l.id === d)))]
  const draft = Object.keys(drafts).length > 0
  const image = drawn?.image ?? lastImage

  const fileRow = (f: FileInfo, name = f.path.split('/').slice(1).join('/')) => (
    <li key={f.path} className={cur === f.path ? 'on' : ''}>
      <button type="button" onClick={() => (f.text || IMAGE.test(f.path) ? openFile(f.path) : undefined)} title={f.path}>
        {f.text ? <FileCode size={14} /> : <FileImage size={14} />}
        <span className="nm">{name}</span>
        {open[f.path] && open[f.path].text !== open[f.path].saved && <span className="dirty" />}
        {f.readonly ? <Lock size={12} className="ro" /> : <span className="sz">{kb(f.size)}</span>}
      </button>
    </li>
  )

  return (
    <section className="looks-page">
      <div className="page-head">
        <h1>Slide looks</h1>
        <div className="tabs">
          <a href="#slides">Templates</a>
          <a href="#slides/looks" className="on">
            Web pages
          </a>
        </div>
        <span className="grow" />
        {msg && <span className={'pill ' + (msg.ok ? 'ok' : 'bad')}>{msg.text}</span>}
      </div>
      {!list.dir && <p className="hint">This instance has no folder of looks.</p>}
      {list.dir && list.chromium === false && (
        <div className="card diff">
          <TriangleAlert size={15} /> No Chromium here: looks made of a web page are not drawn, neither on air nor here (docs/LOOKS.md, What it needs).
        </div>
      )}
      <div className="looks-grid">
        <aside className="card looks-side">
          <div className="looks-head">
            <span className="card-title">Looks</span>
            <button type="button" className="link" onClick={() => setMaking(making ? null : { id: '', from: `example:${list.examples?.[0]?.id ?? ''}` })}>
              <Plus size={14} /> New
            </button>
          </div>
          {making && (
            <div className="looks-new">
              <input autoFocus placeholder="name: letters, digits, - _" value={making.id} onChange={(ev) => setMaking({ ...making, id: ev.target.value.trim() })} onKeyDown={(ev) => ev.key === 'Enter' && makeLook()} />
              <select value={making.from} onChange={(ev) => setMaking({ ...making, from: ev.target.value })}>
                <optgroup label="Start from an example">
                  {(list.examples ?? []).map((x) => (
                    <option key={x.id} value={`example:${x.id}`}>
                      {x.name.replace(/^Example \d+: /, '')}
                    </option>
                  ))}
                </optgroup>
                {list.looks.length > 0 && (
                  <optgroup label="A copy of">
                    {list.looks.map((l) => (
                      <option key={l.id} value={l.id}>
                        {l.id}
                      </option>
                    ))}
                  </optgroup>
                )}
              </select>
              {making.from.startsWith('example:') && <span className="hint">{list.examples?.find((x) => `example:${x.id}` === making.from)?.about}</span>}
              <button type="button" className="button" disabled={!/^[A-Za-z0-9-][A-Za-z0-9_-]*$/.test(making.id)} onClick={makeLook}>
                Make it
              </button>
            </div>
          )}
          <ul className="looks-list">
            {list.looks.map((l) => {
              const n = usedBy(cfg, l.id).length
              return (
                <li key={l.id} className={look === l.id ? 'on' : ''}>
                  <a href={`#slides/looks/${l.id}`} title={l.about}>
                    <b>{l.id}</b>
                    <span className="hint">{l.name !== l.id ? l.name : ''}</span>
                    {n > 0 && <span className="pill ok plain">used by {n}</span>}
                  </a>
                  {look === l.id && <ul className="looks-files">{lookFiles.map((f) => fileRow(f))}</ul>}
                </li>
              )
            })}
            {!list.looks.length && <li className="hint">No look yet: make one with New.</li>}
          </ul>
          {look && (
            <div className="looks-actions">
              <button type="button" className="link" onClick={() => setNewFile(newFile === null ? '' : null)}>
                <FilePlus size={14} /> File
              </button>
              <button type="button" className="link" onClick={() => upload.current?.click()}>
                <Upload size={14} /> Upload
              </button>
              <button type="button" className="link" onClick={() => setMaking({ id: `${look}-2`, from: look })}>
                <Copy size={14} /> Copy
              </button>
              <button type="button" className="link danger" onClick={() => removeLook(look)}>
                <Trash2 size={14} /> Delete
              </button>
              <input ref={upload} type="file" multiple hidden onChange={(ev) => uploadFiles(ev.target.files)} />
            </div>
          )}
          {newFile !== null && (
            <div className="looks-new">
              <input autoFocus placeholder={`style.css, or _shared/draw.js`} value={newFile} onChange={(ev) => setNewFile(ev.target.value.trim())} onKeyDown={(ev) => ev.key === 'Enter' && makeFile()} />
              <button type="button" className="button" disabled={!newFile} onClick={makeFile}>
                Make it
              </button>
            </div>
          )}
          {shared.length > 0 && (
            <>
              <span className="card-title sub">Shared by the looks</span>
              <ul className="looks-files">{files.filter((f) => shared.includes(top(f.path))).map((f) => fileRow(f, f.path))}</ul>
            </>
          )}
          {others.length > 0 && (
            <>
              <span className="card-title sub">Folders without a page</span>
              <ul className="looks-files">{files.filter((f) => others.includes(top(f.path))).map((f) => fileRow(f, f.path))}</ul>
            </>
          )}
          <span className="card-title sub">Written by DABforge</span>
          <ul className="looks-files">{ours.map((f) => fileRow(f, f.path))}</ul>
          <p className="hint">
            New, from an example: six of them, from plain text in HTML and CSS (1) to drawing on a canvas (6), each explained line by line. What a page gets is under the slide, in <i>What the page gets</i>; all of it in <span className="mono">docs/LOOKS.md</span>.
          </p>
        </aside>

        <div className="card looks-code">
          <div className="looks-tabs">
            {tabs.map((p) => (
              <span key={p} className={'ltab' + (p === cur ? ' on' : '')}>
                <button type="button" onClick={() => setCur(p)} title={p}>
                  {p}
                  {open[p] && open[p].text !== open[p].saved && <span className="dirty" />}
                </button>
                <button type="button" className="x" aria-label={`Close ${p}`} onClick={() => close(p)}>
                  <X size={13} />
                </button>
              </span>
            ))}
          </div>
          {cur && (
            <div className="looks-bar">
              {curFile?.readonly ? (
                <span className="hint">
                  <Lock size={12} /> written by DABforge at every start: read only
                </span>
              ) : curFile ? (
                <>
                  <button type="button" className="button" disabled={curFile.text === curFile.saved} onClick={() => save(cur)} title="Ctrl S">
                    <Save size={14} /> Save
                  </button>
                  <button type="button" className="button ghost" disabled={curFile.text === curFile.saved} onClick={() => setText(cur, curFile.saved)}>
                    <RotateCcw size={14} /> Undo all
                  </button>
                  <select
                    value=""
                    disabled={!versions.length}
                    onChange={async (ev) => {
                      const v = ev.target.value
                      if (!v) return
                      try {
                        setText(cur, await (await call(`./api/looks/history?path=${encodeURIComponent(cur)}&at=${v}`)).text())
                        setMsg({ ok: true, text: `The version of ${new Date(Number(v)).toLocaleString()} is in the editor: Save puts it back.` })
                      } catch (err) {
                        setMsg({ ok: false, text: (err as Error).message })
                      }
                    }}
                  >
                    <option value="">{versions.length ? `Earlier versions (${versions.length})` : 'No earlier versions'}</option>
                    {versions.map((v) => (
                      <option key={v.at} value={v.at}>
                        {new Date(v.at).toLocaleString()}, {kb(v.size)}
                      </option>
                    ))}
                  </select>
                </>
              ) : null}
              <span className="grow" />
              {fileOf(cur) && !fileOf(cur)?.readonly && (
                <button type="button" className="link danger" onClick={() => removeFile(cur)}>
                  <Trash2 size={14} /> Take the file away
                </button>
              )}
            </div>
          )}
          <div className="looks-host" ref={host} style={{ display: curFile ? undefined : 'none' }} />
          {cur && !curFile && IMAGE.test(cur) && (
            <div className="looks-img">
              <img src={url(cur)} alt={cur} />
            </div>
          )}
          {!cur && <p className="hint looks-empty">Pick a file on the left.</p>}
        </div>

        <aside className="card looks-preview">
          <div className="looks-head">
            <span className="card-title">Slide</span>
            {draft && <span className="pill warn plain">with changes not saved</span>}
            {drawing && <span className="hint">drawing…</span>}
            <span className="grow" />
            <button type="button" className={'link' + (raw ? ' on' : '')} title="The slide as the page drew it, before the JPEG compression of its PAD" onClick={() => setRaw(!raw)}>
              {raw ? 'As on air' : 'Before the JPEG'}
            </button>
            <button type="button" className="link" onClick={() => setRedraw((n) => n + 1)}>
              Draw again
            </button>
          </div>
          <div className={'looks-shot' + (drawn?.error || drawn?.none ? ' stale' : '')}>{image && <img src={raw && drawn?.drawn ? drawn.drawn : image} alt="" width={480} height={360} />}</div>
          {drawn?.none && <p className="hint">The page has no slide of this kind (its render returned false): on air the built-in look draws it.</p>}
          {drawn?.error && (
            <div className="looks-error">
              <TriangleAlert size={14} /> <Place line={drawn.error} go={go} />
            </div>
          )}
          {drawn?.image && (
            <p className="hint">
              {drawn.ms} ms, {kb(drawn.bytes ?? 0)} as it goes on air: the station's PAD aims at JPEG quality {drawn.quality} and {kb(drawn.aim_bytes ?? 0)}
            </p>
          )}
          <div className="looks-opts">
            <label>
              Station
              <select value={opts.station} onChange={(ev) => setOpts({ ...opts, station: ev.target.value, notice: 0 })}>
                {stations.map((s) => (
                  <option key={s.id} value={s.id}>
                    {stationName(s)}
                    {usedBy(cfg, look).some((u) => u.id === s.id) ? ' (uses it)' : ''}
                  </option>
                ))}
              </select>
            </label>
            <div className="tabs">
              {[
                ['song', 'Song'],
                ['station', 'No song'],
                ['notice', 'Notice'],
              ].map(([k, l]) => (
                <button key={k} type="button" className={opts.kind === k ? 'on' : ''} onClick={() => setOpts({ ...opts, kind: k })}>
                  {l}
                </button>
              ))}
            </div>
            {opts.kind === 'song' && (
              <>
                <label>
                  Artist
                  <input value={opts.artist} placeholder="the song on air now" onChange={(ev) => setOpts({ ...opts, artist: ev.target.value })} />
                </label>
                <label>
                  Title
                  <input value={opts.title} placeholder="the song on air now" onChange={(ev) => setOpts({ ...opts, title: ev.target.value })} />
                </label>
                <label className="check">
                  <input type="checkbox" checked={opts.cover} onChange={(ev) => setOpts({ ...opts, cover: ev.target.checked })} /> With a cover
                </label>
              </>
            )}
            {opts.kind === 'station' && (
              <label>
                Line
                <input value={opts.title} placeholder="The morning show" onChange={(ev) => setOpts({ ...opts, title: ev.target.value })} />
              </label>
            )}
            {opts.kind === 'notice' && (
              <label>
                Notice
                <select value={opts.notice} onChange={(ev) => setOpts({ ...opts, notice: Number(ev.target.value) })}>
                  {notices === 0 && <option value={0}>a made-up one (the station has none)</option>}
                  {Array.from({ length: notices }, (_, i) => (
                    <option key={i} value={i}>
                      the station's notice {i + 1}
                    </option>
                  ))}
                </select>
              </label>
            )}
          </div>
          {users.length > 0 && <p className="hint">On air at {users.map(stationName).join(', ')}: a save shows at their next slide.</p>}
          {drawn?.slide && (
            <details className="looks-data">
              <summary>What the page gets (slide)</summary>
              <pre>{JSON.stringify(drawn.slide, null, 2)}</pre>
            </details>
          )}
          {(drawn?.console?.length ?? 0) > 0 && (
            <>
              <span className="card-title sub">Console</span>
              <ul className="looks-console">
                {drawn?.console?.map((l, i) => (
                  <li key={i} className={l.startsWith('error') ? 'err' : l.startsWith('warn') ? 'warn' : ''}>
                    <Place line={l} go={go} />
                  </li>
                ))}
              </ul>
            </>
          )}
        </aside>
      </div>
    </section>
  )
}
