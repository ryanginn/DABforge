//! Packet mode data from a file of packets (SPI, Journaline generators), looped and read again at each
//! loop. Whole packets only; padding packets where the next one does not fit. Enhanced packet mode:
//! the packets also fill the 12 x 188 application data table, whose RS(204,188) parity goes out in
//! FEC packets (address 1022) after it (EN 300 401 clause 5.3.5), as ODR-DabMux does it.
//!
//! The packets of an address count on from one to the next (their continuity index) also where the
//! file starts over or a new carousel takes the place of the old one: a radio that sees the count
//! jump takes it for lost packets and may drop the data group that starts there.

use std::collections::HashMap;

use dabforge_pad::crc::crc16;

use crate::{rs, SubInput};

/// A padding packet (address 0, nothing in it).
pub const PADDING: [u8; 24] = {
    let mut p = [0u8; 24];
    p[22] = 0x60;
    p[23] = 0x4B;
    p
};

/// Where the packets come from: a file (read again at every loop) or a buffer filled in memory.
pub enum PacketSource {
    File(String),
    Shared(std::sync::Arc<parking_lot::Mutex<Vec<u8>>>),
}

pub struct PacketFileInput {
    source: PacketSource,
    data: Vec<u8>,
    pos: usize,
    pending: Option<Vec<u8>>,
    enhanced: bool,
    table: Vec<[u8; 204]>,
    table_len: usize,
    fec_waiting: usize,
    /// the continuity index the next packet of each address goes out with
    next_ci: HashMap<u16, u8>,
    /// said once: packets longer than a frame of the sub-channel
    warned: bool,
}

impl PacketFileInput {
    pub fn new(path: &str, enhanced: bool) -> Self {
        Self::from_source(PacketSource::File(path.into()), enhanced)
    }

    pub fn from_source(source: PacketSource, enhanced: bool) -> Self {
        Self { source, data: Vec::new(), pos: 0, pending: None, enhanced, table: vec![[0u8; 204]; 12], table_len: 0, fec_waiting: 0, next_ci: HashMap::new(), warned: false }
    }

    fn next_packet(&mut self) -> Option<Vec<u8>> {
        if let Some(p) = self.pending.take() {
            return Some(p);
        }
        for _ in 0..2 {
            if self.pos + 3 <= self.data.len() {
                let len = ((self.data[self.pos] >> 6) as usize + 1) * 24;
                if self.pos + len <= self.data.len() {
                    let p = self.data[self.pos..self.pos + len].to_vec();
                    self.pos += len;
                    return Some(p);
                }
            }
            self.data = match &self.source {
                PacketSource::File(p) => std::fs::read(p).unwrap_or_default(),
                PacketSource::Shared(b) => b.lock().clone(),
            };
            self.pos = 0;
        }
        None
    }

    /// Gives a packet that goes out now the continuity index that follows the last packet of its
    /// address (EN 300 401 clause 5.3.2.1), with its CRC made anew. The first packet of an address
    /// keeps its own. Padding (address 0) and packets whose CRC is wrong stay as they are.
    fn count_on(&mut self, p: &mut [u8]) {
        let body = p.len() - 2;
        let address = (u16::from(p[0] & 0x03) << 8) | u16::from(p[1]);
        if address == 0 || crc16(&p[..body]).to_be_bytes() != p[body..] {
            return;
        }
        let written = (p[0] >> 4) & 0x03;
        let next = self.next_ci.entry(address).or_insert(written);
        let ci = *next;
        *next = (ci + 1) & 0x03;
        if written != ci {
            p[0] = (p[0] & !0x30) | (ci << 4);
            let c = crc16(&p[..body]);
            p[body..].copy_from_slice(&c.to_be_bytes());
        }
    }

    fn fill_table(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.table_len >= 12 * 188 {
                break;
            }
            self.table[self.table_len % 12][self.table_len / 12] = b;
            self.table_len += 1;
        }
        if self.table_len >= 12 * 188 {
            for row in self.table.iter_mut() {
                let p = rs::parity(&row[..188], 16);
                row[188..].copy_from_slice(&p);
            }
            self.fec_waiting = 192;
        }
    }

    fn fec_packet(&mut self) -> [u8; 24] {
        let done = 192 - self.fec_waiting;
        let mut p = [0u8; 24];
        p[0] = (((done / 22) as u8) << 2) | 0x03;
        p[1] = 0xFE;
        let (mut col, mut row) = (188 + done / 12, done % 12);
        for b in p[2..].iter_mut() {
            if self.fec_waiting == 0 {
                break;
            }
            *b = self.table[row][col];
            row += 1;
            if row == 12 {
                row = 0;
                col += 1;
            }
            self.fec_waiting -= 1;
        }
        if self.fec_waiting == 0 {
            self.table_len = 0;
        }
        p
    }
}

impl SubInput for PacketFileInput {
    fn frame(&mut self, len: usize) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(len);
        let mut too_long = 0usize;
        while out.len() < len {
            if self.fec_waiting > 0 {
                let p = self.fec_packet();
                out.extend_from_slice(&p);
                continue;
            }
            let Some(mut pkt) = self.next_packet() else {
                if out.is_empty() {
                    return None;
                }
                out.extend_from_slice(&PADDING);
                continue;
            };
            // a packet never runs over into the next frame: one longer than a frame could never go
            // out, and waiting for it would hold back every packet after it
            if pkt.len() > len {
                if !self.warned {
                    self.warned = true;
                    eprintln!("packet data: packets of {} bytes do not fit a frame of {len} bytes, they are left out (shorter packets or a higher bitrate)", pkt.len());
                }
                too_long += 1;
                if too_long > 64 {
                    out.extend_from_slice(&PADDING);
                }
                continue;
            }
            let fits = out.len() + pkt.len() <= len && (!self.enhanced || self.table_len + pkt.len() <= 12 * 188);
            let sent: Vec<u8> = if fits {
                self.count_on(&mut pkt);
                pkt
            } else {
                self.pending = Some(pkt);
                PADDING.to_vec()
            };
            if self.enhanced {
                self.fill_table(&sent);
            }
            out.extend_from_slice(&sent);
        }
        out.truncate(len);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packet of 24 bytes as a generator writes it.
    fn packet(address: u16, ci: u8, fill: u8) -> Vec<u8> {
        let mut p = vec![((ci & 3) << 4) | (0b11 << 2) | ((address >> 8) as u8 & 0x03), address as u8, 19];
        p.resize(22, fill);
        let c = crc16(&p);
        p.extend_from_slice(&c.to_be_bytes());
        p
    }

    /// The packets of the address in what went out: (continuity index, CRC right).
    fn seen(out: &[u8], address: u16) -> Vec<(u8, bool)> {
        out.chunks(24).filter(|p| (u16::from(p[0] & 0x03) << 8) | u16::from(p[1]) == address).map(|p| ((p[0] >> 4) & 3, crc16(&p[..22]).to_be_bytes() == p[22..])).collect()
    }

    #[test]
    fn the_padding_packet_has_its_crc() {
        assert_eq!(crc16(&PADDING[..22]).to_be_bytes(), PADDING[22..]);
    }

    #[test]
    fn packets_count_on_where_the_carousel_starts_over() {
        // three packets of one address and two of another: neither a multiple of four
        let round: Vec<u8> = [packet(5, 0, 1), packet(9, 2, 2), packet(5, 1, 3), packet(5, 2, 4), packet(9, 3, 5)].concat();
        let buf = std::sync::Arc::new(parking_lot::Mutex::new(round.clone()));
        let mut input = PacketFileInput::from_source(PacketSource::Shared(buf.clone()), false);
        let mut out = Vec::new();
        for _ in 0..10 {
            out.extend(input.frame(48).expect("a frame"));
        }
        assert_eq!(&out[..round.len()], &round[..], "the first round goes out as it was written");
        for (address, first) in [(5u16, 0u8), (9, 2)] {
            let got = seen(&out, address);
            assert!(got.len() >= 8);
            for (n, (ci, crc_ok)) in got.iter().enumerate() {
                assert_eq!((*ci, *crc_ok), ((first + n as u8) & 3, true), "address {address}, packet {n}");
            }
        }
        // a carousel made anew counts from its own start: on air the count goes on
        let before = seen(&out, 5).len();
        *buf.lock() = [packet(5, 0, 9), packet(5, 1, 9)].concat();
        for _ in 0..6 {
            out.extend(input.frame(48).expect("a frame"));
        }
        let got = seen(&out, 5);
        assert!(got.len() > before + 4);
        for (n, (ci, crc_ok)) in got.iter().enumerate() {
            assert_eq!((*ci, *crc_ok), (n as u8 & 3, true), "packet {n}");
        }
    }

    #[test]
    fn enhanced_packet_mode_counts_on_too() {
        let round: Vec<u8> = (0..7u8).flat_map(|n| packet(3, n, n)).collect();
        let buf = std::sync::Arc::new(parking_lot::Mutex::new(round));
        let mut input = PacketFileInput::from_source(PacketSource::Shared(buf), true);
        let mut out = Vec::new();
        for _ in 0..200 {
            out.extend(input.frame(48).expect("a frame"));
        }
        let got = seen(&out, 3);
        assert!(got.len() > 300);
        for (n, (ci, crc_ok)) in got.iter().enumerate() {
            assert_eq!((*ci, *crc_ok), (n as u8 & 3, true), "packet {n}");
        }
        assert!(!seen(&out, 1022).is_empty(), "the FEC packets are there");
    }
}
