// The config being edited, for the whole UI: stations, muxes and settings pages change it, one button
// in the bar at the top saves every change; and the Settings page (monitoring, logins, exchange, the config
// as text, problems).
import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { EdCtx, setAt, useEd, type Issue, type J, type Path } from './cfgkit'
import { AboutPage } from './cfg/about'
import { LoginsPage } from './cfg/pages'
import { placeRoute } from './cfg/model'
import { Card, Row, Seg } from './cfg/ui'
import { merge3, same } from './merge'

export interface Editor {
  cfg: J | null
  orig: J | null
  dirty: boolean
  issues: Issue[]
  errors: Issue[]
  parseErr: string | null
  textErr: string | null
  setTextErr: (e: string | null) => void
  blocked: boolean
  canUndo: boolean
  msg: { ok: boolean; text: string } | null
  pendingRestart: boolean
  changedElsewhere: boolean
  set: (p: Path, v: J) => void
  apply: (f: (c: J) => void, key?: string) => void
  replace: (c: J) => void
  undo: () => void
  save: () => Promise<void>
  load: () => Promise<void>
}

const Ctx = createContext<Editor>(null!)
export const useEditor = () => useContext(Ctx)

/** Holds the config while it is edited: loads it, checks every change, saves it. */
export function ConfigProvider({ children }: { children: ReactNode }) {
  const [cfg, setCfg] = useState<J | null>(null)
  const [orig, setOrig] = useState<J | null>(null)
  const [past, setPast] = useState<J[]>([])
  const [issues, setIssues] = useState<Issue[]>([])
  const [parseErr, setParseErr] = useState<string | null>(null)
  const [textErr, setTextErr] = useState<string | null>(null)
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null)
  const [pendingRestart, setPendingRestart] = useState(false)
  const [changedElsewhere, setChangedElsewhere] = useState(false)
  const last = useRef<{ key: string; at: number }>({ key: '', at: 0 })

  const dirty = useMemo(() => cfg !== null && JSON.stringify(cfg) !== JSON.stringify(orig), [cfg, orig])
  const errors = issues.filter((i) => i.level === 'error')
  const blocked = errors.length > 0 || parseErr !== null || textErr !== null

  const status = async () => {
    const r = await fetch('./api/config/status')
    if (r.ok) setPendingRestart(((await r.json()) as { pending: boolean }).pending)
  }
  const load = async () => {
    const r = await fetch('./api/config')
    if (!r.ok) return
    const c = await r.json()
    setCfg(c)
    setOrig(c)
    setPast([])
    setChangedElsewhere(false)
    status()
  }
  useEffect(() => {
    load()
  }, [])
  // saved elsewhere meanwhile (the slide editor, another browser, a script)? Nothing edited here:
  // take it, so that this page shows what is saved. Edited here: say so; saving puts the changes
  // made here onto it.
  useEffect(() => {
    const t = setInterval(async () => {
      const r = await fetch('./api/config')
      if (!r.ok) return
      const now = await r.json()
      if (same(now, orig)) setChangedElsewhere(false)
      else if (dirty) setChangedElsewhere(true)
      else {
        setCfg(now)
        setOrig(now)
        setPast([])
      }
    }, 15000)
    return () => clearInterval(t)
  }, [dirty, orig])
  useEffect(() => {
    if (!dirty) return
    const f = (e: BeforeUnloadEvent) => e.preventDefault()
    window.addEventListener('beforeunload', f)
    return () => window.removeEventListener('beforeunload', f)
  }, [dirty])
  // every change is checked
  useEffect(() => {
    if (!cfg) return
    const t = setTimeout(async () => {
      const r = await fetch('./api/config/check', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(cfg) })
      if (r.ok) {
        setIssues(((await r.json()) as { issues: Issue[] }).issues)
        setParseErr(null)
      } else setParseErr(await r.text())
    }, 350)
    return () => clearTimeout(t)
  }, [cfg])

  const step = (key?: string) => {
    const now = Date.now()
    if (!key || key !== last.current.key || now - last.current.at > 1500) setPast((h) => [...h.slice(-99), cfg])
    last.current = { key: key ?? '', at: now }
    setMsg(null)
  }
  const set = (p: Path, v: J) => {
    step(JSON.stringify(p))
    setCfg(setAt(cfg, p, v))
  }
  const apply = (f: (c: J) => void, key?: string) => {
    step(key)
    const c = structuredClone(cfg)
    f(c)
    setCfg(c)
  }
  const replace = (c: J) => {
    step()
    setCfg(c)
  }
  const undo = () => {
    if (!past.length) return
    setCfg(past[past.length - 1])
    setPast(past.slice(0, -1))
    last.current = { key: '', at: 0 }
  }
  const save = async () => {
    // the changes made here, onto the config as it is saved now: what others saved meanwhile stays
    let body = cfg
    const now = await fetch('./api/config')
    if (now.ok) {
      const theirs = await now.json()
      if (!same(theirs, orig)) {
        const m = merge3(orig, cfg, theirs)
        if (m.conflicts.length) {
          setChangedElsewhere(true)
          setMsg({ ok: false, text: `Not saved: the saved config changed meanwhile in the same places (${m.conflicts.slice(0, 3).join('; ')}). Load the saved one and make the change again.` })
          return
        }
        body = m.value
      }
    }
    const r = await fetch('./api/config', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) })
    const text = await r.text()
    let v: { issues: Issue[] } | null = null
    try {
      v = JSON.parse(text)
    } catch {
      /* an error text */
    }
    if (v) setIssues(v.issues)
    if (r.ok) {
      setMsg({ ok: true, text: 'Saved. The previous file is kept in the history folder.' })
      await load()
    } else setMsg({ ok: false, text: v ? 'Not saved: fix the problems first.' : `Not saved: ${text}` })
  }
  useEffect(() => {
    const f = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === 's' && dirty && !blocked) {
        e.preventDefault()
        save()
      }
    }
    window.addEventListener('keydown', f)
    return () => window.removeEventListener('keydown', f)
  })

  const ed: Editor = {
    cfg,
    orig,
    dirty,
    issues,
    errors,
    parseErr,
    textErr,
    setTextErr,
    blocked,
    canUndo: past.length > 0,
    msg,
    pendingRestart,
    changedElsewhere,
    set,
    apply,
    replace,
    undo,
    save,
    load,
  }
  return (
    <Ctx.Provider value={ed}>
      <EdCtx.Provider value={{ cfg, orig, set, apply }}>{children}</EdCtx.Provider>
    </Ctx.Provider>
  )
}

/** Notes above a page that edits the config. */
export function ConfigBanners() {
  const e = useEditor()
  return (
    <>
      {e.changedElsewhere && (
        <div className="banner warn">
          The saved config changed since you started (another browser, the slide editor or the API). Saving keeps that and adds your changes.{' '}
          <button className="link" onClick={e.load}>
            Load the saved one
          </button>
        </div>
      )}
      {e.msg && !e.msg.ok && <div className="banner bad">{e.msg.text}</div>}
    </>
  )
}

function TextPage() {
  const { cfg } = useEd()
  const e = useEditor()
  const [text, setText] = useState<string | null>(null)
  const [err, setErr] = useState<string | null>(null)
  const edited = useRef(false)
  useEffect(() => {
    ;(async () => {
      const r = await fetch('./api/config/render', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(cfg) })
      setText(r.ok ? await r.text() : `# the pages do not make a config yet:\n# ${await r.text()}`)
    })()
    return () => e.setTextErr(null)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  useEffect(() => {
    if (text === null || !edited.current) return
    const t = setTimeout(async () => {
      const r = await fetch('./api/config/parse', { method: 'POST', headers: { 'Content-Type': 'text/plain' }, body: text })
      if (r.ok) {
        setErr(null)
        e.setTextErr(null)
        e.replace(await r.json())
      } else {
        const x = await r.text()
        setErr(x)
        e.setTextErr(x)
      }
    }, 600)
    return () => clearTimeout(t)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [text])
  return (
    <>
      <div className="set-note-line hint">The same config in TOML. Changes here change the pages too; the button at the top saves them. Secrets show as "***" and keep their value.</div>
      {err && <pre className="banner bad">{err}</pre>}
      <textarea
        className="toml"
        spellCheck={false}
        value={text ?? 'Loading…'}
        onChange={(ev) => {
          edited.current = true
          setText(ev.target.value)
        }}
      />
    </>
  )
}

function ProblemsPage() {
  const e = useEditor()
  const sorted = [...e.issues].sort((a, b) => (a.level === b.level ? 0 : a.level === 'error' ? -1 : 1))
  return (
    <>
      {e.parseErr && <pre className="banner bad">{e.parseErr}</pre>}
      <Card title={`${e.errors.length} errors, ${e.issues.length - e.errors.length} warnings`} note="Errors stop the saving, warnings do not.">
        {sorted.map((i, k) => {
          // a click takes to where it is put right
          const to = e.cfg ? placeRoute(e.cfg, i.place) : null
          return <Row key={k} label={<span className={i.level === 'error' ? 'bad' : 'warn-text'}>{i.message}</span>} hint={to ? `${i.place}: click to go there` : i.place} onClick={to ? () => void (location.hash = '#' + to) : undefined} />
        })}
        {!sorted.length && !e.parseErr && <Row label="Nothing to fix." />}
      </Card>
    </>
  )
}

export const SETTINGS_TABS: [string, string][] = [
  ['logins', 'Logins'],
  ['text', 'Config as text'],
  ['problems', 'Problems'],
  ['about', 'Version'],
]

export function SettingsPage({ tab, go }: { tab: string; go: (p: string) => void }) {
  const e = useEditor()
  const cur = SETTINGS_TABS.some(([k]) => k === tab) ? tab : 'logins'
  if (!e.cfg) return <p className="hint">Loading the config…</p>
  const n = e.errors.length + (e.parseErr ? 1 : 0)
  return (
    <div className="settings-page">
      <div className="set-head">
        <div>
          <h2>Settings</h2>
          <div className="hint">DABforge itself: who logs in, the whole config as text</div>
        </div>
      </div>
      <Seg value={cur} options={SETTINGS_TABS.map(([k, l]) => [k, k === 'problems' && (n || e.issues.length) ? `${l} (${n || e.issues.length})` : l])} onChange={(k) => go(`settings/${k}`)} />
      <ConfigBanners />
      {cur === 'logins' && <LoginsPage />}
      {cur === 'text' && <TextPage />}
      {cur === 'problems' && <ProblemsPage />}
      {cur === 'about' && <AboutPage />}
    </div>
  )
}
