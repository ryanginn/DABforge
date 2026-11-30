//! The status page of the bridge: one page and its numbers as JSON, served by a few lines of
//! HTTP of its own, so that the bridge stays a small program.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::SharedStats;

const PAGE: &str = r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>DABforge bridge</title>
<style>
  :root { color-scheme: dark; }
  body { margin: 0; padding: 28px 20px; background: #1a1e27; color: #e8ebf2; font: 15px/1.5 system-ui, sans-serif; }
  main { max-width: 760px; margin: 0 auto; }
  h1 { margin: 0 0 4px; font-size: 22px; }
  .sub { color: #9aa3b5; margin-bottom: 22px; }
  .cards { display: grid; grid-template-columns: repeat(auto-fit, minmax(230px, 1fr)); gap: 14px; }
  .card { background: #232935; border: 1px solid #323a4a; border-radius: 14px; padding: 16px 18px; }
  .card h2 { margin: 0 0 10px; font-size: 13px; font-weight: 600; letter-spacing: .04em; text-transform: uppercase; color: #9aa3b5; }
  .big { font-size: 26px; font-weight: 650; }
  .row { display: flex; justify-content: space-between; gap: 12px; padding: 3px 0; color: #c5cbd8; }
  .row b { min-width: 0; color: #e8ebf2; font-weight: 600; font-variant-numeric: tabular-nums; text-align: right; overflow-wrap: anywhere; }
  .state { margin-bottom: 8px; }
  .pill { display: inline-block; padding: 2px 10px; border-radius: 999px; font-size: 13px; font-weight: 600; }
  .ok { background: #173a2a; color: #4ade80; } .bad { background: #43202a; color: #f87171; } .warn { background: #44351a; color: #fbbf24; }
  .bar { height: 10px; margin: 10px 0 4px; border-radius: 6px; background: #161a22; overflow: hidden; }
  .bar i { display: block; height: 100%; border-radius: 6px; background: #ff8142; }
  .err { margin-top: 14px; color: #fbbf24; }
</style>
<main>
  <h1>DABforge bridge</h1>
  <div class="sub" id="sub">EDI in, ETI over ZeroMQ out</div>
  <div class="cards">
    <div class="card"><h2>In</h2><div id="in"></div></div>
    <div class="card"><h2>Buffer</h2><div id="buf"></div></div>
    <div class="card"><h2>Out</h2><div id="out"></div></div>
  </div>
  <div class="err" id="err"></div>
</main>
<script>
  const row = (k, v) => `<div class="row"><span>${k}</span><b>${v}</b></div>`
  const n = (x) => x.toLocaleString('en')
  const span = (s) => s < 90 ? `${s} s` : s < 5400 ? `${Math.round(s / 60)} min` : s < 172800 ? `${Math.round(s / 3600)} h` : `${Math.round(s / 86400)} days`
  async function tick() {
    try {
      const s = await (await fetch('status')).json()
      document.getElementById('sub').textContent = (s.mux ? `${s.mux}${s.eid != null ? ` (${s.eid.toString(16).toUpperCase()})` : ''}, ${s.services} services, ` : '') + `running for ${span(Math.max(0, s.now - s.started))}`
      document.getElementById('in').innerHTML =
        `<div class="state"><span class="pill ${s.receiving ? 'ok' : 'bad'}">${s.receiving ? 'receiving' : 'nothing comes'}</span></div>` +
        row('from', s.peer || s.input) + row('frames', n(s.frames_in)) +
        (s.fragments ? row('made good by FEC', n(s.repaired)) : '') +
        row('lost', n(s.missing)) + (s.late ? row('too late', n(s.late)) : '') +
        (s.refused ? row('from other senders, not taken', n(s.refused)) : '') +
        row('time stamps', s.tist ? 'yes' : 'no')
      const pct = Math.min(100, Math.round(100 * s.buffer_ms / Math.max(1, 2 * s.target_ms)))
      document.getElementById('buf').innerHTML =
        `<div class="big">${(s.buffer_ms / 1000).toFixed(2)} s</div><div class="bar"><i style="width:${pct}%"></i></div>` +
        row('kept at', `${(s.target_ms / 1000).toFixed(1)} s`) + row('ran empty', `${n(s.underruns)} times`)
      document.getElementById('out').innerHTML =
        `<div class="state"><span class="pill ${s.clients ? 'ok' : 'warn'}">${s.clients ? `${s.clients} modulator${s.clients === 1 ? '' : 's'} connected` : 'no modulator connected'}</span></div>` +
        row('ZeroMQ', s.output) + row('frames', n(s.frames_out))
      document.getElementById('err').textContent = s.error || ''
    } catch (e) {
      document.getElementById('err').textContent = 'The bridge does not answer.'
    }
  }
  tick(); setInterval(tick, 1000)
</script>
</html>
"#;

fn answer(mut s: TcpStream, stats: &SharedStats) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    let mut r = BufReader::new(s.try_clone()?);
    r.read_line(&mut line)?;
    // the rest of the request is of no interest
    let mut rest = String::new();
    while r.read_line(&mut rest)? > 2 {
        rest.clear();
    }
    let path = line.split_whitespace().nth(1).unwrap_or("/");
    let (code, kind, body) = match path.split('?').next().unwrap_or("/") {
        "/" | "/index.html" => ("200 OK", "text/html; charset=utf-8", PAGE.as_bytes().to_vec()),
        "/status" => ("200 OK", "application/json", serde_json_line(stats).into_bytes()),
        _ => ("404 Not Found", "text/plain", b"not here".to_vec()),
    };
    write!(s, "HTTP/1.1 {code}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
    s.write_all(&body)
}

fn serde_json_line(stats: &SharedStats) -> String {
    serde_json::to_string(&*stats.lock()).unwrap_or_default()
}

/// Serves the page at `addr` until `stop` is set.
pub fn serve(addr: &str, stats: SharedStats, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    std::thread::Builder::new().name("bridge-page".into()).spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((s, _)) => {
                    let _ = s.set_nonblocking(false);
                    let st = stats.clone();
                    let _ = std::thread::Builder::new().name("bridge-http".into()).spawn(move || {
                        let _ = answer(s, &st);
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    })?;
    Ok(())
}
