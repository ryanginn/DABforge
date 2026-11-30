//! One multiplex frame as EDI (TS 102 693: AF packet with *ptr, deti, est<n>) or ETI(NI) (EN 300 799).

use dabforge_pad::crc::crc16;

pub struct Stream<'a> {
    pub subch_id: u8,
    /// start address (CU)
    pub sad: u16,
    pub tpl: u8,
    pub data: &'a [u8],
}

fn tag(out: &mut Vec<u8>, name: &[u8], value: &[u8]) {
    out.extend_from_slice(name);
    out.extend_from_slice(&((value.len() * 8) as u32).to_be_bytes());
    out.extend_from_slice(value);
}

/// AF packet of frame `frame` (DLFC = frame % 5000). Timestamps: `tist` = (UTC offset, EDI seconds,
/// TSTA in 1/16384000 s) or None.
pub fn edi_af(seq: u16, frame: u64, fic: &[u8], streams: &[Stream], tist: Option<(u8, u32, u32)>) -> Vec<u8> {
    let dlfc = (frame % 5000) as u16;
    let fct = (dlfc % 250) as u8;
    let fcth = (dlfc / 250) as u8;
    let mut payload = Vec::with_capacity(8 + 16 + fic.len() + streams.iter().map(|s| s.data.len() + 11).sum::<usize>());
    tag(&mut payload, b"*ptr", b"DETI\0\0\0\0");
    let atstf = tist.is_some();
    let deti_header: u16 = u16::from(fct) | (u16::from(fcth) << 8) | (1 << 14) | (u16::from(atstf) << 15);
    let fp = (frame % 8) as u32;
    // stat 0xFF (no error), mid 1 (mode I), fp, rfa 0, rfu 1 (MNSC not used), MNSC 0xFFFF
    let eti_header: u32 = (0xFF << 24) | (1 << 22) | (fp << 19) | (1 << 16) | 0xFFFF;
    let mut deti = Vec::with_capacity(6 + 8 + fic.len());
    deti.extend_from_slice(&deti_header.to_be_bytes());
    deti.extend_from_slice(&eti_header.to_be_bytes());
    if let Some((utco, secs, tsta)) = tist {
        deti.push(utco);
        deti.extend_from_slice(&secs.to_be_bytes());
        deti.extend_from_slice(&tsta.to_be_bytes()[1..]);
    }
    deti.extend_from_slice(fic);
    tag(&mut payload, b"deti", &deti);
    for (i, s) in streams.iter().enumerate() {
        let sstc: u32 = (u32::from(s.subch_id) << 18) | (u32::from(s.sad & 0x3FF) << 8) | (u32::from(s.tpl & 0x3F) << 2);
        let mut v = Vec::with_capacity(3 + s.data.len());
        v.extend_from_slice(&sstc.to_be_bytes()[1..]);
        v.extend_from_slice(s.data);
        tag(&mut payload, &[b'e', b's', b't', (i + 1) as u8], &v);
    }
    while payload.len() % 8 != 0 {
        payload.push(0);
    }
    let mut p = Vec::with_capacity(payload.len() + 12);
    p.extend_from_slice(b"AF");
    p.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    p.extend_from_slice(&seq.to_be_bytes());
    p.push(0x80 | 0x10); // CRC present, version 1
    p.push(b'T');
    p.extend_from_slice(&payload);
    let c = crc16(&p);
    p.extend_from_slice(&c.to_be_bytes());
    p
}

pub const ETI_FRAME: usize = 6144;

/// Length of an ETI frame without its padding: SYNC, FC, STC, EOH, MST, EOF and TIST.
pub fn eti_len(f: &[u8]) -> usize {
    if f.len() < 8 {
        return f.len();
    }
    let fl = (usize::from(f[6] & 0x07) << 8) | usize::from(f[7]);
    ((fl + 4) * 4).min(f.len())
}

/// What the head of an ETI frame says besides its streams.
pub struct EtiHead {
    /// error level (0xFF: none)
    pub err: u8,
    /// frame count, 0..249
    pub fct: u8,
    /// the frame sync word alternates: the one of odd frames
    pub odd: bool,
    /// frame phase
    pub fp: u8,
    /// transmission mode
    pub mid: u8,
    /// multiplex network signalling channel
    pub mnsc: u16,
}

/// ETI(NI) frame of 6144 bytes, of a mux in mode I that sends no signalling in the MNSC.
pub fn eti(frame: u64, fic: &[u8], streams: &[Stream], tist: Option<u32>) -> Vec<u8> {
    eti_with(&EtiHead { err: 0xFF, fct: (frame % 250) as u8, odd: frame % 2 == 1, fp: (frame % 8) as u8, mid: 1, mnsc: 0xFFFF }, fic, streams, tist)
}

/// ETI(NI) frame of 6144 bytes with the head given.
pub fn eti_with(h: &EtiHead, fic: &[u8], streams: &[Stream], tist: Option<u32>) -> Vec<u8> {
    let mut f = Vec::with_capacity(ETI_FRAME);
    f.push(h.err);
    f.extend_from_slice(if h.odd { &[0xF8, 0xC5, 0x49] } else { &[0x07, 0x3A, 0xB6] });
    let words = fic.len() / 4 + streams.iter().map(|s| s.data.len() / 4).sum::<usize>();
    // FL counts STC, EOH and MST (EN 300 799 5.3.3, as ODR-DabMux), not EOF
    let fl = streams.len() + 1 + words;
    f.push(h.fct);
    f.push((if fic.is_empty() { 0 } else { 0x80 }) | (streams.len() as u8 & 0x7F));
    f.push(((h.fp & 0x07) << 5) | ((h.mid & 0x03) << 3) | ((fl >> 8) as u8 & 0x07));
    f.push(fl as u8);
    for s in streams {
        let stl = s.data.len() / 8;
        f.push((s.subch_id << 2) | ((s.sad >> 8) as u8 & 0x03));
        f.push(s.sad as u8);
        f.push((s.tpl << 2) | ((stl >> 8) as u8 & 0x03));
        f.push(stl as u8);
    }
    f.extend_from_slice(&h.mnsc.to_be_bytes());
    let c = crc16(&f[4..]);
    f.extend_from_slice(&c.to_be_bytes());
    let mst = f.len();
    f.extend_from_slice(fic);
    for s in streams {
        f.extend_from_slice(s.data);
    }
    let c = crc16(&f[mst..]);
    f.extend_from_slice(&c.to_be_bytes());
    f.extend_from_slice(&[0xFF, 0xFF]);
    f.extend_from_slice(&(tist.map(|t| (t << 8) | 0xFF).unwrap_or(0xFFFF_FFFF)).to_be_bytes());
    f.resize(ETI_FRAME, 0x55);
    f
}
