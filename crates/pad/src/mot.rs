//! MOT slideshow objects as MSC data groups in X-PAD (EN 301 234, ETSI TS 101 499).
//! Ported from ODR-PadEnc (sls.cpp, GPL-3.0-or-later).

use crate::charset::to_ebu_latin;
use crate::packetizer::DataGroup;

pub const APPTYPE_START: u8 = 12;
pub const APPTYPE_CONT: u8 = 13;
/// Body segment size: with the headers the data group is 1024 bytes.
const MAX_SEGMENT: usize = 1013;
/// Largest slide receivers must take (TS 101 499, simple profile).
pub const MAX_SLIDE: usize = 51200;

/// Optional slide parameters (TS 101 499 clause 6).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlideParams {
    /// CategoryID / SlideID (category browsing)
    pub category_slide: Option<(u8, u8)>,
    pub category_title: Option<String>,
    pub click_through_url: Option<String>,
    pub alternative_location_url: Option<String>,
}

/// A MOT header: the core (body size, header size, content type) and its parameters.
pub struct Header {
    pub data: Vec<u8>,
    size: usize,
}

impl Header {
    pub fn new(body_size: usize, content_type: u8, subtype: u16) -> Self {
        let mut data = vec![0u8; 7];
        data[0] = (body_size >> 20) as u8;
        data[1] = (body_size >> 12) as u8;
        data[2] = (body_size >> 4) as u8;
        data[3] = ((body_size << 4) & 0xF0) as u8;
        data[5] = ((content_type << 1) & 0x7E) | ((subtype >> 8) & 0x01) as u8;
        data[6] = (subtype & 0xFF) as u8;
        let mut h = Self { data, size: 0 };
        h.grow(7);
        h
    }

    /// The header size field (13 bits over bytes 3..5).
    fn grow(&mut self, n: usize) {
        self.size += n;
        let s = self.size;
        self.data[3] = (self.data[3] & 0xF0) | ((s >> 9) & 0x0F) as u8;
        self.data[4] = ((s >> 1) & 0xFF) as u8;
        self.data[5] = (self.data[5] & 0x7F) | ((s << 7) & 0x80) as u8;
    }

    pub fn param(&mut self, id: u8, field: &[u8]) {
        let pli = match field.len() {
            0 => 0,
            1 => 1,
            4 => 2,
            _ => 3,
        };
        self.data.push(pli << 6 | (id & 0x3F));
        let mut n = 1 + field.len();
        if pli == 3 {
            if field.len() > 127 {
                self.data.push(0x80 | ((field.len() >> 8) & 0x7F) as u8);
                self.data.push(field.len() as u8);
                n += 2;
            } else {
                self.data.push(field.len() as u8);
                n += 1;
            }
        }
        self.data.extend_from_slice(field);
        self.grow(n);
    }
}

fn msc_data_group(dg_type: u8, cindex: u8, segment: u16, last: bool, tid: u16, seg: &[u8]) -> DataGroup {
    let mut b = Vec::with_capacity(9 + seg.len() + 2);
    // extension 0, CRC 1, segment 1, user access 1, type
    b.push(0x40 | 0x20 | 0x10 | (dg_type & 0x0F));
    b.push((cindex & 0x0F) << 4);
    b.push((if last { 0x80 } else { 0 }) | ((segment >> 8) & 0x7F) as u8);
    b.push(segment as u8);
    // user access: transport id present, length 2
    b.push(0x10 | 0x02);
    b.extend_from_slice(&tid.to_be_bytes());
    // segmentation header: repetition count 0, segment size
    b.push(((seg.len() >> 8) & 0x1F) as u8);
    b.push(seg.len() as u8);
    b.extend_from_slice(seg);
    DataGroup::with_crc(b, APPTYPE_START, APPTYPE_CONT)
}

/// Bytes the last body segment of a held slide has at least.
const SHORT_TAIL: usize = 32;

/// Size of the body segments of a slide whose last one is short (`SHORT_TAIL` to `SHORT_TAIL` plus
/// the number of segments bytes); the others are all of one size, at most `MAX_SEGMENT`.
fn short_tail_segment(len: usize) -> usize {
    if len <= 2 * SHORT_TAIL {
        return len;
    }
    let full = (len - SHORT_TAIL).div_ceil(MAX_SEGMENT);
    (len - SHORT_TAIL) / full
}

#[derive(Default)]
pub struct MotEncoder {
    cindex_header: u8,
    cindex_body: u8,
}

impl MotEncoder {
    /// Data groups (each after its length indicator) carrying one slide: the MOT header, then the body
    /// in segments. `png` false: JPEG.
    pub fn slide(&mut self, body: &[u8], tid: u16, name: &str, png: bool, params: &SlideParams) -> Vec<DataGroup> {
        self.slide_in(body, tid, name, png, params, MAX_SEGMENT)
    }

    /// A slide to send ahead of its time: the data groups of all but its last body segment, and
    /// those of the last one (its length indicator and itself), which is short so that it goes
    /// out in a few frames once the slide may show. Receivers show a slide only when it is whole.
    pub fn slide_held(&mut self, body: &[u8], tid: u16, name: &str, png: bool, params: &SlideParams) -> (Vec<DataGroup>, Vec<DataGroup>) {
        let mut all = self.slide_in(body, tid, name, png, params, short_tail_segment(body.len()));
        let tail = all.split_off(all.len() - 2);
        (all, tail)
    }

    fn slide_in(&mut self, body: &[u8], tid: u16, name: &str, png: bool, params: &SlideParams, segment: usize) -> Vec<DataGroup> {
        let mut h = Header::new(body.len(), 2, if png { 3 } else { 1 });
        h.param(0x05, &[0, 0, 0, 0]); // TriggerTime: now
        let mut cn = vec![0u8]; // charset complete EBU Latin
        cn.extend(to_ebu_latin(name));
        h.param(0x0C, &cn);
        if let Some((cat, slide)) = params.category_slide {
            h.param(0x25, &[cat, slide]);
        }
        if let Some(t) = &params.category_title {
            h.param(0x26, &t.as_bytes()[..t.len().min(128)]);
        }
        if let Some(u) = &params.click_through_url {
            h.param(0x27, &u.as_bytes()[..u.len().min(512)]);
        }
        if let Some(u) = &params.alternative_location_url {
            h.param(0x28, &u.as_bytes()[..u.len().min(512)]);
        }

        let mut out = Vec::new();
        fn add(dg: DataGroup, out: &mut Vec<DataGroup>) {
            out.push(DataGroup::length_indicator(dg.data.len()));
            out.push(dg);
        }
        let header = msc_data_group(3, self.cindex_header, 0, true, tid, &h.data);
        self.cindex_header = (self.cindex_header + 1) % 16;
        add(header, &mut out);
        let segments: Vec<&[u8]> = body.chunks(segment.max(1)).collect();
        for (i, seg) in segments.iter().enumerate() {
            let dg = msc_data_group(4, self.cindex_body, i as u16, i + 1 == segments.len(), tid, seg);
            self.cindex_body = (self.cindex_body + 1) % 16;
            add(dg, &mut out);
        }
        out
    }
}

#[cfg(test)]
mod tail_tests {
    use super::*;

    #[test]
    fn the_last_segment_of_a_held_slide_is_short() {
        for len in [1usize, 40, 64, 65, 1000, 1013, 1046, 5000, 17000, 30000, 51200] {
            let s = short_tail_segment(len);
            assert!((1..=MAX_SEGMENT).contains(&s), "{len}: segment {s}");
            let last = len - (len - 1) / s * s;
            if len > 2 * SHORT_TAIL {
                assert!(last >= SHORT_TAIL && last < SHORT_TAIL + len.div_ceil(s), "{len}: last {last}");
            } else {
                assert_eq!(last, len);
            }
        }
    }
}
