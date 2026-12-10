//! Checks of a whole config: ids, labels, capacity, references between parts and port clashes.

use std::collections::{HashMap, HashSet};

use crate::{band, cu, port_of, Codec, Config, Dls, Give, Input, Mux, Output, Profile, Sls, SubchannelKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub level: Level,
    /// Where in the config, e.g. "mux main / subchannel news".
    pub place: String,
    pub message: String,
}

#[derive(Default)]
struct Check {
    issues: Vec<Issue>,
    /// listening port -> who uses it
    ports: HashMap<u16, String>,
}

impl Check {
    fn error(&mut self, place: &str, message: impl Into<String>) {
        self.issues.push(Issue { level: Level::Error, place: place.to_string(), message: message.into() });
    }

    fn warning(&mut self, place: &str, message: impl Into<String>) {
        self.issues.push(Issue { level: Level::Warning, place: place.to_string(), message: message.into() });
    }

    /// Names in braces in the texts that are no variable: they go on air as they are written.
    fn variables(&mut self, place: &str, dls: Option<&Dls>, sls: Option<&Sls>) {
        let mut names: Vec<String> = dls.map(crate::vars::named_in).into_iter().chain(sls.map(crate::vars::named_in)).flatten().collect();
        names.sort();
        names.dedup();
        for n in names.iter().filter(|n| !crate::vars::TEXT_VARS.iter().any(|(k, _)| k == n)) {
            let known: Vec<String> = crate::vars::TEXT_VARS.iter().map(|(k, _)| format!("{{{k}}}")).collect();
            self.warning(place, format!("its texts name {{{n}}}, which is no variable and goes on air as it is written (there are {})", known.join(", ")));
        }
    }

    fn port(&mut self, place: &str, addr: &str) {
        let Some(port) = port_of(addr) else {
            self.error(place, format!("'{addr}' has no port"));
            return;
        };
        if let Some(other) = self.ports.get(&port).cloned() {
            self.error(place, format!("port {port} is already used by {other}"));
        } else {
            self.ports.insert(port, place.to_string());
        }
    }

    fn unique<'a>(&mut self, place: &str, what: &str, ids: impl Iterator<Item = &'a str>) {
        let mut seen = HashSet::new();
        for id in ids {
            if id.is_empty() {
                self.error(place, format!("a {what} has an empty id"));
            } else if !seen.insert(id) {
                self.error(place, format!("{what} id '{id}' is used twice"));
            }
        }
    }

    fn labels(&mut self, place: &str, label: &str, short: &str) {
        if !label_ok(label, 16) {
            self.error(place, format!("label '{label}' must have 1..16 characters"));
        }
        if !label_ok(short, 8) {
            self.error(place, format!("short label '{short}' must have 1..8 characters"));
        } else if !short_label_ok(label, short) {
            self.error(place, format!("short label '{short}' must be made of characters of '{label}', in order"));
        }
    }
}

pub fn label_ok(label: &str, max: usize) -> bool {
    (1..=max).contains(&label.chars().count())
}

/// The short label is sent as a mask over the label, so its characters must appear in the label in order.
pub fn short_label_ok(label: &str, short: &str) -> bool {
    let mut rest = label.chars();
    short.chars().all(|c| rest.any(|l| l == c))
}

/// Whether a stream address is an HLS playlist (.m3u8), as far as the address tells.
pub fn is_hls(address: &str) -> bool {
    address.split(['?', '#']).next().unwrap_or("").trim().to_ascii_lowercase().ends_with(".m3u8")
}

/// What is said of an HLS input: it works, and it is not a good one for DAB.
pub const HLS_WARNING: &str =
    "is HLS, not a recommended input for DAB: it runs 10 to 30 s behind live and comes in segments, and one that comes late is a gap on air; take an Icecast stream of the station when there is one";

/// Capacity used by a mux in CU; sub-channels with an invalid size count as 0 (validate reports them).
pub fn cu_used(mux: &Mux) -> u32 {
    mux.subchannels.iter().filter_map(|s| cu::size_cu(s.bitrate, s.protection).ok()).sum()
}

/// What the config names that is not there on this machine, as warnings: files (logos, fonts,
/// the file of texts; a slide is drawn without a logo it cannot read, and nothing else would
/// tell) and variables of the environment that stream addresses take in as `${NAME}`. Apart
/// from `validate`, which looks at the config alone.
pub fn missing_files(cfg: &Config) -> Vec<Issue> {
    let mut out: Vec<Issue> = Vec::new();
    let inputs = cfg.stations.iter().map(|s| (format!("station {}", s.label), &s.inputs)).chain(cfg.sources.iter().map(|s| (format!("source {}", s.id), &s.inputs)));
    for (place, list) in inputs {
        for address in list {
            let mut rest = address.as_str();
            while let Some((_, after)) = rest.split_once("${") {
                let Some((name, tail)) = after.split_once('}') else { break };
                if std::env::var(name).is_err() {
                    out.push(Issue { level: Level::Warning, place: place.clone(), message: format!("the stream address takes {name} from the environment DABforge runs in, and it is not set there") });
                }
                rest = tail;
            }
        }
    }
    let mut check = |place: &str, what: &str, path: Option<&String>| {
        let Some(p) = path.map(|p| p.trim()).filter(|p| !p.is_empty()) else { return };
        if !std::path::Path::new(p).is_file() {
            let message = format!("{what} {p}: there is no such file here");
            if !out.iter().any(|i| i.place == place && i.message == message) {
                out.push(Issue { level: Level::Warning, place: place.to_string(), message });
            }
        }
    };
    let mut look = |place: &str, dls: Option<&Dls>, sls: Option<&Sls>| {
        if let Some(s) = sls {
            check(place, "logo", s.logo.as_ref());
            check(place, "wide logo", s.logo_wide.as_ref());
            check(place, "wordmark", s.wordmark.as_ref());
            // a font is a built-in name or a file
            for f in [&s.font_artist, &s.font_song, &s.font_label] {
                check(place, "font", f.as_ref().filter(|f| f.contains('/') || f.ends_with(".ttf") || f.ends_with(".otf")));
            }
        }
        if let Some(d) = dls {
            check(place, "texts file", d.texts_file.as_ref());
        }
    };
    for st in &cfg.stations {
        look(&format!("station {}", st.label), st.dls.as_ref(), st.sls.as_ref());
    }
    for src in &cfg.sources {
        for o in &src.outputs {
            look(&format!("source {} output {}", src.id, o.id), o.dls.as_ref(), o.sls.as_ref());
        }
    }
    for m in &cfg.muxes {
        for s in &m.services {
            look(&format!("mux {} service {}", m.id, if s.id.is_empty() { s.station.as_deref().unwrap_or("") } else { &s.id }), s.dls.as_ref(), s.sls.as_ref());
        }
    }
    // the receiver DABforge starts itself: its program has to be on this machine
    if let Some(p) = cfg.preview.as_ref().filter(|p| p.url.as_deref().is_none_or(|u| u.trim().is_empty())) {
        let program = p.magicdab.trim();
        if !std::path::Path::new(program).is_file() {
            out.push(Issue {
                level: Level::Warning,
                place: "listening".into(),
                message: format!("listening is switched on, but the receiver's program {program} is not on this machine: it stays off until the program is there (an install without MagicDAB)"),
            });
        }
    }
    out
}

pub fn validate(cfg: &Config) -> Vec<Issue> {
    let mut c = Check::default();
    if let Some(l) = &cfg.loudness {
        for (what, ok, range) in [
            ("target", (-40.0..=-5.0).contains(&l.target_lufs), "between -40 and -5 LUFS"),
            ("range", (0.0..=20.0).contains(&l.max_db), "0 to 20 dB"),
            ("pace", (0.05..=10.0).contains(&l.rate_db_per_min), "0.05 to 10 dB a minute"),
            ("window", (60..=3600).contains(&l.window_s), "60 to 3600 seconds"),
        ] {
            if !ok {
                c.error("loudness", format!("{what}: {range}"));
            }
        }
    }
    // stations, and the services that carry them
    c.unique("config", "station", cfg.stations.iter().map(|s| s.id.as_str()));
    let mut station_sids = HashMap::new();
    for st in &cfg.stations {
        let place = format!("station {}", st.label);
        c.labels(&place, &st.label, &st.short_label);
        if st.inputs.is_empty() {
            c.warning(&place, "no stream");
        }
        for (i, _) in st.inputs.iter().enumerate().filter(|(_, a)| is_hls(a)) {
            c.warning(&place, format!("{} {HLS_WARNING}", if i == 0 { "the stream".to_string() } else { format!("backup {i}") }));
        }
        c.variables(&place, st.dls.as_ref(), st.sls.as_ref());
        if let Some(sid) = st.sid {
            if sid.0 == 0 {
                c.error(&place, "SId must not be 0");
            }
            if let Some(other) = station_sids.insert(sid, &st.label) {
                c.warning(&place, format!("SId {sid} is also the one of {other}: they must not go out in the same mux"));
            }
        }
        if st.pty.is_some_and(|p| p > 31) {
            c.error(&place, "PTY must be 0..31");
        }
        for f in &st.fm {
            if !(87.5..=108.0).contains(&f.mhz) {
                c.error(&place, format!("FM frequency {} MHz is outside 87.5..108", f.mhz));
            }
            if f.pi.is_some_and(|p| p.0 == 0 || p.0 > 0xFFFF) {
                c.error(&place, "RDS PI must be 4 hex digits, not 0");
            }
        }
        for a in &st.also_on {
            if !cfg.other_muxes.iter().any(|o| o.id == a.mux) {
                c.error(&place, format!("other mux '{}' does not exist", a.mux));
            }
        }
    }
    c.unique("config", "other mux", cfg.other_muxes.iter().map(|o| o.id.as_str()));
    for o in &cfg.other_muxes {
        if o.channel.as_deref().is_some_and(|ch| band::channel_khz(ch).is_none()) {
            c.error(&format!("other mux {}", o.label), format!("'{}' is not a Band III channel (5A..13F)", o.channel.as_deref().unwrap_or_default()));
        }
    }
    for m in &cfg.muxes {
        if m.channel.as_deref().is_some_and(|ch| band::channel_khz(ch).is_none()) {
            c.error(&format!("mux {}", m.label), format!("'{}' is not a Band III channel (5A..13F)", m.channel.as_deref().unwrap_or_default()));
        }
    }
    for m in &cfg.muxes {
        if let Some(e) = m.engine.as_deref().filter(|e| !matches!(*e, "odr" | "builtin")) {
            c.error(&format!("mux {}", m.label), format!("engine '{e}': \"odr\" (ODR-DabMux) or \"builtin\""));
        }
        for s in m.services.iter().filter(|s| s.station.is_some()) {
            let name = s.station.as_deref().unwrap_or_default();
            let place = format!("mux {} / station {name}", m.label);
            match cfg.stations.iter().find(|x| x.id == name) {
                None => c.error(&place, format!("station '{name}' does not exist")),
                Some(st) if st.sid.is_none() && s.sid.0 == 0 => c.error(&place, "no SId: set it at the station"),
                Some(_) => {}
            }
            if s.bitrate.is_none() {
                c.warning(&place, "no bitrate set, 96 kbps is taken");
            }
            if let Some(k) = s.pad_kbps {
                if !(1..=64).contains(&k) {
                    c.error(&place, format!("PAD {k} kbps: 1 to 64 (usual: 4, 8 or 16)"));
                } else if s.pad_len.is_some() {
                    c.warning(&place, format!("pad_len and pad_kbps both set: pad_len ({} bytes) is taken", s.pad_len.unwrap_or_default()));
                }
            }
            c.variables(&place, s.dls.as_ref(), s.sls.as_ref());
            // a text that names the channel says nothing where the mux has none
            let st = cfg.stations.iter().find(|x| x.id == name);
            let names: Vec<String> = [s.dls.as_ref().or(st.and_then(|x| x.dls.as_ref())).map(crate::vars::named_in), s.sls.as_ref().or(st.and_then(|x| x.sls.as_ref())).map(crate::vars::named_in)]
                .into_iter()
                .flatten()
                .flatten()
                .collect();
            if m.channel.as_deref().is_none_or(|ch| ch.trim().is_empty()) {
                if let Some(n) = names.iter().find(|n| *n == "channel" || *n == "frequency") {
                    c.warning(&place, format!("its texts name {{{n}}}, and the mux has no channel set: nothing stands there on air"));
                }
            }
        }
    }
    // the rest is checked on the form that runs
    // from here on the config with its stations lowered; `written` is the one as it is written
    let written = cfg;
    let low = cfg.lowered();
    let cfg = &low;
    c.port("web", &cfg.web.listen);

    // encoder outputs, "source/output" -> bitrate
    c.unique("config", "source", cfg.sources.iter().map(|s| s.id.as_str()));
    let mut outputs: HashMap<String, u32> = HashMap::new();
    for s in &cfg.sources {
        let place = format!("source {}", s.id);
        c.unique(&place, "output", s.outputs.iter().map(|o| o.id.as_str()));
        if s.inputs.is_empty() {
            c.warning(&place, "no inputs");
        }
        for (i, _) in s.inputs.iter().enumerate().filter(|(_, a)| is_hls(a)) {
            c.warning(&place, format!("{} {HLS_WARNING}", if i == 0 { "the stream".to_string() } else { format!("backup {i}") }));
        }
        for o in &s.outputs {
            let oplace = format!("{place} / output {}", o.id);
            if o.codec == Codec::Mp2 {
                if !(32..=384).contains(&o.bitrate) {
                    c.error(&oplace, format!("MP2 bitrate {} is outside 32..384 kbps", o.bitrate));
                }
            } else if o.bitrate == 0 || o.bitrate % 8 != 0 || o.bitrate > 192 {
                c.error(&oplace, format!("DAB+ bitrate {} must be a multiple of 8 up to 192 kbps", o.bitrate));
            }
            if o.pad_len > 196 {
                c.error(&oplace, format!("PAD {} bytes, max 196", o.pad_len));
            }
            match (o.codec, o.sample_rate) {
                (_, None) => {}
                (Codec::Mp2, Some(r)) if r != 48_000 => c.error(&oplace, format!("MP2 is encoded at 48 kHz here, not {r} Hz")),
                (Codec::Mp2, _) => {}
                (_, Some(r)) if r != 48_000 && r != 32_000 => c.error(&oplace, format!("DAB+ is encoded at 48 or 32 kHz, not {r} Hz")),
                _ => {}
            }
            if o.mp2_psy.is_some_and(|p| p > 3) {
                c.error(&oplace, "the psychoacoustic model of MP2 is 0..3");
            }
            if o.codec != Codec::Mp2 && (o.mp2_psy.is_some() || o.mp2_mode.is_some()) {
                c.warning(&oplace, "psychoacoustic model and channel mode are for MP2 only: not used with DAB+");
            }
            outputs.insert(format!("{}/{}", s.id, o.id), o.bitrate);
        }
    }

    c.unique("config", "mux", cfg.muxes.iter().map(|m| m.id.as_str()));
    for m in &cfg.muxes {
        let place = format!("mux {}", m.id);
        // one encoder may feed several muxes, not two sub-channels of one
        let mut used_outputs: HashSet<&str> = HashSet::new();
        if m.eid.0 == 0 || m.eid.0 > 0xFFFF {
            c.error(&place, format!("EId {} must be 0x0001..0xFFFF", m.eid));
        }
        if m.ecc.0 > 0xFF {
            c.error(&place, format!("ECC {} must be one byte", m.ecc));
        }
        // stations of other countries: their ECC goes in FIG 0/9, whose extended field holds 25 bytes
        for s in m.services.iter().filter(|s| s.ecc.is_some_and(|e| e.0 > 0xFF)) {
            c.error(&format!("{place} / service {}", s.id), format!("ECC {} must be one byte", s.ecc.unwrap_or_default()));
        }
        // the stations as written (lowered, those beyond the room go as of the mux's country)
        if let Some(wm) = written.muxes.iter().find(|x| x.id == m.id) {
            let foreign = written.foreign_of(wm);
            let pairs: Vec<(u8, u16)> = foreign.iter().map(|(e, s, _)| (*e, *s)).collect();
            let (_, left) = crate::fig0_9_subfields(m.ecc.0 as u8, &pairs);
            let parts = crate::fig0_9_parts(m.ecc.0 as u8, &pairs).len();
            if m.fig0_9_carousel && parts > 1 {
                c.warning(
                    &place,
                    format!(
                        "FIG 0/9 carousel (experimental, not in EN 300 401): the countries of {} stations of other countries in {parts} FIG 0/9 in turn; not tested on radios, checked only with MagicDAB and libdabsdr",
                        foreign.len()
                    ),
                );
            } else if !left.is_empty() {
                let names: Vec<String> = left.iter().filter_map(|(e, sid)| foreign.iter().find(|f| f.1 == *sid).map(|f| format!("{} ({e:02X})", f.2))).collect();
                c.warning(
                    &place,
                    format!(
                        "{} stations of other countries: FIG 0/9 has room for the country of {} of them; radios take {} as of the mux's country (fewer countries, or stations of one country, fit more)",
                        foreign.len(),
                        foreign.len() - left.len(),
                        names.join(", ")
                    ),
                );
            }
        }
        c.labels(&place, &m.label, &m.short_label);
        // only muxes DABforge runs bind their ports
        if m.active {
            if let Some(p) = m.management_port {
                c.port(&format!("{place} management"), &format!(":{p}"));
            }
        }

        // sub-channels
        c.unique(&place, "subchannel", m.subchannels.iter().map(|s| s.id.as_str()));
        let mut subch_ids = HashSet::new();
        for s in &m.subchannels {
            let splace = format!("{place} / subchannel {}", s.id);
            if s.subch_id > 63 {
                c.error(&splace, format!("SubChId {} must be 0..63", s.subch_id));
            } else if !subch_ids.insert(s.subch_id) {
                c.error(&splace, format!("SubChId {} is used twice", s.subch_id));
            }
            if let Err(e) = cu::size_cu(s.bitrate, s.protection) {
                c.error(&splace, e);
            }
            if s.kind == SubchannelKind::DabPlus && s.protection.profile == Profile::Uep {
                c.error(&splace, "DAB+ needs EEP protection");
            }
            if s.kind == SubchannelKind::DabPlus && s.protection.profile == Profile::EepA && s.protection.level == 1 && s.bitrate > 160 {
                c.warning(&splace, format!("{} kbps with protection 1-A: some radios do not play a station above 160 kbps at this protection", s.bitrate));
            }
            match &s.input {
                Input::Encoder { output, external_zmq } => {
                    match outputs.get(output) {
                        None => c.error(&splace, format!("encoder output '{output}' does not exist")),
                        Some(&b) if b != s.bitrate => c.error(&splace, format!("encoder output '{output}' is {b} kbps, the sub-channel {} kbps", s.bitrate)),
                        Some(_) => {}
                    }
                    if !used_outputs.insert(output.as_str()) {
                        c.warning(&splace, format!("encoder output '{output}' feeds another sub-channel of this mux too"));
                    }
                    if let (Some(uri), true) = (external_zmq, m.active) {
                        c.port(&splace, uri);
                    }
                }
                Input::Zmq { uri, .. } if m.active => c.port(&splace, uri),
                Input::Zmq { .. } => {}
                Input::Take { take } => match cfg.partners.iter().flat_map(|p| &p.takes).find(|t| &t.id == take) {
                    None => c.error(&splace, format!("no partner gives a station '{take}'")),
                    Some(t) if t.bitrate != s.bitrate => c.error(&splace, format!("'{take}' comes at {} kbps, the sub-channel is {} kbps", t.bitrate, s.bitrate)),
                    Some(_) => {}
                },
                Input::Edi { uri } if m.active => c.port(&splace, uri),
                Input::Edi { .. } => {}
                Input::File { .. } => {}
                Input::Spi { .. } => {
                    if !(8..=64).contains(&s.bitrate) || s.bitrate % 8 != 0 {
                        c.error(&splace, "the programme guide takes 8 to 64 kbps, in steps of 8");
                    }
                }
                Input::Journaline { packet_len, feeds, .. } => {
                    if ![24, 48, 72, 96].contains(packet_len) {
                        c.error(&splace, "Journaline packet_len must be 24, 48, 72 or 96");
                    }
                    if feeds.is_empty() {
                        c.warning(&splace, "Journaline without feeds");
                    }
                    if !matches!(s.kind, SubchannelKind::Packet | SubchannelKind::EnhancedPacket) {
                        c.error(&splace, "Journaline needs a packet mode sub-channel");
                    }
                }
            }
        }
        let used = cu_used(m);
        if used > cu::CU_PER_CIF {
            c.error(&place, format!("{used} CU used, the mux has {}", cu::CU_PER_CIF));
        }
        if let Some(g) = &m.silence_guard {
            if g.sources.is_empty() {
                c.error(&place, "the silence guard watches no source");
            }
            for s in &g.sources {
                if !cfg.sources.iter().any(|x| &x.id == s) {
                    c.error(&place, format!("silence guard source '{s}' does not exist"));
                }
            }
        }

        // services and components
        c.unique(&place, "service", m.services.iter().map(|s| s.id.as_str()));
        let mut sids = HashSet::new();
        let mut used_subch: HashMap<&str, usize> = HashMap::new();
        for s in &m.services {
            let splace = format!("{place} / service {}", s.id);
            if !sids.insert(s.sid) {
                c.error(&splace, format!("SId {} is used twice", s.sid));
            }
            c.labels(&splace, &s.label, &s.short_label);
            if s.pty.is_some_and(|p| p > 31) {
                c.error(&splace, "PTY must be 0..31");
            }
            if s.components.is_empty() {
                c.warning(&splace, "no components");
            }
            let mut audio = false;
            let mut here = HashSet::new();
            for comp in &s.components {
                match m.subchannels.iter().find(|x| x.id == comp.subchannel) {
                    None => c.error(&splace, format!("sub-channel '{}' does not exist", comp.subchannel)),
                    Some(sub) => {
                        audio |= sub.kind.is_audio();
                        *used_subch.entry(sub.id.as_str()).or_default() += 1;
                        // a component may be shared by several services (EN 300 401, 6.3.1), but
                        // within one it is there once
                        if !here.insert(sub.id.as_str()) {
                            c.error(&splace, format!("sub-channel '{}' is in it twice", sub.id));
                        }
                    }
                }
            }
            if audio && s.sid.0 > 0xFFFF {
                c.error(&splace, format!("programme service SId {} must be 16 bits", s.sid));
            }
        }
        for s in &m.subchannels {
            // more than one is fine: a component shared by services (a secondary component of
            // one that is the main one of another), as ODR-DabMux allows
            if !used_subch.contains_key(s.id.as_str()) {
                c.warning(&format!("{place} / subchannel {}", s.id), "not used by any service");
            }
        }

        let mut lsns = HashSet::new();
        for l in &m.linkage_sets {
            let lplace = format!("{place} / linkage set {}", l.lsn);
            if l.lsn.0 > 0xFFF {
                c.error(&lplace, "LSN must be 0x000..0xFFF");
            }
            if !lsns.insert((l.lsn.0, l.international)) {
                c.error(&lplace, "LSN is used twice");
            }
            if !m.services.iter().any(|s| s.id == l.key_service) {
                c.error(&lplace, format!("key service '{}' does not exist", l.key_service));
            }
            if l.links.is_empty() {
                c.warning(&lplace, "no links");
            }
        }
        for f in &m.frequency_info {
            if f.frequencies.is_empty() {
                c.warning(&format!("{place} / frequency info {}", f.id), "no frequencies");
            }
        }
        if let Some(t) = m.tai_utc_s.filter(|t| !(1..=100).contains(t)) {
            c.error(&format!("{place} / TAI - UTC"), format!("{t} s: 37 since 2017"));
        }
        for o in m.outputs.iter().filter(|_| m.active) {
            match o {
                Output::EdiTcp { listen } | Output::EtiTcp { listen } => c.port(&format!("{place} output"), listen),
                Output::Zmq { bind, metadata } => {
                    c.port(&format!("{place} output"), bind);
                    if *metadata && !m.tist {
                        c.warning(&format!("{place} output"), "ZMQ metadata carries the TIST: switch tist on");
                    }
                }
                Output::EdiUdp { .. } | Output::File { .. } => {}
            }
        }
        if m.outputs.is_empty() {
            c.warning(&place, "no outputs");
        }
    }
    if cfg.exchange.is_some() {
        c.warning("config", "the [exchange] section is not used: stations go to and come from partners over EDI or ZeroMQ, set in [[partner]]");
    }
    c.unique("config", "partner", cfg.partners.iter().map(|p| p.id.as_str()));
    c.unique("config", "station taken from a partner", cfg.partners.iter().flat_map(|p| &p.takes).map(|t| t.id.as_str()));
    for p in &cfg.partners {
        let name = if p.name.is_empty() { &p.id } else { &p.name };
        for a in &p.allow {
            if crate::partner::parse_allow(a).is_none() {
                c.error(&format!("partner {name}"), format!("'{a}' is not an address (203.0.113.7) or a network (203.0.113.0/24)"));
            }
        }
        let mut given = HashSet::new();
        for g in &p.gives {
            let place = format!("partner {name} / station {}", g.station);
            if !given.insert(g.station.as_str()) {
                c.error(&place, "given to this partner twice");
            }
            // their mux is not known here: what stands for the mux in a text is empty there
            let st = written.stations.iter().find(|s| s.id == g.station);
            if g.dls.as_ref().or(st.and_then(|s| s.dls.as_ref())).is_some_and(crate::vars::differ_by_mux) || g.sls.as_ref().or(st.and_then(|s| s.sls.as_ref())).is_some_and(crate::vars::differ_by_mux)
            {
                c.warning(&place, "its texts name the channel or the mux, and nothing stands there on the partner's mux: give the station texts of its own for this partner");
            }
            c.variables(&place, g.dls.as_ref(), g.sls.as_ref());
            if !outputs.contains_key(&format!("{}/{}", g.station, Give::output_id(&p.id))) {
                c.error(&place, format!("station '{}' does not exist", g.station));
            }
            if cu::size_cu(g.bitrate, "3-A".parse().expect("3-A")).is_err() {
                c.error(&place, format!("{} kbps is not a DAB bitrate (multiples of 8)", g.bitrate));
            }
            match g.protocol.as_deref() {
                None | Some("edi") | Some("zmq") => {}
                Some(x) => c.error(&place, format!("protocol '{x}': it is edi or zmq")),
            }
            match (&g.to, &g.listen) {
                (Some(_), Some(_)) => c.error(&place, "either `to` (DABforge connects) or `listen` (they connect), not both"),
                (None, None) => c.error(&place, "where to: `to` (their mux listens, DABforge connects) or `listen` (they connect)"),
                (Some(to), None) => {
                    if port_of(to).is_none() {
                        c.error(&place, format!("'{to}' has no port"));
                    }
                }
                (None, Some(l)) => {
                    if g.is_zmq() {
                        c.error(&place, "ZeroMQ is sent to a mux that listens: set `to`");
                    }
                    c.port(&place, l);
                }
            }
        }
        for t in &p.takes {
            let place = format!("partner {name} / station {}", t.label);
            c.labels(&place, &t.label, &t.short_label);
            if t.sid.0 == 0 || t.sid.0 > 0xFFFF {
                c.error(&place, "the SId of a programme service is 16 bits and not 0");
            }
            if cu::size_cu(t.bitrate, "3-A".parse().expect("3-A")).is_err() {
                c.error(&place, format!("{} kbps is not a DAB bitrate (multiples of 8)", t.bitrate));
            }
            match (t.protocol(), &t.listen, &t.connect) {
                ("edi", Some(l), None) | ("zmq", Some(l), None) => c.port(&place, l),
                ("edi", None, Some(to)) | ("mux", None, Some(to)) => {
                    if port_of(to).is_none() {
                        c.error(&place, format!("'{to}' has no port"));
                    }
                }
                ("zmq", _, _) => c.error(&place, "ZeroMQ comes to a port that listens here: set `listen`"),
                ("mux", _, _) => c.error(&place, "the EDI of their mux: set `connect` (host:port)"),
                ("edi", Some(_), Some(_)) => c.error(&place, "either `listen` (they connect) or `connect` (DABforge connects), not both"),
                ("edi", None, None) => c.error(&place, "where from: `listen` (their encoder connects) or `connect`"),
                (x, _, _) => c.error(&place, format!("protocol '{x}': it is edi, zmq or mux")),
            }
            for f in &t.fm {
                if !(87.5..=108.0).contains(&f.mhz) {
                    c.error(&place, format!("FM frequency {} MHz is outside 87.5..108", f.mhz));
                }
            }
            for a in &t.also_on {
                if !cfg.other_muxes.iter().any(|o| o.id == a.mux) {
                    c.error(&place, format!("other mux '{}' does not exist", a.mux));
                }
            }
        }
    }
    for m in &cfg.muxes {
        for s in m.services.iter().filter(|s| s.take.is_some()) {
            // only those the lowering could not place stay with `take` set
            c.error(&format!("mux {} / {}", m.label, s.take.as_deref().unwrap_or_default()), "no partner gives this station");
        }
    }
    c.unique("config", "monitor", cfg.monitors.iter().map(|m| m.id.as_str()));
    for m in &cfg.monitors {
        let place = format!("monitor {}", m.id);
        if port_of(&m.edi).is_none() {
            c.error(&place, format!("EDI address '{}' has no port", m.edi));
        }
        if let Some(mux) = &m.mux {
            if !cfg.muxes.iter().any(|x| &x.id == mux) {
                c.error(&place, format!("mux '{mux}' does not exist"));
            }
        }
    }
    c.issues
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
[web]
listen = "0.0.0.0:9090"

[[mux]]
id = "main"
active = true
eid = "0x3001"
ecc = "0xE2"
label = "Test Mux"
short_label = "Test"
management_port = 12720

[[mux.service]]
id = "one"
sid = "0x3101"
label = "Station One"
short_label = "One"
pty = 10

[[mux.service.component]]
subchannel = "one"
user_apps = ["slideshow"]

[[mux.subchannel]]
id = "one"
subch_id = 1
kind = "dabplus"
bitrate = 96
protection = "3-A"
input = { kind = "encoder", output = "one/main" }

[[mux.output]]
kind = "edi_tcp"
listen = "0.0.0.0:13000"

[[source]]
id = "one"
inputs = ["http://example.invalid/stream"]
retime = true

[[source.output]]
id = "main"
codec = "he_aac_v2"
bitrate = 96
gain_db = -3.0

[source.output.dls]
prefix = "Now playing:"
rotate_s = 12
"#;

    fn errors(cfg: &Config) -> Vec<String> {
        validate(cfg).into_iter().filter(|i| i.level == Level::Error).map(|i| i.message).collect()
    }

    #[test]
    fn sample_is_valid_and_round_trips() {
        let cfg = Config::from_toml(SAMPLE).unwrap();
        assert_eq!(errors(&cfg), Vec::<String>::new());
        assert_eq!(cu_used(&cfg.muxes[0]), 72);
        let again = Config::from_toml(&cfg.to_toml().unwrap()).unwrap();
        assert_eq!(cfg, again);
    }

    #[test]
    fn loudness_settings_are_read_with_their_defaults_and_checked() {
        let text = format!("{SAMPLE}\n[loudness]\ntarget_lufs = -12.0\n");
        let mut cfg = Config::from_toml(&text).unwrap();
        let l = cfg.loudness.clone().unwrap();
        assert_eq!((l.target_lufs, l.max_db, l.rate_db_per_min, l.window_s), (-12.0, 6.0, 0.5, 300));
        assert_eq!(errors(&cfg), Vec::<String>::new());
        cfg.loudness.as_mut().unwrap().target_lufs = -60.0;
        assert_eq!(errors(&cfg), ["target: between -40 and -5 LUFS"]);
        let again = Config::from_toml(&cfg.to_toml().unwrap()).unwrap();
        assert_eq!(cfg, again);
    }

    #[test]
    fn an_hls_input_goes_with_a_warning() {
        let mut cfg = Config::from_toml(SAMPLE).unwrap();
        cfg.sources[0].inputs = vec!["http://example.invalid/stream".into(), "https://cdn.example.invalid/live/index.M3U8?token=x".into()];
        assert!(is_hls(&cfg.sources[0].inputs[1]) && !is_hls(&cfg.sources[0].inputs[0]) && !is_hls("http://example.invalid/list.m3u"));
        assert_eq!(errors(&cfg), Vec::<String>::new());
        let hls: Vec<String> = validate(&cfg).into_iter().filter(|i| i.level == Level::Warning && i.message.contains("HLS")).map(|i| i.message).collect();
        assert_eq!(hls.len(), 1, "{hls:?}");
        assert!(hls[0].starts_with("backup 1 is HLS"), "{hls:?}");
    }

    #[test]
    fn finds_problems() {
        let mut cfg = Config::from_toml(SAMPLE).unwrap();
        let m = &mut cfg.muxes[0];
        m.subchannels[0].bitrate = 192;
        m.subchannels[0].protection = "1-A".parse().unwrap();
        let mut big = m.subchannels[0].clone();
        big.id = "two".into();
        big.subch_id = 1;
        big.input = Input::Zmq { uri: "tcp://*:13000".into(), buffer: None, prebuffer: None };
        m.subchannels.push(big.clone());
        big.id = "three".into();
        big.subch_id = 3;
        big.bitrate = 200;
        big.input = Input::Zmq { uri: "tcp://*:9003".into(), buffer: None, prebuffer: None };
        m.subchannels.push(big);
        m.services[0].short_label = "Owt".into();
        let e = errors(&cfg).join("\n");
        assert!(e.contains("192 kbps"), "{e}");
        assert!(e.contains("SubChId 1 is used twice"), "{e}");
        assert!(e.contains("876 CU used, the mux has 864"), "{e}");
        assert!(e.contains("port 13000"), "{e}");
        assert!(e.contains("short label 'Owt'"), "{e}");
    }

    #[test]
    fn short_labels() {
        assert!(short_label_ok("Station Classics", "St Class"));
        assert!(short_label_ok("Rock & Classics", "RockClas"));
        assert!(!short_label_ok("Station One", "Two"));
    }
}
