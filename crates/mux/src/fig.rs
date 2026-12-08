//! FIG encoders (EN 300 401 clauses 6 and 8). Each returns complete FIGs (header included), split
//! so that each fits a FIB (30 bytes).

use dabforge_config::Profile;
use dabforge_pad::charset::to_ebu_latin;

use crate::plan::{CompKind, Plan};

/// Largest FIG (header + data) in a FIB.
pub const MAX_FIG: usize = 30;

fn fig0_header(len: usize, cn: bool, oe: bool, pd: bool, ext: u8) -> [u8; 2] {
    // len counts the data field: the C/N, OE, P/D, extension byte and what follows
    [((len & 0x1F) as u8), (u8::from(cn) << 7) | (u8::from(oe) << 6) | (u8::from(pd) << 5) | (ext & 0x1F)]
}

/// Type 0 FIGs carrying `entries` (each entry whole in one FIG).
fn pack0(ext: u8, pd: bool, oe: bool, entries: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    for e in entries {
        if !cur.is_empty() && 2 + cur.len() + e.len() > MAX_FIG {
            out.push(std::mem::take(&mut cur));
        }
        cur.extend_from_slice(e);
    }
    if !cur.is_empty() || entries.is_empty() {
        out.push(cur);
    }
    out.into_iter()
        .filter(|body| !body.is_empty())
        .map(|body| {
            let mut f = fig0_header(1 + body.len(), false, oe, pd, ext).to_vec();
            f.extend(body);
            f
        })
        .collect()
}

/// FIG 0/0: ensemble information, CIF count 0..4999. `change`, while a reconfiguration is
/// announced: the change flags (1 sub-channel organisation, 2 service organisation, 3 both) and
/// the occurrence change (the lower part of the CIF count at which it applies).
pub fn fig0_0(p: &Plan, cif: u16, change: Option<(u8, u8)>) -> Vec<u8> {
    let mut f = fig0_header(if change.is_some() { 6 } else { 5 }, false, false, false, 0).to_vec();
    f.extend_from_slice(&p.eid.to_be_bytes());
    // change flags, alarm flag, CIF count high (5 bits) / low (8 bits)
    let flags = change.map_or(0, |(f, _)| f & 0x03);
    f.push((flags << 6) | (u8::from(p.alarm) << 5) | ((cif / 250) & 0x1F) as u8);
    f.push((cif % 250) as u8);
    if let Some((_, occurrence)) = change {
        f.push(occurrence);
    }
    f
}

/// The multiplex configuration information of a plan: FIG 0/1, 0/2, 0/3 and 0/8. `next`: as the
/// configuration that follows (C/N flag set), sent beside the current one before a
/// reconfiguration.
pub fn mci(p: &Plan, next: bool) -> Vec<Vec<u8>> {
    let mut figs = [fig0_1(p), fig0_2(p), fig0_3(p), fig0_8(p)].concat();
    if next {
        for f in figs.iter_mut() {
            f[1] |= 0x80;
        }
    }
    figs
}

/// FIG 0/1: sub-channel organisation.
pub fn fig0_1(p: &Plan) -> Vec<Vec<u8>> {
    let entries: Vec<Vec<u8>> = p
        .subs
        .iter()
        .map(|s| {
            let a = [(s.subch_id << 2) | ((s.start >> 8) as u8 & 0x03), s.start as u8];
            match s.profile {
                Profile::Uep => vec![a[0], a[1], s.uep_index.unwrap_or(0) & 0x3F],
                _ => {
                    let option = if s.profile == Profile::EepB { 1 } else { 0 };
                    vec![a[0], a[1], 0x80 | (option << 4) | ((s.level - 1) << 2) | ((s.size >> 8) as u8 & 0x03), s.size as u8]
                }
            }
        })
        .collect();
    pack0(1, false, false, &entries)
}

fn sid_bytes(sid: u32, data: bool) -> Vec<u8> {
    if data {
        sid.to_be_bytes().to_vec()
    } else {
        (sid as u16).to_be_bytes().to_vec()
    }
}

/// FIG 0/2: basic service and service component definition (programme services, then data services).
pub fn fig0_2(p: &Plan) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for data in [false, true] {
        let entries: Vec<Vec<u8>> = p
            .services
            .iter()
            .filter(|s| s.data == data && !s.comps.is_empty())
            .map(|s| {
                let mut e = sid_bytes(s.sid, data);
                e.push(s.comps.len().min(15) as u8); // local 0, CAId 0
                for c in s.comps.iter().take(15) {
                    let sub = &p.subs[c.sub];
                    let ps = u8::from(c.primary) << 1;
                    match &c.kind {
                        CompKind::Audio { ascty } => e.extend_from_slice(&[*ascty & 0x3F, (sub.subch_id << 2) | ps]),
                        CompKind::Stream { dscty } => e.extend_from_slice(&[0x40 | (*dscty & 0x3F), (sub.subch_id << 2) | ps]),
                        CompKind::Packet { scid, .. } => e.extend_from_slice(&[0xC0 | ((scid >> 6) as u8 & 0x3F), ((*scid as u8 & 0x3F) << 2) | ps]),
                    }
                }
                e
            })
            .collect();
        out.extend(pack0(2, data, false, &entries));
    }
    out
}

/// FIG 0/3: service components in packet mode.
pub fn fig0_3(p: &Plan) -> Vec<Vec<u8>> {
    let mut entries = Vec::new();
    for s in &p.services {
        for c in &s.comps {
            if let CompKind::Packet { scid, dscty, address, data_groups } = &c.kind {
                let sub = &p.subs[c.sub];
                entries.push(vec![
                    (scid >> 4) as u8,
                    ((*scid as u8 & 0x0F) << 4),
                    (u8::from(!*data_groups) << 7) | (*dscty & 0x3F),
                    (sub.subch_id << 2) | ((address >> 8) as u8 & 0x03),
                    *address as u8,
                ]);
            }
        }
    }
    pack0(3, false, false, &entries)
}

/// FIG 0/8: service component global definition (SCIdS of every component).
pub fn fig0_8(p: &Plan) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for data in [false, true] {
        let mut entries = Vec::new();
        for s in p.services.iter().filter(|s| s.data == data) {
            for c in &s.comps {
                let mut e = sid_bytes(s.sid, data);
                e.push(c.scids & 0x0F); // ext 0
                match &c.kind {
                    CompKind::Packet { scid, .. } => e.extend_from_slice(&[0x80 | ((scid >> 8) as u8 & 0x0F), *scid as u8]),
                    _ => e.push(p.subs[c.sub].subch_id & 0x3F),
                }
                entries.push(e);
            }
        }
        out.extend(pack0(8, data, false, &entries));
    }
    out
}

/// Local time offset of the system clock in half hours.
pub fn system_lto() -> i8 {
    #[cfg(unix)]
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if !libc::localtime_r(&t, &mut tm).is_null() {
            return (tm.tm_gmtoff / 1800) as i8;
        }
    }
    0
}

/// FIG 0/9: country, LTO, international table, and the ECC of the programme services of other
/// countries (the extended field, as many as its 25 bytes hold). With the experimental carousel all
/// of them, in parts sent in turn: `turn` (counting up, e.g. the second) picks the part.
pub fn fig0_9(p: &Plan, turn: u64) -> Vec<u8> {
    let lto = p.lto.unwrap_or_else(system_lto);
    let lto_field = (if lto < 0 { 0x20 } else { 0 }) | (lto.unsigned_abs() & 0x1F);
    let foreign: Vec<(u8, u16)> = p.services.iter().filter(|s| !s.data && s.sid <= 0xFFFF).filter_map(|s| s.ecc.map(|e| (e, s.sid as u16))).collect();
    let fields = if p.fig0_9_carousel {
        let parts = dabforge_config::fig0_9_parts(p.ecc, &foreign);
        if parts.is_empty() {
            Vec::new()
        } else {
            parts[(turn % parts.len() as u64) as usize].clone()
        }
    } else {
        dabforge_config::fig0_9_subfields(p.ecc, &foreign).0
    };
    let mut ext = Vec::new();
    for (ecc, sids) in &fields {
        // number of services in the two high bits, then Rfa2
        ext.push((sids.len() as u8 & 0x03) << 6);
        ext.push(*ecc);
        for sid in sids {
            ext.extend_from_slice(&sid.to_be_bytes());
        }
    }
    let mut f = fig0_header(4 + ext.len(), false, false, false, 9).to_vec();
    f.extend_from_slice(&[(if ext.is_empty() { 0 } else { 0x80 }) | lto_field, p.ecc, p.inter_table]);
    f.extend_from_slice(&ext);
    f
}

/// FIG 0/10: date and time (UTC, long form) for unix time `secs` + `ms`.
pub fn fig0_10(secs: u64, ms: u16) -> Vec<u8> {
    let days = secs / 86400;
    let mjd = (days + 40587) as u32;
    let rem = secs % 86400;
    let (h, m, s) = ((rem / 3600) as u8, ((rem % 3600) / 60) as u8, (rem % 60) as u8);
    let mut f = fig0_header(7, false, false, false, 10).to_vec();
    f.extend_from_slice(&[
        ((mjd >> 10) & 0x7F) as u8,
        (mjd >> 2) as u8,
        (((mjd & 0x03) as u8) << 6) | (1 << 4) | (1 << 3) | ((h >> 2) & 0x07),
        ((h & 0x03) << 6) | (m & 0x3F),
        ((s & 0x3F) << 2) | ((ms >> 8) as u8 & 0x03),
        ms as u8,
    ]);
    f
}

/// FIG 0/13: user applications.
pub fn fig0_13(p: &Plan) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for data in [false, true] {
        let mut entries = Vec::new();
        for s in p.services.iter().filter(|s| s.data == data) {
            for c in s.comps.iter().filter(|c| !c.user_apps.is_empty()) {
                let mut e = sid_bytes(s.sid, data);
                e.push((c.scids << 4) | (c.user_apps.len().min(15) as u8));
                for (ua, d) in &c.user_apps {
                    e.push((ua >> 3) as u8);
                    e.push((((ua & 0x07) as u8) << 5) | (d.len() as u8 & 0x1F));
                    e.extend_from_slice(d);
                }
                entries.push(e);
            }
        }
        out.extend(pack0(13, data, false, &entries));
    }
    out
}

/// FIG 0/14: FEC of enhanced packet mode sub-channels.
pub fn fig0_14(p: &Plan) -> Vec<Vec<u8>> {
    let entries: Vec<Vec<u8>> = p.subs.iter().filter(|s| s.fec).map(|s| vec![((s.subch_id & 0x3F) << 2) | 1]).collect();
    pack0(14, false, false, &entries)
}

/// FIG 0/17: programme type (static).
pub fn fig0_17(p: &Plan) -> Vec<Vec<u8>> {
    let entries: Vec<Vec<u8>> = p.services.iter().filter(|s| !s.data).filter_map(|s| s.pty.map(|pty| vec![(s.sid >> 8) as u8, s.sid as u8, 0x00, pty & 0x1F])).collect();
    pack0(17, false, false, &entries)
}

/// FIG 0/5: language of the primary component of programme services.
pub fn fig0_5(p: &Plan) -> Vec<Vec<u8>> {
    let entries: Vec<Vec<u8>> = p
        .services
        .iter()
        .filter(|s| !s.data)
        .filter_map(|s| {
            let lang = s.language?;
            let c = s.comps.first()?;
            // short form: L/S 0, MSC/FIC 0, SubChId, language
            Some(vec![p.subs[c.sub].subch_id & 0x3F, lang])
        })
        .collect();
    pack0(5, false, false, &entries)
}

/// FIG 0/6: service linking. The first subset starts with the key service.
pub fn fig0_6(p: &Plan) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for l in &p.linkage {
        for (i, (idlq, ids)) in l.subsets.iter().enumerate() {
            let first = i == 0;
            let mut ids_all: Vec<(u8, u32)> = Vec::new();
            if first {
                ids_all.push((p.ecc, l.key_sid));
            }
            ids_all.extend(ids.iter().copied());
            let per = if l.international { 3 } else { 2 };
            // 2 (FIG header) + 2 (linkage) + 1 (list header) + ids, in FIGs of at most 30 bytes
            let max_ids = ((MAX_FIG - 5) / per).min(15);
            for (j, chunk) in ids_all.chunks(max_ids).enumerate() {
                let mut body = vec![
                    0x80 | (u8::from(l.active) << 6) | (u8::from(l.hard) << 5) | (u8::from(l.international) << 4) | ((l.lsn >> 8) as u8 & 0x0F),
                    l.lsn as u8,
                    (idlq << 5) | (chunk.len() as u8 & 0x0F),
                ];
                for (ecc, id) in chunk {
                    if l.international {
                        body.push(*ecc);
                    }
                    body.extend_from_slice(&(*id as u16).to_be_bytes());
                }
                let cn = !(first && j == 0);
                let mut f = fig0_header(1 + body.len(), cn, false, false, 6).to_vec();
                f.extend(body);
                out.push(f);
            }
        }
    }
    out
}

/// FIG 0/21: frequency information.
pub fn fig0_21(p: &Plan) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for fi in &p.fi {
        let (rm, per, max): (u8, usize, usize) = match fi.modulation.as_str() {
            "dab" => (0, 3, 2),
            "drm" => (6, 3, 2),
            "amss" => (14, 3, 2),
            _ => (8, 1, 7),
        };
        let freqs: Vec<Vec<u8>> = fi
            .frequencies
            .iter()
            .filter_map(|f| f.parse::<f32>().ok())
            .map(|mhz| match rm {
                8 => vec![((mhz * 1000.0 - 87500.0) / 100.0).round() as u8],
                0 => {
                    let v = (mhz * 1000.0 / 16.0).round() as u32;
                    // control field: adjacent, transmission mode I
                    vec![(2 << 3) | ((v >> 16) as u8 & 0x07), (v >> 8) as u8, v as u8]
                }
                _ => {
                    let v = (mhz * 1000.0).round() as u32;
                    vec![(v >> 16) as u8 & 0x7F, (v >> 8) as u8, v as u8]
                }
            })
            .collect();
        for (i, chunk) in freqs.chunks(max).enumerate() {
            let list_len = chunk.len() * per;
            let mut body = vec![0x00, (3 + list_len) as u8 & 0x1F];
            body.extend_from_slice(&(fi.ident.0 as u16).to_be_bytes());
            body.push((rm << 4) | (u8::from(fi.continuity) << 3) | (list_len as u8 & 0x07));
            for f in chunk {
                body.extend_from_slice(f);
            }
            let mut f = fig0_header(1 + body.len(), i > 0, fi.other_ensemble, false, 21).to_vec();
            f.extend(body);
            out.push(f);
        }
    }
    out
}

/// FIG 0/24: other ensembles carrying our services.
pub fn fig0_24(p: &Plan) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for data in [false, true] {
        let entries: Vec<Vec<u8>> =
            p.oe.iter()
                .filter(|(_, d, _)| *d == data)
                .map(|(sid, _, eids)| {
                    let mut e = sid_bytes(*sid, data);
                    e.push(eids.len().min(15) as u8);
                    for eid in eids.iter().take(15) {
                        e.extend_from_slice(&eid.to_be_bytes());
                    }
                    e
                })
                .collect();
        out.extend(pack0(24, data, false, &entries));
    }
    out
}

/// Character flag field of a short label: the characters of the label it is made of.
pub fn short_flags(label: &[u8], short: &[u8]) -> u16 {
    let mut flags = 0u16;
    let mut j = 0;
    for (i, c) in label.iter().enumerate().take(16) {
        if j < short.len() && *c == short[j] {
            flags |= 0x8000 >> i;
            j += 1;
        }
    }
    flags
}

fn fig1(ext: u8, id: &[u8], label: &str, short: &str) -> Vec<u8> {
    let mut l = to_ebu_latin(label);
    l.truncate(16);
    let s = to_ebu_latin(short);
    let flags = short_flags(&l, &s);
    l.resize(16, b' ');
    let mut f = vec![(1 << 5) | ((1 + id.len() + 16 + 2) as u8 & 0x1F), ext & 0x07]; // charset 0 (EBU Latin)
    f.extend_from_slice(id);
    f.extend_from_slice(&l);
    f.extend_from_slice(&flags.to_be_bytes());
    f
}

/// FIG 1/0, 1/1, 1/5 and 1/4: ensemble, service and component labels.
pub fn fig1_all(p: &Plan) -> Vec<Vec<u8>> {
    let mut out = vec![fig1(0, &p.eid.to_be_bytes(), &p.label, &p.short_label)];
    for s in &p.services {
        if s.data {
            out.push(fig1(5, &s.sid.to_be_bytes(), &s.label, &s.short_label));
        } else {
            out.push(fig1(1, &(s.sid as u16).to_be_bytes(), &s.label, &s.short_label));
        }
        for c in &s.comps {
            if let Some((label, short)) = &c.label {
                let mut id = vec![(u8::from(s.data) << 7) | (c.scids & 0x0F)];
                id.extend(sid_bytes(s.sid, s.data));
                out.push(fig1(4, &id, label, short));
            }
        }
    }
    out
}

/// FIG 0/18: announcement support.
pub fn fig0_18(p: &Plan) -> Vec<Vec<u8>> {
    let entries: Vec<Vec<u8>> = p
        .ann_support
        .iter()
        .map(|(sid, flags, clusters)| {
            let mut e = (*sid as u16).to_be_bytes().to_vec();
            e.extend_from_slice(&flags.to_be_bytes());
            e.push(clusters.len().min(7) as u8);
            e.extend(clusters.iter().take(7));
            e
        })
        .collect();
    pack0(18, false, false, &entries)
}

/// An announcement on air: cluster, ASw flags (0 = ended), the sub-channel carrying it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switch {
    pub cluster: u8,
    pub flags: u16,
    pub subch_id: u8,
    pub new: bool,
}

/// FIG 0/19: announcement switching.
pub fn fig0_19(switches: &[Switch]) -> Vec<Vec<u8>> {
    let entries: Vec<Vec<u8>> = switches
        .iter()
        .map(|s| {
            let mut e = vec![s.cluster];
            e.extend_from_slice(&s.flags.to_be_bytes());
            e.push((u8::from(s.new) << 7) | (s.subch_id & 0x3F));
            e
        })
        .collect();
    pack0(19, false, false, &entries)
}
