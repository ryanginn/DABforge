//! Stations and the muxes that carry them.
//!
//! In the file a station is written once (name, SId, sound, text, slides) and a mux carries it
//! with a service that names it and sets only bitrate, protection and codec. To run, every such
//! service becomes the detailed form: an encoder output of the station's source (one per bitrate /
//! codec / PAD size, shared by the muxes that use the same), a sub-channel and a service with a
//! component. `upgraded` turns a config of the detailed form into stations where it can.

use std::collections::{HashMap, HashSet};

use crate::{
    band, Codec, Component, Config, EncoderOutput, FrequencyInfo, Give, Hex, Input, Link, LinkKind, LinkageSet, Mux, OtherService, Protection, Service, Source, SpiDoc, SpiService, Station,
    Subchannel, SubchannelKind,
};

const DEFAULT_PAD: u16 = 40;
const DEFAULT_BITRATE: u32 = 96;

fn default_protection() -> Protection {
    "3-A".parse().expect("3-A")
}

fn codec_name(c: Codec) -> &'static str {
    match c {
        Codec::Auto => "auto",
        Codec::AacLc => "aac_lc",
        Codec::HeAacV1 => "he_aac_v1",
        Codec::HeAacV2 => "he_aac_v2",
        Codec::Mp2 => "mp2",
    }
}

/// Id of the encoder output of a station for one carriage: "96k", "96k-he_aac_v2", "96k-pad58";
/// a service with its own text or slides gets its own output ("96k-<service>").
pub fn output_id(codec: Codec, bitrate: u32, pad_len: u16) -> String {
    let mut s = format!("{bitrate}k");
    if codec != Codec::Auto {
        s.push('-');
        s.push_str(codec_name(codec));
    }
    if pad_len != DEFAULT_PAD {
        s.push_str(&format!("-pad{pad_len}"));
    }
    s
}

/// `station`: the id the service has when it names none of its own.
fn service_output_id(svc: &Service, station: &str) -> String {
    let mut s = output_id(svc.codec.unwrap_or_default(), svc.bitrate.unwrap_or(DEFAULT_BITRATE), svc.pad_bytes(DEFAULT_BITRATE));
    if let Some(r) = svc.sample_rate {
        s.push_str(&format!("-sr{r}"));
    }
    if let Some(b) = svc.bandwidth_hz {
        s.push_str(&format!("-bw{b}"));
    }
    if let Some(p) = svc.mp2_psy {
        s.push_str(&format!("-psy{p}"));
    }
    if let Some(m) = svc.mp2_mode {
        s.push('-');
        s.push(m.letter());
    }
    if svc.dls.is_some() || svc.sls.is_some() {
        s.push('-');
        s.push_str(if svc.id.is_empty() { station } else { &svc.id });
    }
    s
}

/// Whether texts of the station come while it runs: from a file or an address.
fn texts_come_later(d: &crate::Dls) -> bool {
    d.texts_file.is_some() || d.url.is_some() || d.file.is_some()
}

/// Whether the texts of a station on a mux name a variable that differs from mux to mux.
fn texts_differ_by_mux(svc: &Service, st: &Station) -> bool {
    svc.dls.as_ref().or(st.dls.as_ref()).is_some_and(crate::vars::differ_by_mux) || svc.sls.as_ref().or(st.sls.as_ref()).is_some_and(crate::vars::differ_by_mux)
}

/// Default user applications of a station.
fn station_apps(st: &Station) -> Vec<String> {
    if st.sls.is_some() {
        vec!["slideshow".into()]
    } else {
        Vec::new()
    }
}

/// What linking needs of a station, ours or taken from a partner.
struct Carried<'a> {
    id: &'a str,
    sid: Option<Hex>,
    fm: &'a [crate::FmFrequency],
    fm_aligned: bool,
    lsn: Option<Hex>,
    also_on: &'a [crate::AlsoOn],
    /// a station of this config (muxes name it with `station`), not one taken (`take`)
    ours: bool,
}

/// Where else a station of a mux is heard: (SId there, EId, channel), and whether its sound is
/// in time there.
struct Elsewhere {
    sid: Hex,
    eid: Hex,
    channel: Option<String>,
    aligned: bool,
}

/// "101.4" for FIG 0/21.
fn mhz(v: f32) -> String {
    format!("{:.1}", v)
}

/// The longest packet that fits one frame of a packet mode sub-channel: a packet never runs over
/// into the next frame, and a frame holds 3 bytes for every kbps.
pub fn packet_len_for(bitrate: u32) -> u16 {
    [96u16, 72, 48, 24].into_iter().find(|l| u32::from(*l) <= bitrate * 3).unwrap_or(24)
}

impl Config {
    /// Linking of one mux made from what its stations say about themselves: FM frequencies (a hard
    /// link to the RDS PI and its frequency list) and the other muxes carrying them, of this config
    /// or of other operators (the service on other ensembles, their frequencies, a hard link when
    /// the SId differs there). What the mux writes out itself stays and is not made twice.
    fn linking_of(&self, m: &Mux) -> (Vec<LinkageSet>, Vec<FrequencyInfo>, Vec<OtherService>) {
        let (mut sets, mut fis, mut others) = (Vec::<LinkageSet>::new(), Vec::<FrequencyInfo>::new(), Vec::<OtherService>::new());
        let mut lsns: HashSet<u32> = m.linkage_sets.iter().map(|l| l.lsn.0).collect();
        for svc in &m.services {
            // a station of ours, or one taken from a partner: either may be heard elsewhere too
            let station = svc.station.as_ref().and_then(|id| self.stations.iter().find(|x| &x.id == id));
            let taken = svc.take.as_ref().and_then(|id| self.partners.iter().flat_map(|p| &p.takes).find(|t| &t.id == id));
            let st = match (station, taken) {
                (Some(s), _) => Carried { id: &s.id, sid: s.sid, fm: &s.fm, fm_aligned: s.fm_aligned, lsn: s.lsn, also_on: &s.also_on, ours: true },
                (None, Some(t)) => Carried { id: &t.id, sid: Some(t.sid), fm: &t.fm, fm_aligned: false, lsn: None, also_on: &t.also_on, ours: false },
                (None, None) => continue,
            };
            let sid = if svc.sid.0 != 0 { svc.sid } else { st.sid.unwrap_or(Hex(0)) };
            if sid.0 == 0 {
                continue;
            }
            let key = if svc.id.is_empty() { st.id.to_string() } else { svc.id.clone() };
            let mut links: Vec<Link> = Vec::new();
            // FM
            let mut pis: Vec<Hex> = Vec::new();
            for f in st.fm {
                let pi = f.pi.unwrap_or(sid);
                if !pis.contains(&pi) {
                    pis.push(pi);
                }
            }
            for pi in pis {
                links.push(Link { kind: LinkKind::Fm, id: pi, ecc: None });
                let id = format!("{}-fm-{:x}", st.id, pi.0);
                if !m.frequency_info.iter().chain(fis.iter()).any(|x| x.modulation == "fm" && x.ident == pi) {
                    fis.push(FrequencyInfo {
                        id,
                        modulation: "fm".into(),
                        other_ensemble: false,
                        ident: pi,
                        continuity: st.fm_aligned,
                        frequencies: st.fm.iter().filter(|f| f.pi.unwrap_or(sid) == pi).map(|f| mhz(f.mhz)).collect(),
                    });
                }
            }
            // other muxes: of this config, then of other operators
            let mut elsewhere: Vec<Elsewhere> = Vec::new();
            for o in self.muxes.iter().filter(|o| o.id != m.id && o.eid != m.eid && !o.hidden_from_linking) {
                let there = |x: &&Service| if st.ours { x.station.as_deref() == Some(st.id) } else { x.take.as_deref() == Some(st.id) };
                if let Some(os) = o.services.iter().find(there) {
                    // two muxes made here from the one stream of a station go out in time
                    let aligned = st.ours && m.active && o.active;
                    elsewhere.push(Elsewhere { sid: if os.sid.0 != 0 { os.sid } else { sid }, eid: o.eid, channel: o.channel.clone(), aligned });
                }
            }
            for a in st.also_on {
                if let Some(o) = self.other_muxes.iter().find(|o| o.id == a.mux) {
                    elsewhere.push(Elsewhere { sid: a.sid.unwrap_or(sid), eid: o.eid, channel: o.channel.clone(), aligned: a.aligned });
                }
            }
            let same: Vec<Hex> = elsewhere.iter().filter(|e| e.sid == sid).map(|e| e.eid).collect();
            if !same.is_empty() && !m.other_services.iter().any(|x| x.sid == sid) {
                others.push(OtherService { sid, ensembles: same });
            }
            for e in &elsewhere {
                if e.sid != sid && !links.iter().any(|l| l.kind == LinkKind::Dab && l.id == e.sid) {
                    links.push(Link { kind: LinkKind::Dab, id: e.sid, ecc: None });
                }
                let Some(khz) = e.channel.as_deref().and_then(band::channel_khz) else { continue };
                if !m.frequency_info.iter().chain(fis.iter()).any(|x| x.modulation == "dab" && x.ident == e.eid) {
                    fis.push(FrequencyInfo {
                        id: format!("mux-{:x}", e.eid.0),
                        modulation: "dab".into(),
                        other_ensemble: true,
                        ident: e.eid,
                        continuity: e.aligned,
                        frequencies: vec![format!("{:.3}", khz as f32 / 1000.0)],
                    });
                }
            }
            if !links.is_empty() && !m.linkage_sets.iter().any(|l| l.key_service == key) {
                // the same number wherever the station goes out: its own, else from its SId
                let mut lsn = st.lsn.map(|l| l.0 & 0xFFF).unwrap_or(sid.0 & 0xFFF).max(1);
                while !lsns.insert(lsn) {
                    lsn = if lsn >= 0xFFF { 1 } else { lsn + 1 };
                }
                sets.push(LinkageSet { lsn: Hex(lsn), hard: true, active: true, international: false, key_service: key, links });
            }
        }
        (sets, fis, others)
    }

    /// The FM frequencies a mux signals for one of its services in linking tables written out by
    /// hand (an imported setup has them there, not at the station): a link to an FM programme in
    /// a set of this service, and the list of frequencies of that programme. (PI, MHz).
    fn fm_of_tables(m: &Mux, service: &str) -> Vec<(u32, f32)> {
        let mut out: Vec<(u32, f32)> = Vec::new();
        let links = m.linkage_sets.iter().filter(|l| l.key_service == service).flat_map(|l| &l.links).filter(|k| k.kind == LinkKind::Fm);
        for link in links {
            for fi in m.frequency_info.iter().filter(|f| f.modulation.eq_ignore_ascii_case("fm") && f.ident == link.id) {
                for mhz in fi.frequencies.iter().filter_map(|f| f.trim().parse::<f32>().ok()) {
                    if !out.contains(&(link.id.0, mhz)) {
                        out.push((link.id.0, mhz));
                    }
                }
            }
        }
        out
    }

    /// The programme guide of a mux as it goes out: every station it carries with its names,
    /// description, logo and the other places it is heard.
    pub fn spi_doc(&self, m: &Mux) -> Option<SpiDoc> {
        let spi = m.spi.as_ref()?;
        // stations of other countries FIG 0/9 has no room for: as of the mux's country here too
        let left = self.foreign_left_out(m);
        let own_ecc = |ecc: Option<Hex>, sid: Hex| ecc.map(|e| e.0 as u8).filter(|e| u32::from(*e) != m.ecc.0 && !(sid.0 <= 0xFFFF && left.contains(&(sid.0 as u16))));
        let mut services = Vec::new();
        for svc in &m.services {
            // a station of a partner: its names, where else it is, and (asked for) their guide's entry
            if let Some(t) = svc.take.as_ref().and_then(|id| self.partners.iter().flat_map(|p| &p.takes).find(|t| &t.id == id)) {
                let sid = if svc.sid.0 != 0 { svc.sid } else { t.sid };
                if sid.0 == 0 || !svc.enabled {
                    continue;
                }
                let mut dab = Vec::new();
                for o in self.muxes.iter().filter(|o| o.id != m.id && o.eid != m.eid && !o.hidden_from_linking) {
                    if let Some(os) = o.services.iter().find(|x| x.take.as_deref() == Some(t.id.as_str())) {
                        dab.push((o.ecc.0 as u8, o.eid.0 as u16, if os.sid.0 != 0 { os.sid.0 } else { sid.0 }));
                    }
                }
                for a in &t.also_on {
                    if let Some(o) = self.other_muxes.iter().find(|o| o.id == a.mux) {
                        dab.push((o.ecc.unwrap_or(m.ecc).0 as u8, o.eid.0 as u16, a.sid.unwrap_or(sid).0));
                    }
                }
                services.push(SpiService {
                    sid: sid.0,
                    ecc: own_ecc(svc.ecc.or(t.ecc), sid),
                    label: if svc.label.is_empty() { t.label.clone() } else { svc.label.clone() },
                    short_label: if svc.short_label.is_empty() { t.short_label.clone() } else { svc.short_label.clone() },
                    fm: t.fm.iter().map(|f| (f.pi.unwrap_or(sid).0, f.mhz)).collect(),
                    dab,
                    take: (t.spi && t.protocol() == "mux").then(|| t.id.clone()),
                    ..Default::default()
                });
                continue;
            }
            let Some(st) = svc.station.as_ref().and_then(|id| self.stations.iter().find(|x| &x.id == id)) else { continue };
            let sid = if svc.sid.0 != 0 { svc.sid } else { st.sid.unwrap_or(Hex(0)) };
            if sid.0 == 0 || !svc.enabled {
                continue;
            }
            let mut dab = Vec::new();
            for o in self.muxes.iter().filter(|o| o.id != m.id && o.eid != m.eid && !o.hidden_from_linking) {
                if let Some(os) = o.services.iter().find(|x| x.station.as_deref() == Some(st.id.as_str())) {
                    dab.push((o.ecc.0 as u8, o.eid.0 as u16, if os.sid.0 != 0 { os.sid.0 } else { sid.0 }));
                }
            }
            for a in &st.also_on {
                if let Some(o) = self.other_muxes.iter().find(|o| o.id == a.mux) {
                    dab.push((o.ecc.unwrap_or(m.ecc).0 as u8, o.eid.0 as u16, a.sid.unwrap_or(sid).0));
                }
            }
            let slides = svc.sls.as_ref().or(st.sls.as_ref());
            services.push(SpiService {
                sid: sid.0,
                ecc: own_ecc(svc.ecc.or(st.ecc), sid),
                scids: 0,
                label: if svc.label.is_empty() { st.label.clone() } else { svc.label.clone() },
                short_label: if svc.short_label.is_empty() { st.short_label.clone() } else { svc.short_label.clone() },
                description: st.description.clone().filter(|d| !d.trim().is_empty()),
                logo: st.logo.clone().or_else(|| slides.and_then(|s| s.logo.clone())).filter(|p| !p.trim().is_empty()),
                logo_wide: slides.and_then(|s| s.logo_wide.clone()).filter(|p| !p.trim().is_empty()),
                logo_sizes: st.logo_sizes.clone(),
                logo_zoom: st.logo_zoom,
                logo_background: st.logo_background.clone(),
                // the frequencies entered at the station; without any, those the mux signals itself
                fm: if st.fm.is_empty() { Self::fm_of_tables(m, if svc.id.is_empty() { &st.id } else { &svc.id }) } else { st.fm.iter().map(|f| (f.pi.unwrap_or(sid).0, f.mhz)).collect() },
                dab,
                streams: st.streams.clone(),
                take: None,
            });
        }
        Some(SpiDoc {
            originator: spi.originator.clone().filter(|o| !o.trim().is_empty()).unwrap_or_else(|| m.label.clone()),
            language: spi.language.clone().filter(|l| !l.trim().is_empty()).unwrap_or_else(|| "en".into()),
            ecc: m.ecc.0 as u8,
            eid: m.eid.0 as u16,
            label: m.label.clone(),
            short_label: m.short_label.clone(),
            all_logos: spi.all_logos,
            services,
        })
    }

    /// The detailed form the runtime takes: sources, encoder outputs, sub-channels, services.
    /// Services of unknown stations stay as they are (validation reports them).
    /// Writes down the sub-channel number of every station on a mux that has none: the one it has
    /// on air (`running`: the config that runs, stations lowered), else the next free one. From
    /// then on a station taken off a mux does not move the numbers of the others, so they play
    /// on when the change is applied.
    pub fn pin_subchannels(&mut self, running: Option<&Config>) {
        for m in &mut self.muxes {
            let on_air = running.and_then(|r| r.muxes.iter().find(|x| x.id == m.id));
            let mut taken: HashSet<u8> = m.subchannels.iter().map(|s| s.subch_id).collect();
            taken.extend(m.services.iter().filter_map(|s| s.subch_id));
            taken.extend(m.spi.as_ref().and_then(|s| s.subch_id));
            let carried = |s: &Service| s.subch_id.is_none() && (s.station.is_some() || s.take.is_some());
            // the numbers they have on air
            for svc in m.services.iter_mut().filter(|s| carried(s)) {
                let id = if svc.id.is_empty() { svc.station.clone().or_else(|| svc.take.clone()).unwrap_or_default() } else { svc.id.clone() };
                let has = on_air.and_then(|x| x.subchannels.iter().find(|s| s.id == id)).map(|s| s.subch_id);
                if let Some(n) = has.filter(|n| !taken.contains(n)) {
                    svc.subch_id = Some(n);
                    taken.insert(n);
                }
            }
            // the others: the next free ones, our stations before those of partners (the order
            // in which they get them when nothing is written down)
            for ours in [true, false] {
                for svc in m.services.iter_mut().filter(|s| carried(s) && s.station.is_some() == ours) {
                    let n = (0..64).find(|n| !taken.contains(n)).unwrap_or(63);
                    svc.subch_id = Some(n);
                    taken.insert(n);
                }
            }
        }
    }

    /// The variables of a station where no mux of this config is meant: those of a mux are empty.
    fn vars_on_no_mux(&self, st: &Station, bitrate: u32) -> crate::vars::Vars {
        crate::vars::of_station(&crate::vars::of_no_mux(), &st.label, &st.short_label, st.sid.map_or(0, |s| s.0), bitrate)
    }

    /// The variables of a station on the first mux that carries it (for previews of its texts
    /// and slides); on no mux yet: its own ones.
    pub fn vars_of(&self, station: &str) -> crate::vars::Vars {
        let Some(st) = self.stations.iter().find(|s| s.id == station) else { return Default::default() };
        for m in &self.muxes {
            if let Some(svc) = m.services.iter().find(|s| s.station.as_deref() == Some(station)) {
                let or = |own: &'_ str, of_station: &'_ str| if own.is_empty() { of_station.to_string() } else { own.to_string() };
                let sid = if svc.sid.0 == 0 { st.sid.map_or(0, |s| s.0) } else { svc.sid.0 };
                return crate::vars::of_station(&crate::vars::of_mux(m), &or(&svc.label, &st.label), &or(&svc.short_label, &st.short_label), sid, svc.bitrate.unwrap_or(DEFAULT_BITRATE));
            }
        }
        self.vars_on_no_mux(st, DEFAULT_BITRATE)
    }

    /// The programme services of mux `m` with an ECC of their own (a station's, a partner
    /// station's, a service's): (ECC, SId, name), in the order of the mux.
    pub fn foreign_of(&self, m: &Mux) -> Vec<(u8, u16, String)> {
        let mut out = Vec::new();
        for svc in m.services.iter().filter(|s| s.enabled) {
            let st = svc.station.as_ref().and_then(|id| self.stations.iter().find(|x| &x.id == id));
            let t = svc.take.as_ref().and_then(|id| self.partners.iter().flat_map(|p| &p.takes).find(|t| &t.id == id));
            let ecc = svc.ecc.or(st.and_then(|s| s.ecc)).or(t.and_then(|t| t.ecc));
            let sid = if svc.sid.0 != 0 { svc.sid.0 } else { st.and_then(|s| s.sid).or(t.map(|t| t.sid)).map_or(0, |s| s.0) };
            let name = [&svc.label, st.map_or(&svc.id, |s| &s.label), t.map_or(&svc.id, |t| &t.label), &svc.id].into_iter().find(|n| !n.is_empty()).cloned().unwrap_or_default();
            if let Some(e) = ecc.filter(|e| e.0 != 0 && e.0 <= 0xFF && e.0 != m.ecc.0 && sid != 0 && sid <= 0xFFFF) {
                out.push((e.0 as u8, sid as u16, name));
            }
        }
        out
    }

    /// The SIds of `foreign_of(m)` whose country FIG 0/9 has no room for: those go out as of the
    /// mux's country, in FIG 0/9 and in the guide alike (radios match the two).
    pub fn foreign_left_out(&self, m: &Mux) -> HashSet<u16> {
        // the experimental carousel names them all
        if m.fig0_9_carousel {
            return HashSet::new();
        }
        let foreign: Vec<(u8, u16)> = self.foreign_of(m).into_iter().map(|(e, s, _)| (e, s)).collect();
        crate::fig0_9_subfields(m.ecc.0 as u8, &foreign).1.into_iter().map(|(_, s)| s).collect()
    }

    /// The config as it runs: stations made into sources, encoder outputs and the services of
    /// their muxes. A station of another country whose country FIG 0/9 of its mux has no room
    /// for goes on that mux as of the mux's country.
    pub fn lowered(&self) -> Config {
        let mut c = self.lowered_whole();
        for (m, src) in c.muxes.iter_mut().zip(&self.muxes) {
            let left = self.foreign_left_out(src);
            for s in m.services.iter_mut().filter(|s| s.sid.0 <= 0xFFFF && left.contains(&(s.sid.0 as u16))) {
                s.ecc = None;
            }
        }
        c
    }

    fn lowered_whole(&self) -> Config {
        let mut c = self.clone();
        c.stations.clear();
        for (m, src) in c.muxes.iter_mut().zip(&self.muxes) {
            if !src.manual_linking {
                let (sets, fis, others) = self.linking_of(src);
                m.linkage_sets.extend(sets);
                m.frequency_info.extend(fis);
                m.other_services.extend(others);
            }
        }
        for st in &self.stations {
            if !c.sources.iter().any(|s| s.id == st.id) {
                c.sources.push(Source {
                    id: st.id.clone(),
                    inputs: st.inputs.clone(),
                    delay_ms: st.delay_ms,
                    retime: st.retime,
                    now_playing: st.now_playing.clone(),
                    loudness_auto: st.loudness_auto,
                    outputs: Vec::new(),
                });
            }
        }
        // an encoder output is shared by the muxes that take a station the same way. Where its
        // texts name the channel or the mux, each of those muxes gets an output of its own.
        let mut carried: HashMap<(String, String), u32> = HashMap::new();
        for m in &self.muxes {
            for svc in &m.services {
                if let Some(st) = svc.station.as_ref().and_then(|id| self.stations.iter().find(|x| &x.id == id)) {
                    *carried.entry((st.id.clone(), service_output_id(svc, &st.id))).or_default() += 1;
                }
            }
        }
        for m in &mut c.muxes {
            let mut taken: HashSet<u8> = m.subchannels.iter().map(|s| s.subch_id).collect();
            taken.extend(m.services.iter().filter(|s| s.station.is_some()).filter_map(|s| s.subch_id));
            let mut subs = Vec::new();
            let mux_vars = crate::vars::of_mux(m);
            for svc in &mut m.services {
                let Some(st) = svc.station.as_ref().and_then(|id| self.stations.iter().find(|x| &x.id == id)) else { continue };
                if svc.id.is_empty() {
                    svc.id = st.id.clone();
                }
                if svc.label.is_empty() {
                    svc.label = st.label.clone();
                }
                if svc.short_label.is_empty() {
                    svc.short_label = st.short_label.clone();
                }
                if svc.sid.0 == 0 {
                    svc.sid = st.sid.unwrap_or(Hex(0));
                }
                svc.pty = svc.pty.or(st.pty);
                svc.language = svc.language.or(st.language);
                svc.ecc = svc.ecc.or(st.ecc);
                let codec = svc.codec.unwrap_or_default();
                let bitrate = svc.bitrate.unwrap_or(DEFAULT_BITRATE);
                let pad_len = svc.pad_bytes(DEFAULT_BITRATE);
                let mut out_id = service_output_id(svc, &st.id);
                if carried.get(&(st.id.clone(), out_id.clone())).is_some_and(|n| *n > 1) && texts_differ_by_mux(svc, st) {
                    out_id.push('-');
                    out_id.push_str(&m.id);
                }
                let src = c.sources.iter_mut().find(|s| s.id == st.id).expect("source of the station");
                match src.outputs.iter_mut().find(|o| o.id == out_id) {
                    Some(o) => {
                        if o.pad_socket.is_none() {
                            o.pad_socket = svc.pad_socket.clone();
                        }
                    }
                    None => {
                        // the variables in the texts stand for this mux and this service
                        let vars = crate::vars::of_service(&mux_vars, svc, bitrate);
                        let dls = svc.dls.as_ref().or(st.dls.as_ref()).map(|d| crate::vars::expanded(d, &vars));
                        let sls = svc.sls.as_ref().or(st.sls.as_ref()).map(|s| crate::vars::expanded(s, &vars));
                        // kept for the texts that come while the station runs
                        let reads_a_file = dls.as_ref().is_some_and(texts_come_later);
                        src.outputs.push(EncoderOutput {
                            id: out_id.clone(),
                            codec,
                            bitrate,
                            sample_rate: svc.sample_rate,
                            pad_len,
                            gain_db: st.gain_db,
                            bandwidth_hz: svc.bandwidth_hz,
                            mp2_psy: svc.mp2_psy,
                            mp2_mode: svc.mp2_mode,
                            dls,
                            sls,
                            pad_socket: svc.pad_socket.clone(),
                            vars: if reads_a_file { vars } else { Default::default() },
                        });
                    }
                }
                let subch_id = svc.subch_id.unwrap_or_else(|| {
                    let n = (0..64).find(|n| !taken.contains(n)).unwrap_or(63);
                    taken.insert(n);
                    n
                });
                subs.push(Subchannel {
                    id: svc.id.clone(),
                    subch_id,
                    kind: if codec == Codec::Mp2 { SubchannelKind::Dab } else { SubchannelKind::DabPlus },
                    bitrate,
                    protection: svc.protection.unwrap_or_else(default_protection),
                    // encoded by an encoder of its own that sends EDI here; else by DABforge
                    input: match svc.external_edi.clone().filter(|u| !u.trim().is_empty()) {
                        Some(uri) => Input::Edi { uri },
                        None => Input::Encoder { output: format!("{}/{}", st.id, out_id), external_zmq: svc.external_zmq.clone() },
                    },
                });
                if svc.components.is_empty() {
                    let user_apps = if !svc.user_apps.is_empty() {
                        svc.user_apps.clone()
                    } else if svc.sls.is_some() {
                        vec!["slideshow".into()]
                    } else {
                        station_apps(st)
                    };
                    svc.components.push(Component { subchannel: svc.id.clone(), user_apps, ..Default::default() });
                }
                svc.station = None;
                svc.bitrate = None;
                svc.protection = None;
                svc.codec = None;
                svc.subch_id = None;
                svc.pad_len = None;
                svc.pad_kbps = None;
                svc.external_zmq = None;
                svc.external_edi = None;
                svc.pad_socket = None;
                svc.mp2_psy = None;
                svc.mp2_mode = None;
                svc.user_apps.clear();
                svc.sample_rate = None;
                svc.bandwidth_hz = None;
                svc.dls = None;
                svc.sls = None;
            }
            // the stations' sub-channels first, in the order of the services, then the others
            subs.append(&mut m.subchannels);
            m.subchannels = subs;
        }
        // stations given to partners: an encoder output of the station for each
        for p in &self.partners {
            for g in &p.gives {
                let Some(st) = self.stations.iter().find(|s| s.id == g.station) else { continue };
                let Some(src) = c.sources.iter_mut().find(|s| s.id == st.id) else { continue };
                let id = Give::output_id(&p.id);
                if src.outputs.iter().any(|o| o.id == id) {
                    continue;
                }
                // on their mux: the station's own variables; what stands for the mux is not known here
                let vars = self.vars_on_no_mux(st, g.bitrate);
                let dls = g.dls.as_ref().or(st.dls.as_ref()).map(|d| crate::vars::expanded(d, &vars));
                let sls = g.sls.as_ref().or(st.sls.as_ref()).map(|s| crate::vars::expanded(s, &vars));
                let reads_a_file = dls.as_ref().is_some_and(texts_come_later);
                src.outputs.push(EncoderOutput {
                    id,
                    codec: g.codec,
                    bitrate: g.bitrate,
                    sample_rate: None,
                    pad_len: g.pad_len.unwrap_or(DEFAULT_PAD),
                    gain_db: st.gain_db,
                    bandwidth_hz: None,
                    mp2_psy: None,
                    mp2_mode: None,
                    dls,
                    sls,
                    pad_socket: None,
                    vars: if reads_a_file { vars } else { Default::default() },
                });
            }
        }
        // stations taken from partners: a sub-channel fed by what they send
        for m in &mut c.muxes {
            let mut taken: HashSet<u8> = m.subchannels.iter().map(|s| s.subch_id).collect();
            taken.extend(m.services.iter().filter_map(|s| s.subch_id));
            let mut subs = Vec::new();
            for svc in &mut m.services {
                let Some(t) = svc.take.as_ref().and_then(|id| self.partners.iter().flat_map(|p| &p.takes).find(|t| &t.id == id)) else { continue };
                if svc.id.is_empty() {
                    svc.id = t.id.clone();
                }
                if svc.label.is_empty() {
                    svc.label = t.label.clone();
                }
                if svc.short_label.is_empty() {
                    svc.short_label = t.short_label.clone();
                }
                if svc.sid.0 == 0 {
                    svc.sid = t.sid;
                }
                svc.pty = svc.pty.or(t.pty);
                svc.language = svc.language.or(t.language);
                svc.ecc = svc.ecc.or(t.ecc);
                let subch_id = svc.subch_id.unwrap_or_else(|| {
                    let n = (0..64).find(|n| !taken.contains(n)).unwrap_or(63);
                    taken.insert(n);
                    n
                });
                subs.push(Subchannel {
                    id: svc.id.clone(),
                    subch_id,
                    kind: SubchannelKind::DabPlus,
                    bitrate: t.bitrate,
                    protection: svc.protection.unwrap_or_else(default_protection),
                    input: Input::Take { take: t.id.clone() },
                });
                if svc.components.is_empty() {
                    let user_apps = if !svc.user_apps.is_empty() {
                        svc.user_apps.clone()
                    } else if t.slideshow == Some(false) {
                        Vec::new()
                    } else {
                        vec!["slideshow".into()]
                    };
                    svc.components.push(Component { subchannel: svc.id.clone(), user_apps, ..Default::default() });
                }
                svc.take = None;
                svc.bitrate = None;
                svc.protection = None;
                svc.subch_id = None;
                svc.user_apps.clear();
            }
            m.subchannels.append(&mut subs);
        }
        // the programme guide: a packet sub-channel of its own and the data service that names it
        for (m, src) in c.muxes.iter_mut().zip(&self.muxes) {
            let Some(spi) = &src.spi else { continue };
            if m.subchannels.iter().any(|s| matches!(s.input, Input::Spi { .. })) {
                continue;
            }
            let Some(doc) = self.spi_doc(src) else { continue };
            let taken: HashSet<u8> = m.subchannels.iter().map(|s| s.subch_id).collect();
            let subch_id = spi.subch_id.filter(|n| !taken.contains(n)).unwrap_or_else(|| (0..64).rev().find(|n| !taken.contains(n)).unwrap_or(63));
            let mut id = "epg".to_string();
            while m.subchannels.iter().any(|s| s.id == id) || m.services.iter().any(|s| s.id == id) {
                id.push('-');
            }
            // a data service has a SId of 32 bits: the country code, the mux, a number
            let sid = spi.sid.unwrap_or_else(|| {
                let mut n = ((m.ecc.0 & 0xFF) << 24) | ((m.eid.0 & 0xFFFF) << 8) | 0x01;
                while m.services.iter().any(|s| s.sid.0 == n) {
                    n += 1;
                }
                Hex(n)
            });
            // enhanced packet mode, with its own error correction, in packets of at most 48 bytes:
            // as broadcasters send the guide whose logos a car radio shows
            m.subchannels.push(Subchannel {
                id: id.clone(),
                subch_id,
                kind: SubchannelKind::EnhancedPacket,
                bitrate: spi.bitrate,
                protection: spi.protection.unwrap_or_else(default_protection),
                input: Input::Spi { address: 1, packet_len: packet_len_for(spi.bitrate).min(48), radiodns: spi.source.as_deref() == Some("radiodns"), doc },
            });
            m.services.push(Service {
                id: id.clone(),
                sid,
                label: spi.label.clone().filter(|l| !l.trim().is_empty()).unwrap_or_else(|| "Programme Guide".into()),
                short_label: spi.short_label.clone().filter(|l| !l.trim().is_empty()).unwrap_or_else(|| "Guide".into()),
                // the guide goes in MSC data groups: FIG 0/3 says so (DG flag 0). A receiver that
                // believes the flag finds nothing in the packets otherwise, and shows no logo
                components: vec![Component { subchannel: id, user_apps: vec!["spi".into()], data_type: Some(60), packet_address: Some(1), data_groups: true, ..Default::default() }],
                ..Default::default()
            });
        }
        c
    }

    /// The same config with stations wherever the detailed form allows it: an audio service with one
    /// component whose sub-channel takes an encoder output of a source, when every encoder output of
    /// that source is used that way (or not at all) and none is offered to partners. Sources of the
    /// same programme (same SId of their services, same streams) become one station; a mux whose
    /// output had other text or slides keeps them as its own. Running it (`lowered`) gives the same
    /// muxes; only the encoder output ids change ("main" becomes "96k").
    pub fn upgraded(&self) -> Config {
        let mut c = self.clone();
        struct Cand {
            mux: usize,
            service: usize,
            sub: usize,
            output: String,
        }
        let mut by_source: HashMap<String, Vec<Cand>> = HashMap::new();
        let mut used_otherwise: HashSet<String> = HashSet::new();
        for (mi, m) in self.muxes.iter().enumerate() {
            let mut sub_users: HashMap<&str, usize> = HashMap::new();
            for s in &m.services {
                for comp in &s.components {
                    *sub_users.entry(comp.subchannel.as_str()).or_default() += 1;
                }
            }
            for (xi, sub) in m.subchannels.iter().enumerate() {
                let Input::Encoder { output, .. } = &sub.input else { continue };
                let src = output.split('/').next().unwrap_or_default().to_string();
                let svc = m.services.iter().position(|s| s.station.is_none() && s.components.len() == 1 && s.components[0].subchannel == sub.id);
                let fits = sub.kind.is_audio() && sub_users.get(sub.id.as_str()) == Some(&1);
                match svc.filter(|_| fits) {
                    Some(si) => by_source.entry(src).or_default().push(Cand { mux: mi, service: si, sub: xi, output: output.clone() }),
                    None => {
                        used_otherwise.insert(src);
                    }
                }
            }
        }
        for g in self.partners.iter().flat_map(|p| &p.gives) {
            used_otherwise.insert(g.station.clone());
        }
        // the sources that can go, with the encoder output of each candidate
        let mut eligible: Vec<(&Source, Vec<(&Cand, &EncoderOutput)>)> = Vec::new();
        for src in &self.sources {
            let Some(cands) = by_source.get(&src.id) else { continue };
            if used_otherwise.contains(&src.id) || self.stations.iter().any(|s| s.id == src.id) {
                continue;
            }
            let pairs: Vec<_> = cands
                .iter()
                .filter_map(|cd| {
                    let oid = cd.output.split_once('/').map(|x| x.1).unwrap_or_default();
                    src.outputs.iter().find(|o| o.id == oid).map(|o| (cd, o))
                })
                .collect();
            if pairs.len() != cands.len() || pairs.iter().any(|(_, o)| o.gain_db != pairs[0].1.gain_db) {
                continue;
            }
            eligible.push((src, pairs));
        }
        // sources of the same programme together
        let sid_of = |cd: &Cand| self.muxes[cd.mux].services[cd.service].sid;
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for (i, (src, pairs)) in eligible.iter().enumerate() {
            let same = groups.iter_mut().find(|g| {
                let (s0, p0) = &eligible[g[0]];
                s0.inputs == src.inputs
                    && s0.delay_ms == src.delay_ms
                    && s0.retime == src.retime
                    && s0.now_playing == src.now_playing
                    && sid_of(p0[0].0) == sid_of(pairs[0].0)
                    && p0[0].1.gain_db == pairs[0].1.gain_db
                    // not twice in the same mux
                    && !g.iter().any(|&j| eligible[j].1.iter().any(|(a, _)| pairs.iter().any(|(b, _)| a.mux == b.mux)))
            });
            match same {
                Some(g) => g.push(i),
                None => groups.push(vec![i]),
            }
        }
        let mut drop_subs: Vec<(usize, usize)> = Vec::new();
        let mut renamed: HashMap<String, String> = HashMap::new();
        for g in groups {
            let (src, pairs) = &eligible[g[0]];
            let (cd0, out0) = pairs[0];
            let svc0 = &self.muxes[cd0.mux].services[cd0.service];
            let station = Station {
                id: src.id.clone(),
                label: svc0.label.clone(),
                short_label: svc0.short_label.clone(),
                sid: Some(svc0.sid),
                ecc: svc0.ecc,
                pty: svc0.pty,
                language: svc0.language,
                inputs: src.inputs.clone(),
                delay_ms: src.delay_ms,
                retime: src.retime,
                now_playing: src.now_playing.clone(),
                gain_db: out0.gain_db,
                loudness_auto: src.loudness_auto,
                dls: out0.dls.clone(),
                sls: out0.sls.clone(),
                description: None,
                logo: None,
                logo_sizes: Default::default(),
                logo_zoom: None,
                logo_background: None,
                fm: Vec::new(),
                fm_aligned: false,
                lsn: None,
                also_on: Vec::new(),
                streams: Vec::new(),
            };
            for &i in &g {
                let (other, pairs) = &eligible[i];
                renamed.insert(other.id.clone(), station.id.clone());
                for (cd, out) in pairs {
                    let sub = &self.muxes[cd.mux].subchannels[cd.sub];
                    let old = &self.muxes[cd.mux].services[cd.service];
                    let Input::Encoder { external_zmq, .. } = &sub.input else { continue };
                    let apps = old.components[0].user_apps.clone();
                    let own_sls = (out.sls != station.sls).then(|| out.sls.clone()).flatten();
                    let default_apps = if own_sls.is_some() || (out.sls == station.sls && station.sls.is_some()) { vec!["slideshow".to_string()] } else { Vec::new() };
                    c.muxes[cd.mux].services[cd.service] = Service {
                        id: if old.id == station.id { String::new() } else { old.id.clone() },
                        station: Some(station.id.clone()),
                        take: None,
                        sid: if Some(old.sid) == station.sid { Hex(0) } else { old.sid },
                        ecc: if old.ecc == station.ecc { None } else { old.ecc },
                        label: if old.label == station.label { String::new() } else { old.label.clone() },
                        short_label: if old.short_label == station.short_label { String::new() } else { old.short_label.clone() },
                        bitrate: Some(sub.bitrate),
                        protection: Some(sub.protection),
                        codec: (out.codec != Codec::Auto).then_some(out.codec),
                        subch_id: Some(sub.subch_id),
                        pad_len: (out.pad_len != DEFAULT_PAD).then_some(out.pad_len),
                        pad_kbps: None,
                        external_zmq: external_zmq.clone(),
                        external_edi: None,
                        pad_socket: out.pad_socket.clone(),
                        mp2_psy: out.mp2_psy,
                        mp2_mode: out.mp2_mode,
                        user_apps: if apps == default_apps { Vec::new() } else { apps },
                        sample_rate: out.sample_rate,
                        bandwidth_hz: out.bandwidth_hz,
                        dls: (out.dls != station.dls).then(|| out.dls.clone().unwrap_or_default()),
                        sls: own_sls,
                        enabled: old.enabled,
                        hide_when_silent_s: old.hide_when_silent_s,
                        pty: if old.pty == station.pty { None } else { old.pty },
                        language: if old.language == station.language { None } else { old.language },
                        components: Vec::new(),
                    };
                    drop_subs.push((cd.mux, cd.sub));
                }
            }
            c.stations.push(station);
        }
        drop_subs.sort_unstable_by(|a, b| b.cmp(a));
        drop_subs.dedup();
        for (mi, xi) in drop_subs {
            c.muxes[mi].subchannels.remove(xi);
        }
        c.sources.retain(|s| !renamed.contains_key(&s.id));
        // the silence guards name stations now
        for m in &mut c.muxes {
            if let Some(g) = &mut m.silence_guard {
                for s in &mut g.sources {
                    if let Some(n) = renamed.get(s) {
                        *s = n.clone();
                    }
                }
                g.sources.dedup();
            }
        }
        c.linking_to_stations();
        c
    }

    /// Linking written out at a mux that only says what its stations can say of themselves (an
    /// imported setup has it there) becomes what the stations say: the FM frequencies of a
    /// station with its PI, whether FM is in time, the number of its linkage set; the channel
    /// of a mux of this config; a mux of another operator and the stations that are on it too.
    /// Every mux gets its linking from that again, the same as it was. A mux whose stations
    /// are on another one too and that is not named in the tables of that one stays unnamed
    /// there (`hidden_from_linking`). What cannot be said at a station stays as it is written.
    fn linking_to_stations(&mut self) {
        let had: Vec<bool> = self.muxes.iter().map(|m| !m.manual_linking && !(m.linkage_sets.is_empty() && m.frequency_info.is_empty() && m.other_services.is_empty())).collect();
        if !had.iter().any(|h| *h) {
            return;
        }
        let stations_of = |m: &Mux| -> HashSet<String> { m.services.iter().filter_map(|s| s.station.clone()).collect() };
        // a mux that shares stations with muxes that have tables of their own, none of which names it
        let named: Vec<HashSet<u32>> = self
            .muxes
            .iter()
            .map(|m| {
                m.other_services.iter().flat_map(|o| o.ensembles.iter().map(|e| e.0)).chain(m.frequency_info.iter().filter(|f| f.modulation.eq_ignore_ascii_case("dab")).map(|f| f.ident.0)).collect()
            })
            .collect();
        for oi in 0..self.muxes.len() {
            let mine = stations_of(&self.muxes[oi]);
            let sharers: Vec<usize> = (0..self.muxes.len()).filter(|mi| *mi != oi && had[*mi] && !stations_of(&self.muxes[*mi]).is_disjoint(&mine)).collect();
            if !sharers.is_empty() && sharers.iter().all(|mi| !named[*mi].contains(&self.muxes[oi].eid.0)) {
                self.muxes[oi].hidden_from_linking = true;
            }
        }
        // what every mux wrote out before anything is moved: the stations it has a set for, and
        // the ensembles it names for each SId. A mux with tables of its own that does not say
        // of a station what another one says keeps it that way: such a table is not moved.
        let key_of = |svc: &Service| if svc.id.is_empty() { svc.station.clone().unwrap_or_default() } else { svc.id.clone() };
        let set_keys: Vec<HashSet<String>> = self.muxes.iter().map(|m| m.linkage_sets.iter().map(|l| l.key_service.clone()).collect()).collect();
        let names: Vec<HashMap<u32, HashSet<u32>>> = self.muxes.iter().map(|m| m.other_services.iter().map(|o| (o.sid.0, o.ensembles.iter().map(|e| e.0).collect())).collect()).collect();
        let carries: Vec<Vec<(String, String)>> =
            self.muxes.iter().map(|m| m.services.iter().filter(|s| s.station.is_some()).map(|s| (s.station.clone().unwrap_or_default(), key_of(s))).collect()).collect();
        for mi in (0..self.muxes.len()).filter(|mi| had[*mi]) {
            // --- FM: a hard, active set of a station whose links are all FM programmes with a list of frequencies
            let sets = std::mem::take(&mut self.muxes[mi].linkage_sets);
            let mut kept = Vec::new();
            for set in sets {
                let m = &self.muxes[mi];
                let station =
                    m.services.iter().find(|s| s.station.is_some() && (s.id == set.key_service || (s.id.is_empty() && s.station.as_deref() == Some(set.key_service.as_str())))).and_then(|svc| {
                        let si = self.stations.iter().position(|st| Some(&st.id) == svc.station.as_ref())?;
                        let sid = if svc.sid.0 != 0 { svc.sid } else { self.stations[si].sid? };
                        Some((si, sid))
                    });
                let lists: Vec<Option<&FrequencyInfo>> =
                    set.links.iter().map(|l| m.frequency_info.iter().find(|f| l.kind == LinkKind::Fm && f.modulation.eq_ignore_ascii_case("fm") && !f.other_ensemble && f.ident == l.id)).collect();
                let fits =
                    set.hard && set.active && !set.international && !set.links.is_empty() && lists.iter().all(|f| f.is_some_and(|f| f.frequencies.iter().all(|x| x.trim().parse::<f32>().is_ok())));
                // another mux with tables of its own that carries the station and has no set for it
                let alone = |si: usize| {
                    let id = &self.stations[si].id;
                    (0..self.muxes.len()).filter(|oi| *oi != mi && had[*oi]).all(|oi| carries[oi].iter().filter(|(st, _)| st == id).all(|(_, key)| set_keys[oi].contains(key)))
                };
                let Some((si, sid)) = station.filter(|(si, _)| fits && alone(*si)) else {
                    kept.push(set);
                    continue;
                };
                let mut add: Vec<crate::FmFrequency> = Vec::new();
                let mut aligned = false;
                for (link, list) in set.links.iter().zip(&lists) {
                    let list = list.expect("checked above");
                    aligned |= list.continuity;
                    for mhz in list.frequencies.iter().filter_map(|x| x.trim().parse::<f32>().ok()) {
                        add.push(crate::FmFrequency { mhz, pi: (link.id != sid).then_some(link.id) });
                    }
                }
                let st = &mut self.stations[si];
                for f in add {
                    if !st.fm.iter().any(|x| (x.mhz - f.mhz).abs() < 0.01 && x.pi.unwrap_or(sid) == f.pi.unwrap_or(sid)) {
                        st.fm.push(f);
                    }
                }
                st.fm_aligned |= aligned;
                if st.lsn.is_none() && set.lsn.0 != (sid.0 & 0xFFF) {
                    st.lsn = Some(set.lsn);
                }
            }
            // the lists of the programmes that went to their stations
            let gone: Vec<Hex> = {
                let m = &self.muxes[mi];
                let still: HashSet<u32> = kept.iter().flat_map(|l| l.links.iter().filter(|k| k.kind == LinkKind::Fm).map(|k| k.id.0)).collect();
                let moved: HashSet<u32> = m
                    .services
                    .iter()
                    .filter_map(|s| s.station.as_ref())
                    .filter_map(|id| self.stations.iter().find(|st| &st.id == id))
                    .flat_map(|st| st.fm.iter().map(move |f| f.pi.or(st.sid).map(|h| h.0).unwrap_or(0)))
                    .collect();
                m.frequency_info.iter().filter(|f| f.modulation.eq_ignore_ascii_case("fm") && !f.other_ensemble && moved.contains(&f.ident.0) && !still.contains(&f.ident.0)).map(|f| f.ident).collect()
            };
            self.muxes[mi].linkage_sets = kept;
            self.muxes[mi].frequency_info.retain(|f| !(f.modulation.eq_ignore_ascii_case("fm") && gone.contains(&f.ident)));

            // --- other ensembles: a list of one frequency tells the channel of that mux
            let own_eid = self.muxes[mi].eid;
            let lists: Vec<(Hex, &'static str, bool)> = self.muxes[mi]
                .frequency_info
                .iter()
                .filter(|f| f.modulation.eq_ignore_ascii_case("dab") && f.other_ensemble && f.frequencies.len() == 1)
                .filter_map(|f| Some((f.ident, f.frequencies[0].trim().parse::<f32>().ok().and_then(|mhz| band::channel_of_khz((mhz * 1000.0).round() as u32))?, f.continuity)))
                .collect();
            for (eid, channel, _) in &lists {
                if let Some(o) = self.muxes.iter_mut().find(|o| o.eid == *eid) {
                    o.channel.get_or_insert_with(|| channel.to_string());
                } else if let Some(o) = self.other_muxes.iter_mut().find(|o| o.eid == *eid) {
                    o.channel.get_or_insert_with(|| channel.to_string());
                }
            }
            // --- a station that is on other ensembles too, with the same SId there
            let others = std::mem::take(&mut self.muxes[mi].other_services);
            let mut kept = Vec::new();
            for entry in others {
                let m = &self.muxes[mi];
                let station = m.services.iter().filter(|s| s.station.is_some()).find_map(|svc| {
                    let si = self.stations.iter().position(|st| Some(&st.id) == svc.station.as_ref())?;
                    let sid = if svc.sid.0 != 0 { svc.sid } else { self.stations[si].sid? };
                    (sid == entry.sid).then_some(si)
                });
                let Some(si) = station else {
                    kept.push(entry);
                    continue;
                };
                let id = self.stations[si].id.clone();
                // every ensemble it names must be one the station can name itself: this mux, a
                // mux of this config that carries it, or a mux of another operator, which then
                // every other mux with tables of its own must name for the station as well
                let ways: Vec<Option<Option<Hex>>> = entry
                    .ensembles
                    .iter()
                    .map(|eid| {
                        if *eid == own_eid {
                            return Some(None);
                        }
                        if let Some(o) = self.muxes.iter().find(|o| o.eid == *eid) {
                            return (!o.hidden_from_linking && o.services.iter().any(|s| s.station.as_deref() == Some(id.as_str()))).then_some(None);
                        }
                        let known = self.other_muxes.iter().any(|o| o.eid == *eid) || lists.iter().any(|l| l.0 == *eid);
                        let agreed = (0..self.muxes.len())
                            .filter(|oi| *oi != mi && had[*oi] && carries[*oi].iter().any(|(st, _)| *st == id))
                            .all(|oi| self.muxes[oi].eid == *eid || names[oi].get(&entry.sid.0).is_some_and(|e| e.contains(&eid.0)));
                        (known && agreed).then_some(Some(*eid))
                    })
                    .collect();
                if ways.iter().any(|w| w.is_none()) {
                    kept.push(entry);
                    continue;
                }
                for eid in ways.into_iter().flatten().flatten() {
                    let list = lists.iter().find(|l| l.0 == eid);
                    let mux = match self.other_muxes.iter().find(|o| o.eid == eid) {
                        Some(o) => o.id.clone(),
                        None => {
                            let id = format!("mux-{:x}", eid.0);
                            self.other_muxes.push(crate::OtherMux { id: id.clone(), label: format!("{:04X}", eid.0), eid, ecc: None, channel: list.map(|l| l.1.to_string()) });
                            id
                        }
                    };
                    let aligned = list.is_some_and(|l| l.2);
                    let st = &mut self.stations[si];
                    match st.also_on.iter_mut().find(|a| a.mux == mux) {
                        Some(a) => a.aligned |= aligned,
                        None => st.also_on.push(crate::AlsoOn { mux, sid: None, aligned }),
                    }
                }
            }
            self.muxes[mi].other_services = kept;
            // a list of an ensemble goes when it is made again from the channel of that mux and
            // nothing still written out here names the ensemble
            let still: HashSet<u32> = self.muxes[mi].other_services.iter().flat_map(|o| o.ensembles.iter().map(|e| e.0)).collect();
            let here = stations_of(&self.muxes[mi]);
            let made_again: Vec<Hex> = lists
                .iter()
                .filter(|(eid, channel, _)| {
                    let same = |c: &Option<String>| c.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(channel));
                    self.muxes.iter().any(|o| o.eid == *eid && !o.hidden_from_linking && same(&o.channel) && !stations_of(o).is_disjoint(&here))
                        || self.other_muxes.iter().any(|o| o.eid == *eid && same(&o.channel) && self.stations.iter().any(|st| here.contains(&st.id) && st.also_on.iter().any(|a| a.mux == o.id)))
                })
                .map(|l| l.0)
                .collect();
            self.muxes[mi].frequency_info.retain(|f| !(f.modulation.eq_ignore_ascii_case("dab") && f.other_ensemble && made_again.contains(&f.ident) && !still.contains(&f.ident.0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two muxes of an imported setup: the main one links its station to FM, the test mux
    /// carries the same station and names the main one, which does not name the test mux.
    const IMPORTED: &str = r#"
[[station]]
id = "one"
label = "Station One"
short_label = "One"
sid = "0x3101"
inputs = ["http://stream.example/one"]

[[mux]]
id = "main"
active = true
eid = "0x3001"
ecc = "0xE2"
label = "Main"
short_label = "Main"

[[mux.service]]
station = "one"
bitrate = 96
protection = "3-A"

[[mux.linkage_set]]
lsn = "0x2B1"
hard = true
active = true
international = false
key_service = "one"
link = [{ kind = "fm", id = "0xD3A1" }]

[[mux.frequency_info]]
id = "fi_one"
modulation = "fm"
other_ensemble = false
ident = "0xD3A1"
continuity = true
frequencies = ["101.4", "94.0"]

[[mux]]
id = "test"
active = true
eid = "0x3002"
ecc = "0xE2"
label = "Test"
short_label = "Test"

[[mux.service]]
station = "one"
bitrate = 96
protection = "3-A"

[[mux.linkage_set]]
lsn = "0x2B1"
hard = true
active = true
international = false
key_service = "one"
link = [{ kind = "fm", id = "0xD3A1" }]

[[mux.frequency_info]]
id = "fi_one"
modulation = "fm"
other_ensemble = false
ident = "0xD3A1"
continuity = true
frequencies = ["101.4", "94.0"]

[[mux.frequency_info]]
id = "fi_main"
modulation = "dab"
other_ensemble = true
ident = "0x3001"
continuity = true
frequencies = ["220.352"]

[[mux.other_service]]
sid = "0x3101"
ensembles = ["0x3001", "0x3002"]
"#;

    /// What a mux signals for linking, without the names the tables carry inside the config.
    fn signalled(c: &Config) -> Vec<String> {
        let mut out = Vec::new();
        for m in &c.lowered().muxes {
            for l in &m.linkage_sets {
                out.push(format!("{} set {:x} {} {} {:?}", m.id, l.lsn.0, l.hard, l.key_service, l.links.iter().map(|k| (k.kind, k.id.0)).collect::<Vec<_>>()));
            }
            for f in &m.frequency_info {
                out.push(format!("{} list {} {:x} {} {} {:?}", m.id, f.modulation, f.ident.0, f.other_ensemble, f.continuity, f.frequencies));
            }
            for o in &m.other_services {
                let mut e: Vec<u32> = o.ensembles.iter().map(|e| e.0).filter(|e| *e != m.eid.0).collect();
                e.sort_unstable();
                out.push(format!("{} other {:x} {:?}", m.id, o.sid.0, e));
            }
        }
        out.sort();
        out
    }

    #[test]
    fn linking_of_an_imported_setup_moves_to_its_stations() {
        let cfg = Config::from_toml(IMPORTED).unwrap();
        let up = cfg.upgraded();
        let st = &up.stations[0];
        assert_eq!(st.fm.iter().map(|f| (f.mhz, f.pi)).collect::<Vec<_>>(), [(101.4, Some(Hex(0xD3A1))), (94.0, Some(Hex(0xD3A1)))]);
        assert!(st.fm_aligned);
        assert_eq!(st.lsn, Some(Hex(0x2B1)));
        // nothing is left written out at the muxes; the main one has its channel from the list
        for m in &up.muxes {
            assert!(m.linkage_sets.is_empty() && m.frequency_info.is_empty() && m.other_services.is_empty(), "{}: {:?} {:?} {:?}", m.id, m.linkage_sets, m.frequency_info, m.other_services);
        }
        assert_eq!(up.muxes[0].channel.as_deref(), Some("11C"));
        // the main mux did not name the test mux: it still does not
        assert!(up.muxes[1].hidden_from_linking && !up.muxes[0].hidden_from_linking);
        // and on air nothing changed
        assert_eq!(signalled(&cfg.with_hidden(1)), signalled(&up));
        // done again, it stays as it is
        assert_eq!(up.upgraded(), up);
    }

    #[test]
    fn a_table_another_mux_does_not_agree_with_stays_at_its_mux() {
        // the test mux says the FM list is of another ensemble: a station cannot say that
        let cfg = Config::from_toml(&IMPORTED.replacen(
            "other_ensemble = false\nident = \"0xD3A1\"\ncontinuity = true\nfrequencies = [\"101.4\", \"94.0\"]\n\n[[mux.frequency_info]]\nid = \"fi_main\"",
            "other_ensemble = true\nident = \"0xD3A1\"\ncontinuity = true\nfrequencies = [\"101.4\", \"94.0\"]\n\n[[mux.frequency_info]]\nid = \"fi_main\"",
            1,
        ))
        .unwrap();
        let up = cfg.upgraded();
        assert_eq!(up.stations[0].fm.len(), 2);
        assert!(up.muxes[0].linkage_sets.is_empty());
        assert_eq!((up.muxes[1].linkage_sets.len(), up.muxes[1].frequency_info.iter().filter(|f| f.modulation == "fm").count()), (1, 1));
        assert_eq!(signalled(&cfg.with_hidden(1)), signalled(&up));
    }

    impl Config {
        /// As it is, with one mux kept out of the linking of the others (what the import means).
        fn with_hidden(&self, mux: usize) -> Config {
            let mut c = self.clone();
            c.muxes[mux].hidden_from_linking = true;
            c
        }
    }

    #[test]
    fn the_guide_names_fm_frequencies_the_mux_signals_itself() {
        // linking written out at the mux (as an imported setup has it), nothing at the station
        let cfg = Config::from_toml(
            r#"
[[station]]
id = "one"
label = "Station One"
short_label = "One"
sid = "0x3101"
inputs = ["http://stream.example/one"]

[[station]]
id = "two"
label = "Station Two"
short_label = "Two"
sid = "0x3102"
inputs = ["http://stream.example/two"]

[[mux]]
id = "main"
eid = "0x3001"
ecc = "0xE2"
label = "Main"
short_label = "Main"

[mux.spi]

[[mux.service]]
station = "one"
bitrate = 96
protection = "3-A"

[[mux.service]]
station = "two"
bitrate = 96
protection = "3-A"

[[mux.linkage_set]]
lsn = "0x2B1"
hard = true
active = true
international = false
key_service = "one"
link = [{ kind = "fm", id = "0xD3A1" }]

[[mux.frequency_info]]
id = "fi_one"
modulation = "fm"
other_ensemble = false
ident = "0xD3A1"
continuity = true
frequencies = ["101.4", "94.0"]
"#,
        )
        .unwrap();
        let doc = cfg.spi_doc(&cfg.muxes[0]).unwrap();
        assert_eq!(doc.services[0].fm, [(0xD3A1, 101.4), (0xD3A1, 94.0)]);
        assert!(doc.services[1].fm.is_empty());
    }

    const LINKED: &str = r#"
[[station]]
id = "one"
label = "Station One"
short_label = "One"
sid = "0x3101"
inputs = ["http://stream.example/one"]
[[station.fm]]
mhz = 101.4
[[station.fm]]
mhz = 94.0
[[station.also_on]]
mux = "city"

[[other_mux]]
id = "city"
label = "City"
eid = "0x4ABC"
channel = "10D"

[[mux]]
id = "a"
eid = "0x3001"
ecc = "0xE2"
label = "Mux A"
short_label = "A"
channel = "11C"
[[mux.service]]
station = "one"
bitrate = 96

[[mux]]
id = "b"
eid = "0x3002"
ecc = "0xE2"
label = "Mux B"
short_label = "B"
manual_linking = true
[[mux.service]]
station = "one"
bitrate = 64
"#;

    #[test]
    fn automatic_loudness_goes_from_the_station_to_its_source_and_back() {
        let text = LINKED.replace("inputs = [\"http://stream.example/one\"]", "inputs = [\"http://stream.example/one\"]\nloudness_auto = true");
        let low = Config::from_toml(&text).unwrap().lowered();
        assert!(low.sources.iter().find(|s| s.id == "one").expect("its source").loudness_auto);
        assert!(!Config::from_toml(LINKED).unwrap().lowered().sources[0].loudness_auto);
    }

    const PARTNERS: &str = r#"
[[station]]
id = "one"
label = "Station One"
short_label = "One"
sid = "0x3101"
inputs = ["http://stream.example/one"]

[[partner]]
id = "city"
name = "City DAB"
allow = ["203.0.113.0/24"]

[[partner.give]]
station = "one"
bitrate = 64
codec = "he_aac_v2"
to = "mux.city.example:9210"

[[partner.take]]
id = "city-one"
label = "City One"
short_label = "CityOne"
sid = "0x4101"
bitrate = 128
listen = "0.0.0.0:9201"

[[mux]]
id = "a"
active = true
eid = "0x3001"
ecc = "0xE2"
label = "Mux A"
short_label = "A"
[[mux.output]]
kind = "edi_tcp"
listen = "0.0.0.0:9000"
[[mux.service]]
station = "one"
bitrate = 96
[[mux.service]]
take = "city-one"
protection = "2-A"
"#;

    #[test]
    fn a_station_of_another_country_keeps_its_ecc_and_too_many_are_named() {
        // a mux of 0xE2 with twelve stations of 0xE0: FIG 0/9 holds nine of them
        let mut toml = String::from("[[mux]]\nid = \"a\"\nactive = true\neid = \"0x3001\"\necc = \"0xE2\"\nlabel = \"Mux A\"\nshort_label = \"A\"\n[mux.spi]\n");
        for i in 0..12 {
            toml.push_str(&format!("[[mux.service]]\nstation = \"s{i}\"\nbitrate = 32\nsubch_id = {i}\n"));
        }
        for i in 0..12 {
            toml.push_str(&format!("[[station]]\nid = \"s{i}\"\nlabel = \"Station {i}\"\nshort_label = \"S{i}\"\nsid = \"0xD{i:03X}\"\necc = \"0xE0\"\ninputs = [\"http://stream.example/{i}\"]\n"));
        }
        let cfg = Config::from_toml(&toml).unwrap();
        let low = cfg.lowered();
        assert_eq!(low.muxes[0].services.iter().filter(|s| s.ecc == Some(Hex(0xE0))).count(), 9, "the station's ECC on its service, where FIG 0/9 has room");
        let warnings: Vec<String> = crate::validate::validate(&cfg).into_iter().filter(|i| i.message.contains("FIG 0/9")).map(|i| i.message).collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("12 stations of other countries: FIG 0/9 has room for the country of 9 of them"), "{}", warnings[0]);
        assert!(warnings[0].contains("Station 9 (E0)") && !warnings[0].contains("Station 8 (E0)"), "{}", warnings[0]);
        // the guide names the station's own country in its bearers
        let doc = cfg.spi_doc(&cfg.muxes[0]).unwrap();
        let with: Vec<u32> = doc.services.iter().filter(|s| s.ecc == Some(0xE0)).map(|s| s.sid).collect();
        assert_eq!(with.len(), 9, "only those FIG 0/9 names: radios match the guide with it");
        // the same nine run with their country, the other three as of the mux's
        let ran: Vec<u32> = low.muxes[0].services.iter().filter(|s| s.ecc.is_some()).map(|s| s.sid.0).collect();
        assert_eq!(ran, with);
        // the experimental carousel: all twelve with their country, in two FIG 0/9
        let mut cfg = cfg;
        cfg.muxes[0].fig0_9_carousel = true;
        assert_eq!(cfg.lowered().muxes[0].services.iter().filter(|s| s.ecc == Some(Hex(0xE0))).count(), 12);
        assert_eq!(cfg.spi_doc(&cfg.muxes[0]).unwrap().services.iter().filter(|s| s.ecc == Some(0xE0)).count(), 12);
        let warnings: Vec<String> = crate::validate::validate(&cfg).into_iter().filter(|i| i.message.contains("FIG 0/9")).map(|i| i.message).collect();
        assert!(warnings.len() == 1 && warnings[0].contains("carousel") && warnings[0].contains("in 2 FIG 0/9"), "{warnings:?}");
    }

    #[test]
    fn a_station_given_gets_an_encoder_output_and_one_taken_a_sub_channel() {
        let cfg = Config::from_toml(PARTNERS).unwrap();
        let errors: Vec<String> = crate::validate::validate(&cfg).into_iter().filter(|i| i.level == crate::validate::Level::Error).map(|i| format!("{}: {}", i.place, i.message)).collect();
        assert_eq!(errors, Vec::<String>::new());
        let low = cfg.lowered();
        // ours for them: the bitrate and codec they asked for, beside the one of our own mux
        let src = low.sources.iter().find(|s| s.id == "one").unwrap();
        let out = src.outputs.iter().find(|o| o.id == Give::output_id("city")).expect("the output for the partner");
        assert_eq!((out.bitrate, out.codec), (64, Codec::HeAacV2));
        assert_eq!(src.outputs.len(), 2);
        // theirs for us: a sub-channel of their bitrate with our protection, named as they name it
        let m = &low.muxes[0];
        let sub = m.subchannels.iter().find(|s| s.id == "city-one").unwrap();
        assert_eq!((sub.bitrate, sub.protection.to_string().as_str()), (128, "2-A"));
        assert_eq!(sub.input, Input::Take { take: "city-one".into() });
        let svc = m.services.iter().find(|s| s.id == "city-one").unwrap();
        assert_eq!((svc.sid, svc.label.as_str(), svc.take.as_ref()), (Hex(0x4101), "City One", None));
        assert_eq!(svc.components[0].user_apps, ["slideshow"]);
        // the two sub-channels have ids of their own
        let ids: HashSet<u8> = m.subchannels.iter().map(|s| s.subch_id).collect();
        assert_eq!(ids.len(), m.subchannels.len());
        // a station nobody gives is an error, not a silent sub-channel
        let broken = PARTNERS.replace("take = \"city-one\"", "take = \"nobody\"");
        let issues = crate::validate::validate(&Config::from_toml(&broken).unwrap());
        assert!(issues.iter().any(|i| i.message.contains("no partner gives")), "{issues:?}");
        // a config with an `[exchange]` link loads
        let old = format!("{PARTNERS}\n[exchange]\nid = \"us\"\nlisten = \"0.0.0.0:7710\"\n[[exchange.peer]]\nid = \"x\"\ntoken = \"t\"\nstations = []\n");
        let cfg = Config::from_toml(&old).unwrap();
        assert!(crate::validate::validate(&cfg).iter().any(|i| i.message.contains("the [exchange] section is not used")));
        assert!(!cfg.to_toml().unwrap().contains("exchange"));
    }

    #[test]
    fn frequencies_of_a_station_become_the_linking_of_its_muxes() {
        let low = Config::from_toml(LINKED).unwrap().lowered();
        let a = &low.muxes[0];
        // a hard link to the FM programme, numbered from the SId
        assert_eq!(a.linkage_sets.len(), 1);
        let l = &a.linkage_sets[0];
        assert_eq!((l.lsn, l.hard, l.key_service.as_str()), (Hex(0x101), true, "one"));
        assert_eq!(l.links, vec![Link { kind: LinkKind::Fm, id: Hex(0x3101), ecc: None }]);
        // the FM frequencies, and where the two other ensembles are
        let fm = a.frequency_info.iter().find(|f| f.modulation == "fm").unwrap();
        assert_eq!(fm.frequencies, ["101.4", "94.0"]);
        let dab: Vec<_> = a.frequency_info.iter().filter(|f| f.modulation == "dab").collect();
        assert_eq!(dab.len(), 1, "mux b has no channel, the other operator's has");
        assert_eq!((dab[0].ident, dab[0].frequencies[0].as_str(), dab[0].other_ensemble), (Hex(0x4ABC), "215.072", true));
        // the station on the other ensembles
        assert_eq!(a.other_services, vec![OtherService { sid: Hex(0x3101), ensembles: vec![Hex(0x3002), Hex(0x4ABC)] }]);
        // a mux that writes its linking out itself gets none made
        let b = &low.muxes[1];
        assert!(b.linkage_sets.is_empty() && b.frequency_info.is_empty() && b.other_services.is_empty());
    }

    const OLD: &str = r#"
[[mux]]
id = "m"
active = true
eid = "0x3001"
ecc = "0xE2"
label = "Mux"
short_label = "Mux"

[[mux.service]]
id = "one"
sid = "0x3101"
label = "Station One"
short_label = "One"
pty = 10
[[mux.service.component]]
subchannel = "one"
user_apps = ["slideshow"]

[[mux.service]]
id = "epg"
sid = "0x3109"
label = "EPG"
short_label = "EPG"
[[mux.service.component]]
subchannel = "spi"
data_type = 60
packet_address = 1

[[mux.subchannel]]
id = "one"
subch_id = 3
kind = "dabplus"
bitrate = 96
protection = "2-A"
input = { kind = "encoder", output = "one/main" }

[[mux.subchannel]]
id = "spi"
subch_id = 6
kind = "packet"
bitrate = 16
protection = "3-A"
input = { kind = "file", path = "/spi/out.dat" }

[[source]]
id = "one"
inputs = ["http://stream.example/one"]
now_playing = { kind = "icy" }
[[source.output]]
id = "main"
bitrate = 96
[source.output.dls]
prefix = "Now:"
[source.output.sls]
style = "band"
"#;

    #[test]
    fn upgrade_then_lower_gives_the_same_mux() {
        let old = Config::from_toml(OLD).unwrap();
        let up = old.upgraded();
        assert_eq!(up.stations.len(), 1);
        assert!(up.sources.is_empty());
        let st = &up.stations[0];
        assert_eq!((st.label.as_str(), st.sid, st.pty), ("Station One", Some(Hex(0x3101)), Some(10)));
        let svc = &up.muxes[0].services[0];
        assert_eq!(svc.station.as_deref(), Some("one"));
        assert_eq!((svc.bitrate, svc.subch_id, svc.label.as_str()), (Some(96), Some(3), ""));
        // the data service stays as it was
        assert_eq!(up.muxes[0].subchannels.len(), 1);
        // the file round-trips
        let text = up.to_toml().unwrap();
        assert!(text.contains("[[station]]"), "{text}");
        let again = Config::from_toml(&text).unwrap();
        assert_eq!(again, up);

        let low = up.lowered();
        let m = &low.muxes[0];
        let one = m.subchannels.iter().find(|s| s.id == "one").unwrap();
        assert_eq!((one.subch_id, one.bitrate, one.protection.to_string().as_str()), (3, 96, "2-A"));
        assert_eq!(one.input, Input::Encoder { output: "one/96k".into(), external_zmq: None });
        let svc = m.services.iter().find(|s| s.id == "one").unwrap();
        assert_eq!((svc.sid, svc.label.as_str(), svc.pty), (Hex(0x3101), "Station One", Some(10)));
        assert_eq!(svc.components[0].user_apps, ["slideshow"]);
        let src = low.sources.iter().find(|s| s.id == "one").unwrap();
        assert_eq!(src.outputs[0].dls.as_ref().unwrap().prefix.as_deref(), Some("Now:"));
        assert!(crate::validate::validate(&up).iter().all(|i| i.level != crate::validate::Level::Error), "{:?}", crate::validate::validate(&up));
    }

    #[test]
    fn one_programme_in_two_muxes_becomes_one_station() {
        let mut old = Config::from_toml(OLD).unwrap();
        let mut b = old.muxes[0].clone();
        b.id = "b".into();
        b.eid = Hex(0x3002);
        b.subchannels.retain(|s| s.id == "one");
        b.services.retain(|s| s.id == "one");
        b.subchannels[0].input = Input::Encoder { output: "b-one/main".into(), external_zmq: None };
        old.muxes.push(b);
        let mut src = old.sources[0].clone();
        src.id = "b-one".into();
        src.outputs[0].dls.as_mut().unwrap().prefix = Some("Test:".into());
        old.sources.push(src);
        let up = old.upgraded();
        assert_eq!(up.stations.len(), 1, "{:#?}", up.stations);
        let svc_b = &up.muxes[1].services[0];
        assert_eq!(svc_b.station.as_deref(), Some("one"));
        assert_eq!(svc_b.dls.as_ref().and_then(|d| d.prefix.as_deref()), Some("Test:"));
        let low = up.lowered();
        let outs: Vec<_> = low.sources[0].outputs.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(outs, ["96k", "96k-one"]);
        assert!(crate::validate::validate(&up).iter().all(|i| i.level != crate::validate::Level::Error), "{:?}", crate::validate::validate(&up));
    }

    #[test]
    fn two_muxes_share_an_encoder_with_the_same_carriage() {
        let text = r#"
[[station]]
id = "one"
label = "Station One"
short_label = "One"
sid = "0x3101"
inputs = ["http://stream.example/one"]

[[mux]]
id = "a"
eid = "0x3001"
ecc = "0xE2"
label = "A"
short_label = "A"
[[mux.service]]
station = "one"
bitrate = 96

[[mux]]
id = "b"
eid = "0x3002"
ecc = "0xE2"
label = "B"
short_label = "B"
[[mux.service]]
station = "one"
bitrate = 96
[[mux.service]]
id = "one-hq"
sid = "0x3102"
station = "one"
bitrate = 128
"#;
        let low = Config::from_toml(text).unwrap().lowered();
        let src = &low.sources[0];
        assert_eq!(src.outputs.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["96k", "128k"]);
        assert_eq!(low.muxes[1].subchannels.iter().map(|s| s.subch_id).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn an_encoder_of_its_own_over_edi_and_mp2_settings() {
        let text = r#"
[[station]]
id = "one"
label = "Station One"
short_label = "One"
sid = "0x3101"
inputs = ["http://stream.example/one"]

[[station]]
id = "two"
label = "Station Two"
short_label = "Two"
sid = "0x3102"
inputs = ["http://stream.example/two"]

[[mux]]
id = "a"
eid = "0x3001"
ecc = "0xE2"
label = "A"
short_label = "A"
[[mux.service]]
station = "one"
bitrate = 96
external_edi = "tcp://0.0.0.0:9001"
pad_socket = "one"
[[mux.service]]
station = "two"
bitrate = 128
codec = "mp2"
mp2_psy = 3
mp2_mode = "mono"
"#;
        let cfg = Config::from_toml(text).unwrap();
        let low = cfg.lowered();
        let subs = &low.muxes[0].subchannels;
        assert_eq!(subs[0].input, Input::Edi { uri: "tcp://0.0.0.0:9001".into() });
        // its encoder asks DABforge for the PAD
        assert_eq!(low.sources[0].outputs[0].pad_socket.as_deref(), Some("one"));
        let out = &low.sources[1].outputs[0];
        assert_eq!((out.codec, out.mp2_psy, out.mp2_mode), (Codec::Mp2, Some(3), Some(crate::Mp2Mode::Mono)));
        assert_eq!(subs[1].kind, SubchannelKind::Dab);
        let errors: Vec<_> = crate::validate::validate(&cfg).into_iter().filter(|i| i.level == crate::validate::Level::Error).collect();
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn variables_in_the_texts_stand_for_the_mux_the_station_is_on() {
        let text = r#"
[[station]]
id = "one"
label = "Station One"
short_label = "One"
sid = "0x3101"
inputs = ["http://stream.example/one"]
[station.dls]
station_text = "{station} on DAB+ {channel} ({frequency} MHz), {bitrate} kbps"
texts = ["{mux}", "no variable here"]
texts_file = "/data/texts.txt"
[station.sls]
style = "split"
[[station.sls.notice]]
label = "DAB+ {channel}"
headline = "Test broadcast"
footer = "{mux_short} {eid} {sid} {station_short} {nothing}"

[[station]]
id = "two"
label = "Station Two"
short_label = "Two"
sid = "0x3102"
inputs = ["http://stream.example/two"]
[station.dls]
station_text = "{station}, {bitrate} kbps"

[[mux]]
id = "a"
eid = "0x3001"
ecc = "0xE2"
label = "Mux A"
short_label = "A"
channel = "11c"
[[mux.service]]
station = "one"
bitrate = 96
[[mux.service]]
station = "two"
bitrate = 96

[[mux]]
id = "b"
eid = "0x3002"
ecc = "0xE2"
label = "Mux B"
short_label = "B"
[[mux.service]]
station = "one"
bitrate = 96
[[mux.service]]
station = "one"
id = "one-hq"
label = "One HQ"
short_label = "One HQ"
sid = "0x3109"
bitrate = 128
[[mux.service]]
station = "two"
bitrate = 96
"#;
        let cfg = Config::from_toml(text).unwrap();
        let low = cfg.lowered();
        let one = &low.sources[0];
        // the texts name the channel: each mux that takes the station the same way has its own
        assert_eq!(one.outputs.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["96k-a", "96k-b", "128k"]);
        let station_text = |i: usize| one.outputs[i].dls.as_ref().unwrap().station_text.clone().unwrap();
        assert_eq!(station_text(0), "Station One on DAB+ 11C (220.352 MHz), 96 kbps");
        assert_eq!(station_text(1), "Station One on DAB+  ( MHz), 96 kbps", "a mux without a channel");
        assert_eq!(station_text(2), "One HQ on DAB+  ( MHz), 128 kbps", "the names the service has on that mux");
        assert_eq!(one.outputs[0].dls.as_ref().unwrap().texts, ["Mux A", "no variable here"]);
        let notice = &one.outputs[0].sls.as_ref().unwrap().notices[0];
        assert_eq!((notice.label.as_str(), notice.headline.as_str(), notice.footer.as_str()), ("DAB+ 11C", "Test broadcast", "A 3001 3101 One {nothing}"));
        // for the lines of the texts file, which is read while the station runs
        assert_eq!(one.outputs[0].vars.get("channel").map(String::as_str), Some("11C"));
        assert_eq!(low.muxes[0].subchannels[0].input, Input::Encoder { output: "one/96k-a".into(), external_zmq: None });
        // a station whose texts name nothing of the mux is encoded once for both, as before
        let two = &low.sources[1];
        assert_eq!(two.outputs.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["96k"]);
        assert_eq!(two.outputs[0].dls.as_ref().unwrap().station_text.as_deref(), Some("Station Two, 96 kbps"));
        assert!(two.outputs[0].vars.is_empty());
        // what the editor shows of it, and what the check says
        assert_eq!(cfg.vars_of("one").get("channel").map(String::as_str), Some("11C"));
        let warnings: Vec<String> = crate::validate::validate(&cfg).into_iter().filter(|i| i.level == crate::validate::Level::Warning).map(|i| format!("{}: {}", i.place, i.message)).collect();
        assert!(warnings.iter().any(|w| w.starts_with("station Station One: its texts name {nothing}")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.starts_with("mux Mux B / station one: its texts name {channel}")), "{warnings:?}");
        assert!(!warnings.iter().any(|w| w.contains("Mux A") && w.contains("{channel}")), "{warnings:?}");
        // given to a partner: the station's own variables stand, those of the mux are empty, and the check says so
        let given = Config::from_toml(&format!("{text}\n[[partner]]\nid = \"city\"\n[[partner.give]]\nstation = \"one\"\nbitrate = 64\nto = \"mux.city.example:9210\"\n")).unwrap();
        let low = given.lowered();
        let theirs = low.sources[0].outputs.iter().find(|o| o.id == Give::output_id("city")).unwrap();
        assert_eq!(theirs.dls.as_ref().unwrap().station_text.as_deref(), Some("Station One on DAB+  ( MHz), 64 kbps"));
        let warnings: Vec<String> = crate::validate::validate(&given).into_iter().filter(|i| i.level == crate::validate::Level::Warning).map(|i| format!("{}: {}", i.place, i.message)).collect();
        assert!(warnings.iter().any(|w| w.starts_with("partner city / station one: its texts name the channel or the mux")), "{warnings:?}");
    }

    #[test]
    fn sub_channel_numbers_are_written_down_as_they_are_on_air() {
        let station = |id: &str, sid: u32| format!("[[station]]\nid = \"{id}\"\nlabel = \"Station {id}\"\nshort_label = \"{id}\"\nsid = \"0x{sid:X}\"\ninputs = [\"http://stream.example/{id}\"]\n");
        let text = format!(
            "{}{}{}{}",
            station("a", 0x3101),
            station("b", 0x3102),
            station("c", 0x3103),
            r#"
[[partner]]
id = "city"
name = "City DAB"
[[partner.take]]
id = "guest"
label = "Guest"
short_label = "Guest"
sid = "0x4101"
bitrate = 96
listen = "0.0.0.0:9201"

[[mux]]
id = "m"
active = true
eid = "0x3001"
ecc = "0xE2"
label = "Mux"
short_label = "Mux"
[[mux.service]]
station = "a"
[[mux.service]]
take = "guest"
[[mux.service]]
station = "b"
[[mux.service]]
station = "c"
"#
        );
        let c = Config::from_toml(&text).unwrap();
        // on air: the numbers they got when nothing was written down
        let on_air = c.lowered();
        assert_eq!(on_air.muxes[0].subchannels.iter().map(|s| (s.id.as_str(), s.subch_id)).collect::<Vec<_>>(), [("a", 0), ("b", 1), ("c", 2), ("guest", 3)]);
        let numbers = |c: &Config| -> Vec<Vec<(String, u8)>> { c.lowered().muxes.iter().map(|m| m.subchannels.iter().map(|s| (s.id.clone(), s.subch_id)).collect()).collect() };
        let before = numbers(&c);
        // the first station goes off each mux: without the numbers written down the others move
        let mut gone = c.clone();
        for m in &mut gone.muxes {
            if m.services.len() > 1 {
                m.services.remove(0);
            }
        }
        let mut pinned = gone.clone();
        pinned.pin_subchannels(Some(&on_air));
        for (m, was) in numbers(&pinned).iter().zip(&before) {
            for (id, n) in m {
                assert_eq!(was.iter().find(|(x, _)| x == id).map(|(_, n)| *n), Some(*n), "{id} keeps its number");
            }
        }
        assert!(pinned.muxes.iter().flat_map(|m| &m.services).filter(|s| s.station.is_some() || s.take.is_some()).all(|s| s.subch_id.is_some()));
        // nothing on air: the numbers it would get anyway
        let mut fresh = c.clone();
        fresh.pin_subchannels(None);
        assert_eq!(fresh.muxes[0].services.iter().map(|s| s.subch_id).collect::<Vec<_>>(), [Some(0), Some(3), Some(1), Some(2)]);
        assert_eq!(numbers(&fresh), before);
    }
}
