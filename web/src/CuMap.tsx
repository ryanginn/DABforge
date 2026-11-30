// Mux occupancy, the same look as MagicDAB's capacity map (MagicDAB web/src/views/InfoView.tsx, same owner, AGPL).
import type { LiveSubchannel } from './types'

/** Capacity units of a multiplex (DAB transmission mode I). */
export const CUS = 864

export const SUBCH_COLORS = ['#7c5cff', '#22b3a6', '#f5a524', '#ef5d8a', '#4a9df8', '#9bc53d', '#c06cdb', '#f08a4b']

const share = (cu: number) => `${((cu / CUS) * 100).toFixed(1)} %`

/** Colour of a sub-channel: by its place in the mux, so the map and the service list match. */
export function subchColor(subchannels: LiveSubchannel[]) {
  const order = [...subchannels].sort((a, b) => a.start - b.start).map((s) => s.id)
  return (id: number | null) => (id === null ? 'transparent' : SUBCH_COLORS[Math.max(0, order.indexOf(id)) % SUBCH_COLORS.length])
}

export function CuMap({
  subchannels,
  planned,
  sel,
  onPick,
}: {
  subchannels: LiveSubchannel[]
  planned: number | null
  sel: number | null
  onPick: (id: number) => void
}) {
  const color = subchColor(subchannels)
  const used = subchannels.reduce((n, s) => n + s.size, 0)
  const audio = subchannels.filter((s) => s.audio).reduce((n, s) => n + s.size, 0)
  return (
    <div className="card cu-map">
      <div className="cu-head">
        <span className="card-title">Capacity</span>
        <span className="hint">
          used <b>{used} CU</b> ({share(used)}), audio {audio}, data {used - audio}, free {CUS - used}
          {planned !== null && planned !== used ? `, config ${planned} CU` : ''}
        </span>
      </div>
      <div className={'cu-track' + (used > CUS ? ' over' : '')}>
        {subchannels.map((x) => (
          <button
            key={x.id}
            className={'cu-seg' + (x.audio ? '' : ' data') + (sel === x.id ? ' sel' : '')}
            style={{ left: `${(x.start / CUS) * 100}%`, width: `${(x.size / CUS) * 100}%`, background: color(x.id) }}
            title={`Sub-channel ${x.id}: ${x.services.join(', ')}, CU ${x.start}-${x.start + x.size - 1}, ${x.bitrate} kbps, ${x.protection}`}
            onClick={() => onPick(x.id)}
          >
            <span>{x.services.join(', ')}</span>
          </button>
        ))}
      </div>
      <div className="cu-scale">
        {[0, 216, 432, 648, CUS].map((v) => (
          <span key={v} style={{ left: `${(v / CUS) * 100}%` }}>
            {v}
          </span>
        ))}
      </div>
    </div>
  )
}
