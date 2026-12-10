//! Supervisor programs of an ODR setup to DABforge sources (the format of
//! /etc/supervisor/conf.d/*.conf): each `[program:…]` that runs odr-audioenc becomes a source
//! with one encoder output, bound to the sub-channel its ZMQ (`-o`) or EDI (`-e`) output feeds;
//! the odr-padenc program that serves its `--pad-socket` gives it its text file. Secrets in
//! addresses are masked.

use std::collections::BTreeMap;

use dabforge_config::{port_of, Codec, Config, Dls, EncoderOutput, Input, Mp2Mode, NowPlaying, Source};

use crate::compose::mask_credentials;

/// A file of Supervisor programs, as opposed to a docker-compose file.
pub fn looks_like(text: &str) -> bool {
    text.lines().any(|l| l.trim_start().starts_with("[program:"))
}

struct Program {
    name: String,
    /// the command, split as a shell would
    args: Vec<String>,
}

/// The `command=` of each `[program:name]`: its value runs on over the lines indented under it.
fn programs(text: &str) -> Vec<Program> {
    let mut out = Vec::new();
    let mut section: Option<String> = None;
    let mut key: Option<String> = None;
    let mut command = String::new();
    let flush = |section: &Option<String>, command: &mut String, out: &mut Vec<Program>| {
        if let Some(name) = section.as_ref().and_then(|s| s.strip_prefix("program:")) {
            if !command.trim().is_empty() {
                out.push(Program { name: name.trim().to_string(), args: split(command) });
            }
        }
        command.clear();
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            flush(&section, &mut command, &mut out);
            section = Some(trimmed[1..trimmed.len() - 1].trim().to_string());
            key = None;
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        // a value goes on over the indented lines under it
        if line.starts_with([' ', '\t']) && key.is_some() {
            if key.as_deref() == Some("command") {
                command.push(' ');
                command.push_str(strip_comment(trimmed));
            }
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else { continue };
        let k = k.trim().to_string();
        if k == "command" {
            command = strip_comment(v.trim()).to_string();
        }
        key = Some(k);
    }
    flush(&section, &mut command, &mut out);
    out
}

/// "a ; note": Supervisor takes a `;` after a space as the start of a comment.
fn strip_comment(v: &str) -> &str {
    match v.find(" ;").or_else(|| v.find("\t;")) {
        Some(i) => v[..i].trim_end(),
        None => v,
    }
}

/// A command line split into its words, quotes and backslashes as a shell has them.
fn split(cmd: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    started = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if started || !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if started || !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// The options of a command: ("--name" or "-n", value) in order; "--name=value", "--name value"
/// and "-nvalue" alike. `takes` names the options that take a value.
fn options(args: &[String], takes: &[&str]) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some((k, v)) = a.split_once('=').filter(|(k, _)| k.starts_with("--")) {
            out.push((k.to_string(), Some(v.to_string())));
        } else if takes.contains(&a.as_str()) {
            out.push((a.clone(), args.get(i + 1).cloned()));
            i += 1;
        } else if a.len() > 2 && a.starts_with('-') && !a.starts_with("--") && takes.contains(&&a[..2]) {
            out.push((a[..2].to_string(), Some(a[2..].to_string())));
        } else {
            out.push((a.clone(), None));
        }
        i += 1;
    }
    out
}

fn program_of(args: &[String]) -> &str {
    args.first().map(|p| p.rsplit('/').next().unwrap_or(p)).unwrap_or("")
}

const AUDIOENC_TAKES: &[&str] = &[
    "--dabpsy",
    "--dabmode",
    "-i",
    "--input",
    "-d",
    "--device",
    "-j",
    "--jack",
    "-v",
    "--vlc-uri",
    "-G",
    "--gst-uri",
    "--gst-pipeline",
    "-V",
    "-L",
    "--vlc-opt",
    "-b",
    "--bitrate",
    "-r",
    "--rate",
    "-c",
    "--channels",
    "-g",
    "--gain",
    "-B",
    "--bandwidth",
    "-p",
    "--pad",
    "-P",
    "--pad-socket",
    "-o",
    "--output",
    "-e",
    "--edi",
    "-s",
    "--silence",
    "-w",
    "--write-icy-text",
    "-l",
    "--level",
    "-T",
    "--timestamp-delay",
    "-k",
    "--secret-key",
    "--identifier",
    "--stats",
    "-S",
    "--fifo-silence",
    "--startup-check",
    "--decode",
    "-f",
    "--format",
    "-W",
    "--write-icy-text-dl-plus",
    "-C",
    "--vlc-cache",
];

const PADENC_TAKES: &[&str] = &[
    "-d",
    "--dir",
    "-s",
    "--sleep",
    "-t",
    "--dls",
    "-p",
    "--pad",
    "-c",
    "--charset",
    "-o",
    "--output",
    "-l",
    "--label",
    "-L",
    "--label-ins",
    "-I",
    "--item-state",
    "-m",
    "--max-slide-size",
    "-f",
    "--fifo",
    "-X",
    "--dl-plus",
];

struct Pad {
    program: String,
    dls_files: Vec<String>,
    label_s: Option<u32>,
    others: BTreeMap<String, String>,
    skipped: Vec<String>,
}

fn padenc(p: &Program) -> (Option<String>, Pad) {
    let mut socket = None;
    let mut pad = Pad { program: p.name.clone(), dls_files: Vec::new(), label_s: None, others: BTreeMap::new(), skipped: Vec::new() };
    for (k, v) in options(&p.args[1..], PADENC_TAKES) {
        match (k.as_str(), v) {
            ("-o" | "--output", Some(v)) => socket = Some(v),
            ("-t" | "--dls", Some(v)) => pad.dls_files.push(v),
            ("-l" | "--label", Some(v)) => pad.label_s = v.parse().ok(),
            ("-d" | "--dir", Some(v)) => {
                pad.others.insert("slides_dir".into(), v);
            }
            ("-s" | "--sleep", Some(v)) => {
                pad.others.insert("slides_every_s".into(), v);
            }
            // how odr-padenc sends: DABforge has its own
            ("-L" | "--label-ins" | "-c" | "--charset" | "-p" | "--pad" | "-e" | "--erase" | "-R" | "--raw-slides" | "-C" | "--raw-dls" | "-r" | "--remove-dls" | "-v" | "--verbose", _) => {}
            (k, v) => pad.skipped.push(v.map(|v| format!("{k} {v}")).unwrap_or_else(|| k.to_string())),
        }
    }
    (socket, pad)
}

fn source_id(name: &str) -> String {
    let id = ["odr-audioencoder-", "odr-audioenc-", "audioencoder-", "audioenc-", "enc-"].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name);
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' }).collect()
}

pub fn import_supervisor(text: &str, config: &mut Config, notes: &mut Vec<String>) -> Result<(), String> {
    let progs = programs(text);
    if progs.is_empty() {
        return Err("supervisor: no [program:…] with a command".into());
    }
    // the padenc of each PAD socket
    let mut pads: BTreeMap<String, Pad> = BTreeMap::new();
    for p in &progs {
        match program_of(&p.args) {
            "odr-padenc" => {
                let (socket, pad) = padenc(p);
                match socket {
                    Some(s) => {
                        pads.insert(s, pad);
                    }
                    None => notes.push(format!("{}: odr-padenc without --output, not imported", p.name)),
                }
            }
            "odr-audioenc" => {}
            "odr-dabmux" => notes.push(format!("{}: the mux itself, DABforge runs it now", p.name)),
            "odr-dabmod" => notes.push(format!("{}: a modulator, not imported (DABforge feeds one by its outputs)", p.name)),
            other => notes.push(format!("{}: {other} is not an encoder, not imported", p.name)),
        }
    }

    let mut used_pads = Vec::new();
    for p in progs.iter().filter(|p| program_of(&p.args) == "odr-audioenc") {
        let id = source_id(&p.name);
        let mut out = EncoderOutput {
            id: "main".into(),
            codec: Codec::Auto,
            bitrate: 0,
            sample_rate: None,
            pad_len: 0,
            gain_db: None,
            bandwidth_hz: None,
            mp2_psy: None,
            mp2_mode: None,
            dls: None,
            sls: None,
            pad_socket: None,
            vars: Default::default(),
        };
        let mut inputs = Vec::new();
        let mut zmq_out = Vec::new();
        let mut edi_out = Vec::new();
        let mut socket = None;
        let mut icy = false;
        let mut mono = false;
        let mut skipped = Vec::new();
        for (k, v) in options(&p.args[1..], AUDIOENC_TAKES) {
            let num = || v.as_deref().and_then(|v| v.trim().parse::<f64>().ok());
            match k.as_str() {
                "-i" | "--input" | "-v" | "--vlc-uri" | "-G" | "--gst-uri" => inputs.extend(v.map(|v| mask_credentials(&v))),
                "-d" | "--device" | "-j" | "--jack" | "--gst-pipeline" => skipped.push(format!("{k} {} (only streams and files are inputs here)", v.unwrap_or_default())),
                "-b" | "--bitrate" => out.bitrate = num().unwrap_or(0.0) as u32,
                "-r" | "--rate" => out.sample_rate = num().map(|n| n as u32),
                "-c" | "--channels" => mono = num() == Some(1.0),
                "--dabpsy" => out.mp2_psy = num().map(|n| n as u8),
                "--dabmode" => {
                    out.mp2_mode = match v.as_deref().map(str::trim) {
                        Some("s") => Some(Mp2Mode::Stereo),
                        Some("j") => Some(Mp2Mode::Joint),
                        Some("d") => Some(Mp2Mode::Dual),
                        Some("m") => Some(Mp2Mode::Mono),
                        _ => None,
                    }
                }
                "-g" | "--gain" => out.gain_db = num().map(|n| n as f32),
                "-B" | "--bandwidth" => out.bandwidth_hz = num().map(|n| n as u32),
                "-p" | "--pad" => out.pad_len = num().unwrap_or(0.0) as u16,
                "-P" | "--pad-socket" => socket = v,
                "-o" | "--output" => zmq_out.extend(v),
                "-e" | "--edi" => edi_out.extend(v),
                "--aaclc" => out.codec = Codec::AacLc,
                "--sbr" => out.codec = Codec::HeAacV1,
                "--ps" => out.codec = Codec::HeAacV2,
                "-D" | "--dab" => out.codec = Codec::Mp2,
                "-w" | "--write-icy-text" | "-W" | "--write-icy-text-dl-plus" => icy = true,
                // how the old encoder ran: DABforge does these its own way
                "--drift-comp" | "-A" | "--no-afterburner" | "-s" | "--silence" | "--stats" | "-l" | "--level" | "-T" | "--timestamp-delay" | "--identifier" | "-k" | "--secret-key" | "-S"
                | "--fifo-silence" | "--startup-check" | "-C" | "--vlc-cache" | "-V" | "-L" | "--vlc-opt" | "--restart" | "-R" => {}
                other => skipped.push(v.map(|v| format!("{other} {v}")).unwrap_or_else(|| other.to_string())),
            }
        }
        // MP2 is encoded in mono as odr-audioenc does it: with -c 1 (or --dabmode m)
        if mono {
            if out.codec == Codec::Mp2 {
                out.mp2_mode = Some(Mp2Mode::Mono);
            } else {
                skipped.push("-c 1 (mono: DAB+ is encoded in stereo here)".into());
            }
        }
        if out.codec != Codec::Mp2 {
            out.mp2_psy = None;
            out.mp2_mode = None;
        }
        if out.bitrate == 0 {
            notes.push(format!("{}: no --bitrate, not imported", p.name));
            continue;
        }
        // the texts and slides of DABforge need room in the frames, as odr-audioenc's default
        if out.pad_len == 0 {
            out.pad_len = 40;
        }

        // bound to the sub-channel its output feeds: one fed by ZMQ keeps taking it from the old
        // encoder until that is stopped; one fed by EDI is encoded here from now on
        let mut bound = false;
        for (target, zmq) in zmq_out.iter().map(|t| (t, true)).chain(edi_out.iter().map(|t| (t, false))) {
            let port = port_of(target);
            let mut this = false;
            for mux in &mut config.muxes {
                for s in &mut mux.subchannels {
                    let uri = match &s.input {
                        Input::Zmq { uri, .. } | Input::Edi { uri } => uri.clone(),
                        _ => continue,
                    };
                    if port.is_none() || port_of(&uri) != port || !local(target) {
                        continue;
                    }
                    if s.bitrate != out.bitrate {
                        notes.push(format!("{}: encoder {} kbps, sub-channel {} {} kbps", p.name, out.bitrate, s.id, s.bitrate));
                    }
                    let external = (zmq && matches!(s.input, Input::Zmq { .. })).then_some(uri);
                    if external.is_none() {
                        notes.push(format!("{}: sub-channel {} is encoded by DABforge from now on: stop the program in Supervisor when you apply", p.name, s.id));
                    }
                    s.input = Input::Encoder { output: format!("{id}/main"), external_zmq: external };
                    this = true;
                }
            }
            if !this {
                notes.push(format!("{}: {} {target}: no sub-channel of the mux takes it (a mux elsewhere? give it the station in Exchange)", p.name, if zmq { "ZMQ" } else { "EDI" }));
            }
            bound |= this;
        }
        if !bound && zmq_out.is_empty() && edi_out.is_empty() {
            notes.push(format!("{}: no --output or --edi", p.name));
        }
        let external = config.muxes.iter().flat_map(|m| &m.subchannels).any(|s| matches!(&s.input, Input::Encoder { output, external_zmq: Some(_) } if *output == format!("{id}/main")));

        // its text from the padenc of its PAD socket
        let mut dls = Dls { dl_plus: true, ..Default::default() };
        if let Some(pad) = socket.as_deref().and_then(|s| pads.get(s)) {
            used_pads.push(socket.clone().unwrap_or_default());
            let mut files = pad.dls_files.iter();
            dls.file = files.next().cloned();
            for (n, f) in files.enumerate() {
                dls.legacy.insert(format!("dls_file_{}", n + 2), f.clone());
            }
            if pad.dls_files.len() > 1 {
                dls.rotate_s = pad.label_s;
                notes.push(format!("{}: more than one --dls file; the first is the text, the others are kept as legacy", pad.program));
            }
            for (k, v) in &pad.others {
                dls.legacy.insert(k.clone(), v.clone());
            }
            if pad.others.contains_key("slides_dir") {
                notes.push(format!("{}: the slides of {} are drawn here now (choose a look in Slides); its slide folder is kept as legacy", pad.program, pad.others["slides_dir"]));
            }
            if !pad.skipped.is_empty() {
                notes.push(format!("{}: options not imported: {}", pad.program, pad.skipped.join(" ")));
            }
        } else if let Some(s) = &socket {
            notes.push(format!("{}: no odr-padenc serves the PAD socket {s}", p.name));
        }
        // an old encoder that keeps running asks DABforge for its PAD at the same socket
        if external {
            out.pad_socket = socket.clone();
        }
        out.dls = Some(dls);
        if !skipped.is_empty() {
            notes.push(format!("{}: options not imported: {}", p.name, skipped.join(" ")));
        }
        config.sources.push(Source { id, inputs, delay_ms: None, retime: false, now_playing: icy.then_some(NowPlaying::Icy), loudness_auto: false, outputs: vec![out] });
    }
    for (s, pad) in &pads {
        if !used_pads.contains(s) {
            notes.push(format!("{}: no odr-audioenc takes the PAD of {s}, not imported", pad.program));
        }
    }
    Ok(())
}

/// An address on this machine: a sub-channel of the mux here can take it.
fn local(target: &str) -> bool {
    let host = target.split("://").nth(1).unwrap_or(target);
    let host = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host).trim_start_matches('[').trim_end_matches(']');
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "*" | "0.0.0.0" | "" | "odr-dabmux") || host.starts_with("127.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::muxconf::import_mux;

    const MUX: &str = r#"
ensemble {
    id 0x8FFF
    ecc 0xE3
    label "MPBNL DAB"
    shortlabel "MPBNL"
}
services {
    srv-radio1 {
        id 0x8F01
        label "MPB Radio 1"
    }
}
subchannels {
    sub-radio1 {
        type dabplus
        inputproto edi
        inputuri "tcp://0.0.0.0:9001"
        bitrate 128
        id 1
        protection 3
    }
}
components {
    comp-radio1 {
        service srv-radio1
        subchannel sub-radio1
    }
}
outputs {
    zmq "zmq+tcp://*:18081"
    throttle "simul://"
}
"#;

    const SUPERVISOR: &str = r#"
# P01
[program:odr-padencoder-radio1]
command=/usr/local/bin/odr-padenc
 --dir=/home/ryan/dab/mot/P01/slide/
 --sleep=7
 --dls=/home/ryan/dab/mot/P01/INFO.dls
 --output=radio1
 --label=12
 --label-ins=1200
autostart=true
autorestart=true
priority=10
user=ryan
redirect_stderr=true
stdout_logfile=/var/log/supervisor/odr-padencoder-radio1.log

# P01
[program:odr-audioencoder-radio1]
command=/usr/local/bin/odr-audioenc
 --gst-uri=https://user:pw@streaming.example.invalid/mpbnl/radio1.flac
 --drift-comp
 --silence=60
 --bitrate=128
 --rate=48000
 --channels=2
 --no-afterburner
 --pad=34
 --pad-socket=radio1
 -e tcp://127.0.0.1:9001
 -o tcp://far.example.invalid:2491
 --stats=/var/tmp/P01.stats
autostart=true
stdout_logfile_backups=2
"#;

    #[test]
    fn mp2_with_its_psy_model_and_mode() {
        let mut notes = Vec::new();
        let mux = import_mux(MUX, "main", &mut notes).unwrap();
        let mut cfg = Config { muxes: vec![mux], ..Default::default() };
        let text = "[program:enc-one]\ncommand=odr-audioenc -i in.wav -D --dabpsy=3 -c 1 -b 128 -e tcp://127.0.0.1:9001\n";
        import_supervisor(text, &mut cfg, &mut notes).unwrap();
        let out = &cfg.sources[0].outputs[0];
        assert_eq!((out.codec, out.mp2_psy, out.mp2_mode), (Codec::Mp2, Some(3), Some(Mp2Mode::Mono)));
        let text = "[program:enc-two]\ncommand=odr-audioenc -i in.wav -D --dabmode s -b 128 -e tcp://127.0.0.1:9002\n";
        import_supervisor(text, &mut cfg, &mut notes).unwrap();
        assert_eq!(cfg.sources[1].outputs[0].mp2_mode, Some(Mp2Mode::Stereo));
    }

    #[test]
    fn splits_like_a_shell() {
        assert_eq!(split(r#"a "b c" 'd e' f\ g"#), ["a", "b c", "d e", "f g"]);
        assert!(looks_like(SUPERVISOR));
        assert!(!looks_like("services:\n  a: {}\n"));
    }

    #[test]
    fn imports_encoders_and_their_pad() {
        let mut notes = Vec::new();
        let mux = import_mux(MUX, "main", &mut notes).unwrap();
        let mut cfg = Config { muxes: vec![mux], ..Default::default() };
        import_supervisor(SUPERVISOR, &mut cfg, &mut notes).unwrap();
        let src = &cfg.sources[0];
        assert_eq!(src.id, "radio1");
        assert_eq!(src.inputs, ["https://***@streaming.example.invalid/mpbnl/radio1.flac"]);
        let out = &src.outputs[0];
        assert_eq!((out.bitrate, out.sample_rate, out.pad_len), (128, Some(48000), 34));
        let dls = out.dls.as_ref().unwrap();
        assert_eq!(dls.file.as_deref(), Some("/home/ryan/dab/mot/P01/INFO.dls"));
        assert_eq!(dls.legacy.get("slides_dir").map(String::as_str), Some("/home/ryan/dab/mot/P01/slide/"));
        // fed by EDI: encoded here now
        assert_eq!(cfg.muxes[0].subchannels[0].input, Input::Encoder { output: "radio1/main".into(), external_zmq: None });
        assert_eq!(out.pad_socket, None);
        assert!(notes.iter().any(|n| n.contains("far.example.invalid")), "{notes:?}");
    }
}
