//! A frame of the multiplex as it travels in EDI (TS 102 693: the `deti` tag and an `est` tag for
//! every sub-channel), read whole, so that it goes on as ETI(NI) with all it carried: the frame
//! count and phase, the signalling channel (MNSC), the time stamp.

use dabforge_mux::framing::{self, EtiHead, Stream};
use dabforge_pad::crc::crc16;

#[derive(Debug, Clone, PartialEq)]
pub struct Est {
    pub subch_id: u8,
    /// start address (CU)
    pub sad: u16,
    pub tpl: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Deti {
    /// frame count, 0..4999
    pub dlfc: u16,
    pub stat: u8,
    /// transmission mode
    pub mid: u8,
    /// frame phase
    pub fp: u8,
    pub mnsc: u16,
    /// UTC offset, EDI seconds, and 1/16384000 s within the second
    pub time: Option<(u8, u32, u32)>,
    pub fic: Vec<u8>,
    pub streams: Vec<Est>,
}

/// Length of the AF packet that starts `p` (its first 10 bytes at least), CRC included.
pub fn af_len(p: &[u8]) -> Option<usize> {
    if p.len() < 10 || &p[..2] != b"AF" || p[9] != b'T' {
        return None;
    }
    let len = u32::from_be_bytes([p[2], p[3], p[4], p[5]]) as usize;
    (len <= 1 << 16).then_some(10 + len + if p[8] & 0x80 != 0 { 2 } else { 0 })
}

/// The frame in an AF packet (the whole packet). None: damaged, or not a frame of a multiplex.
pub fn read(p: &[u8]) -> Option<Deti> {
    if af_len(p)? != p.len() {
        return None;
    }
    let crc = p[8] & 0x80 != 0;
    let end = p.len() - if crc { 2 } else { 0 };
    if crc && crc16(&p[..end]).to_be_bytes() != p[end..] {
        return None;
    }
    let payload = &p[10..end];
    let mut d = Deti::default();
    let (mut is_deti, mut got) = (false, false);
    let mut i = 0;
    while i + 8 <= payload.len() {
        let name = &payload[i..i + 4];
        let n = (u32::from_be_bytes([payload[i + 4], payload[i + 5], payload[i + 6], payload[i + 7]]) as usize).div_ceil(8);
        let Some(v) = payload.get(i + 8..i + 8 + n) else { break };
        match name {
            b"*ptr" => is_deti = v.starts_with(b"DETI"),
            b"deti" if v.len() >= 6 => {
                let h = u16::from_be_bytes([v[0], v[1]]);
                let (atstf, ficf) = (h & 0x8000 != 0, h & 0x4000 != 0);
                d.dlfc = ((h >> 8) & 0x1F) * 250 + (h & 0xFF);
                d.stat = v[2];
                d.mid = v[3] >> 6;
                d.fp = (v[3] >> 3) & 0x07;
                d.mnsc = u16::from_be_bytes([v[4], v[5]]);
                let mut at = 6;
                if atstf {
                    let t = v.get(at..at + 8)?;
                    d.time = Some((t[0], u32::from_be_bytes([t[1], t[2], t[3], t[4]]), u32::from_be_bytes([0, t[5], t[6], t[7]])));
                    at += 8;
                }
                if ficf {
                    let len = if d.mid == 3 { 128 } else { 96 };
                    d.fic = v.get(at..at + len)?.to_vec();
                }
                got = true;
            }
            [b'e', b's', b't', _] if v.len() >= 3 => {
                let sstc = u32::from_be_bytes([0, v[0], v[1], v[2]]);
                d.streams.push(Est { subch_id: (sstc >> 18) as u8 & 0x3F, sad: (sstc >> 8) as u16 & 0x3FF, tpl: (sstc >> 2) as u8 & 0x3F, data: v[3..].to_vec() });
            }
            _ => {}
        }
        i += 8 + n;
    }
    // a sub-channel is whole 64-bit words in ETI
    (is_deti && got && d.streams.iter().all(|s| s.data.len() % 8 == 0)).then_some(d)
}

impl Deti {
    /// The frame as ETI(NI), 6144 bytes.
    pub fn eti(&self) -> Vec<u8> {
        let streams: Vec<Stream> = self.streams.iter().map(|s| Stream { subch_id: s.subch_id, sad: s.sad, tpl: s.tpl, data: &s.data }).collect();
        let head = EtiHead { err: self.stat, fct: (self.dlfc % 250) as u8, odd: self.dlfc % 2 == 1, fp: self.fp, mid: self.mid, mnsc: self.mnsc };
        framing::eti_with(&head, &self.fic, &streams, self.time.map(|t| t.2))
    }
}

/// A byte stream (EDI over TCP) cut into its AF packets.
#[derive(Default)]
pub struct AfStream {
    buf: Vec<u8>,
}

impl AfStream {
    pub fn push(&mut self, data: &[u8], mut on_packet: impl FnMut(&[u8])) {
        self.buf.extend_from_slice(data);
        let mut pos = 0;
        loop {
            let rest = &self.buf[pos..];
            let Some(i) = rest.windows(2).position(|w| w == b"AF") else {
                pos = self.buf.len() - rest.len().min(1);
                break;
            };
            pos += i;
            let r = &self.buf[pos..];
            if r.len() < 10 {
                break;
            }
            let Some(total) = af_len(r) else {
                pos += 1;
                continue;
            };
            if r.len() < total {
                break;
            }
            on_packet(&r[..total]);
            pos += total;
        }
        self.buf.drain(..pos);
    }
}
