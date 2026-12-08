//! A mux of the config turned into what the FIC and the CIF need: start addresses, sizes, TPL,
//! service component identifiers, label flags.

use dabforge_config::{cu, FrequencyInfo, LinkKind, Mux, Profile, SubchannelKind};

#[derive(Debug, Clone)]
pub struct PlanSub {
    pub id: String,
    pub subch_id: u8,
    pub start: u16,
    pub size: u16,
    pub bitrate: u32,
    pub profile: Profile,
    pub level: u8,
    pub kind: SubchannelKind,
    /// ETI STC "type and protection level"
    pub tpl: u8,
    /// FIG 0/1 short form table index (UEP)
    pub uep_index: Option<u8>,
    /// enhanced packet mode: RS FEC (FIG 0/14)
    pub fec: bool,
}

impl PlanSub {
    /// Bytes of this sub-channel in one 24 ms CIF.
    pub fn bytes(&self) -> usize {
        self.bitrate as usize * 3
    }

    /// The same sub-channel for a receiver and a modulator, wherever it lies.
    pub fn same_shape(&self, o: &PlanSub) -> bool {
        self.id == o.id && self.subch_id == o.subch_id && self.size == o.size && self.bitrate == o.bitrate && self.profile == o.profile && self.level == o.level && self.kind == o.kind
    }
}

/// The first place of `size` capacity units that none of `taken` (start, size) uses.
fn first_gap(taken: &[(u16, u16)], size: u16) -> Option<u16> {
    let mut t = taken.to_vec();
    t.sort();
    let mut at = 0u16;
    for (start, len) in t {
        if start >= at && start - at >= size {
            return Some(at);
        }
        at = at.max(start + len);
    }
    (at + size <= 864).then_some(at)
}

#[derive(Debug, Clone, PartialEq)]
pub enum CompKind {
    /// audio in stream mode: ASCTy 63 (DAB+) or 0 (MP2)
    Audio { ascty: u8 },
    /// data in stream mode
    Stream { dscty: u8 },
    /// packet mode: service component id, DSCTy, packet address, data groups used
    Packet { scid: u16, dscty: u8, address: u16, data_groups: bool },
}

#[derive(Debug, Clone)]
pub struct PlanComp {
    pub sub: usize,
    pub scids: u8,
    pub primary: bool,
    pub kind: CompKind,
    /// (user application type, data)
    pub user_apps: Vec<(u16, Vec<u8>)>,
    pub label: Option<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct PlanService {
    pub sid: u32,
    /// data service (32-bit SId)
    pub data: bool,
    pub label: String,
    pub short_label: String,
    pub pty: Option<u8>,
    pub language: Option<u8>,
    /// its ECC when not the ensemble's (a station of another country, FIG 0/9)
    pub ecc: Option<u8>,
    pub comps: Vec<PlanComp>,
}

#[derive(Debug, Clone)]
pub struct PlanLinkage {
    pub lsn: u16,
    pub hard: bool,
    pub active: bool,
    pub international: bool,
    pub key_sid: u32,
    /// (IdLQ, ids) per subset of one type: 0 DAB SId, 1 RDS PI, 3 DRM/AMSS
    pub subsets: Vec<(u8, Vec<(u8, u32)>)>,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub eid: u16,
    pub ecc: u8,
    pub label: String,
    pub short_label: String,
    /// local time offset in half hours; None: from the system clock
    pub lto: Option<i8>,
    pub inter_table: u8,
    pub subs: Vec<PlanSub>,
    pub services: Vec<PlanService>,
    pub linkage: Vec<PlanLinkage>,
    pub fi: Vec<FrequencyInfo>,
    /// (SId, data service, other EIds)
    pub oe: Vec<(u32, bool, Vec<u16>)>,
    /// FIG 0/18: (SId, ASu flags, clusters)
    pub ann_support: Vec<(u32, u16, Vec<u8>)>,
    pub alarm: bool,
    /// FIG 0/9 in turns with every station's country (experimental)
    pub fig0_9_carousel: bool,
}

/// Announcement type to its bit in ASu / ASw (EN 300 401 table 14).
/// The name of an announcement type by its flag (one bit).
pub fn ann_name(flag: u16) -> Option<&'static str> {
    const NAMES: [&str; 11] = ["alarm", "traffic", "transport", "warning", "news", "weather", "event", "special", "programme", "sport", "finance"];
    if flag.count_ones() != 1 {
        return None;
    }
    NAMES.get(flag.trailing_zeros() as usize).copied()
}

pub fn ann_bit(t: &str) -> Option<u16> {
    let b = match t.to_ascii_lowercase().as_str() {
        "alarm" => 0,
        "traffic" | "road_traffic" => 1,
        "transport" => 2,
        "warning" | "service" => 3,
        "news" => 4,
        "weather" | "area_weather" => 5,
        "event" => 6,
        "special" | "special_event" => 7,
        "programme" | "programme_information" => 8,
        "sport" => 9,
        "finance" | "financial" => 10,
        _ => return None,
    };
    Some(1 << b)
}

/// User application by name (FIG 0/13): type and data for X-PAD (audio) or packet components.
fn user_app(name: &str, audio: bool) -> Option<(u16, Vec<u8>)> {
    let (ua, xpad, extra): (u16, u8, &[u8]) = match name.to_ascii_lowercase().as_str() {
        "slideshow" | "sls" => (0x002, 12, &[]),
        "website" | "bws" => (0x003, 12, &[0x01, 0xFF]),
        "tpeg" => (0x004, 12, &[]),
        "spi" | "epg" => (0x007, 16, &[0x01]),
        "journaline" => (0x44A, 12, &[0x00, 0x00]),
        _ => return None,
    };
    let mut data = Vec::new();
    if audio {
        // CA 0, CAOrg absent, X-PAD AppTy, DG 0 (data groups used), DSCTy 60 (MOT)
        data.extend_from_slice(&[xpad & 0x1F, 60]);
    }
    data.extend_from_slice(extra);
    Some((ua, data))
}

fn parse_lto(s: &str) -> Option<i8> {
    let t = s.trim();
    if t.eq_ignore_ascii_case("auto") || t.is_empty() {
        return None;
    }
    let h: f32 = t.parse().ok()?;
    Some((h * 2.0).round() as i8)
}

pub fn plan(m: &Mux) -> Result<Plan, String> {
    plan_after(m, None).map(|(p, _)| p)
}

/// The plan of `m` when it follows `prev` on air: a sub-channel that did not change stays where
/// it is (its service plays on through the change), the others take the room that is free then.
/// When that room is in pieces too small, everything is packed anew in the order of the config
/// (the second value says so): every sub-channel moves then.
pub fn plan_after(m: &Mux, prev: Option<&Plan>) -> Result<(Plan, bool), String> {
    let mut subs = Vec::new();
    let mut start = 0u16;
    for s in &m.subchannels {
        let size = cu::size_cu(s.bitrate, s.protection).map_err(|e| format!("subchannel {}: {e}", s.id))? as u16;
        let level0 = s.protection.level - 1;
        let tpl = match s.protection.profile {
            Profile::Uep => 0x10 | (s.protection.level.saturating_sub(1) & 0x07),
            Profile::EepA => 0x20 | level0,
            Profile::EepB => 0x20 | (1 << 2) | level0,
        };
        subs.push(PlanSub {
            id: s.id.clone(),
            subch_id: s.subch_id,
            start,
            size,
            bitrate: s.bitrate,
            profile: s.protection.profile,
            level: s.protection.level,
            kind: s.kind,
            tpl,
            uep_index: if s.protection.profile == Profile::Uep { cu::uep_index(s.bitrate, s.protection.level) } else { None },
            fec: s.kind == SubchannelKind::EnhancedPacket,
        });
        start += size;
    }
    if start > 864 {
        return Err(format!("{start} CU used, 864 available"));
    }
    let mut repacked = false;
    if let Some(prev) = prev {
        let packed: Vec<u16> = subs.iter().map(|s: &PlanSub| s.start).collect();
        let mut taken: Vec<(u16, u16)> = Vec::new();
        let mut placed = vec![false; subs.len()];
        for (i, s) in subs.iter_mut().enumerate() {
            if let Some(o) = prev.subs.iter().find(|o| o.same_shape(s)) {
                s.start = o.start;
                taken.push((s.start, s.size));
                placed[i] = true;
            }
        }
        for (i, s) in subs.iter_mut().enumerate() {
            if placed[i] {
                continue;
            }
            match first_gap(&taken, s.size) {
                Some(at) => {
                    s.start = at;
                    taken.push((at, s.size));
                }
                None => {
                    repacked = true;
                    break;
                }
            }
        }
        if repacked {
            for (s, at) in subs.iter_mut().zip(packed) {
                s.start = at;
            }
        }
        subs.sort_by_key(|s| s.start);
    }
    let mut next_scid = 1u16;
    let mut services = Vec::new();
    for s in &m.services {
        let mut comps = Vec::new();
        let mut data_service = true;
        for (i, c) in s.components.iter().enumerate() {
            let sub = subs.iter().position(|x| x.id == c.subchannel).ok_or_else(|| format!("service {}: no subchannel {}", s.id, c.subchannel))?;
            let kind = match subs[sub].kind {
                SubchannelKind::DabPlus => CompKind::Audio { ascty: 63 },
                SubchannelKind::Dab => CompKind::Audio { ascty: 0 },
                SubchannelKind::Data => CompKind::Stream { dscty: c.data_type.unwrap_or(0) },
                SubchannelKind::Packet | SubchannelKind::EnhancedPacket => {
                    let scid = next_scid;
                    next_scid += 1;
                    // MOT (DSCTy 60) in packet mode always goes in MSC data groups: FIG 0/3 says so
                    // whatever the config, as a receiver that believes the flag decodes nothing else
                    let dscty = c.data_type.unwrap_or(60);
                    CompKind::Packet { scid, dscty, address: c.packet_address.unwrap_or(1), data_groups: c.data_groups || dscty == 60 }
                }
            };
            let audio = matches!(kind, CompKind::Audio { .. });
            if audio {
                data_service = false;
            }
            comps.push(PlanComp {
                sub,
                scids: i as u8,
                primary: i == 0,
                user_apps: c.user_apps.iter().filter_map(|u| user_app(u, audio)).collect(),
                label: c.label.clone().map(|l| (l, c.short_label.clone().unwrap_or_default())),
                kind,
            });
        }
        let ecc = s.ecc.map(|e| e.0 as u8).filter(|e| *e != 0 && u32::from(*e) != m.ecc.0);
        services.push(PlanService { sid: s.sid.0, data: data_service && s.sid.0 > 0xFFFF, label: s.label.clone(), short_label: s.short_label.clone(), pty: s.pty, language: s.language, ecc, comps });
    }
    let mut linkage = Vec::new();
    for l in &m.linkage_sets {
        let key = m.services.iter().find(|s| s.id == l.key_service).map(|s| s.sid.0).ok_or_else(|| format!("linkage set {}: key service {} missing", l.lsn, l.key_service))?;
        let mut subsets: Vec<(u8, Vec<(u8, u32)>)> = Vec::new();
        for link in &l.links {
            let q = match link.kind {
                LinkKind::Dab => 0,
                LinkKind::Fm => 1,
                LinkKind::Drm | LinkKind::Amss => 3,
            };
            let ecc = link.ecc.map(|e| e.0 as u8).unwrap_or(m.ecc.0 as u8);
            match subsets.iter_mut().find(|(t, _)| *t == q) {
                Some((_, ids)) => ids.push((ecc, link.id.0)),
                None => subsets.push((q, vec![(ecc, link.id.0)])),
            }
        }
        linkage.push(PlanLinkage { lsn: (l.lsn.0 & 0xFFF) as u16, hard: l.hard, active: l.active, international: l.international, key_sid: key, subsets });
    }
    let oe = m
        .other_services
        .iter()
        .map(|o| {
            let data = m.services.iter().find(|s| s.sid == o.sid).map(|s| s.sid.0 > 0xFFFF).unwrap_or(o.sid.0 > 0xFFFF);
            (o.sid.0, data, o.ensembles.iter().map(|e| e.0 as u16).collect())
        })
        .collect();
    let mut ann_support: Vec<(u32, u16, Vec<u8>)> = Vec::new();
    for a in &m.announcements {
        let flags = a.types.iter().filter_map(|t| ann_bit(t)).fold(0u16, |f, b| f | b);
        for sid in a.services.iter().filter_map(|id| m.services.iter().find(|s| &s.id == id)).map(|s| s.sid.0) {
            match ann_support.iter_mut().find(|(s, _, _)| *s == sid) {
                Some((_, f, cl)) => {
                    *f |= flags;
                    if !cl.contains(&a.cluster) {
                        cl.push(a.cluster);
                    }
                }
                None => ann_support.push((sid, flags, vec![a.cluster])),
            }
        }
    }
    if m.alarm {
        for s in m.services.iter().filter(|s| s.sid.0 <= 0xFFFF) {
            match ann_support.iter_mut().find(|(sid, _, _)| *sid == s.sid.0) {
                Some((_, f, cl)) => {
                    *f |= 1;
                    if !cl.contains(&0xFF) {
                        cl.push(0xFF);
                    }
                }
                None => ann_support.push((s.sid.0, 1, vec![0xFF])),
            }
        }
    }
    let plan = Plan {
        ann_support,
        alarm: m.alarm,
        fig0_9_carousel: m.fig0_9_carousel,
        eid: m.eid.0 as u16,
        ecc: m.ecc.0 as u8,
        label: m.label.clone(),
        short_label: m.short_label.clone(),
        lto: m.local_time_offset.as_deref().and_then(parse_lto),
        inter_table: 1,
        subs,
        services,
        linkage,
        fi: m.frequency_info.clone(),
        oe,
    };
    Ok((plan, repacked))
}
