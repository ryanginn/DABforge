//! Watching without setting it up: every mux run here is watched by itself (over an EDI output on
//! this machine, added when the mux has none), next to the muxes the config names. And a look at
//! an address before it is added: what mux answers there.

use std::time::{Duration, Instant};

use dabforge_config::{port_of, Config, MonitorCfg, Output};

/// A free TCP port on this machine.
fn free_port() -> Option<u16> {
    std::net::TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok().map(|a| a.port())
}

/// The config as it runs (a loopback EDI output added to a mux run here that has no EDI over TCP)
/// and everything watched: the monitors of the config, then one for each mux run here that none of
/// them watches. The second value says which of them were added here. `prev`: the config that
/// runs now; a mux that got an output for watching there keeps it (the mux is the same then).
pub fn with_own_muxes(cfg: &Config, prev: Option<&Config>) -> (Config, Vec<MonitorCfg>, Vec<bool>) {
    let mut run = cfg.clone();
    let mut monitors = cfg.monitors.clone();
    let mut own = vec![false; monitors.len()];
    for m in run.muxes.iter_mut().filter(|m| m.active) {
        let port = m.outputs.iter().find_map(|o| match o {
            Output::EdiTcp { listen } => port_of(listen),
            _ => None,
        });
        let watched = monitors.iter().any(|x| x.mux.as_deref() == Some(m.id.as_str()) || port.is_some_and(|p| port_of(&x.edi) == Some(p) && is_local(&x.edi)));
        if watched {
            continue;
        }
        let port = match port {
            Some(p) => p,
            None => {
                // the one it has: the last of its outputs that runs, on this machine
                let had = prev.and_then(|c| c.muxes.iter().find(|x| x.id == m.id)).and_then(|x| match x.outputs.last() {
                    Some(Output::EdiTcp { listen }) if listen.starts_with("127.0.0.1:") => port_of(listen),
                    _ => None,
                });
                let Some(p) = had.or_else(free_port) else { continue };
                m.outputs.push(Output::EdiTcp { listen: format!("127.0.0.1:{p}") });
                p
            }
        };
        let mut id = m.id.clone();
        while monitors.iter().any(|x| x.id == id) {
            id.push_str("-own");
        }
        monitors.push(MonitorCfg { id, edi: format!("127.0.0.1:{port}"), mux: Some(m.id.clone()), decode_audio: true, preview_url: None });
        own.push(true);
    }
    (run, monitors, own)
}

fn is_local(edi: &str) -> bool {
    edi.starts_with("127.") || edi.starts_with("localhost:") || edi.starts_with("[::1]")
}

/// What a look at an EDI address found.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub connected: bool,
    pub error: Option<String>,
    pub eid: Option<u16>,
    pub label: String,
    pub services: Vec<String>,
}

/// Connects to an EDI over TCP output for up to `wait` and says what mux it carries.
pub fn probe(edi: &str, wait: Duration) -> Probe {
    let mon = match dabforge_monitor::Monitor::start(dabforge_monitor::Options { id: "probe".into(), edi: edi.to_string(), decode_audio: false, silence_db: -50.0 }) {
        Ok(m) => m,
        Err(e) => return Probe { connected: false, error: Some(e.to_string()), eid: None, label: String::new(), services: Vec::new() },
    };
    let until = Instant::now() + wait;
    let mut seen_at: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let live = mon.shared.live.read().clone();
        // the ensemble shows first, its services a moment later: wait a little for them
        if live.eid.is_some() && !live.label.is_empty() {
            let first = *seen_at.get_or_insert_with(Instant::now);
            if !live.services.is_empty() && first.elapsed() > Duration::from_millis(1500) || Instant::now() >= until {
                return Probe { connected: true, error: None, eid: live.eid, label: live.label, services: live.services.iter().map(|s| s.label.clone()).collect() };
            }
        }
        if Instant::now() >= until {
            return Probe { connected: live.connected, error: live.last_error.or_else(|| Some("no multiplex seen at that address".into())), eid: live.eid, label: live.label, services: Vec::new() };
        }
    }
}
