// Small shared pieces of the UI.
import type { LiveService, SourceStats } from './types'

export const hex = (v: number, n: number) => v.toString(16).toUpperCase().padStart(n, '0')

/** Whether a stream is HLS: its address names an .m3u8 playlist, or it is read as one. */
export const isHls = (url?: string, codec?: string) => /\.m3u8$/i.test((url ?? '').trim().split(/[?#]/)[0]) || !!codec?.includes('HLS')

/** What is said of an HLS input wherever it shows: it works, and it is not a good one for DAB. */
export const HLS_WARNING = 'HLS is not a recommended input for DAB: it runs 10 to 30 s behind live and comes in segments, and one that comes late is a gap on air. Take an Icecast stream of the station when there is one.'

/** A red mark on an HLS stream. */
export const HlsPill = () => (
  <span className="pill bad" title={HLS_WARNING}>
    HLS, not recommended
  </span>
)

export function ago(t: number | null) {
  if (t === null) return ''
  const s = Math.max(0, Math.round(Date.now() / 1000 - t))
  if (s < 60) return `${s} s ago`
  if (s < 3600) return `${Math.floor(s / 60)} min ago`
  return `${Math.floor(s / 3600)} h ago`
}

export function clock(t: number) {
  return new Date(t * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23' })
}

export function Meter({ level, peak, big }: { level: number | null; peak: number | null; big?: boolean }) {
  const pos = (db: number) => `${Math.min(100, Math.max(0, ((db + 60) / 60) * 100))}%`
  return (
    <div className={'meter' + (big ? ' big' : '')} title={level === null ? 'no audio' : `RMS ${level.toFixed(1)} dBFS, peak ${peak?.toFixed(1)} dBFS`}>
      <div className="meter-bar">
        {level !== null && <div className="meter-fill" style={{ width: pos(level) }} />}
        {peak !== null && <div className="meter-peak" style={{ left: pos(peak) }} />}
      </div>
      <span className="meter-text">{level === null ? '' : `${level.toFixed(0)} dB`}</span>
    </div>
  )
}

export function Dls({ s }: { s: LiveService }) {
  if (!s.dls) return <span className="hint">no DLS</span>
  return (
    <div className="dls">
      <div>{s.dls}</div>
      <div className="tags">
        {s.dlPlus.map(([name, text], i) => (
          <span key={i} className="tag" title={text}>
            {name}
          </span>
        ))}
        {s.dlPlus.length > 0 && <span className={'tag ' + (s.itemRunning ? 'run' : 'stop')}>{s.itemRunning ? 'running' : 'stop'}</span>}
        <span className="hint">{ago(s.dlsAt)}</span>
      </div>
    </div>
  )
}

export function Switch({ on, onChange, title }: { on: boolean; onChange: () => void; title?: string }) {
  return <button className={'switch' + (on ? ' on' : '')} onClick={onChange} title={title} aria-pressed={on} />
}

/** The name of input `i` of a source. */
export const inputName = (i: number) => (i === 0 ? 'Main stream' : `Backup stream #${i}`)

/** An address as the running program shows it: without the login in it. */
const hideLogin = (url: string) => url.trim().replace(/^([a-z][a-z0-9+.-]*:\/\/)[^/@\s]*@/i, '$1***@')

/** The state of input `i` of a source: a pill (its class and word) and a line on what was seen of
 * it. None when the program does not run that input (yet): `url` is what the config says there. */
export function inputState(s: SourceStats | undefined, i: number, url?: string): { cls: string; word: string; line?: string } | null {
  const x = s?.inputs?.[i]
  if (!s || !x || (url !== undefined && x.url !== hideLogin(url))) return null
  if (x.playing) return s.silentS >= 10 ? { cls: 'warn', word: `on air, silent ${s.silentS} s` } : { cls: 'ok', word: 'on air' }
  if (x.note === 'has sound') return { cls: 'ok plain', word: 'has sound', line: `heard ${ago(x.at)}` }
  const line = x.note ? `${x.note}, ${ago(x.at)}` : undefined
  if (x.note?.startsWith('failed')) return { cls: 'bad', word: 'failed', line }
  if (x.note?.startsWith('silent')) return { cls: 'warn', word: 'silent', line }
  return { cls: 'off', word: 'standby', line }
}

/** The streams of a source, main first: the one that plays, and the last thing seen of the others. */
export function InputRows({ s }: { s: SourceStats }) {
  const inputs = s.inputs ?? []
  if (inputs.length < 2) return null
  return (
    <>
      {inputs.map((x, i) => {
        const st = inputState(s, i)
        return (
          <div key={i} className={'aside-row input-row' + (x.playing ? ' playing' : '')}>
            <span className="k">
              {inputName(i)}
              <span className="hint mono input-url" title={x.url}>
                {x.url}
              </span>
              {st?.line && <span className="hint">{st.line}</span>}
            </span>
            {isHls(x.url) && <HlsPill />}
            {st && <span className={'pill ' + st.cls}>{st.word}</span>}
          </div>
        )
      })}
    </>
  )
}
