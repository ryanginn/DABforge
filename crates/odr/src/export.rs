//! A DABforge mux as an ODR-DabMux config (INFO format): what ODR-DabMux runs when it is the
//! multiplexer under DABforge. DABforge makes the audio and the data and hands them over; the
//! names written here are the ones its remote control and statistics use.

use std::collections::HashMap;
use std::fmt::Write as _;

use dabforge_config::{band, LinkKind, Mux, Output, Profile, Subchannel, SubchannelKind};

/// How one sub-channel reaches ODR-DabMux.
#[derive(Debug, Clone, PartialEq)]
pub enum Feed {
    /// ZeroMQ, ODR-DabMux binds (odr-audioenc `-o` connects): "tcp://*:9001"
    Zmq { uri: String, buffer: u32, prebuffer: u32 },
    /// EDI (STI-D), ODR-DabMux listens (odr-audioenc `-e` connects): "tcp://*:9001"
    Edi { uri: String, buffer: u32, prebuffer: u32 },
    /// A file read whole and played in a loop, read again at every round (packet data)
    File { path: String },
}

/// What the ODR-DabMux of one mux needs besides the mux.
pub struct Run<'a> {
    /// by sub-channel id
    pub feeds: &'a HashMap<String, Feed>,
    /// the statistics (ZeroMQ request / reply on this port)
    pub management_port: u16,
    /// the remote control, a ZeroMQ endpoint ("tcp://127.0.0.1:12722")
    pub remote: String,
    /// the Count of FIG 0/7 (EN 300 401 clause 6.4.2): without it no FIG 0/7 goes out
    pub reconfig_counter: Option<u16>,
}

/// A name of the config: letters, digits, "-" and "_" only.
fn uid(prefix: &str, id: &str) -> String {
    let clean: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("{prefix}-{clean}")
}

/// The name of a service in the config, for the remote control.
pub fn service_uid(id: &str) -> String {
    uid("srv", id)
}

pub fn subchannel_uid(id: &str) -> String {
    uid("sub", id)
}

/// The name of the announcement cluster entry for `cluster`, type `kind` ("traffic", ...) on the
/// service `service`: switched with `set <name> active 1`.
pub fn announcement_uid(cluster: u8, kind: &str, service: &str) -> String {
    uid(&format!("ann-{cluster}-{kind}"), service)
}

/// ODR-DabMux's name of an announcement type (EN 300 401 table 14).
pub fn announcement_flag(kind: &str) -> Option<&'static str> {
    Some(match kind.to_ascii_lowercase().as_str() {
        "alarm" => "Alarm",
        "traffic" | "road_traffic" => "Traffic",
        "transport" => "Travel",
        "warning" | "service" => "Warning",
        "news" => "News",
        "weather" | "area_weather" => "Weather",
        "event" => "Event",
        "special" | "special_event" => "Special",
        "programme" | "programme_information" => "ProgrammeInfo",
        "sport" => "Sports",
        "finance" | "financial" => "Finance",
        _ => return None,
    })
}

/// A string as the INFO format quotes it.
fn q(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' | '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The config written out, block by block.
struct W {
    out: String,
    depth: usize,
}

impl W {
    fn line(&mut self, s: &str) {
        for _ in 0..self.depth {
            self.out.push_str("    ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn open(&mut self, name: &str) {
        self.line(&format!("{name} {{"));
        self.depth += 1;
    }

    fn close(&mut self) {
        self.depth -= 1;
        self.line("}");
    }

    fn kv(&mut self, key: &str, value: impl std::fmt::Display) {
        self.line(&format!("{key} {value}"));
    }
}

fn hex(v: u32) -> String {
    format!("0x{v:x}")
}

/// The frequency of a DAB channel ("11C") or a number in MHz.
fn mhz(v: &str) -> Option<f64> {
    v.trim().parse::<f64>().ok().or_else(|| band::channel_khz(v).map(|k| f64::from(k) / 1000.0))
}

/// The config of `m` (lowered: services with their components, sub-channels with their inputs).
pub fn mux_conf(m: &Mux, run: &Run) -> Result<String, String> {
    let mut w = W { out: String::new(), depth: 0 };
    w.line("; written by DABforge: changes made here are overwritten");
    w.open("general");
    w.kv("dabmode", 1);
    w.kv("nbframes", 0);
    w.kv("syslog", false);
    w.kv("tist", m.tist);
    if let Some(ms) = m.tist_offset_ms.filter(|_| m.tist) {
        w.kv("tist_offset", f64::from(ms) / 1000.0);
    }
    if m.tist {
        // given, not fetched: without it ODR-DabMux downloads the leap second list at every start
        // with time stamps, and does not start when that fails
        w.kv("tai_clock_offset", m.tai_utc_s.unwrap_or(dabforge_config::TAI_UTC_S));
    }
    w.kv("managementport", run.management_port);
    w.close();

    w.open("remotecontrol");
    w.kv("telnetport", 0);
    w.kv("zmqendpoint", q(&run.remote));
    w.close();

    // the sub-channel that carries each service (its first component)
    let subch_of = |service: &str| -> Option<&Subchannel> {
        let s = m.services.iter().find(|s| s.id == service)?;
        let c = s.components.first()?;
        m.subchannels.iter().find(|x| x.id == c.subchannel)
    };

    w.open("ensemble");
    w.kv("id", hex(m.eid.0));
    w.kv("ecc", hex(m.ecc.0));
    w.kv("label", q(&m.label));
    w.kv("shortlabel", q(&m.short_label));
    w.kv("local-time-offset", q(m.local_time_offset.as_deref().filter(|v| !v.trim().is_empty()).unwrap_or("auto")));
    if m.fig0_9_carousel {
        // experimental (odr-dabmux/ of DABforge): every station's country, FIG 0/9 in turns
        w.kv("fig0-9-carousel", true);
    }
    if let Some(n) = run.reconfig_counter {
        // ODR-DabMux takes it at the start and adds one at every reconfiguration it makes
        w.kv("reconfig-counter", n % 1024);
    }
    // one entry for each cluster, type and service that may carry it: switched on and off one by
    // one over the remote control
    let mut clusters: Vec<(String, u8, &str, String)> = Vec::new();
    for a in &m.announcements {
        for kind in &a.types {
            let Some(flag) = announcement_flag(kind) else { return Err(format!("announcements: unknown type '{kind}'")) };
            for s in &a.services {
                let Some(sub) = subch_of(s) else { continue };
                clusters.push((announcement_uid(a.cluster, kind, s), a.cluster, flag, subchannel_uid(&sub.id)));
            }
        }
    }
    if m.alarm {
        // the alarm (cluster 0xFF) may come on any station; its presence sets the alarm flag
        for s in m.services.iter().filter(|s| subch_of(&s.id).is_some_and(|x| x.kind.is_audio())) {
            let sub = subch_of(&s.id).map(|x| subchannel_uid(&x.id)).unwrap_or_default();
            clusters.push((announcement_uid(255, "alarm", &s.id), 255, "Alarm", sub));
        }
    }
    if !clusters.is_empty() {
        w.open("announcements");
        for (name, cluster, flag, sub) in &clusters {
            w.open(name);
            w.kv("cluster", cluster);
            w.open("flags");
            w.kv(flag, true);
            w.close();
            w.kv("subchannel", sub);
            w.close();
        }
        w.close();
    }
    w.close();

    w.open("services");
    for s in &m.services {
        w.open(&service_uid(&s.id));
        w.kv("id", hex(s.sid.0));
        // a station of another country: its ECC, in FIG 0/9
        if let Some(ecc) = s.ecc.filter(|e| e.0 != 0 && e.0 != m.ecc.0) {
            w.kv("ecc", hex(ecc.0));
        }
        w.kv("label", q(&s.label));
        if !s.short_label.is_empty() {
            w.kv("shortlabel", q(&s.short_label));
        }
        if let Some(pty) = s.pty.filter(|p| *p > 0) {
            w.kv("pty", pty);
            w.kv("pty-sd", "static");
        }
        if let Some(l) = s.language {
            w.kv("language", l);
        }
        if !s.enabled {
            w.kv("active", false);
        }
        // the announcements it takes, and in which clusters
        let mut flags: Vec<&str> = Vec::new();
        let mut ids: Vec<u8> = Vec::new();
        for a in m.announcements.iter().filter(|a| a.services.contains(&s.id)) {
            ids.push(a.cluster);
            for f in a.types.iter().filter_map(|k| announcement_flag(k)) {
                if !flags.contains(&f) {
                    flags.push(f);
                }
            }
        }
        if !flags.is_empty() {
            w.open("announcements");
            for f in flags {
                w.kv(f, true);
            }
            ids.dedup();
            w.kv("clusters", q(&ids.iter().map(u8::to_string).collect::<Vec<_>>().join(",")));
            w.close();
        }
        w.close();
    }
    w.close();

    w.open("subchannels");
    for s in &m.subchannels {
        let Some(feed) = run.feeds.get(&s.id) else { return Err(format!("sub-channel {}: no way into the mux", s.id)) };
        w.open(&subchannel_uid(&s.id));
        w.kv(
            "type",
            match s.kind {
                SubchannelKind::DabPlus => "dabplus",
                SubchannelKind::Dab => "audio",
                SubchannelKind::Packet => "packet",
                SubchannelKind::EnhancedPacket => "enhancedpacket",
                SubchannelKind::Data => "data",
            },
        );
        w.kv("bitrate", s.bitrate);
        w.kv("id", s.subch_id);
        w.kv("protection", s.protection.level);
        if s.protection.profile != Profile::Uep {
            w.kv("protection-profile", if s.protection.profile == Profile::EepA { "EEP_A" } else { "EEP_B" });
        }
        match feed {
            Feed::Zmq { uri, buffer, prebuffer } => {
                w.kv("inputproto", "zmq");
                w.kv("inputuri", q(uri));
                w.kv("zmq-buffer", buffer);
                w.kv("zmq-prebuffering", prebuffer);
                w.kv("buffer-management", "prebuffering");
            }
            Feed::Edi { uri, buffer, prebuffer } => {
                w.kv("inputproto", "edi");
                w.kv("inputuri", q(uri));
                w.kv("buffer", buffer);
                w.kv("prebuffering", prebuffer);
                w.kv("buffer-management", "prebuffering");
            }
            Feed::File { path } => {
                w.kv("inputproto", "file");
                w.kv("inputuri", q(path));
                w.kv("load_entire_file", true);
            }
        }
        w.close();
    }
    w.close();

    w.open("components");
    for s in &m.services {
        for (i, c) in s.components.iter().enumerate() {
            let Some(sub) = m.subchannels.iter().find(|x| x.id == c.subchannel) else { return Err(format!("service {}: no sub-channel {}", s.id, c.subchannel)) };
            w.open(&uid("comp", &format!("{}-{i}", s.id)));
            w.kv("service", service_uid(&s.id));
            w.kv("subchannel", subchannel_uid(&sub.id));
            if let Some(l) = c.label.as_deref().filter(|l| !l.is_empty()) {
                w.kv("label", q(l));
                if let Some(sl) = c.short_label.as_deref().filter(|l| !l.is_empty()) {
                    w.kv("shortlabel", q(sl));
                }
            }
            let packet = matches!(sub.kind, SubchannelKind::Packet | SubchannelKind::EnhancedPacket);
            if let Some(t) = c.data_type.filter(|_| !sub.kind.is_audio()) {
                w.kv("type", t);
            }
            if packet {
                w.kv("address", hex(u32::from(c.packet_address.unwrap_or(1))));
                w.kv("datagroup", c.data_groups);
            }
            let apps: Vec<&str> = c
                .user_apps
                .iter()
                .map(String::as_str)
                .filter_map(|a| match a.to_ascii_lowercase().as_str() {
                    "slideshow" | "sls" => Some("slideshow"),
                    "spi" | "epg" => Some("spi"),
                    "website" | "bws" => Some("website"),
                    "journaline" => Some("journaline"),
                    _ => None,
                })
                .collect();
            if !apps.is_empty() {
                w.open("user-applications");
                for a in apps {
                    w.kv("userapp", q(a));
                }
                w.close();
            }
            w.close();
        }
    }
    w.close();

    if !m.linkage_sets.is_empty() {
        w.open("linking");
        for (i, set) in m.linkage_sets.iter().enumerate() {
            w.open(&format!("set-{i}"));
            w.kv("lsn", hex(set.lsn.0));
            w.kv("hard", set.hard);
            w.kv("active", set.active);
            w.kv("international", set.international);
            w.kv("keyservice", service_uid(&set.key_service));
            w.open("list");
            for (j, l) in set.links.iter().enumerate() {
                w.open(&format!("link-{j}"));
                w.kv(
                    "type",
                    match l.kind {
                        LinkKind::Fm => "fm",
                        LinkKind::Dab => "dab",
                        LinkKind::Drm => "drm",
                        LinkKind::Amss => "amss",
                    },
                );
                w.kv("id", hex(l.id.0));
                if let Some(e) = l.ecc {
                    w.kv("ecc", hex(e.0));
                }
                w.close();
            }
            w.close();
            w.close();
        }
        w.close();
    }

    if !m.frequency_info.is_empty() {
        w.open("frequency_information");
        for (i, f) in m.frequency_info.iter().enumerate() {
            let rm = f.modulation.to_ascii_lowercase();
            let freqs: Vec<f64> = f.frequencies.iter().filter_map(|v| mhz(v)).collect();
            if freqs.is_empty() {
                continue;
            }
            w.open(&format!("fi-{i}"));
            w.kv("oe", f.other_ensemble);
            w.kv("continuity", f.continuity);
            let list = freqs.iter().map(|v| format!("{v}")).collect::<Vec<_>>().join(" ");
            match rm.as_str() {
                "dab" => {
                    w.kv("range_modulation", "dab");
                    w.kv("eid", hex(f.ident.0));
                    w.open("frequencies");
                    for (j, v) in freqs.iter().enumerate() {
                        w.open(&format!("f-{j}"));
                        w.kv("signal_mode_1", true);
                        w.kv("adjacent", true);
                        w.kv("frequency", format!("{v:.3}"));
                        w.close();
                    }
                    w.close();
                }
                "drm" => {
                    w.kv("range_modulation", "drm");
                    w.kv("drm_id", hex(f.ident.0));
                    w.kv("frequencies", q(&list));
                }
                "amss" => {
                    w.kv("range_modulation", "amss");
                    w.kv("amss_id", hex(f.ident.0));
                    w.kv("frequencies", q(&list));
                }
                _ => {
                    w.kv("range_modulation", "fm");
                    w.kv("pi_code", hex(f.ident.0));
                    w.kv("frequencies", q(&list));
                }
            }
            w.close();
        }
        w.close();
    }

    if !m.other_services.is_empty() {
        w.open("other-services");
        for (i, o) in m.other_services.iter().enumerate() {
            w.open(&format!("os-{i}"));
            w.kv("id", hex(o.sid.0));
            w.kv("other_ensembles", q(&o.ensembles.iter().map(|e| hex(e.0)).collect::<Vec<_>>().join(",")));
            w.close();
        }
        w.close();
    }

    w.open("outputs");
    // one frame every 24 ms: nothing else holds the pace
    w.kv("throttle", q("simul://"));
    let edi: Vec<&Output> = m.outputs.iter().filter(|o| matches!(o, Output::EdiTcp { .. } | Output::EdiUdp { .. })).collect();
    if !edi.is_empty() {
        w.open("edi");
        w.open("destinations");
        for (i, o) in edi.iter().enumerate() {
            w.open(&format!("edi-{i}"));
            match o {
                Output::EdiTcp { listen } => {
                    let Some(port) = dabforge_config::port_of(listen) else { return Err(format!("EDI output {listen}: no port")) };
                    w.kv("protocol", "tcp");
                    w.kv("listenport", port);
                    w.kv("enable_pft", false);
                }
                Output::EdiUdp { destination, source_port, pft, fec } => {
                    let (host, port) = destination.rsplit_once(':').ok_or_else(|| format!("EDI output {destination}: no port"))?;
                    w.kv("protocol", "udp");
                    w.kv("destination", q(host.trim_start_matches('[').trim_end_matches(']')));
                    w.kv("port", port);
                    if let Some(p) = source_port {
                        w.kv("sourceport", p);
                    }
                    w.kv("enable_pft", pft);
                    w.kv("fec", fec.unwrap_or(if *pft { 2 } else { 0 }));
                }
                _ => {}
            }
            w.close();
        }
        w.close();
        w.close();
    }
    for (i, o) in m.outputs.iter().enumerate() {
        match o {
            Output::Zmq { bind, metadata } => {
                let at = bind.replace("0.0.0.0", "*");
                if *metadata {
                    w.open("zeromq");
                    w.kv("endpoint", q(&format!("tcp://{at}")));
                    w.kv("allowmetadata", true);
                    w.close();
                } else {
                    w.kv(&format!("zmq-{i}"), q(&format!("zmq+tcp://{at}")));
                }
            }
            Output::EtiTcp { listen } => w.kv(&format!("eti-{i}"), q(&format!("tcp://{listen}"))),
            Output::File { path } => w.kv(&format!("file-{i}"), q(&format!("file://{path}?type=raw"))),
            _ => {}
        }
    }
    w.close();
    let mut out = w.out;
    // the file ends with a line break, as ODR-DabMux's own examples do
    if !out.ends_with('\n') {
        let _ = writeln!(out);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::muxconf::{import_mux, SAMPLE};

    fn feeds_of(m: &Mux) -> HashMap<String, Feed> {
        m.subchannels
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let f = if s.kind.is_audio() { Feed::Edi { uri: format!("tcp://127.0.0.1:{}", 19000 + i), buffer: 40, prebuffer: 20 } } else { Feed::File { path: format!("/tmp/{}.dat", s.id) } };
                (s.id.clone(), f)
            })
            .collect()
    }

    #[test]
    fn the_fig_0_7_count_is_written_when_there_is_one() {
        let m = import_mux(SAMPLE, "main", &mut Vec::new()).unwrap();
        let feeds = feeds_of(&m);
        let run = |n| Run { feeds: &feeds, management_port: 1, remote: "tcp://127.0.0.1:2".into(), reconfig_counter: n };
        assert!(!mux_conf(&m, &run(None)).unwrap().contains("reconfig-counter"), "no count: no FIG 0/7");
        assert!(mux_conf(&m, &run(Some(7))).unwrap().contains("reconfig-counter 7"));
        assert!(mux_conf(&m, &run(Some(1025))).unwrap().contains("reconfig-counter 1"), "ten bits");
    }

    #[test]
    fn a_mux_goes_out_and_comes_back_the_same() {
        let mut notes = Vec::new();
        let mut m = import_mux(SAMPLE, "main", &mut notes).unwrap();
        m.services[0].label = "Station \"One\"".into();
        let feeds = feeds_of(&m);
        let text = mux_conf(&m, &Run { feeds: &feeds, management_port: 12720, remote: "tcp://127.0.0.1:12722".into(), reconfig_counter: None }).unwrap();
        let back = import_mux(&text, "main", &mut Vec::new()).unwrap();
        assert_eq!((back.eid, back.ecc, &back.label, &back.short_label), (m.eid, m.ecc, &m.label, &m.short_label));
        assert_eq!(back.services.len(), 2);
        assert_eq!(back.services[0].label, "Station \"One\"", "a quote in a name stays");
        assert_eq!((back.services[0].sid, back.services[0].pty), (m.services[0].sid, m.services[0].pty));
        assert_eq!(back.services[1].components[0].packet_address, Some(1));
        assert!(back.services[1].components[0].data_groups);
        assert_eq!(back.services[0].components[0].user_apps, ["slideshow"]);
        assert_eq!(
            back.subchannels.iter().map(|s| (s.subch_id, s.bitrate, s.protection, s.kind)).collect::<Vec<_>>(),
            m.subchannels.iter().map(|s| (s.subch_id, s.bitrate, s.protection, s.kind)).collect::<Vec<_>>()
        );
        assert_eq!(back.subchannels[0].input, dabforge_config::Input::Edi { uri: "tcp://127.0.0.1:19000".into() });
        assert_eq!(back.linkage_sets, m.linkage_sets);
        assert_eq!(back.frequency_info[0].frequencies, ["98.1", "101.2"]);
        assert_eq!(back.outputs, m.outputs);
        assert!(text.contains("zmqendpoint \"tcp://127.0.0.1:12722\"") && text.contains("managementport 12720"));
        assert!(text.contains("throttle \"simul://\""));
        assert!(!text.contains("tai_clock_offset"), "no time stamps: nothing of TAI");
    }

    #[test]
    fn time_stamps_bring_their_own_tai_offset() {
        let mut m = import_mux(SAMPLE, "main", &mut Vec::new()).unwrap();
        m.tist = true;
        m.tist_offset_ms = Some(1500);
        let feeds = feeds_of(&m);
        let run = Run { feeds: &feeds, management_port: 1, remote: "tcp://127.0.0.1:2".into(), reconfig_counter: None };
        let text = mux_conf(&m, &run).unwrap();
        assert!(text.contains("tist true") && text.contains("tist_offset 1.5"), "{text}");
        assert!(text.contains("tai_clock_offset 37"), "{text}");
        m.tai_utc_s = Some(38);
        assert!(mux_conf(&m, &run).unwrap().contains("tai_clock_offset 38"));
    }

    #[test]
    fn announcements_go_in_one_entry_per_cluster_type_and_station() {
        let mut m = import_mux(SAMPLE, "main", &mut Vec::new()).unwrap();
        m.announcements = vec![dabforge_config::AnnouncementSupport { cluster: 1, types: vec!["traffic".into(), "news".into()], services: vec!["one".into()] }];
        m.alarm = true;
        let feeds = feeds_of(&m);
        let text = mux_conf(&m, &Run { feeds: &feeds, management_port: 1, remote: "tcp://127.0.0.1:2".into(), reconfig_counter: None }).unwrap();
        for name in [announcement_uid(1, "traffic", "one"), announcement_uid(1, "news", "one"), announcement_uid(255, "alarm", "one")] {
            assert!(text.contains(&format!("{name} {{")), "{name} in\n{text}");
        }
        assert!(!text.contains(&announcement_uid(255, "alarm", "guide")), "no alarm on the guide");
        assert!(text.contains("clusters \"1\"") && text.contains("Traffic true") && text.contains("News true"));
        // a type not known is an error, not a silent gap
        m.announcements[0].types.push("gossip".into());
        assert!(mux_conf(&m, &Run { feeds: &feeds, management_port: 1, remote: "tcp://127.0.0.1:2".into(), reconfig_counter: None }).is_err());
    }

    #[test]
    fn dab_frequencies_by_channel_and_switched_off_services() {
        let mut m = import_mux(SAMPLE, "main", &mut Vec::new()).unwrap();
        m.frequency_info.push(dabforge_config::FrequencyInfo {
            id: "x".into(),
            modulation: "dab".into(),
            other_ensemble: true,
            ident: dabforge_config::Hex(0x3002),
            continuity: true,
            frequencies: vec!["11C".into()],
        });
        m.services[0].enabled = false;
        let feeds = feeds_of(&m);
        let text = mux_conf(&m, &Run { feeds: &feeds, management_port: 1, remote: "tcp://127.0.0.1:2".into(), reconfig_counter: None }).unwrap();
        assert!(text.contains("frequency 220.352") && text.contains("eid 0x3002"), "{text}");
        assert!(text.contains("active false"));
    }
}
