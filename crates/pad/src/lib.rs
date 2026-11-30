//! Programme Associated Data for DAB+ / DAB: dynamic labels with DL Plus, MOT slideshow, the X-PAD
//! packetizer and the PAD socket of odr-audioenc (a drop-in for odr-padenc).

pub mod charset;
pub mod crc;
pub mod dls;
pub mod mot;
pub mod packetizer;
#[cfg(unix)]
pub mod socket;

use std::time::{Duration, Instant};

pub use dls::{Label, Tag};
pub use mot::SlideParams;
pub use packetizer::{pad_len_ok, DataGroup, Packetizer};

/// A slide ready to send (JPEG or PNG, 320x240 for the simple profile).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slide {
    pub data: Vec<u8>,
    pub png: bool,
    pub params: SlideParams,
}

impl Slide {
    /// Type from the first bytes; None for anything but JPEG / PNG.
    pub fn new(data: Vec<u8>, params: SlideParams) -> Option<Self> {
        let png = data.starts_with(b"\x89PNG\r\n\x1a\n");
        (png || data.starts_with(&[0xFF, 0xD8, 0xFF])).then_some(Self { data, png, params })
    }
}

/// Scheduler of one PAD stream: the label is re-inserted every `label_every` (sooner when it changes);
/// the current slide is repeated every `slide_every` (start to start) so receivers tuning in get it soon.
/// A new slide drops what is queued of the old one; only the data group on air is finished.
pub struct PadEncoder {
    packetizer: Packetizer,
    dls: dls::DlsEncoder,
    mot: mot::MotEncoder,
    label: Option<Label>,
    remove_label: bool,
    pub label_every: Duration,
    next_label: Option<Instant>,
    slide: Option<(Slide, u16)>,
    pub slide_every: Duration,
    next_slide: Option<Instant>,
    next_tid: u16,
    pub slides_sent: u64,
}

impl PadEncoder {
    pub fn new(pad_len: usize) -> Result<Self, String> {
        Ok(Self {
            packetizer: Packetizer::new(pad_len)?,
            dls: dls::DlsEncoder::default(),
            mot: mot::MotEncoder::default(),
            label: None,
            remove_label: false,
            label_every: Duration::from_millis(1200),
            next_label: None,
            slide: None,
            slide_every: Duration::from_secs(1),
            next_slide: None,
            // not 0 after every restart: receivers may keep a slide of a TID they already have
            next_tid: (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) % 60000) as u16,
            slides_sent: 0,
        })
    }

    pub fn pad_len(&self) -> usize {
        self.packetizer.pad_len()
    }

    /// The label to show; a different one goes out at the next frame.
    pub fn set_label(&mut self, label: Label) {
        if self.label.as_ref() != Some(&label) {
            self.next_label = None;
        }
        self.label = Some(label);
    }

    /// Stop the label and tell receivers to clear it.
    pub fn clear_label(&mut self) {
        if self.label.take().is_some() {
            self.remove_label = true;
        }
    }

    pub fn label(&self) -> Option<&Label> {
        self.label.as_ref()
    }

    /// The slide to show (None: no slides). A different one starts at once, with a new transport id.
    pub fn set_slide(&mut self, slide: Option<Slide>) {
        if self.slide.as_ref().map(|(s, _)| s) == slide.as_ref() {
            return;
        }
        self.packetizer.drop_pending(&[mot::APPTYPE_START, packetizer::APPTYPE_DGLI]);
        self.next_slide = None;
        self.slide = slide.map(|s| {
            let tid = self.next_tid;
            self.next_tid = self.next_tid.wrapping_add(1);
            (s, tid)
        });
    }

    pub fn send_slide(&mut self, slide: Slide) {
        self.set_slide(Some(slide));
    }

    /// A slide is still going out.
    pub fn slide_busy(&self) -> bool {
        self.packetizer.has(mot::APPTYPE_START)
    }

    /// PAD of the next audio frame (odr-audioenc layout, see `Packetizer::next_pad`).
    pub fn next_pad(&mut self, now: Instant) -> Vec<u8> {
        if let Some((s, tid)) = &self.slide {
            if !self.slide_busy() && self.next_slide.is_none_or(|t| now >= t) {
                let name = format!("{:04}.{}", tid % 10000, if s.png { "png" } else { "jpg" });
                for dg in self.mot.slide(&s.data, *tid, &name, s.png, &s.params) {
                    self.packetizer.push(dg);
                }
                self.next_slide = Some(now + self.slide_every);
                self.slides_sent += 1;
            }
        }
        if self.remove_label {
            self.remove_label = false;
            self.packetizer.push_front_all(vec![self.dls.remove_label()]);
        }
        if let Some(label) = &self.label {
            let due = self.next_label.is_none_or(|t| now >= t);
            if due && !self.packetizer.has(dls::APPTYPE_START) {
                let dgs = self.dls.data_groups(label);
                self.packetizer.push_front_all(dgs);
                self.next_label = Some(now + self.label_every);
            }
        }
        self.packetizer.next_pad(true)
    }
}

#[cfg(test)]
mod tests;
