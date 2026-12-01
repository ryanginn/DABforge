//! FLAC in Ogg, as Icecast sends lossless streams: pages, the packets in them, the stream info and
//! the comments (the title) ahead of the frames. A stream that starts anew inside the connection
//! (a new title) is followed.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::Sink;

/// The checksum of an Ogg page (CRC-32, polynomial 0x04C11DB7, nothing reflected).
fn crc(parts: &[&[u8]]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, v) in t.iter_mut().enumerate() {
            let mut r = (i as u32) << 24;
            for _ in 0..8 {
                r = if r & 0x8000_0000 != 0 { (r << 1) ^ 0x04C1_1DB7 } else { r << 1 };
            }
            *v = r;
        }
        t
    });
    let mut c = 0u32;
    for b in parts.iter().flat_map(|p| p.iter()) {
        c = (c << 8) ^ table[((c >> 24) as u8 ^ b) as usize];
    }
    c
}

struct Page {
    /// 1: its first packet goes on from the page before, 2: the first page of a stream
    flags: u8,
    /// pages are counted
    sequence: u32,
    lacing: Vec<u8>,
    body: Vec<u8>,
}

/// The next page with a right checksum; what lies between pages is passed over.
fn next_page(r: &mut impl Read) -> Result<Page, String> {
    let ended = |_| "stream ended".to_string();
    let mut passed = 0usize;
    loop {
        let mut head = [0u8; 27];
        r.read_exact(&mut head[..4]).map_err(ended)?;
        while &head[..4] != b"OggS" {
            head.copy_within(1..4, 0);
            r.read_exact(&mut head[3..4]).map_err(ended)?;
            passed += 1;
            if passed > 1 << 20 {
                return Err("no Ogg page in the stream".into());
            }
        }
        r.read_exact(&mut head[4..]).map_err(ended)?;
        let mut lacing = vec![0u8; head[26] as usize];
        r.read_exact(&mut lacing).map_err(ended)?;
        let mut body = vec![0u8; lacing.iter().map(|&l| l as usize).sum()];
        r.read_exact(&mut body).map_err(ended)?;
        let sent = u32::from_le_bytes([head[22], head[23], head[24], head[25]]);
        head[22..26].fill(0);
        if crc(&[&head, &lacing, &body]) == sent {
            return Ok(Page { flags: head[5], sequence: u32::from_le_bytes([head[18], head[19], head[20], head[21]]), lacing, body });
        }
    }
}

/// Sample rate and bits per sample of a stream.
#[derive(Clone, Copy)]
struct Info {
    rate: u32,
    bits: u32,
}

/// The stream info block (34 bytes) of FLAC.
fn stream_info(b: &[u8]) -> Option<Info> {
    let b = b.get(..34)?;
    let rate = (u32::from(b[10]) << 12) | (u32::from(b[11]) << 4) | (u32::from(b[12]) >> 4);
    let bits = ((u32::from(b[12]) & 1) << 4 | u32::from(b[13]) >> 4) + 1;
    (rate > 0).then_some(Info { rate, bits })
}

/// What a frame says of itself in its header, else what the stream info said.
fn frame_format(frame: &[u8], info: Option<Info>) -> Option<Info> {
    let (b2, b3) = (*frame.get(2)?, *frame.get(3)?);
    let rate = match b2 & 0x0F {
        1 => 88_200,
        2 => 176_400,
        3 => 192_000,
        4 => 8_000,
        5 => 16_000,
        6 => 22_050,
        7 => 24_000,
        8 => 32_000,
        9 => 44_100,
        10 => 48_000,
        11 => 96_000,
        _ => info?.rate,
    };
    let bits = match (b3 >> 1) & 0x07 {
        1 => 8,
        2 => 12,
        4 => 16,
        5 => 20,
        6 => 24,
        _ => info?.bits,
    };
    Some(Info { rate, bits })
}

/// "Artist - Title" of the comments, the title alone when no artist is named.
pub(crate) fn title_of(artist: Option<&str>, title: Option<&str>) -> Option<String> {
    fn clean(s: Option<&str>) -> Option<&str> {
        s.map(str::trim).filter(|s| !s.is_empty())
    }
    match (clean(artist), clean(title)) {
        (Some(a), Some(t)) => Some(format!("{a} - {t}")),
        (None, Some(t)) => Some(t.to_string()),
        _ => None,
    }
}

/// The title out of a comment block (the vendor, then "NAME=value" entries; lengths little-endian).
fn comment_title(b: &[u8]) -> Option<String> {
    fn take<'a>(b: &'a [u8], pos: &mut usize, n: usize) -> Option<&'a [u8]> {
        let s = b.get(*pos..pos.checked_add(n)?)?;
        *pos += n;
        Some(s)
    }
    fn len(b: &[u8], pos: &mut usize) -> Option<usize> {
        take(b, pos, 4).map(|l| u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize)
    }
    let mut pos = 0usize;
    let vendor = len(b, &mut pos)?;
    take(b, &mut pos, vendor)?;
    let count = len(b, &mut pos)?;
    let (mut artist, mut title) = (None, None);
    for _ in 0..count.min(256) {
        let n = len(b, &mut pos)?;
        let entry = String::from_utf8_lossy(take(b, &mut pos, n)?).into_owned();
        if let Some((name, value)) = entry.split_once('=') {
            match name.to_ascii_lowercase().as_str() {
                "artist" => artist = Some(value.to_string()),
                "title" => title = Some(value.to_string()),
                _ => {}
            }
        }
    }
    title_of(artist.as_deref(), title.as_deref())
}

/// A decoded block as interleaved stereo in -1..1 (one channel twice, of more the first two).
pub(crate) fn interleave(block: &claxon::frame::Block, bits: u32, pcm: &mut Vec<f32>) {
    let scale = 1.0 / (1u64 << (bits.clamp(1, 32) - 1)) as f32;
    let left = block.channel(0);
    let right = if block.channels() > 1 { block.channel(1) } else { left };
    pcm.clear();
    pcm.extend(left.iter().zip(right).flat_map(|(&l, &r)| [l as f32 * scale, r as f32 * scale]));
}

/// The first packet of a stream tells what it carries.
fn begin(packet: &[u8]) -> Result<Option<Info>, String> {
    if packet.starts_with(b"\x7fFLAC") {
        // version (2), header packets (2), "fLaC", the header of the block (4), the stream info
        return Ok(packet.get(17..).and_then(stream_info));
    }
    let what = if packet.starts_with(b"OpusHead") {
        "Opus"
    } else if packet.starts_with(b"\x01vorbis") {
        "Vorbis"
    } else {
        "not FLAC"
    };
    Err(format!("the stream is Ogg with {what} in it: of Ogg streams only FLAC is read (and MP3, AAC)"))
}

/// Ogg pages out of `reader`, their FLAC frames into the sink, until the stream ends or `stop`.
pub(crate) fn read(mut reader: impl Read, sink: &mut Sink, stop: &AtomicBool) -> Result<(), String> {
    let mut info: Option<Info> = None;
    let mut packet: Vec<u8> = Vec::new();
    // the packet in hand misses its start (a page was lost): passed over up to its end
    let mut broken = true;
    let mut last: Option<u32> = None;
    let mut samples: Vec<i32> = Vec::new();
    let mut pcm: Vec<f32> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let page = next_page(&mut reader)?;
        let mut first = page.flags & 0x02 != 0;
        let lost = last.is_some_and(|l| l.wrapping_add(1) != page.sequence);
        last = Some(page.sequence);
        if first || page.flags & 0x01 == 0 {
            // a packet starts with this page: what was in hand is void
            packet.clear();
            broken = false;
        } else if lost {
            packet.clear();
            broken = true;
        }
        let mut at = 0usize;
        for &l in &page.lacing {
            let l = l as usize;
            if !broken {
                packet.extend_from_slice(&page.body[at..at + l]);
            }
            at += l;
            if l == 255 {
                continue; // the packet goes on
            }
            let whole = !std::mem::replace(&mut broken, false);
            if whole && !packet.is_empty() {
                if std::mem::replace(&mut first, false) {
                    info = begin(&packet)?;
                    sink.codec("FLAC");
                } else if packet[0] == 0xFF {
                    if let Some(f) = frame_format(&packet, info) {
                        let mut frames = claxon::frame::FrameReader::new(std::io::Cursor::new(&packet[..]));
                        if let Ok(Some(block)) = frames.read_next_or_eof(std::mem::take(&mut samples)) {
                            interleave(&block, f.bits, &mut pcm);
                            sink.push(&pcm, f.rate, 2);
                            samples = block.into_buffer();
                        }
                    }
                } else if packet[0] & 0x7F == 4 {
                    if let Some(t) = packet.get(4..).and_then(comment_title) {
                        sink.title(t);
                    }
                }
            }
            packet.clear();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SharedRing;
    use std::sync::Arc;

    fn crc8(b: &[u8]) -> u8 {
        b.iter().fold(0u8, |mut c, &x| {
            c ^= x;
            for _ in 0..8 {
                c = if c & 0x80 != 0 { (c << 1) ^ 0x07 } else { c << 1 };
            }
            c
        })
    }

    fn crc16(b: &[u8]) -> u16 {
        b.iter().fold(0u16, |mut c, &x| {
            c ^= u16::from(x) << 8;
            for _ in 0..8 {
                c = if c & 0x8000 != 0 { (c << 1) ^ 0x8005 } else { c << 1 };
            }
            c
        })
    }

    /// A FLAC frame of 192 samples, 48 kHz, 16 bits, two channels, the samples as they are.
    fn frame(number: u8, left: i16, right: i16) -> Vec<u8> {
        let mut f = vec![0xFF, 0xF8, 0x1A, 0x18, number];
        f.push(crc8(&f));
        for v in [left, right] {
            f.push(0x02);
            for _ in 0..192 {
                f.extend_from_slice(&v.to_be_bytes());
            }
        }
        let c = crc16(&f);
        f.extend_from_slice(&c.to_be_bytes());
        f
    }

    fn page(flags: u8, sequence: u32, packets: &[&[u8]]) -> Vec<u8> {
        let mut lacing = Vec::new();
        let mut body = Vec::new();
        for p in packets {
            lacing.extend(std::iter::repeat_n(255u8, p.len() / 255));
            lacing.push((p.len() % 255) as u8);
            body.extend_from_slice(p);
        }
        let mut head = vec![b'O', b'g', b'g', b'S', 0, flags];
        head.extend_from_slice(&[0; 8]);
        head.extend_from_slice(&7u32.to_le_bytes());
        head.extend_from_slice(&sequence.to_le_bytes());
        head.extend_from_slice(&[0; 4]);
        head.push(lacing.len() as u8);
        let c = crc(&[&head, &lacing, &body]);
        head[22..26].copy_from_slice(&c.to_le_bytes());
        [head, lacing, body].concat()
    }

    fn headers(title: &str) -> Vec<u8> {
        let mut first = b"\x7fFLAC\x01\x00\x00\x01fLaC\x00\x00\x00\x22".to_vec();
        let mut si = [0u8; 34];
        // 48 kHz, two channels, 16 bits
        si[10..14].copy_from_slice(&[0x0B, 0xB8, 0x02, 0xF0]);
        first.extend_from_slice(&si);
        let mut comment = vec![0x84, 0, 0, 0];
        comment.extend_from_slice(&4u32.to_le_bytes());
        comment.extend_from_slice(b"test");
        comment.extend_from_slice(&2u32.to_le_bytes());
        for entry in ["ARTIST=An Artist".to_string(), format!("Title={title}")] {
            comment.extend_from_slice(&(entry.len() as u32).to_le_bytes());
            comment.extend_from_slice(entry.as_bytes());
        }
        [page(2, 0, &[&first]), page(0, 1, &[&comment])].concat()
    }

    #[test]
    fn flac_in_ogg_is_decoded_with_its_title() {
        let mut stream = headers("A Song");
        stream.extend(page(0, 2, &[&frame(0, 16384, -8192), &frame(1, 16384, -8192)]));
        // a page with a wrong checksum is passed over, the stream goes on behind it
        let mut bad = page(0, 3, &[&frame(2, 1, 1)]);
        let n = bad.len();
        bad[n - 5] ^= 0x40;
        stream.extend(bad);
        // the stream starts anew with another title
        stream.extend(headers("Another"));
        stream.extend(page(0, 2, &[&frame(0, 0, 0)]));

        let ring: SharedRing = Arc::default();
        let r = read(&stream[..], &mut Sink::new(&ring, 1 << 20), &AtomicBool::new(false));
        assert_eq!(r, Err("stream ended".into()));
        let g = ring.lock();
        assert_eq!(g.codec, "FLAC");
        assert_eq!(g.received_frames, 3);
        assert_eq!(g.samples.len(), 3 * 192 * 2);
        // the last frame of the first two (0.5, -0.25), still setting in with the stream
        let (l, r) = (g.samples[2 * 383], g.samples[2 * 383 + 1]);
        assert!((l - 0.5 * crate::ease(383.0 / crate::FADE as f32)).abs() < 1e-6 && l == -2.0 * r, "{l} {r}");
        let titles: Vec<&str> = g.titles.iter().map(|t| t.1.as_str()).collect();
        assert_eq!(titles, ["An Artist - A Song", "An Artist - Another"]);
        assert_eq!(g.titles[1].0, 2 * 192 * 2);
    }

    #[test]
    fn another_codec_in_ogg_is_named() {
        let stream = page(2, 0, &[b"OpusHead\x01\x02"]);
        let ring: SharedRing = Arc::default();
        let r = read(&stream[..], &mut Sink::new(&ring, 1 << 20), &AtomicBool::new(false));
        assert!(r.unwrap_err().contains("Opus"));
    }
}
