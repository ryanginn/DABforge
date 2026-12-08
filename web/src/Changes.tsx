// What was changed and not saved yet, in the bar across the top: a button with the count, and under
// it the list of changes with Undo, Discard and Save. A saved config that does not run yet is
// applied from here too, while everything runs: what it leaves as it is plays on.
import { useEffect, useMemo, useRef, useState } from 'react'
import { OthersEditing, savedText, useEditor } from './Config'
import type { J } from './cfgkit'
import { placeRoute } from './cfg/model'

export interface Change {
  where: string
  what: string
  before?: string
  after?: string
}

const isObj = (x: J) => x !== null && typeof x === 'object' && !Array.isArray(x)
const words = (k: string) => k.replace(/_/g, ' ')
const nameOf = (o: J, i: number): string => String(o?.label || o?.name || o?.id || o?.station || `no. ${i + 1}`)

function show(v: J): string {
  if (v === undefined || v === null) return 'not set'
  if (typeof v === 'string') return v === '' ? 'empty' : v
  if (typeof v === 'boolean') return v ? 'on' : 'off'
  if (Array.isArray(v)) return v.length ? v.map((x) => (typeof x === 'object' ? JSON.stringify(x) : String(x))).join(', ') : 'none'
  if (typeof v === 'object') return JSON.stringify(v)
  return String(v)
}

function walk(a: J, b: J, path: string[], out: Change[]) {
  if (JSON.stringify(a) === JSON.stringify(b)) return
  const where = path.slice(0, -1).join(' › ')
  const what = path[path.length - 1] ?? ''
  if (isObj(a) && isObj(b)) {
    for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) walk(a[k], b[k], [...path, words(k)], out)
    return
  }
  if (Array.isArray(a) && Array.isArray(b) && [...a, ...b].every(isObj) && a.length + b.length > 0) {
    // lists of things: the same thing is found by its id, or by its place when it has none
    const key = (o: J, i: number) => String(o.id ?? o.station ?? o.name ?? `#${i}`)
    const am = new Map(a.map((o: J, i: number) => [key(o, i), [o, i] as [J, number]]))
    const bm = new Map(b.map((o: J, i: number) => [key(o, i), [o, i] as [J, number]]))
    const before = out.length
    for (const [k, [o, i]] of am) {
      const other = bm.get(k)
      if (!other) out.push({ where: path.join(' › '), what: nameOf(o, i), after: 'removed' })
      else walk(o, other[0], [...path.slice(0, -1), `${what} ${nameOf(other[0], other[1])}`], out)
    }
    for (const [k, [o, i]] of bm) if (!am.has(k)) out.push({ where: path.join(' › '), what: nameOf(o, i), after: 'added' })
    if (out.length === before) out.push({ where, what, after: 'order changed' })
    return
  }
  if (a === undefined && isObj(b)) out.push({ where, what, after: 'added' })
  else if (isObj(a) && b === undefined) out.push({ where, what, after: 'removed' })
  else out.push({ where, what, before: show(a), after: show(b) })
}

/** Every difference between the saved config and the edited one, in words. */
export function changesOf(orig: J, cfg: J): Change[] {
  const out: Change[] = []
  if (orig && cfg) walk(orig, cfg, [], out)
  return out
}

export function Changes({ go }: { go: (p: string) => void }) {
  const e = useEditor()
  const [open, setOpen] = useState(false)
  const [busy, setBusy] = useState(false)
  const [failed, setFailed] = useState<string | null>(null)
  // what the last apply did on air, and until when receivers are being told about it
  const [done, setDone] = useState<{ lines: string[]; problems: string[]; until: number } | null>(null)
  const [now, setNow] = useState(Date.now())
  useEffect(() => {
    if (!done || done.until <= Date.now()) return
    const t = setInterval(() => setNow(Date.now()), 500)
    return () => clearInterval(t)
  }, [done])
  const box = useRef<HTMLDivElement>(null)
  const list = useMemo(() => (e.dirty ? changesOf(e.orig, e.cfg) : []), [e.dirty, e.orig, e.cfg])

  useEffect(() => {
    if (!open) return
    const out = (ev: MouseEvent) => {
      if (box.current && !box.current.contains(ev.target as Node)) setOpen(false)
    }
    const esc = (ev: KeyboardEvent) => ev.key === 'Escape' && setOpen(false)
    document.addEventListener('mousedown', out)
    document.addEventListener('keydown', esc)
    return () => {
      document.removeEventListener('mousedown', out)
      document.removeEventListener('keydown', esc)
    }
  }, [open])

  const pending = e.pendingRestart && !e.dirty
  const left = done ? Math.max(0, Math.ceil((done.until - now) / 1000)) : 0
  if (!e.dirty && !pending && !busy && !done) return null

  const apply = async () => {
    setBusy(true)
    setFailed(null)
    try {
      const r = await fetch('./api/apply', { method: 'POST' })
      if (!r.ok) throw new Error(await r.text())
      const rep = (await r.json()) as { lines: string[]; problems: string[]; in_s: number }
      setDone({ lines: rep.lines, problems: rep.problems, until: Date.now() + rep.in_s * 1000 })
      setNow(Date.now())
      await e.load()
    } catch (err) {
      setFailed(`Not applied: ${err instanceof Error ? err.message : err}`)
    }
    setBusy(false)
  }

  const n = list.length
  const label = busy ? 'Applying…' : e.dirty ? (e.blocked ? 'Fix before saving' : `${n} change${n === 1 ? '' : 's'}, review`) : pending ? 'Saved, not applied' : left > 0 ? `Applied, on air in ${left} s` : done?.problems.length ? 'Applied, with problems' : 'Applied'
  return (
    <div className="changes" ref={box}>
      <button type="button" className={'changes-btn' + (e.dirty ? (e.blocked ? ' blocked' : '') : done?.problems.length && !pending ? ' blocked' : ' quiet')} aria-expanded={open} onClick={() => setOpen(!open)}>
        {label}
      </button>
      {open && (
        <div className="changes-panel" role="dialog" aria-label="Changes">
          {e.dirty ? (
            <>
              <div className="changes-head">
                {n} change{n === 1 ? '' : 's'} not saved
                <span className="hint">Nothing changes on air until you save and apply.</span>
              </div>
              <div className="changes-list">
                {list.slice(0, 80).map((c, i) => (
                  <div key={i} className="change">
                    {c.where && <div className="change-where">{c.where[0].toUpperCase() + c.where.slice(1)}</div>}
                    <div className="change-what">
                      <span>{c.what}</span>
                      {c.before !== undefined && <del>{c.before}</del>}
                      {c.before !== undefined && <span className="arrow">→</span>}
                      <ins>{c.after}</ins>
                    </div>
                  </div>
                ))}
                {n > 80 && <div className="change hint">and {n - 80} more</div>}
              </div>
              {e.blocked && (
                <div className="changes-note bad">
                  {e.parseErr ? 'The config does not read.' : e.textErr ? 'The text does not read.' : e.errors[0] ? `${e.errors[0].place}: ${e.errors[0].message}` : ''}{' '}
                  <button
                    className="link"
                    onClick={() => {
                      setOpen(false)
                      // straight to where the first problem is put right; the list when there is no page for it
                      const first = !e.parseErr && !e.textErr && e.cfg && e.errors[0] ? placeRoute(e.cfg, e.errors[0].place) : null
                      go(first ?? 'settings/problems')
                    }}
                  >
                    {e.errors.length > 1 ? `Show the first of ${e.errors.length} problems` : 'Show where'}
                  </button>
                </div>
              )}
              <OthersEditing compact />
              {e.changedElsewhere && <div className="changes-note warn">{savedText(e.savedBy)} Saving keeps that and adds these changes.</div>}
              {e.msg && !e.msg.ok && <div className="changes-note bad">{e.msg.text}</div>}
              <div className="changes-foot">
                <button className="btn" disabled={!e.canUndo} onClick={e.undo}>
                  Undo
                </button>
                <button className="btn quiet" onClick={() => confirm('Drop all changes?') && e.load()}>
                  Discard
                </button>
                <span className="grow" />
                <button className="btn primary" disabled={e.blocked} onClick={e.save} title="Ctrl+S">
                  Save
                </button>
              </div>
            </>
          ) : pending ? (
            <>
              <div className="changes-head">
                Saved, not running yet
                <span className="hint">The previous file is kept in the history folder.</span>
              </div>
              <div className="changes-note">
                Applying changes it while everything runs. <b>What you did not change plays on without a gap.</b> A mux whose stations or sub-channels change tells radios six seconds ahead and then moves to it. A station whose bitrate or protection changed goes on in its new form from the start of a superframe; one whose stream changed starts anew (a short gap).
              </div>
              {left > 0 && <div className="changes-note">Radios are still being told about the last change: {left} s.</div>}
              {failed && <div className="changes-note bad">{failed}</div>}
              <div className="changes-foot">
                <span className="grow" />
                <button className="btn primary" disabled={busy || left > 0} onClick={apply}>
                  {busy ? <span className="spin" /> : null} Apply now
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="changes-head">
                {left > 0 ? `Applied, on air in ${left} s` : 'Applied'}
                <span className="hint">{left > 0 ? 'Radios are being told ahead, as the standard asks.' : 'This config runs now.'}</span>
              </div>
              <div className="changes-list">
                {(done?.lines.length ? done.lines : ['Nothing on air changed.']).map((l, i) => (
                  <div key={i} className="change">
                    <div className="change-what">
                      <span>{l}</span>
                    </div>
                  </div>
                ))}
              </div>
              {done?.problems.map((p, i) => (
                <div key={i} className="changes-note bad">
                  Not started: {p}
                </div>
              ))}
              <div className="changes-foot">
                <span className="grow" />
                <button
                  className="btn"
                  onClick={() => {
                    // while radios are still being told, the countdown stays on the button
                    if (left === 0) setDone(null)
                    setOpen(false)
                  }}
                >
                  Close
                </button>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  )
}
