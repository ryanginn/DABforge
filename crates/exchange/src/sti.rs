//! One 24 ms frame of an encoded sub-channel as an EDI AF packet with STI-D tags (TS 102 821,
//! TS 102 693), as ODR-AudioEnc sends it and ODR-DabMux reads it: `*ptr` (protocol DSTI), `dsti`
//! (frame count, time), `ss` (the frame), and the two tags ODR tools add: `ODRa` (audio peaks) and
//! `ODRv` (who sends, and for how long).

use dabforge_pad::crc::crc16;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    /// frame count, modulo 5000
    pub dlfc: u16,
    /// time of the frame: UTC offset, EDI seconds, and 1/16384000 s within the second
    pub time: Option<(u8, u32, u32)>,
    /// the frame of the sub-channel
    pub data: Vec<u8>,
    /// peaks of the left and the right channel (0..32767)
    pub levels: Option<(i16, i16)>,
    /// the sender's name with its version, and its uptime in seconds
    pub sender: Option<(String, u32)>,
}

fn tag(out: &mut Vec<u8>, name: &[u8; 4], value: &[u8]) {
    out.extend_from_slice(name);
    out.extend_from_slice(&((value.len() * 8) as u32).to_be_bytes());
    out.extend_from_slice(value);
}

/// The AF packet of a frame.
pub fn write(seq: u16, f: &Frame) -> Vec<u8> {
    let mut payload = Vec::with_capacity(f.data.len() + 96);
    tag(&mut payload, b"*ptr", b"DSTI\0\0\0\0");
    // no STI header, the time when there is one, no RFAD; the frame count in its two parts
    let dlfc = f.dlfc % 5000;
    let header: u16 = (dlfc % 250) | ((dlfc / 250) << 8) | (u16::from(f.time.is_some()) << 14);
    let mut dsti = header.to_be_bytes().to_vec();
    if let Some((utco, secs, tsta)) = f.time {
        dsti.push(utco);
        dsti.extend_from_slice(&secs.to_be_bytes());
        dsti.extend_from_slice(&tsta.to_be_bytes()[1..]);
    }
    tag(&mut payload, b"dsti", &dsti);
    // stream 1: an MSC sub-channel (type 0) of audio (extension 0), without a CRC, stream id 0
    let mut ss = Vec::with_capacity(3 + f.data.len());
    ss.extend_from_slice(&[0, 0, 0]);
    ss.extend_from_slice(&f.data);
    tag(&mut payload, b"ss\x00\x01", &ss);
    if let Some((l, r)) = f.levels {
        let mut v = l.to_be_bytes().to_vec();
        v.extend_from_slice(&r.to_be_bytes());
        tag(&mut payload, b"ODRa", &v);
    }
    if let Some((name, uptime)) = &f.sender {
        let mut v = name.as_bytes().to_vec();
        v.extend_from_slice(&uptime.to_be_bytes());
        tag(&mut payload, b"ODRv", &v);
    }
    while payload.len() % 8 != 0 {
        payload.push(0);
    }
    let mut p = Vec::with_capacity(payload.len() + 12);
    p.extend_from_slice(b"AF");
    p.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    p.extend_from_slice(&seq.to_be_bytes());
    p.push(0x80 | 0x10); // CRC present, version 1.0
    p.push(b'T');
    p.extend_from_slice(&payload);
    let c = crc16(&p);
    p.extend_from_slice(&c.to_be_bytes());
    p
}

/// Length of the AF packet that starts `p` (10 bytes of it at least), CRC included.
fn af_len(p: &[u8]) -> Option<usize> {
    if p.len() < 10 || &p[..2] != b"AF" || p[9] != b'T' {
        return None;
    }
    let len = u32::from_be_bytes([p[2], p[3], p[4], p[5]]) as usize;
    (len <= 1 << 16).then_some(10 + len + if p[8] & 0x80 != 0 { 2 } else { 0 })
}

/// The frame in an AF packet (the whole packet, "AF" to its CRC). None: damaged, or not STI-D.
pub fn read(p: &[u8]) -> Option<Frame> {
    if af_len(p)? != p.len() {
        return None;
    }
    let crc = p[8] & 0x80 != 0;
    let end = p.len() - if crc { 2 } else { 0 };
    if crc && crc16(&p[..end]).to_be_bytes() != p[end..] {
        return None;
    }
    let payload = &p[10..end];
    let mut f = Frame::default();
    let (mut sti, mut got) = (false, false);
    let mut i = 0;
    while i + 8 <= payload.len() {
        let name = &payload[i..i + 4];
        let n = (u32::from_be_bytes([payload[i + 4], payload[i + 5], payload[i + 6], payload[i + 7]]) as usize).div_ceil(8);
        let Some(v) = payload.get(i + 8..i + 8 + n) else { break };
        match name {
            b"*ptr" => sti = v.starts_with(b"DSTI"),
            b"dsti" if v.len() >= 2 => {
                let h = u16::from_be_bytes([v[0], v[1]]);
                f.dlfc = ((h >> 8) & 0x1F) * 250 + (h & 0xFF);
                let at = 2 + if h & 0x8000 != 0 { 3 } else { 0 };
                if h & 0x4000 != 0 && v.len() >= at + 8 {
                    f.time = Some((v[at], u32::from_be_bytes([v[at + 1], v[at + 2], v[at + 3], v[at + 4]]), u32::from_be_bytes([0, v[at + 5], v[at + 6], v[at + 7]])));
                }
            }
            // the first stream is the station; a CRC after the frame when its flag says so
            [b's', b's', _, _] if v.len() > 3 && !got => {
                let tail = if v[1] & 0x10 != 0 { 2 } else { 0 };
                f.data = v[3..v.len().saturating_sub(tail).max(3)].to_vec();
                got = true;
            }
            b"ODRa" if v.len() >= 4 => f.levels = Some((i16::from_be_bytes([v[0], v[1]]), i16::from_be_bytes([v[2], v[3]]))),
            b"ODRv" if v.len() >= 4 => {
                let at = v.len() - 4;
                f.sender = Some((String::from_utf8_lossy(&v[..at]).into_owned(), u32::from_be_bytes([v[at], v[at + 1], v[at + 2], v[at + 3]])));
            }
            _ => {}
        }
        i += 8 + n;
    }
    (sti && got).then_some(f)
}

/// A byte stream (TCP) cut into the frames of its AF packets.
#[derive(Default)]
pub struct Stream {
    buf: Vec<u8>,
    /// bytes passed over to find the next packet
    pub skipped: u64,
}

impl Stream {
    pub fn push(&mut self, data: &[u8], mut on_frame: impl FnMut(Frame)) {
        self.buf.extend_from_slice(data);
        let mut pos = 0;
        loop {
            let rest = &self.buf[pos..];
            let Some(i) = rest.windows(2).position(|w| w == b"AF") else {
                // nothing that starts a packet: keep the last byte, it may be an 'A'
                let keep = rest.len().min(1);
                self.skipped += (rest.len() - keep) as u64;
                pos = self.buf.len() - keep;
                break;
            };
            self.skipped += i as u64;
            pos += i;
            let r = &self.buf[pos..];
            if r.len() < 10 {
                break;
            }
            let Some(total) = af_len(r) else {
                self.skipped += 1;
                pos += 1;
                continue;
            };
            if r.len() < total {
                break;
            }
            match read(&r[..total]) {
                Some(f) => {
                    on_frame(f);
                    pos += total;
                }
                None => {
                    self.skipped += 1;
                    pos += 1;
                }
            }
        }
        self.buf.drain(..pos);
    }
}

/// Milliseconds since 1970 of a frame's time (UTC offset, EDI seconds, 1/16384000 s).
pub fn unix_ms_of(time: (u8, u32, u32)) -> u64 {
    ((i64::from(time.1) + 946_684_800 - i64::from(time.0)).max(0) as u64) * 1000 + u64::from(time.2 / 16_384)
}

/// The time of the frames sent: the clock of this machine when it starts, 24 ms on with every
/// frame, as ODR-AudioEnc counts it.
pub struct Clock {
    utco: u8,
    secs: u32,
    tsta: u32,
}

/// TAI is ahead of UTC by this many seconds (since 2017).
const TAI_UTC: i64 = 37;
const SECOND: u32 = 16_384_000;
const FRAME: u32 = 24 * 16_384;

impl Clock {
    pub fn at(unix_ms: u64) -> Self {
        let utco = TAI_UTC - 32;
        let secs = (unix_ms / 1000) as i64 - 946_684_800 + utco;
        Clock { utco: utco as u8, secs: secs as u32, tsta: (unix_ms % 1000) as u32 * 16_384 }
    }

    /// Milliseconds since 1970 of the next frame.
    pub fn unix_ms(&self) -> u64 {
        ((i64::from(self.secs) + 946_684_800 - i64::from(self.utco)) as u64) * 1000 + u64::from(self.tsta / 16_384)
    }

    /// The time of the next frame; the clock goes on by one frame.
    pub fn step(&mut self) -> (u8, u32, u32) {
        let t = (self.utco, self.secs, self.tsta);
        self.tsta += FRAME;
        if self.tsta >= SECOND {
            self.tsta -= SECOND;
            self.secs += 1;
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(n: u16) -> Frame {
        Frame {
            dlfc: n,
            time: Some((5, 849_000_000 + u32::from(n), 393_216)),
            data: (0..288).map(|i| (i as u16 ^ n) as u8).collect(),
            levels: Some((1200, -3)),
            sender: Some(("DABforge 0.1".into(), 77)),
        }
    }

    #[test]
    fn a_frame_reads_back() {
        let f = frame(4999);
        let p = write(9, &f);
        assert_eq!(p.len() % 8, 4, "the payload is padded to 8 bytes; header 10 and CRC 2 beside it");
        assert_eq!(read(&p), Some(f.clone()));
        // without the time and the extras
        let bare = Frame { dlfc: 251, data: vec![1, 2, 3], ..Default::default() };
        assert_eq!(read(&write(0, &bare)), Some(bare));
        // one flipped bit fails the CRC
        let mut bad = p.clone();
        bad[40] ^= 1;
        assert_eq!(read(&bad), None);
    }

    #[test]
    fn the_layout_is_the_one_odr_tools_write() {
        let p = write(1, &Frame { dlfc: 260, time: None, data: vec![0xAA; 4], levels: None, sender: None });
        // AF header, then *ptr (DSTI 0.0), dsti with the count as 250 * high + low, ss 1 with three
        // bytes before the frame
        assert_eq!(&p[..2], b"AF");
        assert_eq!(&p[8..10], &[0x90, b'T']);
        assert_eq!(&p[10..26], b"*ptr\0\0\0\x40DSTI\0\0\0\0");
        assert_eq!(&p[26..36], b"dsti\0\0\0\x10\x01\x0A");
        assert_eq!(&p[36..51], b"ss\0\x01\0\0\0\x38\0\0\0\xAA\xAA\xAA\xAA");
    }

    #[test]
    fn a_stream_is_cut_into_frames_and_finds_its_way_back() {
        let mut bytes = Vec::new();
        for n in 0..6 {
            bytes.extend(write(n, &frame(n)));
            if n == 2 {
                bytes.extend_from_slice(b"AF\0garbage in between, an AF that is none");
            }
        }
        let mut s = Stream::default();
        let mut got = Vec::new();
        // in pieces that do not fall on packet borders
        for piece in bytes.chunks(97) {
            s.push(piece, |f| got.push(f.dlfc));
        }
        assert_eq!(got, [0, 1, 2, 3, 4, 5]);
        assert!(s.skipped > 0);
    }

    #[test]
    fn the_clock_counts_frames() {
        let mut c = Clock::at(1_796_000_000_976);
        assert_eq!(c.unix_ms(), 1_796_000_000_976);
        let a = c.step();
        let b = c.step();
        assert_eq!(a.1 + 1, b.1, "24 ms after .976 is in the next second");
        assert_eq!(b.2, 0);
        assert_eq!(c.unix_ms(), 1_796_000_001_024);
    }
}
