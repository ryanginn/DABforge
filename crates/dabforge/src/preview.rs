//! MagicDAB as the preview: started and kept running next to DABforge, every mux we send and every
//! monitored mux mapped to a channel of it (EDI over TCP), so its whole view of the air is at hand.

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dabforge_config::{Config, Output};

/// Channels for the muxes that name none of their own (or one already taken), in this order.
const CHANNELS: [&str; 16] = ["5A", "5B", "5C", "5D", "6A", "6B", "6C", "6D", "7A", "7B", "7C", "7D", "8A", "8B", "8C", "8D"];

/// (channel, EDI address, what) for every mux to preview.
pub fn channel_maps(cfg: &Config) -> Vec<(String, String, String)> {
    let host = cfg.preview.as_ref().and_then(|p| p.edi_host.clone()).unwrap_or_else(|| "127.0.0.1".into());
    let mut out = Vec::new();
    for m in cfg.muxes.iter().filter(|m| m.active) {
        if let Some(port) = m.outputs.iter().find_map(|o| match o {
            Output::EdiTcp { listen } => dabforge_config::port_of(listen),
            _ => None,
        }) {
            out.push((format!("edi+tcp://{host}:{port}"), m.id.clone()));
        }
    }
    for mon in &cfg.monitors {
        if !out.iter().any(|(url, _)| url.ends_with(&mon.edi)) {
            out.push((format!("edi+tcp://{}", mon.edi), mon.id.clone()));
        }
    }
    // a mux is on the channel it is transmitted on, when the config says it and no other mux has it
    let mut taken: Vec<String> = Vec::new();
    let own: Vec<Option<String>> = out
        .iter()
        .map(|(_, id)| {
            let ch = cfg.muxes.iter().find(|m| &m.id == id).and_then(|m| m.channel.as_deref()).map(|c| c.trim().to_uppercase())?;
            if dabforge_config::band::channel_khz(&ch).is_none() || taken.contains(&ch) {
                return None;
            }
            taken.push(ch.clone());
            Some(ch)
        })
        .collect();
    let mut free = CHANNELS.iter().map(|c| c.to_string()).filter(|c| !taken.contains(c)).collect::<Vec<_>>().into_iter();
    out.into_iter().zip(own).filter_map(|((url, what), ch)| Some((ch.or_else(|| free.next())?, url, what))).collect()
}

fn write_settings(dir: &str, maps: &[(String, String, String)]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = std::path::Path::new(dir).join("settings.json");
    let mut v: serde_json::Value = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| {
        // a new preview: private, no wizard, no map, no chat
        serde_json::json!({
            "setupPending": false,
            "openBrowser": false,
            "noIndex": true,
            "chatEnabled": false,
            "listenerMultiplex": true,
            "stationName": "DABforge preview",
            // it hears the muxes over EDI: no tuner to look for, no band to scan
            "device": { "type": "none" },
            "idleScan": { "enabled": false, "idleMinutes": 5, "intervalMinutes": 0 },
            "streams": { "enabled": true, "max": 4, "bitrate": 128 }
        })
    });
    v["channelMaps"] = serde_json::Value::Array(maps.iter().map(|(ch, url, _)| serde_json::json!({ "channel": ch, "url": url })).collect());
    v["listenerMultiplex"] = serde_json::Value::Bool(true);
    // a receiver inside DABforge is nobody's public server, whatever its settings said before:
    // not on the map of receivers, no tunnel, no chat, no updates of its own
    v["serverMap"]["enabled"] = serde_json::Value::Bool(false);
    v["tunnel"]["enabled"] = serde_json::Value::Bool(false);
    v["chatEnabled"] = serde_json::Value::Bool(false);
    v["updateAuto"] = serde_json::Value::Bool(false);
    std::fs::write(path, serde_json::to_string_pretty(&v)?)
}

/// MagicDAB beside DABforge: the program started here, or the one that runs by itself.
#[derive(Clone)]
pub struct PreviewRt {
    made_of: dabforge_config::Preview,
    listen: crate::listen::Listen,
    stop: Arc<AtomicBool>,
}

impl PreviewRt {
    /// Ends the program started here.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

type Maps = Vec<(String, String, String)>;

/// Starts MagicDAB next to DABforge (or takes the one that runs by itself) and says where it
/// answers, with the secret that makes a connection its admin, and which mux is on which channel.
/// The one `prev` has goes on when its settings did not change: who listens there hears no break.
pub fn start(cfg: &Config, prev: Option<&PreviewRt>) -> (Option<PreviewRt>, Option<crate::listen::Listen>, Maps) {
    let maps = channel_maps(cfg);
    let Some(p) = cfg.preview.clone() else {
        if let Some(old) = prev {
            old.stop();
        }
        return (None, None, Vec::new());
    };
    if let Some(old) = prev {
        if old.made_of == p {
            return (Some(old.clone()), Some(old.listen.clone()), maps);
        }
        old.stop();
    }
    let stop = Arc::new(AtomicBool::new(false));
    if let Some(url) = p.url.as_deref().filter(|u| !u.trim().is_empty()) {
        let Some(token) = p.token.clone().filter(|t| t.len() >= 32) else {
            eprintln!("preview: a MagicDAB at {} needs `token` (32 characters or more, its MAGICDAB_PROXY_TOKEN)", dabforge_config::hide_logins(url));
            return (None, None, Vec::new());
        };
        let listen = crate::listen::Listen { base: url.trim_end_matches('/').to_string(), token };
        return (Some(PreviewRt { made_of: p, listen: listen.clone(), stop }), Some(listen), maps);
    }
    let token = p.token.clone().filter(|t| t.len() >= 32).unwrap_or_else(|| crate::auth::random_hex(24));
    let listen = crate::listen::Listen { base: format!("http://{}", p.listen.replace("0.0.0.0", "127.0.0.1")), token: token.clone() };
    if let Err(e) = write_settings(&p.data_dir, &maps) {
        eprintln!("preview: settings in {}: {e}", p.data_dir);
        return (None, None, Vec::new());
    }
    for (ch, url, what) in &maps {
        eprintln!("preview: {what} on channel {ch} ({url})");
    }
    let sp = stop.clone();
    let made_of = p.clone();
    std::thread::spawn(move || {
        let mut pause = 2u64;
        while !sp.load(Ordering::Relaxed) {
            let child: std::io::Result<Child> =
                Command::new(&p.magicdab).args(["--listen", &p.listen, "--data-dir", &p.data_dir, "--no-browser"]).env("MAGICDAB_EMBEDDED", "1").env("MAGICDAB_PROXY_TOKEN", &token).spawn();
            match child {
                Ok(mut c) => {
                    pause = 2;
                    loop {
                        if sp.load(Ordering::Relaxed) {
                            let _ = c.kill();
                            let _ = c.wait();
                            return;
                        }
                        if let Ok(Some(st)) = c.try_wait() {
                            eprintln!("preview: MagicDAB ended ({st})");
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
                Err(e) => eprintln!("preview: {}: {e}", p.magicdab),
            }
            std::thread::sleep(Duration::from_secs(pause));
            pause = (pause * 2).min(60);
        }
    });
    (Some(PreviewRt { made_of, listen: listen.clone(), stop }), Some(listen), maps)
}
