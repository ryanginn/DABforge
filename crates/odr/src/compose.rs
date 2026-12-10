//! docker-compose services of an ODR setup to DABforge sources:
//! odr-audioenc containers (AUDIOENC_* / PADENC_* / DLS_* env) become sources with one encoder output,
//! bound to the sub-channel whose ZMQ input they feed; slideshow and DLS helper containers sharing their
//! /padenc volume are folded into that output. Secrets are masked.

use std::collections::BTreeMap;

use dabforge_config::{port_of, Codec, Config, Dls, EncoderOutput, Input, NowPlaying, Sls, Source};
use serde::Deserialize;

#[derive(Deserialize)]
struct Compose {
    #[serde(default)]
    services: BTreeMap<String, ComposeService>,
}

#[derive(Deserialize)]
struct ComposeService {
    #[serde(default)]
    environment: Option<Env>,
    #[serde(default)]
    volumes: Vec<serde_yaml::Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Env {
    List(Vec<String>),
    Map(BTreeMap<String, serde_yaml::Value>),
}

struct Container {
    name: String,
    env: BTreeMap<String, String>,
    /// host directory mounted at /padenc
    padenc: Option<String>,
}

fn value_str(v: &serde_yaml::Value) -> String {
    match v {
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Null => String::new(),
        other => serde_yaml::to_string(other).unwrap_or_default().trim().to_string(),
    }
}

fn env_map(env: Option<Env>) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    match env {
        Some(Env::List(items)) => {
            for item in items {
                let (k, v) = item.split_once('=').unwrap_or((item.as_str(), ""));
                m.insert(k.trim().to_string(), v.to_string());
            }
        }
        Some(Env::Map(map)) => {
            for (k, v) in map {
                m.insert(k, value_str(&v));
            }
        }
        None => {}
    }
    m
}

/// A path inside a container as the host has it, when it lies in the directory the container
/// sees as /padenc: written as in the compose file, so relative to that file.
fn on_host(c: &Container, path: &str) -> String {
    match (&c.padenc, path.strip_prefix("/padenc/")) {
        (Some(dir), Some(rest)) => format!("{dir}/{rest}"),
        _ => path.to_string(),
    }
}

fn padenc_dir(volumes: &[serde_yaml::Value]) -> Option<String> {
    volumes.iter().filter_map(|v| v.as_str()).find_map(|v| {
        let mut parts = v.split(':');
        let host = parts.next()?;
        let target = parts.next()?;
        (target.trim_end_matches('/') == "/padenc").then(|| host.trim_end_matches('/').to_string())
    })
}

fn is_secret(key: &str) -> bool {
    let k = key.to_ascii_uppercase();
    ["PASS", "SECRET", "TOKEN", "APIKEY", "API_KEY"].iter().any(|s| k.contains(s))
}

/// "http://user:pass@host/x" -> "http://***@host/x"
pub fn mask_credentials(v: &str) -> String {
    if let Some(i) = v.find("://") {
        let rest = &v[i + 3..];
        let end = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..end].rfind('@') {
            return format!("{}***@{}", &v[..i + 3], &rest[at + 1..]);
        }
    }
    v.to_string()
}

// What an operator's own slide generator added to the common settings (src/house.rs, outside
// this repository): nothing without it.
#[cfg(feature = "house")]
use crate::house::{FONT_ARTIST_KEYS, FONT_SONG_KEYS, NOW_LABEL};
#[cfg(not(feature = "house"))]
const FONT_ARTIST_KEYS: &[&str] = &[];
#[cfg(not(feature = "house"))]
const FONT_SONG_KEYS: &[&str] = &[];
#[cfg(not(feature = "house"))]
const NOW_LABEL: Option<&str> = None;

fn cleaned(env: &BTreeMap<String, String>, skip: &[&str]) -> BTreeMap<String, String> {
    env.iter().filter(|(k, _)| !skip.contains(&k.as_str())).map(|(k, v)| (k.clone(), if is_secret(k) { "***".to_string() } else { mask_credentials(v) })).collect()
}

fn parse_env<T: std::str::FromStr>(env: &BTreeMap<String, String>, key: &str) -> Option<T> {
    env.get(key).and_then(|v| v.trim().parse().ok())
}

fn encoder_output(c: &Container, bitrate: u32, notes: &mut Vec<String>) -> EncoderOutput {
    let env = &c.env;
    let mut out = EncoderOutput {
        id: "main".into(),
        codec: Codec::Auto,
        bitrate,
        sample_rate: None,
        pad_len: parse_env(env, "AUDIOENC_PAD").unwrap_or(40),
        gain_db: None,
        bandwidth_hz: None,
        mp2_psy: None,
        mp2_mode: None,
        dls: None,
        sls: None,
        pad_socket: None,
        vars: Default::default(),
    };
    let mut skipped = Vec::new();
    if let Some(others) = env.get("AUDIOENC_OTHERS") {
        let toks: Vec<&str> = others.split_whitespace().collect();
        let mut i = 0;
        while i < toks.len() {
            let next = toks.get(i + 1).copied();
            match toks[i] {
                "--aaclc" => out.codec = Codec::AacLc,
                "--sbr" => out.codec = Codec::HeAacV1,
                "--ps" => out.codec = Codec::HeAacV2,
                "-g" | "--gain" => {
                    out.gain_db = next.and_then(|v| v.parse().ok());
                    i += 1;
                }
                "-B" | "--bandwidth" => {
                    out.bandwidth_hz = next.and_then(|v| v.parse().ok());
                    i += 1;
                }
                "-r" | "--rate" => {
                    out.sample_rate = next.and_then(|v| v.parse().ok());
                    i += 1;
                }
                other => skipped.push(other.to_string()),
            }
            i += 1;
        }
    }

    let mut dls = Dls { dl_plus: true, prefix: env.get("DLS_PREFIX").cloned(), ..Default::default() };
    if let Some(p) = env.get("PADENC_OTHERS") {
        let toks: Vec<&str> = p.split_whitespace().collect();
        let mut i = 0;
        while i < toks.len() {
            match (toks[i], toks.get(i + 1).copied()) {
                ("-t", Some(file)) => {
                    let key = format!("text_file_{}", dls.legacy.len() + 1);
                    dls.legacy.insert(key, file.to_string());
                    i += 1;
                }
                ("-l", Some(v)) => {
                    dls.rotate_s = v.parse().ok();
                    i += 1;
                }
                (other, _) => skipped.push(format!("padenc {other}")),
            }
            i += 1;
        }
    }
    if let Some(f) = env.get("DLS_FILE") {
        dls.legacy.insert("dls_file".into(), f.clone());
    }
    // the info text rotated with the title (padenc -t <file>): its plain source is <file>.src
    if let Some(f) = dls.legacy.get("text_file_1").cloned() {
        dls.texts_file = Some(format!("{}.src", on_host(c, &f)));
        dls.rotate_s = dls.rotate_s.or(Some(12));
    }
    out.dls = Some(dls);
    if !skipped.is_empty() {
        notes.push(format!("{}: options not imported: {}", c.name, skipped.join(" ")));
    }
    out
}

pub fn import_compose(text: &str, config: &mut Config, notes: &mut Vec<String>) -> Result<(), String> {
    let compose: Compose = serde_yaml::from_str(text).map_err(|e| format!("compose: {e}"))?;
    let containers: Vec<Container> = compose
        .services
        .into_iter()
        .map(|(name, s)| {
            let padenc = padenc_dir(&s.volumes);
            Container { name, env: env_map(s.environment), padenc }
        })
        .collect();

    // encoders
    let mut sources: Vec<Source> = Vec::new();
    let mut by_padenc: BTreeMap<String, usize> = BTreeMap::new();
    for c in &containers {
        let Some(target) = c.env.get("AUDIOENC_OUTPUT") else { continue };
        let id = ["odr-audioenc-", "enc-"].iter().find_map(|p| c.name.strip_prefix(p)).unwrap_or(&c.name).to_string();
        if c.env.get("AUDIOENC_TV").is_some_and(|v| v == "1") {
            notes.push(format!("{}: TV input is not supported, imported as an audio source", c.name));
        }
        let Some(bitrate) = parse_env::<u32>(&c.env, "AUDIOENC_BITRATE") else {
            notes.push(format!("{}: no AUDIOENC_BITRATE, not imported", c.name));
            continue;
        };
        let output = encoder_output(c, bitrate, notes);

        let port = port_of(target);
        let mut bound = false;
        for mux in &mut config.muxes {
            for s in &mut mux.subchannels {
                let Input::Zmq { uri, .. } = &s.input else { continue };
                if port.is_none() || port_of(uri) != port {
                    continue;
                }
                let external = uri.clone();
                if s.bitrate != bitrate {
                    notes.push(format!("{}: encoder {bitrate} kbps, sub-channel {} {} kbps", c.name, s.id, s.bitrate));
                }
                s.input = Input::Encoder { output: format!("{id}/main"), external_zmq: Some(external) };
                bound = true;
            }
        }
        if !bound {
            notes.push(format!("{}: no sub-channel takes {target}", c.name));
        }

        if let Some(dir) = &c.padenc {
            by_padenc.insert(dir.clone(), sources.len());
        }
        sources.push(Source {
            id,
            inputs: c.env.get("AUDIOENC_INPUT").map(|v| mask_credentials(v)).into_iter().collect(),
            // AUDIOENC_RETIME=1: the encoder plays RETIME_DELAY_MS behind the live edge, 1.5 s when
            // it names none (a file delay_ms beside the logos wins over both: see `rebase_files`)
            delay_ms: c.env.get("AUDIOENC_RETIME").is_some_and(|v| v == "1").then(|| parse_env(&c.env, "RETIME_DELAY_MS").unwrap_or(1500)),
            retime: c.env.get("AUDIOENC_RETIME").is_some_and(|v| v == "1"),
            // an encoder told to write the title of its stream as the text: the stream names the songs
            now_playing: c.env.contains_key("DLS_FILE").then_some(NowPlaying::Icy),
            loudness_auto: false,
            outputs: vec![output],
        });
    }

    // slideshow and DLS helpers next to an encoder
    for c in &containers {
        if c.env.contains_key("AUDIOENC_OUTPUT") {
            continue;
        }
        if c.name.contains("silence-guard") {
            let src = c.padenc.as_ref().and_then(|d| by_padenc.get(d)).map(|&i| sources[i].id.clone());
            match (src, config.muxes.first_mut()) {
                (Some(source), Some(m)) => {
                    m.silence_guard = Some(dabforge_config::SilenceGuard {
                        sources: vec![source],
                        when: Default::default(),
                        stop_after_s: parse_env(&c.env, "STOP_AFTER_S").unwrap_or(300),
                        start_after_s: parse_env(&c.env, "START_AFTER_S").unwrap_or(10),
                    });
                }
                _ => notes.push(format!("{}: silence guard without a matching encoder, not imported", c.name)),
            }
            continue;
        }
        let slideshow = c.env.contains_key("OUTPUT_IMAGE") || c.name.contains("slideshow");
        let dls_helper = c.name.starts_with("dab-dls-") || c.name.starts_with("dls-");
        if !slideshow && !dls_helper {
            notes.push(format!("{}: not an encoder, slideshow or DLS helper, not imported", c.name));
            continue;
        }
        let Some(i) = c.padenc.as_ref().and_then(|d| by_padenc.get(d)).copied() else {
            notes.push(format!("{}: no encoder shares its /padenc directory, not imported", c.name));
            continue;
        };
        if slideshow {
            let out = &mut sources[i].outputs[0];
            let env = &c.env;
            // a font named by its file (/app/<File>.ttf): the ones built in go by their name
            let font = |k: &str| {
                env.get(k).map(|v| {
                    let f = v.rsplit('/').next().unwrap_or(v).to_ascii_lowercase();
                    match f.trim_end_matches(".ttf") {
                        "montserrat-extrabold" | "montserrat-medium" | "jost-extrabold" => f.trim_end_matches(".ttf").to_string(),
                        "anton-regular" => "anton".to_string(),
                        _ => v.clone(),
                    }
                })
            };
            out.sls = Some(Sls {
                style: env.get("SLIDE_STYLE").cloned(),
                accent: env.get("ACCENT_COLOR").cloned(),
                accent2: env.get("ACCENT2_COLOR").cloned(),
                now_label: env.get("NOW_LABEL").cloned().or_else(|| NOW_LABEL.map(str::to_string)),
                station_tag: env.get("STATION_TAG").cloned(),
                font_artist: font("CARD_FONT_ARTIST").or_else(|| FONT_ARTIST_KEYS.iter().find_map(|k| font(k))),
                font_song: font("CARD_FONT_SONG").or_else(|| FONT_SONG_KEYS.iter().find_map(|k| font(k))),
                font_label: font("CARD_FONT_LABEL"),
                logo: env.get("LOGO_FILE").map(|p| on_host(c, p)),
                logo_wide: env.get("LOGO_WIDE_FILE").map(|p| on_host(c, p)),
                wordmark: env.get("WORDMARK_FILE").map(|p| on_host(c, p)),
                // SLIDE_MAX_BYTES is the limit of a slide, 50 kB when the compose file names none
                max_bytes: Some(parse_env(env, "SLIDE_MAX_BYTES").unwrap_or(50_000)),
                silence_title: env.get("SILENCE_TITLE").filter(|t| !t.is_empty()).cloned(),
                silence_text: env.get("SILENCE_TEXT").filter(|t| !t.is_empty()).cloned(),
                silence_after_s: env.get("SILENCE_TITLE").and_then(|_| parse_env(env, "SILENCE_S")),
                notice_lines: env.get("NOTICES").map(|n| n.split('|').map(str::to_string).collect()).unwrap_or_default(),
                notice_every_s: parse_env(env, "NOTICE_EVERY"),
                notice_hold_s: parse_env(env, "NOTICE_HOLD"),
                legacy: cleaned(
                    env,
                    &[
                        &[
                            "SLIDE_STYLE",
                            "ACCENT_COLOR",
                            "ACCENT2_COLOR",
                            "NOW_LABEL",
                            "STATION_TAG",
                            "CARD_FONT_ARTIST",
                            "CARD_FONT_SONG",
                            "CARD_FONT_LABEL",
                            "LOGO_FILE",
                            "LOGO_WIDE_FILE",
                            "NOTICES",
                            "NOTICE_EVERY",
                            "NOTICE_HOLD",
                            "SILENCE_TITLE",
                            "SILENCE_TEXT",
                            "SILENCE_S",
                            "SILENCE_FILE",
                            "ARTIST_JOIN",
                            "WORDMARK_FILE",
                            "SLIDE_MAX_BYTES",
                        ][..],
                        FONT_ARTIST_KEYS,
                        FONT_SONG_KEYS,
                    ]
                    .concat(),
                ),
                ..Default::default()
            });
            // "A; B" of a title written "A & B" on the slides: a clean-up of the titles here
            if env.contains_key("ARTIST_JOIN") {
                if let Some(d) = out.dls.as_mut() {
                    d.filters.push("join_artists".into());
                }
            }
            // INPUT_META names a file the stream's titles were written to; here they are read from
            // the stream itself
            if env.contains_key("INPUT_META") {
                sources[i].now_playing = Some(NowPlaying::Icy);
            }
        } else if let Some(dls) = sources[i].outputs[0].dls.as_mut() {
            // a container that fetched the radio text: from INPUT every INTERVAL s, SILENCE_TEXT
            // after SILENCE_S of silence
            let env = &c.env;
            if let Some(url) = env.get("INPUT").filter(|u| u.starts_with("http")) {
                dls.url = Some(url.clone());
                dls.url_every_s = parse_env(env, "INTERVAL");
            }
            dls.silence_text = env.get("SILENCE_TEXT").filter(|t| !t.is_empty()).cloned();
            if dls.silence_text.is_some() {
                dls.silence_after_s = parse_env(env, "SILENCE_S");
            }
            for (k, v) in cleaned(env, &["INPUT", "INTERVAL", "OUTPUT", "SILENCE_TEXT", "SILENCE_S", "SILENCE_FILE", "UNESCAPE_SLASHES"]) {
                dls.legacy.insert(format!("{}.{k}", c.name), v);
            }
        }
    }
    config.sources.extend(sources);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::muxconf::{import_mux, SAMPLE};
    use dabforge_config::validate::{validate, Level};

    const COMPOSE: &str = r#"
services:
  odr-dabmux:
    image: dabmux
  odr-audioenc-one:
    volumes:
      - ./padenc/one:/padenc/
    environment:
    - AUDIOENC_INPUT=http://user:secret@stream.example.invalid:8000/one
    - AUDIOENC_RETIME=1
    - DLS_FILE=/padenc/dls.txt
    - "DLS_PREFIX=Now playing:"
    - PADENC_OTHERS=-t /padenc/dls-info.txt -l 12
    - AUDIOENC_OUTPUT=tcp://odr-dabmux:9001
    - AUDIOENC_BITRATE=104 # comment
    - AUDIOENC_OTHERS=--sbr -g -3
    - AUDIOENC_PAD=40
  dab-slideshow-one:
    volumes:
      - ./padenc/one:/padenc/
    environment:
      OUTPUT_IMAGE: /padenc/sls/now.jpg
      SLIDE_STYLE: card
      LOGO_FILE: /padenc/logo.png
      SILENCE_TITLE: A break
      SILENCE_S: 45
      SILENCE_FILE: /padenc/silence_s
      NOTICES: "Test|Text us"
      NOTICE_EVERY: 30
      API_TOKEN: abc
"#;

    #[test]
    fn imports_encoders_and_slides() {
        let mut notes = Vec::new();
        let mux = import_mux(SAMPLE, "main", &mut notes).unwrap();
        let mut cfg = Config { muxes: vec![mux], ..Default::default() };
        import_compose(COMPOSE, &mut cfg, &mut notes).unwrap();

        let src = &cfg.sources[0];
        assert_eq!(src.id, "one");
        assert_eq!(src.inputs, ["http://***@stream.example.invalid:8000/one"]);
        assert!(src.retime);
        assert_eq!(src.delay_ms, Some(1500));
        assert_eq!(src.now_playing, Some(NowPlaying::Icy));
        let out = &src.outputs[0];
        assert_eq!(out.codec, Codec::HeAacV1);
        assert_eq!(out.gain_db, Some(-3.0));
        assert_eq!(out.bitrate, 104);
        let dls = out.dls.as_ref().unwrap();
        assert_eq!(dls.prefix.as_deref(), Some("Now playing:"));
        assert_eq!(dls.rotate_s, Some(12));
        let sls = out.sls.as_ref().unwrap();
        assert_eq!(sls.style.as_deref(), Some("card"));
        assert_eq!(sls.notice_lines, ["Test", "Text us"]);
        // files in the directory shared with the encoder: where the host has them
        assert_eq!(sls.logo.as_deref(), Some("./padenc/one/logo.png"));
        assert_eq!(dls.texts_file.as_deref(), Some("./padenc/one/dls-info.txt.src"));
        assert_eq!((sls.silence_title.as_deref(), sls.silence_after_s), (Some("A break"), Some(45)));
        assert!(!sls.legacy.contains_key("SILENCE_FILE"));
        let mut moved = cfg.clone();
        crate::rebase_files(&mut moved, std::path::Path::new("/srv/radio"));
        assert_eq!(moved.sources[0].outputs[0].sls.as_ref().unwrap().logo.as_deref(), Some("/srv/radio/padenc/one/logo.png"));
        assert_eq!(sls.notice_every_s, Some(30));
        assert_eq!(sls.legacy.get("API_TOKEN").map(String::as_str), Some("***"));

        assert_eq!(cfg.muxes[0].subchannels[0].input, Input::Encoder { output: "one/main".into(), external_zmq: Some("tcp://*:9001".into()) });
        let errors: Vec<_> = validate(&cfg).into_iter().filter(|i| i.level == Level::Error).collect();
        assert!(errors.is_empty(), "{errors:?}");
        assert!(notes.iter().any(|n| n.starts_with("odr-dabmux:")), "{notes:?}");
    }
}
