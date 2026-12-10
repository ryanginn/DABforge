//! Text and slides from SwiftLink (MPBNL): what a station's SwiftLink makes for a multiplex,
//! taken the way SwiftLink Mux takes it. One request is kept open to the server
//! (`POST /api/mux/watch`) for a circuit; the server answers the moment it has something new
//! (or after `WAIT_S` with nothing), and the next request asks for what is newer than that.
//!
//! The DLS circuit sends ODR-PadEnc's DLS file: an optional block of parameters (`DL_PLUS=1`,
//! `DL_PLUS_TAG=<type> <start> <length - 1>`, the item toggle and running bits), then the text. The
//! slideshow circuit sends the picture (JPEG or PNG) with its category and click-through link.

use std::io::Read;
use std::sync::{Arc, Weak};
use std::time::Duration;

use dabforge_config::SwiftLink;
use dabforge_pad::dls::{Label, Tag};
use dabforge_pad::mot::SlideParams;
use parking_lot::Mutex;

/// Seconds the server may hold a request.
const WAIT_S: u64 = 25;

/// The last output of a circuit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Output {
    pub version: i64,
    pub data: Vec<u8>,
    /// slides: the category (title, CategoryID, SlideID) and the link of a tap
    pub params: Option<(String, u8, u8)>,
    pub link: Option<String>,
}

impl Output {
    pub fn slide_params(&self) -> SlideParams {
        SlideParams {
            category_slide: self.params.as_ref().map(|p| (p.1, p.2)),
            category_title: self.params.as_ref().map(|p| p.0.clone()),
            click_through_url: self.link.clone(),
            alternative_location_url: None,
        }
    }
}

/// What a circuit shows now, kept by its watcher.
pub type Slot = Arc<Mutex<Option<Output>>>;

fn b64(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
        if chunk.len() == 1 {
            return None;
        }
    }
    Some(out)
}

/// The server's address as SwiftLink Mux takes it: "https://" when none is given, no path.
pub fn server_url(s: &str) -> String {
    let s = s.trim();
    let s = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
    let (scheme, rest) = s.split_once("://").unwrap_or(("https", &s));
    format!("{scheme}://{}", rest.split('/').next().unwrap_or(rest))
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(timeout).user_agent(&format!("SwiftLink-Mux/compatible DABforge/{}", env!("CARGO_PKG_VERSION"))).build()
}

/// One question to the server about one circuit: its output when newer than `since`, else None
/// after the wait. Err: why it failed, and whether the link itself was refused (removed by the
/// station).
fn ask(agent: &ureq::Agent, cfg: &SwiftLink, since: i64) -> Result<Option<Output>, (String, bool)> {
    let body = serde_json::json!({ "links": [{ "token": cfg.token, "since": { cfg.circuit.clone(): since } }], "wait": WAIT_S });
    let resp = agent.post(&format!("{}/api/mux/watch", server_url(&cfg.server))).send_json(body);
    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => return Err(("this server has no SwiftLink Mux support (404): check the address".into(), false)),
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            let detail = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v["detail"].as_str().map(str::to_string)).unwrap_or(text);
            return Err((format!("the server answered {code}: {}", detail.chars().take(200).collect::<String>()), false));
        }
        Err(e) => return Err((e.to_string(), false)),
    };
    let mut text = String::new();
    resp.into_reader().take(64 << 20).read_to_string(&mut text).map_err(|e| (e.to_string(), false))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|_| ("the server's answer is not JSON".to_string(), false))?;
    let Some(link) = v["links"].as_array().and_then(|l| l.iter().find(|l| l["token"].as_str() == Some(cfg.token.as_str()))) else { return Ok(None) };
    if link["ok"].as_bool() == Some(false) {
        return Err((link["reason"].as_str().unwrap_or("the station removed the link").to_string(), true));
    }
    let Some(c) = link["circuits"].as_array().and_then(|c| c.iter().find(|c| c["id"].as_str() == Some(cfg.circuit.as_str()))) else { return Ok(None) };
    let version = c["version"].as_i64().unwrap_or(-1);
    let data = c["data"].as_str().and_then(b64).unwrap_or_default();
    if version < 0 || c["enabled"].as_bool() == Some(false) || data.is_empty() {
        return Ok(Some(Output { version, ..Default::default() }));
    }
    let params = c.get("category").filter(|c| !c.is_null()).and_then(|cat| {
        let title = cat["title"].as_str()?.to_string();
        let (cid, sid) = (cat["categoryId"].as_u64()?, cat["slideId"].as_u64()?);
        (!title.is_empty() && title.len() <= 128 && !title.contains(['\r', '\n']) && (1..=255).contains(&cid) && sid <= 255).then_some((title, cid as u8, sid as u8))
    });
    let link = c["link"].as_str().filter(|l| !l.is_empty() && l.len() <= 512 && !l.contains(['\r', '\n'])).map(str::to_string);
    Ok(Some(Output { version, data, params, link }))
}

/// Keeps `slot` up to date with the circuit until the slot goes (the programme ends). `problem`
/// says why nothing comes, while that lasts.
pub fn spawn(cfg: SwiftLink, slot: Weak<Mutex<Option<Output>>>, problem: Arc<Mutex<Option<String>>>) {
    let _ = std::thread::Builder::new().name("swiftlink".into()).spawn(move || {
        let agent = agent(Duration::from_secs(WAIT_S + 15));
        let backoff = [2u64, 5, 15, 30, 60];
        let mut failures = 0usize;
        let mut since = -3i64;
        loop {
            if slot.strong_count() == 0 {
                return;
            }
            match ask(&agent, &cfg, since) {
                Ok(got) => {
                    failures = 0;
                    *problem.lock() = None;
                    if let Some(o) = got {
                        since = o.version;
                        let Some(slot) = slot.upgrade() else { return };
                        // an output switched off or empty takes the last one away
                        *slot.lock() = (!o.data.is_empty()).then_some(o);
                    }
                }
                Err((e, refused)) => {
                    let wait = if refused { 300 } else { backoff[failures.min(backoff.len() - 1)] };
                    failures += 1;
                    if problem.lock().as_deref() != Some(e.as_str()) {
                        eprintln!("SwiftLink {} ({}): {e} (again in {wait} s)", server_url(&cfg.server), cfg.name.as_deref().unwrap_or(&cfg.circuit));
                    }
                    *problem.lock() = Some(format!("SwiftLink: {e}"));
                    std::thread::sleep(Duration::from_secs(wait));
                }
            }
        }
    });
}

/// The label of an ODR-PadEnc DLS file, with its DL Plus tags.
pub fn label_of(file: &[u8]) -> Label {
    let s = String::from_utf8_lossy(file).replace("\r\n", "\n");
    let (params, text) = match (s.strip_prefix("##### parameters { #####\n"), s.find("##### parameters } #####")) {
        (Some(_), Some(end)) => {
            let head = &s["##### parameters { #####\n".len()..end];
            let rest = s[end + "##### parameters } #####".len()..].trim_start_matches('\n');
            (head.to_string(), rest.to_string())
        }
        _ => (String::new(), s.clone()),
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut l = Label::text(text.clone());
    let chars = text.chars().count();
    for line in params.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        match k.trim() {
            "DL_PLUS" => l.dl_plus = v == "1",
            "DL_PLUS_ITEM_TOGGLE" => l.item_toggle = v == "1",
            "DL_PLUS_ITEM_RUNNING" => l.item_running = v == "1",
            "DL_PLUS_TAG" => {
                let n: Vec<usize> = v.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                if let [ct, start, len] = n[..] {
                    if ct <= 63 && start + len < chars && start <= 255 && len <= 255 && l.tags.len() < 4 {
                        l.tags.push(Tag { content_type: ct as u8, start: start as u8, length_marker: len as u8 });
                    }
                }
            }
            _ => {}
        }
    }
    l
}

/// The tagged text of a label: the song (artist, title), when it names one.
pub fn song_of(l: &Label) -> Option<(String, String)> {
    let part = |ct: u8| l.tags.iter().find(|t| t.content_type == ct).map(|t| l.text.chars().skip(t.start as usize).take(t.length_marker as usize + 1).collect::<String>());
    match (part(dabforge_pad::dls::content::ITEM_ARTIST), part(dabforge_pad::dls::content::ITEM_TITLE)) {
        (Some(a), Some(t)) if !a.trim().is_empty() && !t.trim().is_empty() => Some((a.trim().to_string(), t.trim().to_string())),
        _ => None,
    }
}

/// What redeeming a pairing code gives: the token, the station and its circuits (id, name,
/// module: "dab_dls" or "dab_sls").
pub fn redeem(server: &str, code: &str, machine: &str) -> Result<serde_json::Value, String> {
    let code = code.trim();
    let shape = code.replace('-', "");
    if shape.len() != 12 || !shape.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("the code has 12 letters and digits, like 4F2A-9C11-B73E".into());
    }
    let url = format!("{}/api/mux/redeem", server_url(server));
    let body = serde_json::json!({ "code": code, "machine": machine, "version": env!("CARGO_PKG_VERSION") });
    match agent(Duration::from_secs(20)).post(&url).send_json(body) {
        Ok(r) => {
            let v: serde_json::Value = r.into_json().map_err(|_| "the server's answer is not JSON".to_string())?;
            if v["token"].as_str().is_none_or(str::is_empty) {
                return Err(v["detail"].as_str().unwrap_or("the server gave no token").to_string());
            }
            Ok(v)
        }
        Err(ureq::Error::Status(code, r)) => {
            let v: serde_json::Value = r.into_json().unwrap_or_default();
            Err(v["detail"].as_str().map(str::to_string).unwrap_or_else(|| format!("the server answered {code}")))
        }
        Err(e) => Err(format!("could not reach {}: {e}", server_url(server))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dls_file_of_odr_padenc_keeps_its_tags() {
        let file = "##### parameters { #####\nDL_PLUS=1\nDL_PLUS_ITEM_TOGGLE=0\nDL_PLUS_ITEM_RUNNING=1\nDL_PLUS_TAG=1 20 7\nDL_PLUS_TAG=4 13 3\n##### parameters } #####\nNow playing: Abba - Waterloo";
        let l = label_of(file.as_bytes());
        assert_eq!(l.text, "Now playing: Abba - Waterloo");
        assert!(l.dl_plus && l.item_running && !l.item_toggle);
        assert_eq!(song_of(&l), Some(("Abba".to_string(), "Waterloo".to_string())));
        let plain = label_of(b"Just a text");
        assert_eq!((plain.text.as_str(), plain.dl_plus, plain.tags.len()), ("Just a text", false, 0));
    }

    #[test]
    fn base64_and_addresses() {
        assert_eq!(b64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(b64("aGk").unwrap(), b"hi");
        assert_eq!(server_url("streaming.mpbnl.nl/x"), "https://streaming.mpbnl.nl");
        assert_eq!(server_url("http://h:8080/"), "http://h:8080");
    }
}
