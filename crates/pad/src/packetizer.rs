//! X-PAD packetizer: puts queued data groups into the X-PAD of successive audio frames
//! (EN 300 401 clause 7.4). Short X-PAD (PAD 6) or variable size X-PAD (PAD 8..196) with
//! contents indicators; a continuation without CI list when that saves bytes.
//! Ported from ODR-PadEnc (pad_common.cpp, GPL-3.0-or-later, Opendigitalradio).

use std::collections::VecDeque;

use crate::crc::with_crc;

pub const APPTYPE_DGLI: u8 = 1;

const SUBFIELD_LENS: [usize; 8] = [4, 6, 8, 12, 16, 24, 32, 48];
const FPAD_LEN: usize = 2;
const SHORT_PAD: usize = 6;
const VARSIZE_PAD_MIN: usize = 8;
const VARSIZE_PAD_MAX: usize = 196;

pub fn pad_len_ok(len: usize) -> bool {
    len == SHORT_PAD || (VARSIZE_PAD_MIN..=VARSIZE_PAD_MAX).contains(&len)
}

/// One data group on its way into X-PAD.
#[derive(Debug, Clone)]
pub struct DataGroup {
    pub data: Vec<u8>,
    /// X-PAD application type of the first sub-field and of the continuations
    pub app_start: u8,
    pub app_cont: u8,
    written: usize,
}

impl DataGroup {
    pub fn new(data: Vec<u8>, app_start: u8, app_cont: u8) -> Self {
        Self { data, app_start, app_cont, written: 0 }
    }

    pub fn with_crc(data: Vec<u8>, app_start: u8, app_cont: u8) -> Self {
        Self::new(with_crc(data), app_start, app_cont)
    }

    /// Data group length indicator (app type 1) announcing an MSC data group of `len` bytes.
    pub fn length_indicator(len: usize) -> Self {
        Self::with_crc(vec![((len >> 8) & 0x3F) as u8, (len & 0xFF) as u8], APPTYPE_DGLI, APPTYPE_DGLI)
    }

    fn available(&self) -> usize {
        self.data.len() - self.written
    }

    /// Fills `out` (zero padded); returns the app type of this sub-field and the one a continuation
    /// would have (None when the group is complete).
    fn write(&mut self, out: &mut [u8]) -> (u8, Option<u8>) {
        let n = out.len().min(self.available());
        out[..n].copy_from_slice(&self.data[self.written..self.written + n]);
        out[n..].fill(0);
        let app = if self.written > 0 { self.app_cont } else { self.app_start };
        self.written += n;
        (app, (self.available() > 0).then_some(self.app_cont))
    }
}

pub struct Packetizer {
    xpad_size_max: usize,
    short_xpad: bool,
    max_cis: usize,
    queue: VecDeque<DataGroup>,
    xpad_size: usize,
    subfields: Vec<u8>,
    ci_type: [u8; 4],
    ci_len_index: [usize; 4],
    used_cis: usize,
    last_ci_type: Option<u8>,
    last_ci_size: usize,
}

impl Packetizer {
    /// `pad_len`: 6 (short X-PAD) or 8..196 (variable size X-PAD).
    pub fn new(pad_len: usize) -> Result<Self, String> {
        if !pad_len_ok(pad_len) {
            return Err(format!("PAD length {pad_len}: use 6, or 8 to 196"));
        }
        let short_xpad = pad_len == SHORT_PAD;
        Ok(Self {
            xpad_size_max: pad_len - FPAD_LEN,
            short_xpad,
            max_cis: if short_xpad { 1 } else { 4 },
            queue: VecDeque::new(),
            xpad_size: 0,
            subfields: Vec::with_capacity(4 * 48),
            ci_type: [0; 4],
            ci_len_index: [0; 4],
            used_cis: 0,
            last_ci_type: None,
            last_ci_size: 0,
        })
    }

    pub fn pad_len(&self) -> usize {
        self.xpad_size_max + FPAD_LEN
    }

    pub fn push(&mut self, dg: DataGroup) {
        self.queue.push_back(dg);
    }

    /// Before everything queued (labels jump ahead of slides).
    pub fn push_front_all(&mut self, dgs: Vec<DataGroup>) {
        for dg in dgs.into_iter().rev() {
            self.queue.push_front(dg);
        }
    }

    /// Drop queued data groups of these app types that have not started yet.
    pub fn drop_pending(&mut self, apps: &[u8]) {
        self.queue.retain(|d| d.written > 0 || !apps.contains(&d.app_start));
    }

    pub fn has(&self, app_start: u8) -> bool {
        self.queue.iter().any(|d| d.app_start == app_start)
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn queued_bytes(&self) -> usize {
        self.queue.iter().map(|d| d.available()).sum()
    }

    fn ci_bytes_needed(&self) -> usize {
        if !self.short_xpad && self.used_cis == 0 {
            2 // the CI and the end marker
        } else if !self.short_xpad && self.used_cis == self.max_cis - 1 {
            0 // the last CI takes the place of the end marker
        } else {
            1
        }
    }

    fn add_ci(&mut self, app: u8, len_index: usize) {
        self.ci_type[self.used_cis] = app;
        self.ci_len_index[self.used_cis] = len_index;
        self.xpad_size += self.ci_bytes_needed();
        self.used_cis += 1;
    }

    /// Smallest sub-field holding all `available` bytes, as far as there is room; one size smaller
    /// when that wastes at least the smallest sub-field.
    fn optimal_subfield(&self, available: usize) -> usize {
        let mut i = 0usize;
        while i + 1 < 8 && SUBFIELD_LENS[i] < available {
            i += 1;
        }
        while i > 0 && SUBFIELD_LENS[i] + self.ci_bytes_needed() > self.xpad_size_max - self.xpad_size {
            i -= 1;
        }
        if i > 0 && SUBFIELD_LENS[i] as isize - available as isize >= SUBFIELD_LENS[0] as isize {
            i -= 1;
        }
        i
    }

    fn write_subfield(&mut self, dg: &mut DataGroup, len: usize) -> u8 {
        let start = self.subfields.len();
        self.subfields.resize(start + len, 0);
        let (app, cont) = dg.write(&mut self.subfields[start..]);
        self.last_ci_type = cont;
        self.xpad_size += len;
        app
    }

    /// Returns true when the X-PAD of this frame is full.
    fn append(&mut self, dg: &mut DataGroup) -> bool {
        let without_ci = self.used_cis == 0
            && self.last_ci_type.is_some()
            && self.last_ci_type == Some(dg.app_cont)
            && (self.short_xpad || (self.last_ci_size >= self.xpad_size_max - self.max_cis && self.last_ci_size.checked_sub(self.max_cis).is_some_and(|n| dg.available() >= n)));
        if without_ci {
            let len = self.last_ci_size;
            self.write_subfield(dg, len);
            return true;
        }
        let len_index = if self.short_xpad { 0 } else { self.optimal_subfield(dg.available()) };
        let len = if self.short_xpad { 3 } else { SUBFIELD_LENS[len_index] };
        let app = self.write_subfield(dg, len);
        self.add_ci(app, len_index);
        self.used_cis == self.max_cis || SUBFIELD_LENS[0] + self.ci_bytes_needed() > self.xpad_size_max - self.xpad_size
    }

    fn flush(&mut self) -> Vec<u8> {
        let mut pad = vec![0u8; self.xpad_size_max + FPAD_LEN + 1];
        let mut off = self.xpad_size_max;
        let has_data = !self.subfields.is_empty();
        if has_data {
            if self.used_cis > 0 {
                for i in 0..self.used_cis {
                    off -= 1;
                    let li = if self.short_xpad { 0 } else { self.ci_len_index[i] as u8 };
                    pad[off] = li << 5 | self.ci_type[i];
                }
                if self.used_cis < self.max_cis {
                    off -= 1;
                    pad[off] = 0x00;
                }
            }
            for &b in &self.subfields {
                off -= 1;
                pad[off] = b;
            }
        } else {
            self.last_ci_type = None;
        }
        pad[self.xpad_size_max] = if has_data {
            if self.short_xpad {
                0x10
            } else {
                0x20
            }
        } else {
            0x00
        };
        pad[self.xpad_size_max + 1] = if has_data && self.used_cis > 0 { 0x02 } else { 0x00 };
        pad[self.xpad_size_max + FPAD_LEN] = (self.xpad_size + FPAD_LEN) as u8;
        self.last_ci_size = self.xpad_size;
        self.xpad_size = 0;
        self.subfields.clear();
        self.used_cis = 0;
        pad
    }

    /// The PAD of the next audio frame in the odr-audioenc layout: `pad_len` bytes (X-PAD reversed, then
    /// F-PAD) and one more byte with the number of bytes used at the end. `with_xpad` false: F-PAD only.
    pub fn next_pad(&mut self, with_xpad: bool) -> Vec<u8> {
        if with_xpad {
            let mut full = false;
            while !full {
                let Some(mut dg) = self.queue.pop_front() else { break };
                while !full && dg.available() > 0 {
                    full = self.append(&mut dg);
                }
                if dg.available() > 0 {
                    self.queue.push_front(dg);
                }
            }
        }
        self.flush()
    }
}
