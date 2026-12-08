import { Activity, ArrowLeftRight, ChevronDown, Eye, Image, LayoutDashboard, Menu, Radio, ScrollText, Search, Settings, TowerControl, User, X } from 'lucide-react'
import { useEffect, useState, type ReactNode } from 'react'
import { Changes } from './Changes'
import { ConfigBanners, ConfigProvider, SETTINGS_TABS, SettingsPage, useEditor } from './Config'
import type { J } from './cfgkit'
import { MuxesListPage, WatchedPage } from './cfg/live'
import { ExchangePage } from './cfg/exchange'
import { MonitoringPage } from './cfg/monitoring'
import { MUX_TABS, MuxPage, NewMuxPage } from './cfg/mux'
import { AddStationPage, AnnouncementsPage, DataPage, ServicePage, StationPage, StationsListPage } from './cfg/pages'
import { DetailsProvider, useDetails } from './layout'
import { Lightbox } from './Lightbox'
import { Login } from './Login'
import { Palette } from './Palette'
import { Events, Overview, Pad, type Data, type EventItem } from './pages'
import { problemLine, problemsOf } from './problems'
import { LooksEditor } from './Looks'
import { SlideEditor } from './SlideEditor'
import type { MuxStats, OutputView, SourceStats, StateView } from './types'

const PAGES = [
  { id: 'overview', label: 'Overview', icon: LayoutDashboard },
  { id: 'stations', label: 'Stations', icon: Radio },
  { id: 'muxes', label: 'Muxes', icon: TowerControl },
  { id: 'monitoring', label: 'Monitoring', icon: Eye },
  { id: 'exchange', label: 'Exchange', icon: ArrowLeftRight },
  { id: 'pad', label: 'PAD', icon: Activity },
  { id: 'slides', label: 'Slides', icon: Image },
  { id: 'events', label: 'Events', icon: ScrollText },
  { id: 'settings', label: 'Settings', icon: Settings },
] as const

type PageId = (typeof PAGES)[number]['id']

// other names of a page lead to the page that shows the same
const MOVED: Record<string, string> = { monitor: 'muxes', sources: 'stations', config: 'stations' }

const pageFromHash = (): PageId => {
  if (location.hash.startsWith('#settings/monitoring')) return 'monitoring'
  if (location.hash.startsWith('#settings/exchange')) return 'exchange'
  const h = location.hash.slice(1).split('/')[0]
  return (PAGES.find((p) => p.id === (MOVED[h] ?? h))?.id ?? 'overview') as PageId
}
const restFromHash = () => location.hash.slice(1).split('/').slice(1)

const EMPTY: Data = { monitors: [], muxes: [], sources: [], outputs: [], events: [] }

export function App() {
  const [page, setPage] = useState<PageId>(pageFromHash)
  const [rest, setRest] = useState<string[]>(restFromHash)
  const [data, setData] = useState<Data>(EMPTY)
  const [version, setVersion] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [needLogin, setNeedLogin] = useState(false)
  const [round, setRound] = useState(0)

  useEffect(() => {
    const f = () => {
      setPage(pageFromHash())
      setRest(restFromHash())
      window.scrollTo(0, 0)
    }
    window.addEventListener('hashchange', f)
    return () => window.removeEventListener('hashchange', f)
  }, [])

  // live data over a WebSocket; each message carries the parts that changed
  useEffect(() => {
    let stop = false
    let ws: WebSocket | null = null
    let retry: ReturnType<typeof setTimeout> | undefined
    const again = () => {
      if (!stop) retry = setTimeout(connect, 2000)
    }
    const connect = async () => {
      // a refused upgrade tells nothing, so ask first whether a login is needed
      try {
        const r = await fetch('./api/state')
        if (r.status === 401) {
          if (!stop) setNeedLogin(true)
          return
        }
        if (!r.ok) throw new Error(`HTTP ${r.status}`)
      } catch (e) {
        if (!stop) setError(String(e))
        return again()
      }
      if (stop) return
      // not ./api/live: see the route on the server
      const url = new URL('./api/live/ws', location.href)
      url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:'
      ws = new WebSocket(url)
      ws.onmessage = (e) => {
        const m = JSON.parse(e.data) as { state?: StateView; outputs?: OutputView[]; muxes?: MuxStats[]; sources?: SourceStats[]; events?: EventItem[] }
        if (m.state) setVersion(m.state.version)
        setData((d) => ({
          monitors: m.state?.muxes ?? d.monitors,
          outputs: m.outputs ?? d.outputs,
          muxes: m.muxes ?? d.muxes,
          sources: m.sources ?? d.sources,
          events: m.events ?? d.events,
        }))
        setError(null)
      }
      ws.onclose = () => {
        if (stop) return
        setError('connection lost, reconnecting')
        again()
      }
    }
    connect()
    return () => {
      stop = true
      clearTimeout(retry)
      ws?.close()
    }
  }, [round])

  const go = (p: string) => {
    location.hash = p
  }

  if (needLogin) {
    return (
      <div className="login-wrap">
        <Login
          onDone={() => {
            setNeedLogin(false)
            setRound(round + 1)
          }}
        />
      </div>
    )
  }

  return (
    <ConfigProvider>
      <DetailsProvider>
        <Shell page={page} rest={rest} data={data} version={version} error={error} go={go} />
      </DetailsProvider>
    </ConfigProvider>
  )
}

/** The sections that edit the config: stations, muxes (with what goes on air now). */
function ConfigSection({ page, rest, data, go }: { page: PageId; rest: string[]; data: Data; go: (p: string) => void }) {
  const e = useEditor()
  // a mux shows more columns with Details on: it gets the room
  const details = useDetails()
  if (!e.cfg) return <p className="hint">Loading the config…</p>
  const n = (k: number) => Number(rest[k])
  let content: React.ReactNode = null
  if (page === 'stations') {
    if (rest[0] === 'new') content = <AddStationPage go={go} />
    else if (rest[0] !== undefined && rest[0] !== '') content = <StationPage key={rest[0]} i={n(0)} go={go} d={data} />
    else content = <StationsListPage go={go} d={data} />
  } else if (page === 'muxes') {
    if (rest[0] === 'watched') content = <WatchedPage id={decodeURIComponent(rest[1] ?? '')} d={data} go={go} />
    else if (rest[0] === 'new') content = <NewMuxPage go={go} />
    else if (rest[0] === undefined || rest[0] === '') content = <MuxesListPage d={data} go={go} />
    else if (rest[1] === 'svc') content = <ServicePage key={rest.join('/')} mi={n(0)} si={n(2)} go={go} />
    else if (rest[1] === 'data') content = <DataPage key={rest.join('/')} mi={n(0)} xi={n(2)} go={go} />
    else if (rest[1] === 'ann') content = <AnnouncementsPage mi={n(0)} go={go} />
    else content = <MuxPage key={rest[0]} mi={n(0)} tab={rest[1] ?? ''} go={go} d={data} />
  }
  // a station or a mux: sections on the left, what is on air on the right
  const one = /^\d+$/.test(rest[0] ?? '') && (rest[1] === undefined || (page === 'muxes' && MUX_TABS.some(([k]) => k === rest[1])))
  return (
    <div className={'settings-page' + (one ? (page === 'stations' || details ? ' wide' : ' mid') : '')}>
      <ConfigBanners />
      {content}
    </div>
  )
}

function Shell({ page, rest, data, version, error, go }: { page: PageId; rest: string[]; data: Data; version: string; error: string | null; go: (p: string) => void }) {
  const e = useEditor()
  const [open, setOpen] = useState(false)
  const [find, setFind] = useState(false)
  const [me, setMe] = useState<{ name: string; open?: boolean } | null>(null)
  useEffect(() => {
    const f = (ev: KeyboardEvent) => {
      if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'k') {
        ev.preventDefault()
        setFind((v) => !v)
      }
    }
    window.addEventListener('keydown', f)
    return () => window.removeEventListener('keydown', f)
  }, [])
  useEffect(() => {
    fetch('./api/me')
      .then((r) => (r.ok ? r.json() : null))
      .then(setMe)
      .catch(() => {})
  }, [])
  // a choice made closes the menus
  const where = page + '/' + rest.join('/')
  useEffect(() => {
    setOpen(false)
    ;(document.activeElement as HTMLElement | null)?.blur?.()
  }, [where])

  // what is wrong on air now: counted next to Monitoring, listed on its page
  const wrong = problemsOf(data, e.cfg)
  const problems = wrong.length
  const errors = e.errors.length + (e.parseErr ? 1 : 0)
  const bad: Partial<Record<PageId, number>> = { monitoring: problems, settings: errors }
  const muxes: J[] = e.cfg?.mux ?? []
  const watchedOnly = data.monitors.filter((x) => !x.configMux || !muxes.some((m) => m.id === x.configMux))
  const menus: Partial<Record<PageId, ReactNode>> = {
    muxes: (
      <>
        {muxes.map((m, mi) => {
          const mon = data.monitors.find((x) => x.configMux === m.id)
          return (
            <a key={mi} href={`#muxes/${mi}`} className={page === 'muxes' && rest[0] === String(mi) ? 'on' : ''}>
              <span className={'mdot ' + (mon ? (mon.onAir ? 'ok' : 'bad') : '')} />
              {m.label || m.id}
              {m.active && <span className="hint">runs here</span>}
            </a>
          )
        })}
        {watchedOnly.map((x) => (
          <a key={x.id} href={`#muxes/watched/${encodeURIComponent(x.id)}`}>
            <span className={'mdot ' + (x.onAir ? 'ok' : 'bad')} />
            {x.label || x.id}
            <span className="hint">watched</span>
          </a>
        ))}
        <div className="tmenu-sep" />
        <a href="#muxes">All muxes</a>
      </>
    ),
    slides: (
      <>
        <a href="#slides" className={page === 'slides' && rest[0] !== 'looks' ? 'on' : ''}>
          Templates
        </a>
        <a href="#slides/looks" className={page === 'slides' && rest[0] === 'looks' ? 'on' : ''}>
          Looks made of a web page
        </a>
      </>
    ),
    settings: SETTINGS_TABS.map(([k, l]) => (
      <a key={k} href={`#settings/${k}`} className={page === 'settings' && (rest[0] ?? 'logins') === k ? 'on' : ''}>
        {l}
        {k === 'problems' && errors > 0 && <span className="count bad">{errors}</span>}
      </a>
    )),
  }
  const logout = async () => {
    await fetch('./api/logout', { method: 'POST' })
    location.reload()
  }
  return (
    <div className="shell">
      <header className={'top' + (open ? ' open' : '')}>
        <a className="brand" href="#overview">
          <img src="./favicon.svg" alt="" />
          <span>
            <b>DAB</b>forge
          </span>
        </a>
        <nav className="tnav">
          {PAGES.map((p) => {
            const Icon = p.icon
            const n = bad[p.id] ?? 0
            const menu = menus[p.id]
            return (
              <div key={p.id} className={'tnav-item' + (menu ? ' has-menu' : '')}>
                <a href={`#${p.id}`} className={page === p.id ? 'on' : ''}>
                  <Icon size={17} strokeWidth={1.9} />
                  <span className="label">{p.label}</span>
                  {n > 0 && (
                    <span className="count bad" title={p.id === 'monitoring' ? `${n} problem${n === 1 ? '' : 's'} on air now:\n${wrong.slice(0, 12).map(problemLine).join('\n')}` : `${n} problem${n === 1 ? '' : 's'} in the config`}>
                      {n}
                    </span>
                  )}
                  {menu && <ChevronDown size={14} className="caret" />}
                </a>
                {menu && <div className="tmenu">{menu}</div>}
              </div>
            )
          })}
        </nav>
        <div className="top-right">
          {error && <span className="pill bad">{error}</span>}
          <Changes go={go} />
          <button type="button" className="top-search" onClick={() => setFind(true)} title="Search (Ctrl K)">
            <Search size={15} />
            <span>Search</span>
            <kbd>Ctrl K</kbd>
          </button>
          <div className="tnav-item has-menu">
            <a href="#settings/logins" aria-label="Account">
              <User size={16} />
              {me && !me.open && me.name && <span className="label">{me.name}</span>}
              <ChevronDown size={14} className="caret" />
            </a>
            <div className="tmenu">
              {me && !me.open && me.name ? (
                <button type="button" onClick={logout}>
                  Log out
                </button>
              ) : (
                <a href="#settings/logins">Logins</a>
              )}
              <div className="ver">DABforge v{version}</div>
            </div>
          </div>
          <button type="button" className="icon top-burger" aria-label="Menu" aria-expanded={open} onClick={() => setOpen(!open)}>
            {open ? <X size={20} /> : <Menu size={20} />}
          </button>
        </div>
      </header>
      <main className="main">
        {page === 'overview' && <Overview d={data} go={go} />}
        {(page === 'stations' || page === 'muxes') && <ConfigSection page={page} rest={rest} data={data} go={go} />}
        {page === 'monitoring' && (
          <div className="settings-page">
            <ConfigBanners />
            {e.cfg ? <MonitoringPage d={data} go={go} /> : <p className="hint">Loading the config…</p>}
          </div>
        )}
        {page === 'exchange' && (
          <div className="settings-page mid">
            <ConfigBanners />
            {e.cfg ? <ExchangePage go={go} at={rest[0]} /> : <p className="hint">Loading the config…</p>}
          </div>
        )}
        {page === 'pad' && <Pad d={data} />}
        {page === 'slides' && (rest[0] === 'looks' ? <LooksEditor at={rest.slice(1)} /> : <SlideEditor />)}
        {page === 'events' && <Events d={data} />}
        {page === 'settings' && <SettingsPage tab={rest[0] ?? ''} go={go} />}
      </main>
      <Palette open={find} onClose={() => setFind(false)} go={go} />
      <Lightbox />
    </div>
  )
}
