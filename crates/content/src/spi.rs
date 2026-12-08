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

/// The logos that go on air, each named after the station, its width and a short sum of the picture
/// ("4001_32_a1b2.png"): radios keep a logo by its name and do not take it again under the same
/// one, so another picture gets another name. Short, as some radios ignore longer names.
fn air_logos(doc: &SpiDoc, found: &Found) -> Vec<Logo> {
    logos(doc, found, false)
        .into_iter()
        .map(|l| {
            let png = for_air(&l.png, l.width, l.height);
            Logo { name: format!("{}_{}_{:04x}.png", sid_text(l.sid), l.width, hash(&[&png]) & 0xFFFF), png, ..l }
        })
        .collect()
}

/// Largest mean difference (per channel, of 255) a logo may take from fewer colours than 256: so
/// little that the picture looks the same.
const MAX_PALETTE_ERROR: f32 = 2.5;

/// A logo as it goes on air, in the size the document gives it whatever size it came in. The two
/// small types (32x32, 112x32) as PNG with a palette of 256 colours, as TS 102 818 (5.8) asks of
/// them; the larger ones as small as they can be (TS 102 371, 6.2): with a palette too, of as few
/// colours as keep the picture as it is, or in full colours where that is smaller.
fn for_air(png_in: &[u8], w: u32, h: u32) -> Vec<u8> {
    let Ok(img) = image::load_from_memory(png_in) else { return png_in.to_vec() };
    let mut img = img.to_rgba8();
    if img.dimensions() != (w, h) {
        img = fit(&img, w, h, 1.0, None);
    }
    let palette_type = SIZES.iter().any(|s| (s.0, s.1) == (w, h) && s.2 != "logo_unrestricted");
    let Some((mut best, _)) = with_palette(&img, 256) else { return png(&img) };
    if palette_type {
        return best;
    }
    for colours in [128, 64] {
        match with_palette(&img, colours) {
            Some((p, error)) if error <= MAX_PALETTE_ERROR && p.len() < best.len() => best = p,
            _ => break,
        }
    }
    let full = png(&img);
    if full.len() < best.len() {
        full
    } else {
        best
    }
}

/// `img` as a PNG with a palette of at most `colours` colours (8 bits a pixel), and how far it is from
/// `img`: the root mean square difference per channel.
fn with_palette(img: &image::RgbaImage, colours: usize) -> Option<(Vec<u8>, f32)> {
    let px: Vec<[u8; 4]> = img.pixels().map(|p| p.0).collect();
    // the colours with how often they are there
    let mut count: std::collections::HashMap<[u8; 4], u32> = std::collections::HashMap::new();
    for p in &px {
        *count.entry(*p).or_default() += 1;
    }
    // in a fixed order: the same picture gives the same file, so its name and the version of the
    // document stay as they are from one build of the carousel to the next
    let mut colours_there: Vec<([u8; 4], u32)> = count.into_iter().collect();
    colours_there.sort_unstable();
    let mut boxes: Vec<Vec<([u8; 4], u32)>> = vec![colours_there];
    while boxes.len() < colours {
        // the box with the widest spread of one channel is cut at its median
        let spread = |b: &Vec<([u8; 4], u32)>| (0..4).map(|c| (c, b.iter().map(|x| x.0[c]).max().unwrap_or(0) - b.iter().map(|x| x.0[c]).min().unwrap_or(0))).max_by_key(|x| x.1).unwrap_or((0, 0));
        let widest = boxes.iter().enumerate().filter(|(_, b)| b.len() > 1).map(|(i, b)| (i, spread(b))).max_by_key(|(_, (_, s))| *s);
        let Some((i, (c, _))) = widest else { break };
        let mut b = boxes.swap_remove(i);
        b.sort_by_key(|x| x.0[c]);
        let total: u32 = b.iter().map(|x| x.1).sum();
        let mut acc = 0;
        let half = b.iter().position(|x| {
            acc += x.1;
            acc * 2 >= total
        });
        let cut = half.unwrap_or(0).min(b.len() - 2) + 1;
        let rest = b.split_off(cut);
        boxes.push(b);
        boxes.push(rest);
    }
    let palette: Vec<[u8; 4]> = boxes
        .iter()
        .map(|b| {
            let n: u64 = b.iter().map(|x| u64::from(x.1)).sum::<u64>().max(1);
            std::array::from_fn(|c| ((b.iter().map(|x| u64::from(x.0[c]) * u64::from(x.1)).sum::<u64>() + n / 2) / n) as u8)
        })
        .collect();
    let nearest = |p: [u8; 4]| -> u8 {
        let d = |q: &[u8; 4]| (0..4).map(|c| (i32::from(p[c]) - i32::from(q[c])).pow(2)).sum::<i32>();
        palette.iter().enumerate().min_by_key(|(_, q)| d(q)).map(|(i, _)| i as u8).unwrap_or(0)
    };
    let mut map: std::collections::HashMap<[u8; 4], u8> = std::collections::HashMap::new();
    let indices: Vec<u8> = px.iter().map(|p| *map.entry(*p).or_insert_with(|| nearest(*p))).collect();
    let squares: f64 = px.iter().zip(&indices).map(|(p, i)| (0..4).map(|c| f64::from((i32::from(p[c]) - i32::from(palette[usize::from(*i)][c])).pow(2))).sum::<f64>()).sum();
    let error = (squares / (px.len().max(1) * 4) as f64).sqrt() as f32;
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, img.width(), img.height());
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::High);
        enc.set_palette(palette.iter().flat_map(|c| [c[0], c[1], c[2]]).collect::<Vec<u8>>());
        if palette.iter().any(|c| c[3] < 255) {
            enc.set_trns(palette.iter().map(|c| c[3]).collect::<Vec<u8>>());
        }
        let mut w = enc.write_header().ok()?;
        w.write_image_data(&indices).ok()?;
    }
    Some((out, error))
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
fn gcc(ecc: u8, sid: u32) -> String {
    let nibble = if sid > 0xFFFF { (sid >> 20) & 0xF } else { (sid >> 12) & 0xF };
    format!("{nibble:x}{ecc:02x}")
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
/// as they are served next to it. `on_air`: as it goes on air, without what the basic profile has
/// not (the descriptions).
pub fn si_xml(doc: &SpiDoc, logos: &[Logo], version: u16, created_unix: u64, on_air: bool) -> String {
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
        if let Some(d) = s.description.as_deref().map(str::trim).filter(|d| !d.is_empty() && !on_air) {
            x.push_str(&format!("      <mediaDescription>\n        <shortDescription>{}</shortDescription>\n      </mediaDescription>\n", xml_escape(&d.chars().take(180).collect::<String>())));
        }
        for l in logos.iter().filter(|l| l.sid == s.sid) {
            let kind = SIZES.iter().find(|(w, h, _)| (*w, *h) == (l.width, l.height)).map(|k| k.2).unwrap_or("logo_unrestricted");
            let dims = if kind == "logo_unrestricted" { format!(" mimeValue=\"image/png\" width=\"{}\" height=\"{}\"", l.width, l.height) } else { String::new() };
            x.push_str(&format!("      <mediaDescription>\n        <multimedia url=\"{}\" type=\"{kind}\"{dims}/>\n      </mediaDescription>\n", xml_escape(&l.name)));
        }
        x.push_str(&format!("      <bearer id=\"dab:{}.{:04x}.{}.{}\" cost=\"20\" mimeValue=\"audio/aacp\"/>\n", gcc(s.ecc.unwrap_or(doc.ecc), s.sid), doc.eid, sid_text(s.sid), s.scids));
        for (ecc, eid, sid) in &s.dab {
            let nibble = if *sid > 0xFFFF { (sid >> 20) & 0xF } else { (sid >> 12) & 0xF };
            x.push_str(&format!("      <bearer id=\"dab:{nibble:x}{ecc:02x}.{eid:04x}.{}.0\" cost=\"25\" mimeValue=\"audio/aacp\"/>\n", sid_text(*sid)));
        }
        for (pi, mhz) in &s.fm {
            x.push_str(&format!("      <bearer id=\"fm:{}.{pi:04x}.{:05}\" cost=\"30\"/>\n", gcc(s.ecc.unwrap_or(doc.ecc), s.sid), (mhz * 100.0).round() as u32));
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
    // the station on this mux as a serviceID (0x29) and nothing more, as broadcasters send it
    // whose logos a car radio shows: its tuner chip knows no bearer element (0x2D) and showed no
    // logo while there were any. The other muxes of a station are in the document on the web.
    b.extend(tlv(0x29, &tlv(0x80, &bearer_id(s.ecc.unwrap_or(doc.ecc), doc.eid, s.sid, s.scids))));
    b.extend(text_el(0x10, &s.short_label));
    b.extend(text_el(0x11, &s.label));
    // no description: it belongs to the advanced profile (TS 102 371, A.1), and the document on air
    // is the basic one that every receiver decodes; the web has it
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
    // character set 4 (ISO Latin-1), the one MOT prefers (EN 301 234, 6.2.2.1.1) and national
    // broadcasters use; the names are plain ASCII, the same in UTF-8
    let mut v = vec![0x40u8];
    v.extend_from_slice(name.as_bytes());
    v
}

const SEGMENT: usize = 1000;

/// The name of the document in the carousel.
const SI_NAME: &str = "SI.xml";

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
    /// bytes of objects the sub-channel carries in a minute, when its bitrate is known
    per_minute: Option<usize>,
}

/// How often the directory goes in a long round (TS 102 371, 6.6: about once a minute).
const DIRECTORY_EVERY_S: usize = 60;

impl Carousel {
    pub fn new(address: u16, packet_len: usize) -> Self {
        Self { pk: Packetizer::new(address, packet_len), ci: [0; 16], last: None, per_minute: None }
    }

    /// The bitrate of the sub-channel: a round longer than a minute then carries the directory (and
    /// the document after it) about once a minute instead of once.
    pub fn with_bitrate(mut self, kbps: u32) -> Self {
        // of the bytes of the sub-channel about four in five carry objects: the rest goes to the
        // error protection, the packet and data group headers and padding
        self.per_minute = Some(kbps as usize * 1000 / 8 * DIRECTORY_EVERY_S * 4 / 5);
        self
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
        let content = content_hash(doc, &logos);
        let (version, created) = match self.last {
            Some((h, v, t)) if h == content => (v, t),
            _ => (version_of(content), now_unix),
        };
        self.last = Some((content, version, created));
        let si = si_binary(doc, &logos, version, created);
        // the objects with their headers: the document first, the logos small to large
        let mut objects: Vec<(u16, Vec<u8>, &[u8])> = Vec::new();
        let mut taken = std::collections::HashSet::new();
        let mut tid_of = |name: &str, body: &[u8]| {
            let mut t = (hash(&[name.as_bytes(), body]) & 0xFFFF) as u16;
            while t == 0 || !taken.insert(t) {
                t = t.wrapping_add(1);
            }
            t
        };
        // the document: named "SI.xml", with its unique body version (the time it was made)
        let mut named: Vec<(&str, Vec<u8>, &[u8])> = Vec::new();
        let mut h = Header::new(si.len(), 7, 0);
        h.param(0x0C, &name_param(SI_NAME));
        h.param(0x0D, &(created as u32).to_be_bytes());
        h.param(0x27, &[doc.ecc, (doc.eid >> 8) as u8, doc.eid as u8]);
        named.push((SI_NAME, h.data, &si));
        for l in &logos {
            // the name only, as broadcasters send a logo whose logos a car radio shows
            let mut h = Header::new(l.png.len(), 2, 3);
            h.param(0x0C, &name_param(&l.name));
            named.push((&l.name, h.data, &l.png));
        }
        // in the order of their names, as the directory says (sorted header information): as
        // broadcasters send it whose logos a car radio shows
        named.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        let mut si_tid = 0;
        for (name, header, body) in named {
            let tid = tid_of(name, body);
            if name == SI_NAME {
                si_tid = tid;
            }
            objects.push((tid, header, body));
        }
        // the directory: size, number of objects, carousel period (not told), segment size, no
        // extension, then every object's transport id and header
        let entries: Vec<u8> = objects.iter().flat_map(|(tid, header, _)| tid.to_be_bytes().into_iter().chain(header.iter().copied())).collect();
        // the extension: sorted header information, and outdated versions may be used meanwhile
        let extension = [0x00, 0x40 | 0x01, 0x01];
        let size = 13 + extension.len() + entries.len();
        let mut dir = Vec::with_capacity(size);
        dir.extend_from_slice(&((size as u32) & 0x3FFF_FFFF).to_be_bytes());
        dir.extend_from_slice(&(objects.len() as u16).to_be_bytes());
        dir.extend_from_slice(&[0, 0, 0]);
        dir.extend_from_slice(&(SEGMENT as u16 & 0x1FFF).to_be_bytes());
        dir.extend_from_slice(&(extension.len() as u16).to_be_bytes());
        dir.extend_from_slice(&extension);
        dir.extend(entries);
        let dir_tid = {
            let all: Vec<u8> = objects.iter().flat_map(|(t, _, _)| t.to_be_bytes()).collect();
            let mut t = (hash(&[&dir, &all]) & 0xFFFF) as u16;
            while t == 0 || objects.iter().any(|(o, _, _)| *o == t) {
                t = t.wrapping_add(1);
            }
            t
        };
        // on air: the directory, the document right after it so that a radio knows at once the
        // names of the logos it wants, then the logos (TS 102 371, 6.6). In a round longer than a
        // minute the directory and the document go again about every minute, not just before
        // the end of the round.
        let mut packets = Vec::new();
        self.entity(6, dir_tid, &dir, &mut packets);
        self.entity(4, si_tid, &si, &mut packets);
        let logos_on_air: Vec<(u16, &[u8])> = objects.iter().filter(|o| o.0 != si_tid).map(|o| (o.0, o.2)).collect();
        let mut left: usize = logos_on_air.iter().map(|o| o.1.len()).sum();
        let mut since = dir.len() + si.len();
        for (tid, body) in logos_on_air {
            if self.per_minute.is_some_and(|m| since >= m && left >= m / 2) {
                self.entity(6, dir_tid, &dir, &mut packets);
                self.entity(4, si_tid, &si, &mut packets);
                since = dir.len() + si.len();
            }
            self.entity(4, tid, body, &mut packets);
            since += body.len();
            left -= body.len();
        }
        // the document for the web names the large logo too
        let mut for_web = logos.clone();
        for_web.extend(doc.services.iter().filter_map(|s| {
            let own = found.get(&s.sid).and_then(|f| f.logos.get(&(600, 600)).cloned());
            own.or_else(|| logo_of(s, 600, 600)).map(|png| Logo { name: format!("{}-600x600.png", sid_text(s.sid)), sid: s.sid, width: 600, height: 600, png })
        }));
        Built { doc: doc.clone(), xml: si_xml(doc, &for_web, version, created, false), xml_air: si_xml(doc, &logos, version, created, true), logos, packets, version }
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
    let version = version_of(content_hash(doc, &air_logos(doc, found)));
    (si_xml(doc, &all, version, now_unix, false), all)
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
                    ecc: None,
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
                    ecc: None,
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
        // the station on this mux as a serviceID, no bearers
        let mut ids = Vec::new();
        services[0].find_all("serviceID", &mut ids);
        assert_eq!(ids.iter().filter_map(|b| b.attr("id")).collect::<Vec<_>>(), ["dab:4e1.4abc.4001.0"]);
        let mut bearers = Vec::new();
        services[0].find_all("bearer", &mut bearers);
        assert!(bearers.is_empty());
        // the description is not in the basic profile: on the web only
        let mut descriptions = Vec::new();
        services[0].find_all("shortDescription", &mut descriptions);
        assert!(descriptions.is_empty());
    }

    #[test]
    fn the_xml_names_every_bearer() {
        let x = si_xml(&doc(), &[], 3, 1_796_000_000, false);
        assert!(x.contains("originator=\"Example Radio Group\""));
        assert!(x.contains("<bearer id=\"dab:4e1.4abc.4001.0\""));
        assert!(x.contains("<bearer id=\"fm:4e1.4001.10140\""));
        assert!(x.contains("<bearer id=\"https://stream.example/one.mp3\""));
        assert!(x.contains("Music &amp; news &lt;all day&gt;"));
        assert!(!si_xml(&doc(), &[], 3, 1_796_000_000, true).contains("Music"), "on air without the description");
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
        // the same content keeps its version and its packets, also hours later: the carousel
        // changes only with what it carries
        let later = c.build(&d, 1_796_000_000 + 5 * 3600);
        assert_eq!((later.version, &later.xml_air), (built.version, &built.xml_air));
        // and the web names the version on air
        assert!(web(&d, &Found::default(), 1_796_000_000).0.contains(&format!("version=\"{}\"", built.version)));
    }

    #[test]
    fn the_directory_goes_once_a_round_sorted_and_says_so() {
        let d = doc();
        let built = Carousel::new(1, 96).build(&d, 1_796_000_000);
        for l in &built.logos {
            // short, with the station, the width and a sum of the picture
            assert!(l.name.starts_with(&format!("4001_{}_", l.width)) && l.name.len() <= 17, "{}", l.name);
        }
        // the data groups of one round: the directory (type 6) only at the start
        let mut packets = magicdab_dab::packet::PacketDecoder::new();
        let (mut kinds, mut dir, mut firsts) = (Vec::new(), Vec::new(), Vec::new());
        for frame in built.packets.chunks(96) {
            packets.push(frame, |_, dg| {
                kinds.push(dg[0] & 0x0F);
                // the first byte of every first segment of an object
                if dg[0] & 0x0F == 4 && dg[2] & 0x7F == 0 && dg[3] == 0 {
                    firsts.push(dg[9]);
                }
                if dg[0] & 0x0F == 6 {
                    // data group header 2 bytes, segment field 2, user access 3, segment header 2
                    dir.extend_from_slice(&dg[9..dg.len() - 2]);
                }
            });
        }
        let first_other = kinds.iter().position(|&k| k != 6).unwrap();
        assert!(first_other > 0 && kinds[first_other..].iter().all(|&k| k != 6), "{kinds:?}");
        // and the document right after it
        assert_eq!(firsts.first(), Some(&0x03), "the SI document (tag 0x03) first after the directory");
        // the directory says it is sorted, and its objects are in the order of their names
        assert_eq!(&dir[11..16], &[0, 3, 0x00, 0x41, 0x01]);
        let mut names = Vec::new();
        let mut at = 16;
        while at < dir.len() {
            let header = &dir[at + 2..];
            let core = u64::from_be_bytes([0, header[0], header[1], header[2], header[3], header[4], header[5], header[6]]);
            let size = ((core >> 15) & 0x1FFF) as usize;
            // the content name: parameter 0x0C, its length, the character set byte (ISO Latin-1),
            // the name
            let p = header[..size].windows(1).position(|w| w[0] == 0xCC).unwrap();
            assert_eq!(header[p + 2], 0x40);
            names.push(String::from_utf8_lossy(&header[p + 3..p + 2 + usize::from(header[p + 1])]).to_string());
            at += 2 + size;
        }
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names.len(), 1 + built.logos.len());
        assert_eq!(names, sorted);
    }

    fn png_of(img: &image::RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn logos_go_with_a_palette_in_the_size_the_document_gives() {
        // the small types with a palette (colour type 3, 8 bits), whatever they came as
        let tiny = png_of(&image::RgbaImage::from_pixel(32, 32, image::Rgba([200, 20, 20, 128])));
        let t = for_air(&tiny, 32, 32);
        assert_eq!((t[24], t[25]), (8, 3), "8 bits, a palette");
        // a picture of another size is fitted into the one the document gives
        let odd = for_air(&png_of(&image::RgbaImage::from_pixel(40, 30, image::Rgba([0, 90, 200, 255]))), 112, 32);
        assert_eq!(image::load_from_memory(&odd).unwrap().into_rgba8().dimensions(), (112, 32));
        // a larger one with as few colours as keep it as it is (a logo of flat colours), or in full
        // colours where that is smaller still (a busy one), each with its transparency
        let flat = image::RgbaImage::from_fn(320, 240, |x, y| match (x / 40 + y / 40) % 5 {
            0 => image::Rgba([0, 0, 0, 0]),
            n => image::Rgba([n as u8 * 50, 255 - n as u8 * 40, 30, 255]),
        });
        let (p256, _) = with_palette(&flat, 256).unwrap();
        let f = for_air(&png_of(&flat), 320, 240);
        assert!(f.len() <= p256.len());
        // the same picture, the same file
        assert_eq!(for_air(&png_of(&flat), 320, 240), f);
        assert_eq!(with_palette(&flat, 256).unwrap().0, p256);
        assert_eq!(with_palette(&flat, 64).unwrap().1, 0.0, "few colours: no difference at all");
        let mut seed = 1u32;
        let busy = image::RgbaImage::from_fn(320, 240, |x, y| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgba([(x * 255 / 320) as u8, (y * 255 / 240) as u8, (seed >> 29) as u8 * 30, if x < 20 { 0 } else { 255 }])
        });
        let full = png_of(&busy);
        let b = for_air(&full, 320, 240);
        assert!(b.len() < full.len() && b.len() <= with_palette(&busy, 256).unwrap().0.len(), "{} of {} bytes", b.len(), full.len());
        assert_eq!(image::load_from_memory(&b).unwrap().to_rgba8().get_pixel(5, 5).0[3], 0, "transparency kept");
    }

    #[test]
    fn a_long_round_carries_the_directory_and_the_document_about_every_minute() {
        // two stations with logos that do not compress to nothing, through 8 kbps: a round of
        // some minutes
        let mut d = doc();
        let mut seed = 3u32;
        let noise = image::RgbImage::from_fn(320, 240, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
        });
        let path = std::env::temp_dir().join(format!("dabforge-spi-minute-{}.png", std::process::id()));
        noise.save(&path).unwrap();
        for s in &mut d.services {
            s.logo = Some(path.to_string_lossy().into_owned());
        }
        let len = usize::from(dabforge_config::packet_len_for(8));
        let built = Carousel::new(1, len).with_bitrate(8).build(&d, 1_796_000_000);
        let once = Carousel::new(1, len).build(&d, 1_796_000_000);
        let _ = std::fs::remove_file(&path);
        let groups = |packets: &[u8]| {
            let mut dec = magicdab_dab::packet::PacketDecoder::new();
            let mut out: Vec<(u8, u8)> = Vec::new();
            for frame in packets.chunks(len) {
                dec.push(frame, |_, dg| {
                    if dg[2] & 0x7F == 0 && dg[3] == 0 {
                        out.push((dg[0] & 0x0F, dg[9]));
                    }
                });
            }
            out
        };
        // a minute of 8 kbps carries some 48 kB of objects
        let seconds = built.packets.len() as f32 / 1000.0;
        let g = groups(&built.packets);
        let dirs: Vec<usize> = g.iter().enumerate().filter(|(_, x)| x.0 == 6).map(|(i, _)| i).collect();
        assert!(seconds > 120.0 && dirs.len() >= 2 && dirs.len() as f32 <= seconds / 60.0 + 1.0, "{seconds} s, {} directories", dirs.len());
        for i in &dirs {
            assert_eq!(g[i + 1], (4, 0x03), "the document right after each directory");
        }
        // without the bitrate: once a round
        assert_eq!(groups(&once.packets).iter().filter(|x| x.0 == 6).count(), 1);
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
