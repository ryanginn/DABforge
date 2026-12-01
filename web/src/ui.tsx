// Small shared pieces of the UI.
import type { LiveService, SourceStats } from './types'

export const hex = (v: number, n: number) => v.toString(16).toUpperCase().padStart(n, '0')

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

/** The streams of a source, main first: the one that plays, and the last thing seen of the others. */
export function InputRows({ s }: { s: SourceStats }) {
  const inputs = s.inputs ?? []
  if (inputs.length < 2) return null
  return (
    <>
      {inputs.map((x, i) => {
        const [cls, word] = x.playing
          ? s.silentS >= 10
            ? ['warn', `on air, silent ${s.silentS} s`]
            : ['ok', 'on air']
          : x.note?.startsWith('failed')
            ? ['bad', 'failed']
            : x.note?.startsWith('silent')
              ? ['warn', 'silent']
              : x.note === 'has sound'
                ? ['ok plain', 'has sound']
                : ['off', 'standby']
        return (
          <div key={i} className={'aside-row input-row' + (x.playing ? ' playing' : '')}>
            <span className="k">
              {i === 0 ? 'Main stream' : `Backup stream #${i}`}
              <span className="hint mono input-url" title={x.url}>
                {x.url}
              </span>
              {!x.playing && x.note && x.note !== 'has sound' && (
                <span className="hint">
                  {x.note}, {ago(x.at)}
                </span>
              )}
              {!x.playing && x.note === 'has sound' && <span className="hint">heard {ago(x.at)}</span>}
            </span>
            <span className={'pill ' + cls}>{word}</span>
          </div>
        )
      })}
    </>
  )
}
