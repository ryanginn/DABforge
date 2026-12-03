//! Differences between a mux of the config and what is on air.

use dabforge_config::{validate::cu_used, Mux};

use crate::LiveMux;

/// Human readable differences; empty when the air matches the config.
pub fn diff(cfg: &Mux, live: &LiveMux) -> Vec<String> {
    let mut out = Vec::new();
    if live.eid.is_none() {
        return out; // nothing decoded yet
    }
    if live.eid != Some(cfg.eid.0 as u16) {
        out.push(format!("EId {:04X} on air, {:04X} in the config", live.eid.unwrap_or(0), cfg.eid.0));
    }
    if !cfg.label.is_empty() && live.label != cfg.label.trim() {
        out.push(format!("ensemble label '{}' on air, '{}' in the config", live.label, cfg.label));
    }
    for s in &cfg.services {
        let Some(l) = live.services.iter().find(|x| x.sid == s.sid.0) else {
            out.push(format!("{} ({}) is not on air", s.label, s.sid));
            continue;
        };
        if l.label != s.label.trim() {
            out.push(format!("{}: label '{}' on air", s.label, l.label));
        }
        let Some(sub) = s.components.first().and_then(|c| cfg.subchannels.iter().find(|x| x.id == c.subchannel)) else {
            continue;
        };
        if u32::from(l.bitrate) != sub.bitrate && l.subch.is_some() {
            out.push(format!("{}: {} kbps on air, {} kbps in the config", s.label, l.bitrate, sub.bitrate));
        }
        let want = sub.protection.to_string();
        // the receiver writes "EEP 3-A" and "UEP 3", the config "3-A" and "UEP-3"
        let bare = |p: &str| p.to_ascii_uppercase().replace(['-', ' '], "");
        if !l.protection.is_empty() && !bare(&l.protection).contains(&bare(&want)) {
            out.push(format!("{}: protection {} on air, {} in the config", s.label, l.protection, want));
        }
    }
    for l in &live.services {
        if !cfg.services.iter().any(|s| s.sid.0 == l.sid) {
            out.push(format!("{} ({:X}) is on air but not in the config", l.label, l.sid));
        }
    }
    let want = cu_used(cfg);
    if live.used_cu != want && !live.subchannels.is_empty() {
        out.push(format!("{} CU on air, {} CU in the config", live.used_cu, want));
    }
    out
}
