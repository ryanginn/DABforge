//! Service and programme information (SPI: ETSI TS 102 818, binary form TS 102 371) of a mux, made
//! from what its stations say about themselves: the SI document as XML (for the web and the preview)
//! and in its binary form, the logos in the sizes receivers take, and the MOT directory carousel in
//! packet mode that carries them on air.

use dabforge_config::{SpiDoc, SpiService};
use dabforge_pad::crc::crc16;
use dabforge_pad::mot::Header;
use image::{imageops, RgbaImage};

use crate::journaline::Packetizer;

/// What a station publishes about itself (through RadioDNS), by SId.
pub type Found = std::collections::HashMap<u32, crate::radiodns::Published>;

/// The document with the names and descriptions the stations publish themselves put in.
pub fn with_found(doc: &SpiDoc, found: &Found) -> SpiDoc {
    let mut d = doc.clone();
    for s in &mut d.services {
        if let Some(f) = found.get(&s.sid) {
            if let Some(n) = f.medium_name.clone().filter(|n| !n.trim().is_empty()) {
                s.label = n;
            }
            if let Some(n) = f.short_name.clone().filter(|n| !n.trim().is_empty()) {
                s.short_label = n;
            }
            if let Some(t) = f.description.clone().filter(|t| !t.trim().is_empty()) {
                s.description = Some(t);
            }
        }
    }
    d
}

/// A logo of a station in one of the sizes of the specification.
#[derive(Clone)]
pub struct Logo {
    /// the name it has in the carousel and next to SI.xml on the web
    pub name: String,
    pub sid: u32,
    pub width: u32,
    pub height: u32,
    pub png: Vec<u8>,
}

/// (width, height, the type the document gives it): the two every receiver takes, the two more a
/// mux may send, and the large one that is for the internet only (not sent on air).
pub const SIZES: [(u32, u32, &str); 5] =
    [(32, 32, "logo_colour_square"), (320, 240, "logo_unrestricted"), (112, 32, "logo_colour_rectangle"), (128, 128, "logo_unrestricted"), (600, 600, "logo_unrestricted")];

/// The sizes of a document: on air two or four, on the web the large one too.
fn sizes(doc: &SpiDoc, web: bool) -> Vec<(u32, u32)> {
    let on_air = if doc.all_logos { 4 } else { 2 };
    let mut v: Vec<(u32, u32)> = SIZES[..on_air].iter().map(|s| (s.0, s.1)).collect();
    if web {
        v.push((600, 600));
    }
    v
}

/// A logo without its transparency, on `background`: a PNG of plain RGB. On air, for radios
/// that do not draw the alpha channel of a PNG (some show no logo at all then).
fn opaque(png: &[u8], background: [u8; 3]) -> Vec<u8> {
    let Ok(img) = image::load_from_memory(png) else { return png.to_vec() };
    let rgba = img.to_rgba8();
    let rgb = image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y).0;
        let a = u16::from(p[3]);
        image::Rgb(std::array::from_fn(|i| ((u16::from(p[i]) * a + u16::from(background[i]) * (255 - a) + 127) / 255) as u8))
    });
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Best, image::codecs::png::FilterType::Adaptive);
    match image::ImageEncoder::write_image(enc, rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8) {
        Ok(()) => out,
        Err(_) => png.to_vec(),
    }
}

/// The logos that go on air: without transparency, on the station's logo background or black.
/// Each is named after the station, its width and a short sum of the picture ("30e2_32_a1b2.png"):
/// radios keep a logo by its name and do not take it again under the same one, so another
/// picture gets another name. Short, as some radios ignore longer names.
fn air_logos(doc: &SpiDoc, found: &Found) -> Vec<Logo> {
    let background = |sid: u32| doc.services.iter().find(|s| s.sid == sid).and_then(|s| s.logo_background.as_deref()).and_then(colour).unwrap_or([0, 0, 0]);
    logos(doc, found, false)
        .into_iter()
        .map(|l| {
            let png = opaque(&l.png, background(l.sid));
            Logo { name: format!("{}_{}_{:04x}.png", sid_text(l.sid), l.width, hash(&[&png]) & 0xFFFF), png, ..l }
        })
        .collect()
}

/// The carousel is made anew every so many seconds: other transport ids, another version and the
/// time of now. Some radios take a logo only from an object they have not seen before.
const RENEW_S: u64 = 3600;

/// What the content of a carousel is in the hour `now_unix` falls in.
fn renewed(content: u64, now_unix: u64) -> u64 {
    content ^ (now_unix / RENEW_S).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn colour(s: &str) -> Option<[u8; 3]> {
    let v = s.trim().trim_start_matches('#');
    let n = u32::from_str_radix(v, 16).ok().filter(|_| v.len() == 6)?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn xml_escape(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Country nibble of the SId with the ECC, as bearers write it ("4e1").
fn gcc(doc: &SpiDoc, sid: u32) -> String {
    let nibble = if sid > 0xFFFF { (sid >> 20) & 0xF } else { (sid >> 12) & 0xF };
    format!("{nibble:x}{:02x}", doc.ecc)
}

fn sid_text(sid: u32) -> String {
    if sid > 0xFFFF {
        format!("{sid:08x}")
    } else {
        format!("{sid:04x}")
    }
}

/// `image` set into w x h: `zoom` 1 fits it whole, more cuts into it, less leaves a margin; on
/// the colour given, or on nothing (transparent).
fn fit(image: &RgbaImage, w: u32, h: u32, zoom: f32, background: Option<[u8; 3]>) -> RgbaImage {
    let scale = (w as f32 / image.width() as f32).min(h as f32 / image.height() as f32) * zoom.clamp(0.2, 4.0);
    let (nw, nh) = (((image.width() as f32 * scale).round() as u32).max(1), ((image.height() as f32 * scale).round() as u32).max(1));
    let scaled = imageops::resize(image, nw, nh, imageops::FilterType::Lanczos3);
    let mut out = match background {
        Some([r, g, b]) => RgbaImage::from_pixel(w, h, image::Rgba([r, g, b, 255])),
        None => RgbaImage::new(w, h),
    };
    imageops::overlay(&mut out, &scaled, (i64::from(w) - i64::from(nw)) / 2, (i64::from(h) - i64::from(nh)) / 2);
    out
}

fn png(image: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Best, image::codecs::png::FilterType::Adaptive);
    let _ = image::ImageEncoder::write_image(enc, image.as_raw(), image.width(), image.height(), image::ExtendedColorType::Rgba8);
    out
}

/// One logo of a station in one size: the file made for that size as it is, else the station's
/// logo (the wide one for a wide size) fitted into it.
pub fn logo_of(s: &SpiService, w: u32, h: u32) -> Option<Vec<u8>> {
    let read = |p: &str| std::fs::read(p).ok().and_then(|b| image::load_from_memory(&b).ok()).map(|i| i.to_rgba8());
    if let Some(own) = s.logo_sizes.get(&format!("{w}x{h}")).and_then(|p| read(p)) {
        // made for this size: sent as it is (fitted only when it is not that size after all)
        return Some(png(&if own.dimensions() == (w, h) { own } else { fit(&own, w, h, 1.0, None) }));
    }
    let (square, wide) = (s.logo.as_deref().and_then(read), s.logo_wide.as_deref().and_then(read));
    let src = if w > h * 2 { wide.as_ref().or(square.as_ref()) } else { square.as_ref().or(wide.as_ref()) }?;
    Some(png(&fit(src, w, h, s.logo_zoom.unwrap_or(1.0), s.logo_background.as_deref().and_then(colour))))
}

/// The logos of every station that has one: the sizes sent on air, with `web` the large one too.
/// A logo the station publishes itself (`found`) goes before one made here.
pub fn logos(doc: &SpiDoc, found: &Found, web: bool) -> Vec<Logo> {
    let mut out = Vec::new();
    for s in &doc.services {
        for (w, h) in sizes(doc, web) {
            let own = found.get(&s.sid).and_then(|f| f.logos.get(&(w, h)).cloned());
            if let Some(png) = own.or_else(|| logo_of(s, w, h)) {
                out.push(Logo { name: format!("{}-{w}x{h}.png", sid_text(s.sid)), sid: s.sid, width: w, height: h, png });
            }
        }
    }
    out
}

/// What a station lacks for a full entry, in words for the operator.
pub fn gaps(doc: &SpiDoc, found: &Found) -> Vec<String> {
    let mut out = Vec::new();
    for s in &doc.services {
        if found.get(&s.sid).is_some_and(|f| !f.logos.is_empty()) {
            // the station publishes its own logos
        } else if s.logo.is_none() && s.logo_wide.is_none() && s.logo_sizes.is_empty() {
            out.push(format!("{}: no logo", s.label));
        } else if [&s.logo, &s.logo_wide].iter().filter_map(|p| p.as_ref()).chain(s.logo_sizes.values()).all(|p| std::fs::metadata(p).is_err()) {
            out.push(format!("{}: the logo file is not there", s.label));
        }
        if s.description.as_deref().unwrap_or("").trim().is_empty() {
            out.push(format!("{}: no description", s.label));
        }
    }
    out
}

/// Seconds since 1970 as "2026-11-30T16:00:00+00:00".
fn iso(unix: u64) -> String {
    let days = (unix / 86400) as i64;
    let (h, m, s) = ((unix % 86400) / 3600, (unix % 3600) / 60, unix % 60);
    // days to a date (the civil calendar from a day count)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}+00:00")
}

/// The SI document as XML (TS 102 818): for the web (RadioDNS) and to look at. `logos` are named
/// as they are served next to it.
pub fn si_xml(doc: &SpiDoc, logos: &[Logo], version: u16, created_unix: u64) -> String {
    let lang = xml_escape(&doc.language);
    let mut x = String::new();
    x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    x.push_str(&format!(
        "<serviceInformation xmlns=\"http://www.worlddab.org/schemas/spi/31\" version=\"{version}\" creationTime=\"{}\" originator=\"{}\" xml:lang=\"{lang}\">\n",
        iso(created_unix),
        xml_escape(&doc.originator)
    ));
    x.push_str("  <services>\n");
    for s in &doc.services {
        x.push_str("    <service>\n");
        x.push_str(&format!("      <shortName>{}</shortName>\n", xml_escape(&s.short_label)));
        x.push_str(&format!("      <mediumName>{}</mediumName>\n", xml_escape(&s.label)));
        if let Some(d) = s.description.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            x.push_str(&format!("      <mediaDescription>\n        <shortDescription>{}</shortDescription>\n      </mediaDescription>\n", xml_escape(&d.chars().take(180).collect::<String>())));
        }
        for l in logos.iter().filter(|l| l.sid == s.sid) {
            let kind = SIZES.iter().find(|(w, h, _)| (*w, *h) == (l.width, l.height)).map(|k| k.2).unwrap_or("logo_unrestricted");
            let dims = if kind == "logo_unrestricted" { format!(" mimeValue=\"image/png\" width=\"{}\" height=\"{}\"", l.width, l.height) } else { String::new() };
            x.push_str(&format!("      <mediaDescription>\n        <multimedia url=\"{}\" type=\"{kind}\"{dims}/>\n      </mediaDescription>\n", xml_escape(&l.name)));
        }
        x.push_str(&format!("      <bearer id=\"dab:{}.{:04x}.{}.{}\" cost=\"20\" mimeValue=\"audio/aacp\"/>\n", gcc(doc, s.sid), doc.eid, sid_text(s.sid), s.scids));
        for (ecc, eid, sid) in &s.dab {
            let nibble = if *sid > 0xFFFF { (sid >> 20) & 0xF } else { (sid >> 12) & 0xF };
            x.push_str(&format!("      <bearer id=\"dab:{nibble:x}{ecc:02x}.{eid:04x}.{}.0\" cost=\"25\" mimeValue=\"audio/aacp\"/>\n", sid_text(*sid)));
        }
        for (pi, mhz) in &s.fm {
            x.push_str(&format!("      <bearer id=\"fm:{}.{pi:04x}.{:05}\" cost=\"30\"/>\n", gcc(doc, s.sid), (mhz * 100.0).round() as u32));
        }
        for url in &s.streams {
            x.push_str(&format!("      <bearer id=\"{}\" cost=\"40\"/>\n", xml_escape(url)));
        }
        x.push_str("    </service>\n");
    }
    x.push_str("  </services>\n</serviceInformation>\n");
    x
}

// ---------------------------------------------------------------- the binary form

/// One element or attribute: tag, length (one byte, or 0xFE and two, or 0xFF and three), value.
fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    match body.len() {
        n if n < 0xFE => v.push(n as u8),
        n if n <= 0xFFFF => {
            v.push(0xFE);
            v.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            v.push(0xFF);
            v.extend_from_slice(&(n as u32).to_be_bytes()[1..]);
        }
    }
    v.extend_from_slice(body);
    v
}

fn cdata(text: &str) -> Vec<u8> {
    tlv(0x01, text.as_bytes())
}

/// A text element (name, description) with its characters.
fn text_el(tag: u8, text: &str) -> Vec<u8> {
    tlv(tag, &cdata(text))
}

/// A DAB bearer: flags (ensemble given, long SId, SCIdS), ECC, EId, SId.
fn bearer_id(ecc: u8, eid: u16, sid: u32, scids: u8) -> Vec<u8> {
    let long = sid > 0xFFFF;
    let mut v = vec![0x40 | if long { 0x10 } else { 0 } | (scids & 0x0F), ecc];
    v.extend_from_slice(&eid.to_be_bytes());
    if long {
        v.extend_from_slice(&sid.to_be_bytes());
    } else {
        v.extend_from_slice(&(sid as u16).to_be_bytes());
    }
    v
}

/// A time point in four bytes: the day (MJD), hours and minutes, UTC.
fn time_point(unix: u64) -> [u8; 4] {
    let mjd = 40_587 + (unix / 86400) as u32;
    let (h, m) = (((unix % 86400) / 3600) as u32, ((unix % 3600) / 60) as u32);
    ((mjd << 14) | (h << 6) | m).to_be_bytes()
}

fn service_binary(doc: &SpiDoc, s: &SpiService, logos: &[Logo]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(tlv(0x2D, &tlv(0x80, &bearer_id(doc.ecc, doc.eid, s.sid, s.scids))));
    for (ecc, eid, sid) in &s.dab {
        b.extend(tlv(0x2D, &tlv(0x80, &bearer_id(*ecc, *eid, *sid, 0))));
    }
    b.extend(text_el(0x10, &s.short_label));
    b.extend(text_el(0x11, &s.label));
    if let Some(d) = s.description.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        b.extend(tlv(0x13, &text_el(0x1A, &d.chars().take(180).collect::<String>())));
    }
    for l in logos.iter().filter(|l| l.sid == s.sid) {
        let mut m = Vec::new();
        let kind = match (l.width, l.height) {
            (32, 32) => 0x04,
            (112, 32) => 0x06,
            _ => 0x02,
        };
        if kind == 0x02 {
            m.extend(tlv(0x80, b"image/png"));
        }
        m.extend(tlv(0x82, l.name.as_bytes()));
        m.extend(tlv(0x83, &[kind]));
        if kind == 0x02 {
            m.extend(tlv(0x84, &(l.width as u16).to_be_bytes()));
            m.extend(tlv(0x85, &(l.height as u16).to_be_bytes()));
        }
        b.extend(tlv(0x13, &tlv(0x2B, &m)));
    }
    tlv(0x28, &b)
}

/// The SI document in its binary form (TS 102 371): the ensemble with its names and services.
pub fn si_binary(doc: &SpiDoc, logos: &[Logo], version: u16, created_unix: u64) -> Vec<u8> {
    let mut ens = tlv(0x80, &[doc.ecc, (doc.eid >> 8) as u8, doc.eid as u8]);
    ens.extend(text_el(0x10, &doc.short_label));
    ens.extend(text_el(0x11, &doc.label));
    for s in &doc.services {
        ens.extend(service_binary(doc, s, logos));
    }
    let mut si = tlv(0x80, &version.to_be_bytes());
    si.extend(tlv(0x81, &time_point(created_unix)));
    si.extend(tlv(0x82, doc.originator.as_bytes()));
    si.extend(tlv(0x26, &ens));
    tlv(0x03, &si)
}

// ---------------------------------------------------------------- the carousel

fn hash(parts: &[&[u8]]) -> u64 {
    // FNV-1a: stable from run to run, so an unchanged object keeps its number
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in *p {
            h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

/// An MSC data group with a transport id: one segment of a MOT entity.
fn data_group(dg_type: u8, ci: u8, segment: u16, last: bool, tid: u16, seg: &[u8]) -> Vec<u8> {
    // no extension, CRC, segment field, user access field, the type
    let mut b = vec![0x40 | 0x20 | 0x10 | (dg_type & 0x0F), (ci & 0x0F) << 4];
    b.push((if last { 0x80 } else { 0 }) | ((segment >> 8) & 0x7F) as u8);
    b.push(segment as u8);
    // user access: transport id present, length 2
    b.push(0x10 | 0x02);
    b.extend_from_slice(&tid.to_be_bytes());
    // segmentation header: repetition count 0, segment size
    b.push(((seg.len() >> 8) & 0x1F) as u8);
    b.push(seg.len() as u8);
    b.extend_from_slice(seg);
    let c = crc16(&b);
    b.extend_from_slice(&c.to_be_bytes());
    b
}

fn name_param(name: &str) -> Vec<u8> {
    // character set 0 (EBU Latin): the names are plain ASCII
    let mut v = vec![0u8];
    v.extend_from_slice(name.as_bytes());
    v
}

const SEGMENT: usize = 1000;

/// What goes on air and what it was made from.
pub struct Built {
    /// the document that was sent: with what the stations publish themselves put in
    pub doc: SpiDoc,
    /// the document for the web: it names the large logo too
    pub xml: String,
    /// the document as it goes out on air, as text
    pub xml_air: String,
    pub logos: Vec<Logo>,
    /// the whole carousel as packets, to be sent round and round
    pub packets: Vec<u8>,
    pub version: u16,
}

/// Builds the carousel of a mux: the directory, the SI document and the logos, as packets.
pub struct Carousel {
    pk: Packetizer,
    ci: [u8; 16],
    /// what the last build was made from, its version and when it was made
    last: Option<(u64, u16, u64)>,
}

impl Carousel {
    pub fn new(address: u16, packet_len: usize) -> Self {
        Self { pk: Packetizer::new(address, packet_len), ci: [0; 16], last: None }
    }

    fn entity(&mut self, dg_type: u8, tid: u16, data: &[u8], out: &mut Vec<u8>) {
        let segs: Vec<&[u8]> = data.chunks(SEGMENT).collect();
        for (i, seg) in segs.iter().enumerate() {
            let ci = self.ci[usize::from(dg_type)];
            self.ci[usize::from(dg_type)] = (ci + 1) & 0x0F;
            let dg = data_group(dg_type, ci, i as u16, i + 1 == segs.len(), tid, seg);
            out.extend(self.pk.packets(&dg));
        }
    }

    /// The carousel for the document now. The version changes with the content, and every hour.
    pub fn build(&mut self, doc: &SpiDoc, now_unix: u64) -> Built {
        self.build_with(doc, &Found::default(), now_unix)
    }

    /// The same, with what the stations publish themselves (names, descriptions, logos) put in.
    pub fn build_with(&mut self, doc: &SpiDoc, found: &Found, now_unix: u64) -> Built {
        let doc = &with_found(doc, found);
        let logos = air_logos(doc, found);
        let content = renewed(content_hash(doc, &logos), now_unix);
        let (version, created) = match self.last {
            Some((h, v, t)) if h == content => (v, t),
            _ => (version_of(content), now_unix),
        };
        self.last = Some((content, version, created));
        let si = si_binary(doc, &logos, version, created);
        // the objects with their headers: the document first, the logos small to large
        let mut objects: Vec<(u16, Vec<u8>, &[u8])> = Vec::new();
        let mut taken = std::collections::HashSet::new();
        let period = (now_unix / RENEW_S).to_be_bytes();
        let mut tid_of = |name: &str, body: &[u8]| {
            let mut t = (hash(&[name.as_bytes(), body, &period]) & 0xFFFF) as u16;
            while t == 0 || !taken.insert(t) {
                t = t.wrapping_add(1);
            }
            t
        };
        let mut h = Header::new(si.len(), 7, 0);
        h.param(0x0C, &name_param("SI.xml"));
        h.param(0x27, &[doc.ecc, (doc.eid >> 8) as u8, doc.eid as u8]);
        objects.push((tid_of("SI.xml", &si), h.data, &si));
        let mut sorted: Vec<&Logo> = logos.iter().collect();
        sorted.sort_by_key(|l| l.png.len());
        for l in sorted {
            let mut h = Header::new(l.png.len(), 2, 3);
            h.param(0x0C, &name_param(&l.name));
            h.param(0x10, b"image/png");
            objects.push((tid_of(&l.name, &l.png), h.data, &l.png));
        }
        // the directory: size, number of objects, carousel period (not told), segment size, no
        // extension, then every object's transport id and header
        let entries: Vec<u8> = objects.iter().flat_map(|(tid, header, _)| tid.to_be_bytes().into_iter().chain(header.iter().copied())).collect();
        let size = 13 + entries.len();
        let mut dir = Vec::with_capacity(size);
        dir.extend_from_slice(&((size as u32) & 0x3FFF_FFFF).to_be_bytes());
        dir.extend_from_slice(&(objects.len() as u16).to_be_bytes());
        dir.extend_from_slice(&[0, 0, 0]);
        dir.extend_from_slice(&(SEGMENT as u16 & 0x1FFF).to_be_bytes());
        dir.extend_from_slice(&[0, 0]);
        dir.extend(entries);
        let dir_tid = {
            let all: Vec<u8> = objects.iter().flat_map(|(t, _, _)| t.to_be_bytes()).collect();
            let mut t = (hash(&[&dir, &all]) & 0xFFFF) as u16;
            while t == 0 || objects.iter().any(|(o, _, _)| *o == t) {
                t = t.wrapping_add(1);
            }
            t
        };
        // on air: the directory once a round, then the document and the logos. A directory sent
        // more often made a radio draw its logo anew at each one, from one size to another.
        let mut packets = Vec::new();
        self.entity(6, dir_tid, &dir, &mut packets);
        for (tid, _, body) in &objects {
            self.entity(4, *tid, body, &mut packets);
        }
        // the document for the web names the large logo too
        let mut for_web = logos.clone();
        for_web.extend(doc.services.iter().filter_map(|s| {
            let own = found.get(&s.sid).and_then(|f| f.logos.get(&(600, 600)).cloned());
            own.or_else(|| logo_of(s, 600, 600)).map(|png| Logo { name: format!("{}-600x600.png", sid_text(s.sid)), sid: s.sid, width: 600, height: 600, png })
        }));
        Built { doc: doc.clone(), xml: si_xml(doc, &for_web, version, created), xml_air: si_xml(doc, &logos, version, created), logos, packets, version }
    }
}

fn content_hash(doc: &SpiDoc, logos: &[Logo]) -> u64 {
    let doc_bytes = format!("{doc:?}");
    let mut parts: Vec<&[u8]> = vec![doc_bytes.as_bytes()];
    parts.extend(logos.iter().map(|l| l.png.as_slice()));
    hash(&parts)
}

/// The version of a document: from its content, so the same document has the same number on air
/// and on the web, also after a restart.
fn version_of(content: u64) -> u16 {
    ((content >> 16) % 65_535 + 1) as u16
}

/// The document of a mux as the web serves it, without the carousel.
pub fn web(doc: &SpiDoc, found: &Found, now_unix: u64) -> (String, Vec<Logo>) {
    let doc = &with_found(doc, found);
    let all = logos(doc, found, true);
    // the version of what is on air (the large logo is not part of it)
    let version = version_of(renewed(content_hash(doc, &air_logos(doc, found)), now_unix));
    (si_xml(doc, &all, version, now_unix), all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> SpiDoc {
        SpiDoc {
            originator: "Example Radio Group".into(),
            language: "en".into(),
            ecc: 0xE1,
            eid: 0x4ABC,
            label: "City DAB".into(),
            short_label: "City".into(),
            all_logos: false,
            services: vec![
                SpiService {
                    sid: 0x4001,
                    scids: 0,
                    label: "Radio One".into(),
                    short_label: "One".into(),
                    description: Some("Music & news <all day>".into()),
                    logo: None,
                    logo_wide: None,
                    logo_sizes: Default::default(),
                    logo_zoom: None,
                    logo_background: None,
                    fm: vec![(0x4001, 101.4)],
                    dab: vec![(0xE1, 0x4ABD, 0x4001)],
                    streams: vec!["https://stream.example/one.mp3".into()],
                    take: None,
                },
                SpiService {
                    sid: 0x4002,
                    scids: 0,
                    label: "Radio Two".into(),
                    short_label: "Two".into(),
                    description: None,
                    logo: None,
                    logo_wide: None,
                    logo_sizes: Default::default(),
                    logo_zoom: None,
                    logo_background: None,
                    fm: vec![],
                    dab: vec![],
                    streams: vec![],
                    take: None,
                },
            ],
        }
    }

    #[test]
    fn the_binary_document_reads_back() {
        let d = doc();
        let bin = si_binary(&d, &[], 7, 1_796_000_000);
        let (root, problems) = magicdab_dab::spi::decode_checked(&bin, 0xE1_4ABC);
        assert!(problems.is_empty(), "{problems:?}");
        let root = root.expect("a document");
        assert_eq!(root.name, "serviceInformation");
        assert_eq!(root.attr("version"), Some("7"));
        assert_eq!(root.attr("originator"), Some("Example Radio Group"));
        let ens = root.child("ensemble").expect("the ensemble");
        assert_eq!(ens.attr("id"), Some("e1.4abc"));
        let mut services = Vec::new();
        ens.find_all("service", &mut services);
        assert_eq!(services.len(), 2);
        assert_eq!(services[0].child("mediumName").and_then(|n| n.text()), Some("Radio One"));
        let mut bearers = Vec::new();
        services[0].find_all("bearer", &mut bearers);
        assert_eq!(bearers.iter().filter_map(|b| b.attr("id")).collect::<Vec<_>>(), ["dab:4e1.4abc.4001.0", "dab:4e1.4abd.4001.0"]);
    }

    #[test]
    fn the_xml_names_every_bearer() {
        let x = si_xml(&doc(), &[], 3, 1_796_000_000);
        assert!(x.contains("originator=\"Example Radio Group\""));
        assert!(x.contains("<bearer id=\"dab:4e1.4abc.4001.0\""));
        assert!(x.contains("<bearer id=\"fm:4e1.4001.10140\""));
        assert!(x.contains("<bearer id=\"https://stream.example/one.mp3\""));
        assert!(x.contains("Music &amp; news &lt;all day&gt;"));
    }

    #[test]
    fn the_carousel_reads_back_as_a_directory_with_its_objects() {
        let d = doc();
        let mut c = Carousel::new(1, 96);
        let built = c.build(&d, 1_796_000_000);
        assert_eq!(built.packets.len() % 96, 0);
        // packets to data groups to MOT objects, as a receiver does it
        let mut packets = magicdab_dab::packet::PacketDecoder::new();
        let mut mot = magicdab_dab::mot::MotDecoder::new();
        let mut objects = Vec::new();
        for _ in 0..2 {
            for frame in built.packets.chunks(96) {
                packets.push(frame, |_, dg| mot.process(&dg, &mut objects));
            }
        }
        let si = objects.iter().find(|o| o.content_type == 7).expect("the SI object");
        assert_eq!(si.content_name, "SI.xml");
        let root = magicdab_dab::spi::decode(&si.body, 0xE1_4ABC).expect("a document");
        assert_eq!(root.attr("version").map(str::to_string), Some(built.version.to_string()));
        // the same content again keeps its version within the hour
        assert_eq!(c.build(&d, 1_796_000_300).version, built.version);
        // the next hour the carousel is made anew: another version, other transport ids
        let next = c.build(&d, 1_796_000_000 + RENEW_S);
        assert_ne!(next.version, built.version);
        assert_ne!(next.packets, built.packets);
        // and the web names the version on air
        assert!(web(&d, &Found::default(), 1_796_000_000).0.contains(&format!("version=\"{}\"", built.version)));
    }

    #[test]
    fn the_directory_goes_once_a_round_and_the_logos_are_opaque() {
        let mut d = doc();
        let path = std::env::temp_dir().join(format!("dabforge-spi-alpha-{}.png", std::process::id()));
        image::RgbaImage::from_fn(64, 64, |x, _| image::Rgba([250, 20, 20, if x < 32 { 0 } else { 255 }])).save(&path).unwrap();
        d.services[0].logo = Some(path.to_string_lossy().into_owned());
        let built = Carousel::new(1, 96).build(&d, 1_796_000_000);
        let _ = std::fs::remove_file(&path);
        for l in &built.logos {
            // short, with the station, the width and a sum of the picture
            assert!(l.name.starts_with(&format!("4001_{}_", l.width)) && l.name.len() <= 17, "{}", l.name);
            let img = image::load_from_memory(&l.png).unwrap();
            assert_eq!(img.color(), image::ColorType::Rgb8, "{} without transparency", l.name);
            // the transparent half on black, the station having no logo background
            assert_eq!(img.to_rgb8().get_pixel(0, img.height() / 2).0, [0, 0, 0], "{}", l.name);
        }
        // the data groups of one round: the directory (type 6) only at the start
        let mut packets = magicdab_dab::packet::PacketDecoder::new();
        let mut kinds = Vec::new();
        for frame in built.packets.chunks(96) {
            packets.push(frame, |_, dg| kinds.push(dg[0] & 0x0F));
        }
        let first_other = kinds.iter().position(|&k| k != 6).unwrap();
        assert!(first_other > 0 && kinds[first_other..].iter().all(|&k| k != 6), "{kinds:?}");
    }

    #[test]
    fn the_carousel_goes_through_a_narrow_sub_channel() {
        use dabforge_mux::SubInput;
        // 16 kbps: 48 bytes a frame, so the packets are 48 bytes long
        let len = usize::from(dabforge_config::packet_len_for(16));
        assert_eq!(len, 48);
        // a station with a logo that does not compress to nothing, so its body takes several segments
        let mut d = doc();
        let mut seed = 7u32;
        let noise = image::RgbImage::from_fn(96, 96, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
        });
        let path = std::env::temp_dir().join(format!("dabforge-spi-test-{}.png", std::process::id()));
        noise.save(&path).unwrap();
        d.services[0].logo = Some(path.to_string_lossy().into_owned());
        let built = Carousel::new(1, len).build(&d, 1_796_000_000);
        let _ = std::fs::remove_file(&path);
        assert_eq!(built.logos.len(), 2);
        assert!(built.logos.iter().any(|l| l.png.len() > 3 * SEGMENT), "a logo of several segments");
        let total = built.packets.len();
        let buf = std::sync::Arc::new(parking_lot::Mutex::new(built.packets));
        let mut input = dabforge_mux::packet::PacketFileInput::from_source(dabforge_mux::packet::PacketSource::Shared(buf), false);
        let mut packets = magicdab_dab::packet::PacketDecoder::new();
        let mut mot = magicdab_dab::mot::MotDecoder::new();
        let mut objects = Vec::new();
        for _ in 0..(2 * total / 48 + 4) {
            let frame = input.frame(48).expect("a frame");
            assert_eq!(frame.len(), 48);
            packets.push(&frame, |_, dg| mot.process(&dg, &mut objects));
        }
        assert!(objects.iter().any(|o| o.content_type == 7), "the SI object");
        for l in &built.logos {
            assert!(objects.iter().any(|o| o.content_name == l.name && o.body == l.png), "the logo {} whole", l.name);
        }
    }
}
