//! Alerts: a multiplex without EDI, a silent service. One message when a problem starts, one when it ends.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use dabforge_config::Alerts;
use dabforge_monitor::unix_now;

use crate::server::App;

/// Sends a message to every channel set; for each, whether it went (the error by its kind only:
/// its text may hold a token).
pub fn send_to_all(cfg: &Alerts, text: &str) -> Vec<(&'static str, Result<(), String>)> {
    let text = format!("DABforge: {text}");
    let mut out = Vec::new();
    if let (Some(token), Some(chat)) = (&cfg.telegram_token, &cfg.telegram_chat) {
        let url = format!("https://api.telegram.org/bot{token}/sendMessage");
        let r = ureq::post(&url).send_form(&[("chat_id", chat.as_str()), ("text", text.as_str())]);
        out.push(("telegram", r.map(|_| ()).map_err(|e| e.kind().to_string())));
    }
    if let Some(url) = &cfg.slack_webhook {
        let r = ureq::post(url).send_json(serde_json::json!({ "text": text }));
        out.push(("slack", r.map(|_| ()).map_err(|e| e.kind().to_string())));
    }
    if let Some(url) = &cfg.discord_webhook {
        let r = ureq::post(url).send_json(serde_json::json!({ "content": text }));
        out.push(("discord", r.map(|_| ()).map_err(|e| e.kind().to_string())));
    }
    out
}

fn send(cfg: &Alerts, text: &str) {
    eprintln!("alert: {text}");
    for (channel, r) in send_to_all(cfg, text) {
        if let Err(e) = r {
            eprintln!("alert: {channel} failed ({e})");
        }
    }
}

struct Tracker {
    cfg: Alerts,
    active: HashMap<String, bool>,
}

impl Tracker {
    fn check(&mut self, key: String, problem: bool, start: impl FnOnce() -> String, end: impl FnOnce() -> String) {
        let was = self.active.insert(key, problem).unwrap_or(false);
        if problem && !was {
            send(&self.cfg, &start());
        } else if !problem && was {
            send(&self.cfg, &end());
        }
    }
}

/// Watches whatever runs, with the alert settings of the config that runs then. What it knows of
/// each problem stays through a change of the config: a problem that goes on is not told again.
pub fn spawn(app: Arc<App>) {
    let started = unix_now();
    std::thread::Builder::new()
        .name("alerts".into())
        .spawn(move || {
            let mut t: Option<Tracker> = None;
            let mut down_since: HashMap<String, u64> = HashMap::new();
            let mut differs_since: HashMap<String, u64> = HashMap::new();
            while !app.stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(5));
                let app = app.run();
                let Some(cfg) = app.config.alerts.clone() else {
                    t = None;
                    continue;
                };
                // a mux that is being changed differs from its config until receivers were told
                let changing = app.changing().is_some();
                let t = t.get_or_insert_with(|| Tracker { cfg: cfg.clone(), active: HashMap::new() });
                t.cfg = cfg.clone();
                let now = unix_now();
                for src in &app.sources {
                    let st = src.stats.lock().clone();
                    t.check(
                        format!("source/{}/noise", st.id),
                        st.noise_s >= 15,
                        || format!("source {}: noise instead of programme for {} s", st.id, st.noise_s),
                        || format!("source {}: programme again (no more noise)", st.id),
                    );
                    t.check(
                        format!("source/{}/down", st.id),
                        !st.connected && st.reconnects > 0,
                        || format!("source {}: stream down ({})", st.id, st.error.clone().unwrap_or_default()),
                        || format!("source {}: stream back", st.id),
                    );
                }
                for (m, mcfg) in app.monitors.iter().zip(&app.monitor_cfgs) {
                    let live = m.shared.live.read().clone();
                    let down = if live.connected {
                        down_since.remove(&m.id);
                        0
                    } else {
                        now.saturating_sub(*down_since.entry(m.id.clone()).or_insert(live.last_frame.unwrap_or(started)))
                    };
                    let err = live.last_error.clone().unwrap_or_default();
                    t.check(
                        format!("{}/edi", m.id),
                        cfg.disconnect_s > 0 && down >= u64::from(cfg.disconnect_s),
                        || format!("{}: no EDI for {down} s ({err})", m.id),
                        || format!("{}: EDI is back", m.id),
                    );
                    if !live.connected {
                        continue;
                    }
                    // on air for a minute with something else than the config says
                    if cfg.on_diff && !changing {
                        // a station off the list for silence has its own alert, it is no difference
                        let planned = mcfg.mux.as_ref().and_then(|id| app.planned(id));
                        let diff = planned.as_ref().map(|p| dabforge_monitor::diff(p, &live)).unwrap_or_default();
                        let since = if diff.is_empty() {
                            differs_since.remove(&m.id);
                            0
                        } else {
                            now.saturating_sub(*differs_since.entry(m.id.clone()).or_insert(now))
                        };
                        t.check(
                            format!("{}/diff", m.id),
                            since >= 60,
                            || format!("{}: on air differs from the config: {}", m.id, diff.join("; ")),
                            || format!("{}: on air matches the config again", m.id),
                        );
                    }
                    for s in live.services.iter().filter(|s| s.kind != "data") {
                        if let (Some(min), Some(at)) = (cfg.stale_text_min.filter(|m| *m > 0), s.dls_at) {
                            t.check(
                                format!("{}/{:X}/text", m.id, s.sid),
                                now.saturating_sub(at) >= u64::from(min) * 60,
                                || format!("{}: the radio text of {} has not changed for {min} min", m.id, s.label),
                                || format!("{}: the radio text of {} changes again", m.id, s.label),
                            );
                        }
                        let silent = cfg.silence_s > 0 && s.level_db.is_some() && s.silent_s >= cfg.silence_s;
                        t.check(format!("{}/{:X}/silence", m.id, s.sid), silent, || format!("{}: {} silent for {} s", m.id, s.label, s.silent_s), || format!("{}: {} has sound again", m.id, s.label));
                    }
                }
            }
        })
        .expect("alerts thread");
}
