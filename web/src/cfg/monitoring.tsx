// Monitoring: the alerts (where they go, with a test message, and what raises one) and listening.
// What is watched needs no setting up: a mux run here is watched by itself, one run elsewhere has
// the address it is watched at on its own page.
import { useState } from 'react'
import { useEd, type J, type Path } from '../cfgkit'
import { Detail } from '../layout'
import { useListen } from '../listen'
import { OptionCards } from './station'
import type { Data } from '../pages'
import { problemsOf } from '../problems'
import { Card, NumF, OptToggle, Row, SecretF, TextF } from './ui'

type Go = (page: string) => void

function TestButton({ only }: { only: 'telegram' | 'slack' | 'discord' }) {
  const { cfg } = useEd()
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null)
  const [busy, setBusy] = useState(false)
  const a = cfg.alerts ?? {}
  const body: J = { silence_s: 0, disconnect_s: 0 }
  if (only === 'telegram') Object.assign(body, { telegram_token: a.telegram_token, telegram_chat: a.telegram_chat })
  if (only === 'slack') body.slack_webhook = a.slack_webhook
  if (only === 'discord') body.discord_webhook = a.discord_webhook
  const ready = only === 'telegram' ? !!(a.telegram_token && a.telegram_chat) : !!a[`${only}_webhook`]
  const send = async () => {
    setBusy(true)
    try {
      const r = await fetch('./api/alerts/test', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) })
      const res = (await r.json()) as { channel: string; ok: boolean; error: string | null }[]
      const mine = res.find((x) => x.channel === only)
      setMsg(mine ? { ok: mine.ok, text: mine.ok ? 'sent' : `failed (${mine.error})` } : { ok: false, text: 'not set' })
    } catch (e) {
      setMsg({ ok: false, text: String(e) })
    }
    setBusy(false)
  }
  return (
    <span className="set-inline">
      {msg && <span className={'pill ' + (msg.ok ? 'ok' : 'bad')}>{msg.text}</span>}
      <button className="btn" disabled={!ready || busy} onClick={send}>
        {busy ? 'Sending…' : 'Send test'}
      </button>
    </span>
  )
}

/** A rule as a sentence with a tick: off writes 0 (or leaves the key out), on writes `on`. */
function Rule({ p, on, off, children }: { p: Path; on: J; off: J; children: React.ReactNode }) {
  const { cfg, set } = useEd()
  const v = p.reduce((o: J, k) => o?.[k], cfg)
  const active = !(v === undefined || v === null || v === 0 || v === false)
  return (
    <div className="set-row freq-row rule-row">
      <label className="tick">
        <input type="checkbox" checked={active} onChange={(e) => set(p, e.target.checked ? on : off)} />
        <span className={'sentence' + (active ? '' : ' muted')}>{children}</span>
      </label>
    </div>
  )
}

function Alerts() {
  const { cfg } = useEd()
  return (
    <Card title="Alerts" note="One message when a problem starts and one when it ends." right={<OptToggle p={['alerts']} make={() => ({ silence_s: 60, silence_db: -50, disconnect_s: 30 })} />}>
      {cfg.alerts ? (
        <>
          <Row label="Telegram" hint="the token of your bot and the chat it writes to">
            <span className="set-inline">
              <SecretF p={['alerts', 'telegram_token']} opt ph="bot token" />
              <TextF p={['alerts', 'telegram_chat']} opt mono ph="chat id" />
              <TestButton only="telegram" />
            </span>
          </Row>
          <Row label="Slack" hint="an incoming webhook address">
            <span className="set-inline">
              <SecretF p={['alerts', 'slack_webhook']} opt ph="https://hooks.slack.com/…" />
              <TestButton only="slack" />
            </span>
          </Row>
          <Row label="Discord" hint="a webhook address of the channel">
            <span className="set-inline">
              <SecretF p={['alerts', 'discord_webhook']} opt ph="https://discord.com/api/webhooks/…" />
              <TestButton only="discord" />
            </span>
          </Row>
          <Rule p={['alerts', 'disconnect_s']} on={30} off={0}>
            A mux is off air for <NumF p={['alerts', 'disconnect_s']} min={0} /> s
          </Rule>
          <Rule p={['alerts', 'silence_s']} on={60} off={0}>
            A station is silent for <NumF p={['alerts', 'silence_s']} min={0} /> s
          </Rule>
          <Rule p={['alerts', 'on_diff']} on={true} off={undefined}>
            A mux on air differs from the config for a minute
          </Rule>
          <Rule p={['alerts', 'stale_text_min']} on={60} off={undefined}>
            The radio text of a station has not changed for <NumF p={['alerts', 'stale_text_min']} min={1} ph="60" /> min
          </Rule>
          <Detail>
            <Row label="Silence is below" hint="the level under which a station counts as silent">
              <NumF p={['alerts', 'silence_db']} unit="dBFS" step={1} />
            </Row>
          </Detail>
        </>
      ) : (
        <Row label="No alerts are sent." hint="Switch them on to hear about a mux off air or a silent station in Telegram, Slack or Discord." />
      )}
    </Card>
  )
}

/** The receiver beside DABforge: started by it, or one that runs by itself. */
function Listening() {
  const { cfg, set } = useEd()
  const st = useListen()
  const p = cfg.preview
  const own = !p?.url
  return (
    <Card
      title="Listening"
      note="MagicDAB, a DAB receiver in the browser, beside DABforge: it receives the muxes run and watched here, so you hear and see them as a radio does, under /listen/ with the login of DABforge."
      right={<OptToggle p={['preview']} make={() => ({ magicdab: '/usr/local/bin/magicdab', listen: '127.0.0.1:9091', data_dir: '/data/magicdab' })} />}
    >
      {p ? (
        <>
          <Row label={st?.up ? 'The receiver answers' : 'The receiver does not answer'} hint={st?.set ? undefined : 'it starts when the change is saved and applied'}>
            <span className="set-inline">
              <span className={'pill ' + (st?.up ? 'ok' : 'off')}>{st?.up ? 'up' : 'not yet'}</span>
              <a className="btn" href="./listen/" target="_blank" rel="noreferrer">
                Open
              </a>
            </span>
          </Row>
          <div className="set-row wide">
            <OptionCards
              value={own ? 'own' : 'other'}
              options={[
                ['own', 'Started by DABforge', 'the MagicDAB program on this machine, started and kept running by DABforge'],
                ['other', 'Runs by itself', 'a MagicDAB in its own container or on another machine, updated on its own'],
              ]}
              onChange={(v) => set(['preview'], v === 'own' ? { magicdab: '/usr/local/bin/magicdab', listen: '127.0.0.1:9091', data_dir: '/data/magicdab' } : { ...p, url: p.url ?? 'http://magicdab:3222' })}
            />
          </div>
          {!own && (
            <>
              <Row label="Its address" hint="as DABforge reaches it">
                <TextF p={['preview', 'url']} mono ph="http://magicdab:3222" />
              </Row>
              <Row label="Shared secret" hint="the same 32 characters or more as its MAGICDAB_PROXY_TOKEN">
                <SecretF p={['preview', 'token']} opt />
              </Row>
              <Row label="DABforge as it sees it" hint="the host name its EDI connections go to">
                <TextF p={['preview', 'edi_host']} opt mono ph="127.0.0.1" />
              </Row>
            </>
          )}
          {own && (
            <Detail>
              <Row label="MagicDAB program">
                <TextF p={['preview', 'magicdab']} mono />
              </Row>
              <Row label="It listens on" hint="only DABforge connects to it">
                <TextF p={['preview', 'listen']} mono />
              </Row>
              <Row label="Its data folder">
                <TextF p={['preview', 'data_dir']} mono />
              </Row>
            </Detail>
          )}
        </>
      ) : (
        <Row label="Not set up." hint="Switch it on to hear the muxes in the browser." />
      )}
    </Card>
  )
}

/** What is wrong on air now: what the number in the menu counts. */
function Now({ d, go }: { d: Data; go: Go }) {
  const { cfg } = useEd()
  const wrong = problemsOf(d, cfg)
  return (
    <Card
      title={wrong.length ? `${wrong.length} problem${wrong.length === 1 ? '' : 's'} on air now` : 'On air now'}
      note={wrong.length ? 'The number next to Monitoring in the menu counts these. Each one is gone from here when it is over.' : undefined}
    >
      {wrong.map((p, i) => (
        <Row key={i} label={p.station ? `${p.station} on ${p.mux}` : p.mux} hint={p.what} onClick={() => go(p.page)}>
          <span className={'pill ' + (p.station || p.what.startsWith('on air differs') ? 'warn' : 'bad')}>{p.what.startsWith('off air') ? 'off air' : p.what.startsWith('on air differs') ? 'differs' : p.what}</span>
        </Row>
      ))}
      {!wrong.length && <Row label={d.monitors.length ? `No problem: ${d.monitors.length} mux${d.monitors.length === 1 ? ' is' : 'es are'} watched, all on air with sound on every station.` : 'Nothing is on air yet.'} hint={d.monitors.length ? undefined : 'A mux that runs here is watched by itself.'} />}
    </Card>
  )
}

export function MonitoringPage({ d, go }: { d: Data; go: Go }) {
  return (
    <>
      <div className="set-head">
        <div>
          <h2>Monitoring</h2>
          <div className="hint">what is wrong on air now, who hears about it, and the receiver beside DABforge. Every mux is watched by itself.</div>
        </div>
      </div>
      <Now d={d} go={go} />
      <Alerts />
      <Listening />
    </>
  )
}
