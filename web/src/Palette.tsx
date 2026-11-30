// Find anything by name (Ctrl K): a station, a mux, a page.
import { Activity, CornerDownLeft, Image, LayoutDashboard, Plus, Radio, ScrollText, Search, Settings, TowerControl, type LucideIcon } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { SETTINGS_TABS, useEditor } from './Config'
import type { J } from './cfgkit'

interface Item {
  group: string
  label: string
  hint?: string
  /** more words it is found by */
  also?: string
  to: string
  icon: LucideIcon
}

const PAGES: [string, string, LucideIcon][] = [
  ['overview', 'Overview', LayoutDashboard],
  ['stations', 'Stations', Radio],
  ['muxes', 'Muxes', TowerControl],
  ['pad', 'PAD: text and slides sent', Activity],
  ['slides', 'Slides', Image],
  ['events', 'Events', ScrollText],
]

const hexOf = (v: J) => (v == null || v === '' ? '' : typeof v === 'number' ? v.toString(16).toUpperCase() : String(v).replace(/^0x/i, '').toUpperCase())

export function Palette({ open, onClose, go }: { open: boolean; onClose: () => void; go: (p: string) => void }) {
  const e = useEditor()
  const [q, setQ] = useState('')
  const [cur, setCur] = useState(0)
  const input = useRef<HTMLInputElement>(null)
  const listEl = useRef<HTMLDivElement>(null)

  const items = useMemo<Item[]>(() => {
    const cfg = e.cfg
    const muxes: J[] = cfg?.mux ?? []
    const out: Item[] = []
    for (const [i, st] of ((cfg?.station ?? []) as J[]).entries()) {
      const on = muxes.filter((m) => (m.service ?? []).some((s: J) => s.station === st.id)).map((m) => m.label || m.id)
      out.push({ group: 'Stations', label: st.label || st.id, hint: on.length ? on.join(', ') : 'on no mux', also: `${st.id} ${hexOf(st.sid)} ${st.short_label ?? ''}`, to: `stations/${i}`, icon: Radio })
    }
    for (const [i, m] of muxes.entries()) {
      out.push({ group: 'Muxes', label: m.label || m.id, hint: `EId ${hexOf(m.eid)}${m.active ? ', runs here' : ''}`, also: `${m.id} ${m.short_label ?? ''}`, to: `muxes/${i}`, icon: TowerControl })
    }
    for (const [id, label, icon] of PAGES) out.push({ group: 'Pages', label, to: id, icon })
    for (const [k, l] of SETTINGS_TABS) out.push({ group: 'Pages', label: `Settings: ${l}`, to: `settings/${k}`, icon: Settings })
    out.push({ group: 'Do', label: 'Add a station', to: 'stations/new', icon: Plus })
    return out
  }, [e.cfg])

  const found = useMemo(() => {
    const parts = q.toLowerCase().split(/\s+/).filter(Boolean)
    if (!parts.length) return items
    return items.filter((it) => {
      const hay = `${it.label} ${it.hint ?? ''} ${it.also ?? ''} ${it.group}`.toLowerCase()
      return parts.every((p) => hay.includes(p))
    })
  }, [q, items])

  useEffect(() => {
    if (open) {
      setQ('')
      setCur(0)
      input.current?.focus()
    }
  }, [open])
  useEffect(() => setCur(0), [q])
  useEffect(() => {
    listEl.current?.querySelector('.cmdk-item.on')?.scrollIntoView({ block: 'nearest' })
  }, [cur])

  if (!open) return null
  const pick = (it?: Item) => {
    if (!it) return
    onClose()
    go(it.to)
  }
  const key = (ev: React.KeyboardEvent) => {
    if (ev.key === 'ArrowDown') {
      ev.preventDefault()
      setCur((c) => Math.min(found.length - 1, c + 1))
    } else if (ev.key === 'ArrowUp') {
      ev.preventDefault()
      setCur((c) => Math.max(0, c - 1))
    } else if (ev.key === 'Enter') {
      ev.preventDefault()
      pick(found[cur])
    } else if (ev.key === 'Escape') onClose()
  }
  let group = ''
  return (
    <div className="cmdk-back" onMouseDown={(ev) => ev.target === ev.currentTarget && onClose()}>
      <div className="cmdk" role="dialog" aria-label="Search">
        <div className="cmdk-input">
          <Search size={18} />
          <input ref={input} value={q} placeholder="Station, mux or page" spellCheck={false} onChange={(ev) => setQ(ev.target.value)} onKeyDown={key} />
          <kbd>Esc</kbd>
        </div>
        <div className="cmdk-list" ref={listEl}>
          {found.map((it, i) => {
            const head = it.group !== group ? ((group = it.group), (<div className="cmdk-group">{it.group}</div>)) : null
            const Icon = it.icon
            return (
              <div key={it.to + it.label}>
                {head}
                <button type="button" className={'cmdk-item' + (i === cur ? ' on' : '')} onMouseMove={() => setCur(i)} onClick={() => pick(it)}>
                  <Icon size={16} />
                  <span>{it.label}</span>
                  {it.hint && <span className="hint">{it.hint}</span>}
                  {i === cur && !it.hint && (
                    <span className="hint">
                      <CornerDownLeft size={13} />
                    </span>
                  )}
                </button>
              </div>
            )
          })}
          {!found.length && <div className="cmdk-empty">Nothing with that name.</div>}
        </div>
      </div>
    </div>
  )
}
