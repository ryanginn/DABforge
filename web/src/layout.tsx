// The frame of a page that edits one thing (a station, a mux): its sections listed on the left, the
// settings in the middle, what is on air now on the right. And the "Details" switch: the settings
// most people never change show only when it is on.
import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'

const KEY = 'dabforge.details'

const DetailsCtx = createContext<{ on: boolean; set: (v: boolean) => void }>({ on: false, set: () => {} })

/** Whether the detailed settings are shown. */
export const useDetails = () => useContext(DetailsCtx).on

export function DetailsProvider({ children }: { children: ReactNode }) {
  const [on, setOn] = useState(() => {
    try {
      return localStorage.getItem(KEY) === '1'
    } catch {
      return false
    }
  })
  const set = (v: boolean) => {
    setOn(v)
    try {
      localStorage.setItem(KEY, v ? '1' : '0')
    } catch {
      /* kept for this visit only */
    }
  }
  return <DetailsCtx.Provider value={{ on, set }}>{children}</DetailsCtx.Provider>
}

export function DetailsSwitch() {
  const { on, set } = useContext(DetailsCtx)
  return (
    <label className="details-switch" title="Show the settings most setups never change">
      Details
      <span className="toggle">
        <input type="checkbox" role="switch" checked={on} onChange={(e) => set(e.target.checked)} />
        <span />
      </span>
    </label>
  )
}

/** Shown only with "Details" on. */
export function Detail({ children }: { children: ReactNode }) {
  return useDetails() ? <>{children}</> : null
}

const secId = (id: string) => `sec-${id}`

/** Sections ([id, name]; a card with that id) on the left, the cards, and `aside` on the right. */
export function PageLayout({ sections, aside, children }: { sections: [string, string][]; aside?: ReactNode; children: ReactNode }) {
  const [cur, setCur] = useState(sections[0]?.[0] ?? '')
  const ids = sections.map(([id]) => id).join(' ')
  useEffect(() => {
    const f = () => {
      const list = ids.split(' ')
      let best = list[0] ?? ''
      for (const id of list) {
        const el = document.getElementById(secId(id))
        if (el && el.getBoundingClientRect().top <= 140) best = id
      }
      // at the end of the page the last section may never reach the top
      if (window.scrollY > 40 && window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 4) {
        const last = [...list].reverse().find((id) => document.getElementById(secId(id)))
        if (last) best = last
      }
      setCur(best)
    }
    f()
    window.addEventListener('scroll', f, { passive: true })
    window.addEventListener('resize', f)
    return () => {
      window.removeEventListener('scroll', f)
      window.removeEventListener('resize', f)
    }
  }, [ids])
  return (
    <div className={'page-grid' + (aside ? ' with-aside' : '')}>
      <nav className="toc" aria-label="Sections">
        {sections.map(([id, label]) => (
          <button key={id} type="button" className={id === cur ? 'on' : ''} onClick={() => document.getElementById(secId(id))?.scrollIntoView({ behavior: 'smooth', block: 'start' })}>
            {label}
          </button>
        ))}
        {/* the list stays in view while the page scrolls: the switch with it */}
        <div className="toc-details">
          <DetailsSwitch />
        </div>
      </nav>
      <div className="page-col">{children}</div>
      {aside && <aside className="page-aside">{aside}</aside>}
    </div>
  )
}

/** The id of a card listed in the sections of its page. */
export const sectionId = secId
