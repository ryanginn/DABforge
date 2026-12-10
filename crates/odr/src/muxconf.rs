//! ODR-DabMux config (INFO format) to a DABforge mux.

use dabforge_config::{Component, FrequencyInfo, Hex, Input, Link, LinkKind, LinkageSet, Mux, OtherService, Output, Profile, Protection, Service, Subchannel, SubchannelKind};

use crate::info::{self, Node};

/// "0x4abc" (hex) or "19132" (decimal), as ODR accepts both.
pub fn parse_int(s: &str) -> Result<u32, String> {
    let t = s.trim();
    let r = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16),
        None => t.parse(),
    };
    r.map_err(|_| format!("'{s}' is not a number"))
}

fn parse_bool(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
}

fn flag(node: &Node, key: &str) -> bool {
    node.get(key).map(parse_bool).unwrap_or(false)
}

/// ODR configs usually prefix ids ("srv-", "sub-"); DABforge ids drop the prefix.
fn strip(key: &str, prefix: &str) -> String {
    key.strip_prefix(prefix).unwrap_or(key).to_string()
}

fn num(node: &Node, key: &str, place: &str) -> Result<Option<u32>, String> {
    node.get(key).map(|v| parse_int(v).map_err(|e| format!("{place} {key}: {e}"))).transpose()
}

fn need(node: &Node, key: &str, place: &str) -> Result<u32, String> {
    num(node, key, place)?.ok_or_else(|| format!("{place} has no {key}"))
}

fn note_unknown(node: &Node, known: &[&str], place: &str, notes: &mut Vec<String>) {
    for c in &node.children {
        if !known.contains(&c.key.as_str()) {
            notes.push(format!("{place}: '{}' not imported", c.key));
        }
    }
}

/// A line written in UTF-8 and read once as Latin-1 on its way here ("RaidiÃ³" for "Raidió"):
/// its characters back to bytes make UTF-8 again. A line in plain Latin-1 does not ("é" alone
/// is no UTF-8), nor one with characters past Latin-1: those stay as they are.
pub fn mended(line: &str) -> Option<String> {
    if line.is_ascii() || line.chars().any(|c| c as u32 > 0xFF) {
        return None;
    }
    let bytes: Vec<u8> = line.chars().map(|c| c as u8).collect();
    String::from_utf8(bytes).ok().filter(|m| m != line)
}

pub fn import_mux(text: &str, mux_id: &str, notes: &mut Vec<String>) -> Result<Mux, String> {
    let mut fixed = Vec::new();
    let text: String = text
        .lines()
        .map(|l| match mended(l) {
            Some(m) => {
                fixed.push(m.trim().to_string());
                m
            }
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    if !fixed.is_empty() {
        notes.push(format!("texts mended (UTF-8 that had been read as Latin-1): {}", fixed.join(", ")));
    }
    let root = info::parse(&text)?;
    note_unknown(&root, &["general", "remotecontrol", "ensemble", "services", "subchannels", "components", "linking", "frequency_information", "other-services", "outputs"], "config", notes);

    let ens = root.child("ensemble").ok_or("no 'ensemble' block")?;
    let ecc = num(ens, "ecc", "ensemble")?.unwrap_or(0);
    if ecc == 0 {
        notes.push("ensemble: no ecc".into());
    }
    // the character table and the reconfiguration counter: DABforge sets them itself
    note_unknown(ens, &["id", "ecc", "label", "shortlabel", "local-time-offset", "international-table", "reconfig-counter"], "ensemble", notes);
    let mut mux = Mux {
        id: mux_id.to_string(),
        eid: Hex(need(ens, "id", "ensemble")?),
        ecc: Hex(ecc),
        label: ens.get("label").unwrap_or("").to_string(),
        short_label: ens.get("shortlabel").unwrap_or("").to_string(),
        local_time_offset: ens.get("local-time-offset").map(str::to_string),
        ..Default::default()
    };

    if let Some(g) = root.child("general") {
        mux.management_port = num(g, "managementport", "general")?.map(|p| p as u16);
        if let Some(mode) = g.get("dabmode") {
            if mode.trim() != "1" {
                notes.push(format!("general: dabmode {mode}, only mode I is supported"));
            }
        }
        if flag(g, "tist") {
            notes.push("general: tist was on, set timestamps on the EDI output".into());
        }
        note_unknown(g, &["dabmode", "nbframes", "syslog", "tist", "managementport"], "general", notes);
    }
    if root.child("remotecontrol").is_some() {
        notes.push("remotecontrol: not imported, DABforge has its own API".into());
    }

    if let Some(services) = root.child("services") {
        for s in &services.children {
            let place = format!("service {}", s.key);
            // pty-sd: static or dynamic PTY, the static one is what DABforge sends
            note_unknown(s, &["id", "ecc", "label", "shortlabel", "pty", "pty-sd", "language"], &place, notes);
            mux.services.push(Service {
                id: strip(&s.key, "srv-"),
                sid: Hex(need(s, "id", &place)?),
                ecc: num(s, "ecc", &place)?.map(Hex).filter(|e| e.0 != 0 && e.0 != ecc),
                label: s.get("label").unwrap_or("").to_string(),
                short_label: s.get("shortlabel").unwrap_or("").to_string(),
                pty: num(s, "pty", &place)?.map(|v| v as u8),
                language: num(s, "language", &place)?.map(|v| v as u8),
                ..Default::default()
            });
        }
    }

    if let Some(subs) = root.child("subchannels") {
        // ODR-DabMux gives a sub-channel without an id the lowest one free
        let mut unnamed = Vec::new();
        for s in &subs.children {
            let (sub, named) = subchannel(s, notes)?;
            if !named {
                unnamed.push(mux.subchannels.len());
            }
            mux.subchannels.push(sub);
        }
        for i in unnamed {
            let taken: Vec<u8> = mux.subchannels.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, s)| s.subch_id).collect();
            let free = (0..64u8).find(|n| !taken.contains(n)).ok_or("more than 64 sub-channels")?;
            mux.subchannels[i].subch_id = free;
            notes.push(format!("subchannel {}: no id, given {free} (the lowest free one, as ODR-DabMux does)", mux.subchannels[i].id));
        }
    }

    if let Some(comps) = root.child("components") {
        for c in &comps.children {
            let place = format!("component {}", c.key);
            let service = strip(c.get("service").ok_or_else(|| format!("{place} has no service"))?, "srv-");
            let user_apps: Vec<String> = c.child("user-applications").map(|u| u.all("userapp").map(|a| a.value.clone()).collect()).unwrap_or_default();
            let comp = Component {
                subchannel: strip(c.get("subchannel").ok_or_else(|| format!("{place} has no subchannel"))?, "sub-"),
                label: c.get("label").map(str::to_string),
                short_label: c.get("shortlabel").map(str::to_string),
                user_apps,
                data_type: num(c, "type", &place)?.map(|v| v as u8),
                packet_address: num(c, "address", &place)?.map(|v| v as u16),
                data_groups: flag(c, "datagroup"),
            };
            note_unknown(c, &["service", "subchannel", "label", "shortlabel", "user-applications", "type", "address", "datagroup"], &place, notes);
            match mux.services.iter_mut().find(|s| s.id == service) {
                Some(s) => s.components.push(comp),
                None => notes.push(format!("{place}: service '{service}' not found, component dropped")),
            }
        }
    }

    if let Some(linking) = root.child("linking") {
        for set in &linking.children {
            let place = format!("linkage set {}", set.key);
            let mut links = Vec::new();
            if let Some(list) = set.child("list") {
                for l in &list.children {
                    let kind = match l.get("type").unwrap_or("") {
                        "fm" => LinkKind::Fm,
                        "dab" => LinkKind::Dab,
                        "drm" => LinkKind::Drm,
                        "amss" => LinkKind::Amss,
                        other => {
                            notes.push(format!("{place}: link type '{other}' not imported"));
                            continue;
                        }
                    };
                    let lplace = format!("{place} link {}", l.key);
                    links.push(Link { kind, id: Hex(need(l, "id", &lplace)?), ecc: num(l, "ecc", &lplace)?.map(Hex) });
                }
            }
            note_unknown(set, &["lsn", "hard", "active", "international", "keyservice", "list"], &place, notes);
            mux.linkage_sets.push(LinkageSet {
                lsn: Hex(need(set, "lsn", &place)?),
                hard: flag(set, "hard"),
                active: flag(set, "active"),
                international: flag(set, "international"),
                key_service: strip(set.get("keyservice").unwrap_or(""), "srv-"),
                links,
            });
        }
    }

    if let Some(fis) = root.child("frequency_information") {
        for f in &fis.children {
            let place = format!("frequency information {}", f.key);
            let ident = match num(f, "pi_code", &place)? {
                Some(v) => Some(v),
                None => num(f, "eid", &place)?,
            };
            let Some(ident) = ident else {
                notes.push(format!("{place}: no pi_code or eid, not imported"));
                continue;
            };
            mux.frequency_info.push(FrequencyInfo {
                id: f.key.clone(),
                modulation: f.get("range_modulation").unwrap_or("fm").to_string(),
                other_ensemble: flag(f, "oe"),
                ident: Hex(ident),
                continuity: flag(f, "continuity"),
                frequencies: match f.child("frequencies") {
                    // DAB: frequencies { name { frequency 227.360 ... } }
                    Some(n) if !n.children.is_empty() => n.children.iter().filter_map(|c| c.get("frequency")).map(str::to_string).collect(),
                    Some(n) => n.value.split_whitespace().map(str::to_string).collect(),
                    None => Vec::new(),
                },
            });
        }
    }

    if let Some(oe) = root.child("other-services") {
        for o in &oe.children {
            let place = format!("other service {}", o.key);
            let ensembles = o
                .get("other_ensembles")
                .unwrap_or("")
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|v| !v.is_empty())
                .map(|v| parse_int(v).map(Hex).map_err(|e| format!("{place}: {e}")))
                .collect::<Result<Vec<_>, _>>()?;
            mux.other_services.push(OtherService { sid: Hex(need(o, "id", &place)?), ensembles });
        }
    }

    if let Some(outs) = root.child("outputs") {
        for o in &outs.children {
            outputs(o, &mut mux, notes)?;
        }
    }
    Ok(mux)
}

fn subchannel(s: &Node, notes: &mut Vec<String>) -> Result<(Subchannel, bool), String> {
    let place = format!("subchannel {}", s.key);
    let kind = match s.get("type").unwrap_or("") {
        "dabplus" => SubchannelKind::DabPlus,
        "audio" => SubchannelKind::Dab,
        "packet" => SubchannelKind::Packet,
        "enhancedpacket" => SubchannelKind::EnhancedPacket,
        "data" => SubchannelKind::Data,
        other => return Err(format!("{place}: unknown type '{other}'")),
    };
    let profile = match s.get("protection-profile") {
        Some("EEP_A") => Profile::EepA,
        Some("EEP_B") => Profile::EepB,
        Some("UEP") => Profile::Uep,
        Some(other) => return Err(format!("{place}: unknown protection-profile '{other}'")),
        None if kind == SubchannelKind::Dab => Profile::Uep,
        None => Profile::EepA,
    };
    let protection = Protection::new(profile, need(s, "protection", &place)? as u8).map_err(|e| format!("{place}: {e}"))?;
    let uri = s.get("inputuri").or_else(|| s.get("inputfile")).unwrap_or("").to_string();
    let proto = match s.get("inputproto") {
        Some(p) => p.to_string(),
        None if uri.starts_with("tcp://") => "zmq".to_string(),
        None => "file".to_string(),
    };
    let input = match proto.as_str() {
        "zmq" => Input::Zmq { uri, buffer: num(s, "zmq-buffer", &place)?, prebuffer: num(s, "zmq-prebuffering", &place)? },
        "edi" => Input::Edi { uri },
        "file" => Input::File { path: uri, load_entire_file: flag(s, "load_entire_file") },
        other => return Err(format!("{place}: input protocol '{other}' is not supported yet")),
    };
    if let Some(b) = s.get("buffer-management") {
        if b != "prebuffering" {
            notes.push(format!("{place}: buffer-management {b} not imported"));
        }
    }
    note_unknown(
        s,
        &[
            "type",
            "bitrate",
            "id",
            "protection",
            "protection-profile",
            "inputuri",
            "inputfile",
            "inputproto",
            "zmq-buffer",
            "zmq-prebuffering",
            "buffer-management",
            "buffer",
            "prebuffering",
            "load_entire_file",
        ],
        &place,
        notes,
    );
    let subch_id = num(s, "id", &place)?;
    // until the free ones are known: those named first
    let sub = Subchannel { id: strip(&s.key, "sub-"), subch_id: subch_id.unwrap_or(255) as u8, kind, bitrate: need(s, "bitrate", &place)?, protection, input };
    Ok((sub, subch_id.is_some()))
}

fn outputs(o: &Node, mux: &mut Mux, notes: &mut Vec<String>) -> Result<(), String> {
    match o.key.as_str() {
        "edi" => {
            if let Some(dests) = o.child("destinations") {
                for d in &dests.children {
                    let place = format!("EDI destination {}", d.key);
                    match d.get("protocol").unwrap_or("udp") {
                        "tcp" => {
                            let port = need(d, "listenport", &place)?;
                            mux.outputs.push(Output::EdiTcp { listen: format!("0.0.0.0:{port}") });
                        }
                        "udp" => {
                            let host = d.get("destination").unwrap_or("");
                            let port = num(d, "port", &place)?.unwrap_or(12000);
                            mux.outputs.push(Output::EdiUdp {
                                destination: format!("{host}:{port}"),
                                source_port: num(d, "sourceport", &place)?.map(|p| p as u16),
                                pft: flag(o, "enable_pft"),
                                fec: num(o, "fec", "EDI")?.map(|v| v as u8),
                            });
                        }
                        other => notes.push(format!("{place}: protocol '{other}' not imported")),
                    }
                }
            }
            note_unknown(o, &["destinations", "enable_pft", "fec"], "EDI output", notes);
        }
        "throttle" => {}
        _ => {
            let uri = o.value.as_str();
            if let Some(rest) = uri.strip_prefix("zmq+tcp://") {
                mux.outputs.push(Output::Zmq { bind: rest.replace('*', "0.0.0.0"), metadata: false });
            } else if let Some(rest) = uri.strip_prefix("tcp://") {
                mux.outputs.push(Output::EtiTcp { listen: rest.replace('*', "0.0.0.0") });
            } else if let Some(rest) = uri.strip_prefix("file://") {
                mux.outputs.push(Output::File { path: rest.split('?').next().unwrap_or(rest).to_string() });
            } else if !uri.starts_with("simul://") {
                notes.push(format!("output {}: '{uri}' not imported", o.key));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) const SAMPLE: &str = r#"
general {
    dabmode 1
    nbframes 0
    managementport 12720
}
remotecontrol {
    telnetport 12721
}
ensemble {
    id 0x3001 ; hex or decimal
    ecc 0xe2
    label "Test Mux"
    shortlabel "Test"
    local-time-offset "+1"
}
linking {
    set-one {
        lsn 0x2b1
        hard true
        active true
        international false
        keyservice srv-one
        list {
            one-on-fm {
                type fm
                id 0x3101
            }
        }
    }
}
frequency_information {
    fi_one {
        oe false
        range_modulation fm
        pi_code 0x3101
        continuity true
        frequencies "98.1 101.2"
    }
}
services {
    srv-one {
        label "Station One"
        shortlabel "One"
        id 0x3101
        pty 15
    }
    srv-guide {
        label "Programme Guide"
        shortlabel "Guide"
        id 0xe2300001
    }
}
subchannels {
    sub-one {
        type dabplus
        bitrate 104
        id 1
        protection 3
        protection-profile EEP_A
        inputproto zmq
        inputuri "tcp://*:9001"
        zmq-buffer 42
        zmq-prebuffering 21
        buffer-management prebuffering
    }
    sub-guide {
        type enhancedpacket
        id 6
        bitrate 64
        protection-profile EEP_A
        protection 3
        inputuri "/data/spi.dat"
        inputproto file
        load_entire_file true
    }
}
components {
    comp-one {
        service srv-one
        subchannel sub-one
        user-applications {
            userapp "slideshow"
        }
    }
    comp-guide {
        type 60
        service srv-guide
        subchannel sub-guide
        user-applications {
            userapp "spi"
        }
        address 0x1
        datagroup true
    }
}
outputs {
    edi {
        destinations {
            example_tcp {
                protocol tcp
                listenport 13000
            }
        }
    }
    throttle "simul://"
}
"#;

#[cfg(test)]
mod mend_tests {
    use super::*;

    #[test]
    fn utf8_read_as_latin1_is_mended() {
        assert_eq!(mended(r#"label "RaidiÃ³ RÃ­-RÃ¡""#).as_deref(), Some(r#"label "Raidió Rí-Rá""#));
        assert_eq!(mended(r#"label "Raidió""#), None);
        assert_eq!(mended(r#"label "Radio""#), None);
        let mut notes = Vec::new();
        let m = import_mux("ensemble {\n id 0x2EA1\n ecc 0xe3\n label \"RaidiÃ³ RÃ­-RÃ¡\"\n shortlabel \"RÃ­-RÃ¡\"\n}\n", "a", &mut notes).unwrap();
        assert_eq!((m.label.as_str(), m.short_label.as_str()), ("Raidió Rí-Rá", "Rí-Rá"));
        assert!(notes.iter().any(|n| n.starts_with("texts mended")), "{notes:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dabforge_config::validate::{cu_used, validate, Level};
    use dabforge_config::Config;

    #[test]
    fn imports_sample() {
        let mut notes = Vec::new();
        let mux = import_mux(SAMPLE, "main", &mut notes).unwrap();
        assert_eq!(mux.eid, Hex(0x3001));
        assert_eq!(mux.ecc, Hex(0xE2));
        assert_eq!(mux.management_port, Some(12720));
        assert_eq!(mux.services.len(), 2);
        assert_eq!(mux.services[0].id, "one");
        assert_eq!(mux.services[0].components[0].subchannel, "one");
        assert_eq!(mux.services[1].components[0].packet_address, Some(1));
        assert_eq!(mux.subchannels[0].protection.to_string(), "3-A");
        assert_eq!(cu_used(&mux), 78 + 48);
        assert_eq!(mux.linkage_sets[0].key_service, "one");
        assert_eq!(mux.frequency_info[0].frequencies, ["98.1", "101.2"]);
        assert_eq!(mux.outputs, [Output::EdiTcp { listen: "0.0.0.0:13000".into() }]);
        assert_eq!(notes, ["remotecontrol: not imported, DABforge has its own API"]);

        let cfg = Config { muxes: vec![mux], ..Default::default() };
        let errors: Vec<_> = validate(&cfg).into_iter().filter(|i| i.level == Level::Error).collect();
        assert!(errors.is_empty(), "{errors:?}");
    }
}
