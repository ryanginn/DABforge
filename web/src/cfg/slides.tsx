// Slides of a station: the look of the song slide, chosen from a gallery drawn by the server with
// the station's own logo and the song on air, with colours, fonts and the place of the logo; and
// the notices, one card each with its fields, icon, hours and days.
import { ArrowDown, ArrowUp, Copy, Pencil, Plus, Trash2, X } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { getAt, useEd, type J, type Path } from '../cfgkit'
import { Detail } from '../layout'
import { showImage } from '../Lightbox'
import { COVERS } from './model'
import { Upload } from './station'
import { SwiftLinkRows, SwiftLinkSlidesToggle } from './swiftlink'
import { ColorF, NumF, Row, Seg, SegF, TextF, Toggle, VarsRow } from './ui'

interface Choices {
  notice_looks: { id: string; name: string; about: string }[]
  /** page: a look made of a web page, edited in the browser */
  looks: { id: string; name: string; about: string; page?: boolean }[]
  fonts: { id: string; name: string }[]
  icons: string[]
}

let choices: Promise<Choices> | null = null

/** The looks, font pairs and icons the server draws. */
function useChoices(): Choices | null {
  const [c, setC] = useState<Choices | null>(null)
  useEffect(() => {
    choices ??= fetch('./api/slide/choices').then((r) => r.json())
    choices.then(setC).catch(() => (choices = null))
  }, [])
  return c
}

const lookOf = (sls: J) => sls?.style ?? 'split'

const drawn = new Map<string, string>()

/** A slide drawn by the server from settings that may not be saved yet. */
export function SlideImg({ body, className, zoom }: { body: J; className?: string; zoom?: string }) {
  const key = JSON.stringify(body)
  const [url, setUrl] = useState<string | null>(drawn.get(key) ?? null)
  const latest = useRef(key)
  useEffect(() => {
    latest.current = key
    const had = drawn.get(key)
    if (had) return setUrl(had)
    const t = setTimeout(async () => {
      try {
        const r = await fetch('./api/slide/look', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: key })
        if (!r.ok) return
        const u = URL.createObjectURL(await r.blob())
        if (drawn.size > 150) drawn.clear()
        drawn.set(key, u)
        if (latest.current === key) setUrl(u)
      } catch {
        /* the last picture stays */
      }
    }, 300)
    return () => clearTimeout(t)
  }, [key])
  const img = url ? <img src={url} alt="" /> : <span className="slide-wait" />
  if (!zoom || !url) return <span className={'slide-img ' + (className ?? '')}>{img}</span>
  return (
    <button type="button" className={'slide-img thumb-btn ' + (className ?? '')} title="Show large" onClick={() => showImage(url, zoom)}>
      {img}
    </button>
  )
}

/** The settings without what only the editor keeps. */
const clean = (sls: J): J => {
  const { legacy: _legacy, template: _template, notice_template: _nt, ...rest } = sls ?? {}
  return rest
}

/* ---------- the gallery of looks ---------- */

function LookGallery({ p, station, name, onClose }: { p: Path; station: string; name: string; onClose: () => void }) {
  const { cfg, apply } = useEd()
  const c = useChoices()
  const sls = getAt(cfg, p) ?? {}
  const cur = lookOf(sls)
  useEffect(() => {
    const f = (e: KeyboardEvent) => e.key === 'Escape' && onClose()
    window.addEventListener('keydown', f)
    return () => window.removeEventListener('keydown', f)
  }, [onClose])
  const colours: string = sls.colours ?? 'cover'
  return (
    <div className="modal-back" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal look-modal" role="dialog" aria-label="Look of the slides">
        <div className="modal-head">
          <div>
            <h3>Look of the song slide</h3>
            <div className="hint">Drawn with this station's logo and the song on air now. Pick one, then set its colours, fonts and logo.</div>
          </div>
          <button type="button" className="icon" aria-label="Close" onClick={onClose}>
            <X size={18} />
          </button>
        </div>
        <div className="look-body">
          <div className="look-grid">
            {(c?.looks ?? []).map((l) => (
              <button
                key={l.id}
                type="button"
                className={'look-tile' + (l.id === cur && !sls.template ? ' on' : '')}
                aria-pressed={l.id === cur}
                onClick={() =>
                  apply((x) => {
                    const s = getAt(x, p)
                    s.style = l.id
                    delete s.template
                  })
                }
              >
                <SlideImg body={{ station, name, sls: { ...clean(sls), style: l.id } }} />
                <b>{l.name}</b>
                <span>{l.about}</span>
              </button>
            ))}
            {!c && <div className="hint">Loading the looks…</div>}
          </div>
          <div className="look-side">
            <div className="look-opt">
              <b>Colours</b>
              <Seg
                value={colours}
                options={[
                  ['cover', 'From the cover'],
                  ['logo', 'From the logo'],
                  ['own', 'Own'],
                ]}
                onChange={(v) => apply((x) => void (v === 'cover' ? delete getAt(x, p).colours : (getAt(x, p).colours = v)))}
              />
              {colours === 'own' && (
                <div className="look-line">
                  <span>Station colour</span>
                  <ColorF p={[...p, 'accent']} ph="none" />
                </div>
              )}
              <div className="look-line">
                <span>Title colour</span>
                <ColorF p={[...p, 'accent2']} ph="from the look" />
              </div>
            </div>
            <div className="look-opt">
              <b>Fonts</b>
              <div className="font-pairs">
                {[{ id: '', name: 'Of the look' }, ...(c?.fonts ?? [])].map((f) => (
                  <button
                    key={f.id}
                    type="button"
                    className={'chip' + ((sls.fonts ?? '') === f.id ? ' on' : '')}
                    onClick={() => apply((x) => void (f.id === '' ? delete getAt(x, p).fonts : (getAt(x, p).fonts = f.id)))}
                  >
                    {f.name}
                  </button>
                ))}
              </div>
            </div>
            <div className="look-opt">
              <b>Logo</b>
              <Seg
                value={sls.logo_at ?? ''}
                options={[
                  ['', 'Where the look has it'],
                  ['top', 'Top'],
                  ['bottom', 'Bottom'],
                  ['off', 'None'],
                ]}
                onChange={(v) => apply((x) => void (v === '' ? delete getAt(x, p).logo_at : (getAt(x, p).logo_at = v)))}
              />
            </div>
            <div className="look-opt">
              <b>Own design</b>
              {c?.looks.find((l) => l.id === cur)?.page ? (
                <>
                  <div className="hint">This look is a web page: change its HTML and CSS in the browser, with this station's slide drawn beside it.</div>
                  <a className="btn" href={`#slides/looks/${cur}/${encodeURIComponent(station)}`} onClick={onClose}>
                    Edit this look
                  </a>
                </>
              ) : (
                <>
                  <div className="hint">A look of your own, made of a web page: started from an example, written in the browser, with this station's slide drawn beside it.</div>
                  <a className="btn" href={`#slides/looks/new/${encodeURIComponent(station)}`} onClick={onClose}>
                    Make a look of your own
                  </a>
                </>
              )}
              <a className="hint-link" href="#slides" onClick={onClose}>
                or draw it layer by layer
              </a>
            </div>
            <button type="button" className="btn primary look-done" onClick={onClose}>
              Done
            </button>
          </div>
        </div>
      </div>
    </div>
  )
}

/** The slide settings of a station, or of a station in one mux. */
export function SlideRows({ p, station, name }: { p: Path; station: string; name: string }) {
  const { cfg, set } = useEd()
  const c = useChoices()
  const sls = getAt(cfg, p) ?? {}
  const [open, setOpen] = useState(false)
  const look = c?.looks.find((l) => l.id === lookOf(sls))
  if (sls.swiftlink != null)
    return (
      <>
        <SwiftLinkSlidesToggle p={p} />
        <SwiftLinkRows p={p} module="dab_sls" />
      </>
    )
  return (
    <>
      <SwiftLinkSlidesToggle p={p} />
      <div className="set-row wide">
        <div className="look-now">
          <SlideImg body={{ station, name, sls: clean(sls) }} className="look-now-img" zoom={`${name}: ${sls.template ? 'own design' : (look?.name ?? lookOf(sls))}`} />
          <div className="look-now-text">
            <div className="set-name">{sls.template ? 'Own design' : (look?.name ?? lookOf(sls))}</div>
            <div className="hint">{sls.template ? 'drawn layer by layer in the designer' : (look?.about ?? '')}</div>
            <div className="set-inline start">
              <button type="button" className="btn primary" onClick={() => setOpen(true)}>
                Choose a look
              </button>
            </div>
          </div>
        </div>
      </div>
      <Row label="Album covers from">
        <SegF p={[...p, 'covers']} options={COVERS} def="itunes" opt />
      </Row>
      <Row label="Logo on the slides" hint={sls.logo ? 'a square picture of its own for the slides' : "square, PNG or JPEG; the station's logo (Identity) when none is uploaded here"}>
        <span className="set-inline">
          <Upload station={station} slot="slide-logo" label={sls.logo ? 'Replace' : 'Upload'} onDone={(path) => (drawn.clear(), set([...p, 'logo'], path))} />
          {sls.logo && (
            <button type="button" className="icon bad" title="Remove the logo of the slides" onClick={() => set([...p, 'logo'], undefined)}>
              <Trash2 size={15} />
            </button>
          )}
        </span>
      </Row>
      <Row label="Wide logo" hint={sls.logo_wide ? 'used where a look has room for a wide one' : 'PNG with a transparent background, e.g. the symbol with the name beside it'}>
        <span className="set-inline">
          <Upload station={station} slot="slide-logo-wide" label={sls.logo_wide ? 'Replace' : 'Upload'} onDone={(path) => (drawn.clear(), set([...p, 'logo_wide'], path))} />
          {sls.logo_wide && (
            <button type="button" className="icon bad" title="Remove the wide logo" onClick={() => set([...p, 'logo_wide'], undefined)}>
              <Trash2 size={15} />
            </button>
          )}
        </span>
      </Row>
      <Detail>
        <Row label="Logo files" hint="where the pictures are on this server">
          <span className="set-inline">
            <TextF p={[...p, 'logo']} opt ph="/data/logo.png" />
            <TextF p={[...p, 'logo_wide']} opt ph="/data/logo-wide.png" />
          </span>
        </Row>
        <Row label="Words on the slides" hint="now playing, next, earlier: in the language of your listeners">
          <span className="set-inline">
            <TextF p={[...p, 'now_label']} opt ph="NOW PLAYING" />
            <TextF p={[...p, 'next_label']} opt ph="NEXT" />
            <TextF p={[...p, 'recent_label']} opt ph="EARLIER" />
          </span>
        </Row>
        <Row label="Station tag" hint="a word next to the wide logo, in the first look">
          <TextF p={[...p, 'station_tag']} opt />
        </Row>
        <Row label="Fonts from files" hint="a .ttf for the name and one for the title, instead of a pair">
          <span className="set-inline">
            <TextF p={[...p, 'font_artist']} opt ph="/data/name.ttf" />
            <TextF p={[...p, 'font_song']} opt ph="/data/title.ttf" />
          </span>
        </Row>
        <Row label="Largest slide" hint="at most; a slide follows the PAD (4 kbps: JPEG 75 and 12 kB, 8 kbps: 85 and 17 kB, 16 kbps: 90 and 30 kB)">
          <NumF p={[...p, 'max_bytes']} unit="bytes" ph="from the PAD" min={4000} max={50000} />
        </Row>
      </Detail>
      {open && <LookGallery p={p} station={station} name={name} onClose={() => setOpen(false)} />}
    </>
  )
}

/* ---------- notices ---------- */

const ICON_NAMES: Record<string, string> = { sms: 'SMS', phone: 'Phone', facebook: 'Facebook', instagram: 'Instagram', web: 'Web', mail: 'Mail' }
const DAYS: [number, string][] = [
  [1, 'Mon'],
  [2, 'Tue'],
  [3, 'Wed'],
  [4, 'Thu'],
  [5, 'Fri'],
  [6, 'Sat'],
  [7, 'Sun'],
]
const FIELDS: [string, string, string, number][] = [
  ['label', 'Label', 'small capitals at the top', 28],
  ['headline', 'Headline', 'How do you hear us?', 30],
  ['line', 'Line', 'Text the studio', 40],
  ['big', 'Big line', '123 456 789', 24],
  ['footer', 'Footer', 'DAB+ channel 11C', 44],
]

const LINE_ICONS: Record<string, string> = { sms: 'sms', tel: 'phone', phone: 'phone', fb: 'facebook', facebook: 'facebook', ig: 'instagram', instagram: 'instagram', www: 'web', web: 'web', mail: 'mail', email: 'mail' }

/** A line ":sms: text" as a row: the icon by its short name, then the text. */
const rowOfLine = (line: string): J | null => {
  const m = /^\s*:(\w+):(.*)$/.exec(line)
  if (!m || !LINE_ICONS[m[1]]) return null
  return { icon: LINE_ICONS[m[1]], text: m[2].trim() }
}

/** A notice written as lines: five lines in fixed places, or a headline and rows
 *  (a line before the rows is the line under the headline, one after them the footer). */
const fromLines = (lines: string[]): J => {
  const n: J = {}
  if (lines.some((l) => rowOfLine(l))) {
    const rows: J[] = []
    for (const l of lines.filter((x) => x.trim() !== '')) {
      const r = rowOfLine(l)
      const plain = l.trim().replace(/^\*+/, '').trim()
      if (r) rows.push(r)
      else if (!n.headline) n.headline = plain
      else if (!rows.length && !n.line) n.line = plain
      else n.footer = plain
    }
    if (rows.length) n.row = rows
    return n
  }
  ;['label', 'headline', 'line', 'big', 'footer'].forEach((k, i) => {
    if ((lines[i] ?? '').trim() !== '') n[k] = lines[i].trim()
  })
  return n
}

/** The notices of `notice_lines`: lines, with ";;" in a line where one notice ends and the next starts. */
const noticesOfLines = (lines: string[] | undefined): J[] => {
  const all: string[][] = [[]]
  for (const l of lines ?? []) {
    const parts = l.split(';;')
    all[all.length - 1].push(parts[0])
    for (const p of parts.slice(1)) all.push([p])
  }
  return all.filter((x) => x.some((l) => l.trim() !== '')).map(fromLines)
}

const EXAMPLE: J = { label: 'Stay in touch', headline: 'How do you hear us?', line: 'Text the studio', big: '123 456 789', icon: 'sms', footer: 'DAB+ digital radio' }

const noticeName = (n: J) => n.headline || n.big || n.label || n.line || n.row?.[0]?.text || n.footer || (n.image ? 'Picture' : 'Empty notice')

const when = (n: J) => {
  const parts: string[] = []
  if (n.off) parts.push('not shown')
  if (n.hours) parts.push(`${String(n.hours[0]).padStart(2, '0')}:00 to ${String(n.hours[1]).padStart(2, '0')}:00`)
  if ((n.days ?? []).length) parts.push(DAYS.filter(([d]) => n.days.includes(d)).map(([, l]) => l).join(' '))
  return parts.join(', ') || 'always'
}

export function NoticeRows({ p, station, name }: { p: Path; station: string; name: string }) {
  const { cfg, apply } = useEd()
  const c = useChoices()
  const sls = getAt(cfg, p) ?? {}
  // notices written as lines (`notice_lines`) show as notices and become them at the first change
  const list: J[] = sls.notice ?? noticesOfLines(sls.notice_lines)
  const [sel, setSel] = useState<number | null>(null)
  const change = (f: (list: J[]) => J[] | void) =>
    apply((x) => {
      const s = getAt(x, p)
      const now: J[] = structuredClone(s.notice ?? noticesOfLines(s.notice_lines))
      const next = f(now) ?? now
      delete s.notice_lines
      if (next.length) s.notice = next
      else delete s.notice
    }, 'notice')
  const setField = (i: number, k: string, v: J) =>
    change((l) => {
      if (v === '' || v == null || (Array.isArray(v) && !v.length) || v === false) delete l[i][k]
      else l[i][k] = v
    })
  const preview = (n: J) => ({ station, name, sls: clean(sls), notice: n })
  return (
    <>
      <div className="set-row wide">
        <div className="sentence">
          A notice shows every <NumF p={[...p, 'notice_every_s']} ph="180" min={10} /> s for <NumF p={[...p, 'notice_hold_s']} ph="20" min={3} /> s in place of the song slide. With several, they take turns.
        </div>
      </div>
      <div className="set-row wide">
        <div className="set-label">
          <div className="set-name">Look of the notices</div>
          <div className="hint">drawn with the first notice, or an example</div>
        </div>
        <div className="notice-looks">
          {(c?.notice_looks ?? []).map((l) => (
            <button
              key={l.id}
              type="button"
              className={'look-tile' + ((sls.notice_look ?? 'bar') === l.id ? ' on' : '')}
              title={l.about}
              onClick={() => apply((x) => void (l.id === 'bar' ? delete getAt(x, p).notice_look : (getAt(x, p).notice_look = l.id)))}
            >
              <SlideImg body={{ station, name, sls: { ...clean(sls), notice_look: l.id }, notice: { ...(list[0] ?? EXAMPLE), look: undefined } }} />
              <b>{l.name}</b>
            </button>
          ))}
        </div>
        <div className="notice-colour">
          <span>Colour of the notices</span>
          <ColorF p={[...p, 'notice_colour']} ph="auto" />
          <span className="hint">empty: the station's own colour when it has one, else orange</span>
        </div>
      </div>
      {list.map((n, i) => (
        <div key={i} className={'set-row wide notice-item' + (sel === i ? ' open' : '')}>
          <div className="notice-head">
            <SlideImg body={preview(n)} className="notice-thumb" zoom={noticeName(n)} />
            <div className="set-label">
              <div className={'set-name' + (n.off ? ' muted' : '')}>{noticeName(n)}</div>
              <div className="hint">{when(n)}</div>
            </div>
            <span className="set-inline">
              <button type="button" className="icon" title="Earlier" disabled={i === 0} onClick={() => (change((l) => void ([l[i - 1], l[i]] = [l[i], l[i - 1]])), setSel(null))}>
                <ArrowUp size={15} />
              </button>
              <button type="button" className="icon" title="Later" disabled={i === list.length - 1} onClick={() => (change((l) => void ([l[i + 1], l[i]] = [l[i], l[i + 1]])), setSel(null))}>
                <ArrowDown size={15} />
              </button>
              <button type="button" className="icon" title="Make a copy" onClick={() => change((l) => void l.splice(i + 1, 0, structuredClone(l[i])))}>
                <Copy size={15} />
              </button>
              <button type="button" className="icon bad" title="Remove" onClick={() => (change((l) => void l.splice(i, 1)), setSel(null))}>
                <Trash2 size={15} />
              </button>
              <Toggle on={!n.off} label="Shown" onChange={(b) => setField(i, 'off', !b)} />
              <button type="button" className="btn" onClick={() => setSel(sel === i ? null : i)}>
                <Pencil size={14} /> {sel === i ? 'Close' : 'Edit'}
              </button>
            </span>
          </div>
          {sel === i && (
            <div className="notice-edit">
              <div className="notice-fields">
                <label>
                  <span>Picture</span>
                  <div className="set-inline start">
                    {n.image && <span className="hint mono">{String(n.image).split('/').pop()}</span>}
                    <Upload station={station} slot={`notice-${i + 1}`} label={n.image ? 'Replace' : 'Upload'} onDone={(path) => setField(i, 'image', path)} />
                    {n.image && (
                      <button type="button" className="icon bad" title="Remove the picture" onClick={() => setField(i, 'image', '')}>
                        <Trash2 size={14} />
                      </button>
                    )}
                    <span className="hint">{n.image ? 'sent as it is, in place of the words below' : '320x240, PNG or JPEG: a slide of its own in place of the words'}</span>
                  </div>
                </label>
                <label>
                  <span>Shows for</span>
                  <div className="set-inline start">
                    <input type="number" className="num" min={1} placeholder={String(sls.notice_hold_s ?? 20)} value={n.hold_s ?? ''} onChange={(e) => setField(i, 'hold_s', e.target.value === '' ? '' : Math.max(1, Number(e.target.value)))} />
                    <span className="unit">s</span>
                    <span className="hint">empty: as long as the other notices</span>
                  </div>
                </label>
                <label>
                  <span>Icon</span>
                  <div className="font-pairs">
                    {['', ...(c?.icons ?? [])].map((k) => (
                      <button key={k} type="button" className={'chip' + ((n.icon ?? '') === k ? ' on' : '')} onClick={() => setField(i, 'icon', k)}>
                        {k === '' ? 'None' : (ICON_NAMES[k] ?? k)}
                      </button>
                    ))}
                  </div>
                </label>
                {FIELDS.map(([k, label, ph, max]) => (
                  <label key={k}>
                    <span>{label}</span>
                    <input type="text" value={n[k] ?? ''} maxLength={max} placeholder={ph} onChange={(e) => setField(i, k, e.target.value)} />
                  </label>
                ))}
                <label className="top">
                  <span>More rows</span>
                  <div className="notice-rows">
                    {((n.row ?? []) as J[]).map((r, k) => (
                      <div key={k} className="notice-row">
                        <select value={r.icon ?? ''} onChange={(e) => setField(i, 'row', (n.row as J[]).map((x, q) => (q === k ? { ...x, icon: e.target.value || undefined } : x)))}>
                          <option value="">no icon</option>
                          {(c?.icons ?? []).map((ic) => (
                            <option key={ic} value={ic}>
                              {ICON_NAMES[ic] ?? ic}
                            </option>
                          ))}
                        </select>
                        <input type="text" value={r.text ?? ''} maxLength={40} placeholder="Text" onChange={(e) => setField(i, 'row', (n.row as J[]).map((x, q) => (q === k ? { ...x, text: e.target.value } : x)))} />
                        <input type="text" value={r.note ?? ''} maxLength={44} placeholder="Small note under it" onChange={(e) => setField(i, 'row', (n.row as J[]).map((x, q) => (q === k ? { ...x, note: e.target.value || undefined } : x)))} />
                        <button type="button" className="icon bad" title="Remove the row" onClick={() => setField(i, 'row', (n.row as J[]).filter((_, q) => q !== k))}>
                          <Trash2 size={14} />
                        </button>
                      </div>
                    ))}
                    {((n.row ?? []) as J[]).length < 4 && (
                      <button type="button" className="btn" onClick={() => setField(i, 'row', [...((n.row ?? []) as J[]), { text: '' }])}>
                        <Plus size={14} /> Add a row
                      </button>
                    )}
                  </div>
                </label>
                <label>
                  <span>Hours</span>
                  <div className="set-inline start">
                    <Seg
                      value={n.hours ? 'some' : 'all'}
                      options={[
                        ['all', 'All day'],
                        ['some', 'Only between'],
                      ]}
                      onChange={(v) => setField(i, 'hours', v === 'some' ? [6, 22] : null)}
                    />
                    {n.hours && (
                      <span className="hours">
                        <input type="number" className="num" min={0} max={23} value={n.hours[0]} onChange={(e) => setField(i, 'hours', [Math.min(23, Math.max(0, Number(e.target.value))), n.hours[1]])} />
                        <span className="unit">and</span>
                        <input type="number" className="num" min={0} max={24} value={n.hours[1]} onChange={(e) => setField(i, 'hours', [n.hours[0], Math.min(24, Math.max(0, Number(e.target.value)))])} />
                        <span className="unit">o'clock</span>
                      </span>
                    )}
                  </div>
                </label>
                <label>
                  <span>Days</span>
                  <div className="font-pairs">
                    {DAYS.map(([d, l]) => {
                      const days: number[] = n.days ?? []
                      const on = !days.length || days.includes(d)
                      return (
                        <button
                          key={d}
                          type="button"
                          className={'chip' + (on ? ' on' : '')}
                          aria-pressed={on}
                          onClick={() => {
                            const all = days.length ? days : DAYS.map(([x]) => x)
                            const next = on ? all.filter((x) => x !== d) : [...all, d].sort()
                            setField(i, 'days', next.length === 7 || !next.length ? [] : next)
                          }}
                        >
                          {l}
                        </button>
                      )
                    })}
                  </div>
                </label>
              </div>
              <div className="notice-preview">
                <SlideImg body={preview(n)} zoom={noticeName(n)} />
                <div className="hint">Drawn by the server, as it goes on air.</div>
              </div>
            </div>
          )}
        </div>
      ))}
      <div className="set-row wide">
        <div className="set-inline start">
          <button
            type="button"
            className="btn"
            onClick={() => {
              change((l) => void l.push({ headline: 'New notice' }))
              setSel(list.length)
            }}
          >
            <Plus size={15} /> Add a notice
          </button>
          {!list.length && <span className="hint">None yet: a notice is a slide with your own words, e.g. how to reach the studio.</span>}
        </div>
      </div>
      <VarsRow into="a notice" />
      <div className="set-row wide notice-item">
        <div className="notice-head">
          {(sls.silence_title || sls.silence_text) && <SlideImg body={preview({ headline: sls.silence_title, line: sls.silence_text })} className="notice-thumb" zoom="While the station is silent" />}
          <div className="set-label">
            <div className="set-name">While the station is silent</div>
            <div className="hint">A slide of its own in place of the song and the notices, until the sound is back. Both fields empty: silence changes nothing in the slides.</div>
          </div>
        </div>
        <div className="sentence">
          After <NumF p={[...p, 'silence_after_s']} ph="60" min={1} /> s of silence show <TextF p={[...p, 'silence_title']} ph="A break in the programme" max={40} opt /> with <TextF p={[...p, 'silence_text']} ph="We are back soon" max={80} opt /> under it.
        </div>
      </div>
    </>
  )
}
