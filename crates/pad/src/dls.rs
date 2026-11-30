//! Dynamic label segments, DL Plus and the remove-label command (EN 300 401 clause 7.4.5.2,
//! ETSI TS 102 980). Text in EBU Latin, at most 128 bytes. Ported from ODR-PadEnc (dls.cpp, GPL-3.0-or-later).

use crate::charset::to_ebu_latin;
use crate::packetizer::DataGroup;

pub const APPTYPE_START: u8 = 2;
pub const APPTYPE_CONT: u8 = 3;
pub const MAX_LEN: usize = 128;
const SEG_CHARS: usize = 16;
const CMD_REMOVE_LABEL: u8 = 0x01;
const CMD_DL_PLUS: u8 = 0x02;

/// DL Plus content types used here (TS 102 980 annex A).
pub mod content {
    pub const DUMMY: u8 = 0;
    pub const ITEM_TITLE: u8 = 1;
    pub const ITEM_ALBUM: u8 = 2;
    pub const ITEM_ARTIST: u8 = 4;
    pub const STATIONNAME_SHORT: u8 = 31;
    pub const STATIONNAME_LONG: u8 = 32;
    pub const PROGRAMME_NOW: u8 = 33;
    pub const PROGRAMME_HOST: u8 = 39;
    pub const INFO_URL: u8 = 12;
    pub const PHONE_HOTLINE: u8 = 45;
    pub const PHONE_STUDIO: u8 = 46;
    pub const SMS_STUDIO: u8 = 48;
    pub const EMAIL_HOTLINE: u8 = 51;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag {
    pub content_type: u8,
    /// first byte of the tagged text
    pub start: u8,
    /// length - 1
    pub length_marker: u8,
}

/// One label: text and DL Plus state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Label {
    pub text: String,
    /// send DL Plus (with no tags: one DUMMY tag, as for texts that are no item)
    pub dl_plus: bool,
    pub item_toggle: bool,
    pub item_running: bool,
    pub tags: Vec<Tag>,
}

impl Label {
    /// Plain text without DL Plus.
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Default::default() }
    }

    /// Text made of parts; tagged parts get a DL Plus tag (at most four). `item_running` false and
    /// no tags: the DL Plus "stop" for texts that are no programme item.
    pub fn from_parts(parts: &[(&str, Option<u8>)], item_toggle: bool, item_running: bool) -> Self {
        let mut text = String::new();
        let mut tags = Vec::new();
        for (part, ct) in parts {
            let start = to_ebu_latin(&text).len();
            text.push_str(part);
            let len = part.chars().count();
            if let Some(ct) = ct {
                if len > 0 && start + len <= MAX_LEN && tags.len() < 4 {
                    tags.push(Tag { content_type: *ct, start: start as u8, length_marker: (len - 1) as u8 });
                }
            }
        }
        Self { text, dl_plus: true, item_toggle, item_running, tags }
    }
}

#[derive(Default)]
pub struct DlsEncoder {
    toggle: bool,
    prev: Option<Label>,
}

impl DlsEncoder {
    fn prefix0(&self, first: bool, last: bool, command: bool, len_or_cmd: u8) -> u8 {
        (if self.toggle { 0x80 } else { 0 }) | (if first || command { 0x40 } else { 0 }) | (if last || command { 0x20 } else { 0 }) | (if command { 0x10 } else { 0 }) | len_or_cmd
    }

    pub fn remove_label(&self) -> DataGroup {
        DataGroup::with_crc(vec![self.prefix0(false, false, true, CMD_REMOVE_LABEL), 0], APPTYPE_START, APPTYPE_CONT)
    }

    /// Data groups for one insertion of the label: its segments, then DL Plus. A changed label flips the
    /// toggle bit (receivers show it as new).
    pub fn data_groups(&mut self, label: &Label) -> Vec<DataGroup> {
        if self.prev.as_ref() != Some(label) {
            self.toggle = !self.toggle;
            self.prev = Some(label.clone());
        }
        let mut text = to_ebu_latin(&label.text);
        text.truncate(MAX_LEN);
        let segs = text.len().div_ceil(SEG_CHARS).max(1);
        let mut out = Vec::with_capacity(segs + 1);
        for i in 0..segs {
            let chunk = &text[(i * SEG_CHARS).min(text.len())..((i + 1) * SEG_CHARS).min(text.len())];
            let first = i == 0;
            let last = i == segs - 1;
            let len = chunk.len().max(1);
            let mut d = Vec::with_capacity(2 + len + 2);
            d.push(self.prefix0(first, last, false, (len - 1) as u8));
            // first segment: charset 0 (complete EBU Latin); others: segment number
            d.push(if first { 0 } else { (i as u8) << 4 });
            if chunk.is_empty() {
                d.push(b' ');
            } else {
                d.extend_from_slice(chunk);
            }
            out.push(DataGroup::with_crc(d, APPTYPE_START, APPTYPE_CONT));
        }
        if label.dl_plus {
            let tags: Vec<Tag> = if label.tags.is_empty() { vec![Tag { content_type: content::DUMMY, start: 0, length_marker: 0 }] } else { label.tags.iter().take(4).copied().collect() };
            let field_len = 1 + 3 * tags.len();
            let mut d = Vec::with_capacity(2 + field_len + 2);
            d.push(self.prefix0(false, false, true, CMD_DL_PLUS));
            d.push((if self.toggle { 0x80 } else { 0 }) | (field_len - 1) as u8);
            d.push((if label.item_toggle { 0x08 } else { 0 }) | (if label.item_running { 0x04 } else { 0 }) | (tags.len() - 1) as u8);
            for t in &tags {
                d.extend_from_slice(&[t.content_type & 0x7F, t.start & 0x7F, t.length_marker & 0x7F]);
            }
            out.push(DataGroup::with_crc(d, APPTYPE_START, APPTYPE_CONT));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_and_tags() {
        let l = Label::from_parts(&[("Now: ", None), ("Artist", Some(content::ITEM_ARTIST)), (" - ", None), ("Title", Some(content::ITEM_TITLE))], true, true);
        assert_eq!(l.text, "Now: Artist - Title");
        assert_eq!(l.tags[0], Tag { content_type: 4, start: 5, length_marker: 5 });
        assert_eq!(l.tags[1], Tag { content_type: 1, start: 14, length_marker: 4 });
    }

    #[test]
    fn segments() {
        let mut e = DlsEncoder::default();
        let dgs = e.data_groups(&Label::text("x".repeat(40)));
        assert_eq!(dgs.len(), 3);
        assert_eq!(dgs[0].data[0] & 0x60, 0x40); // first
        assert_eq!(dgs[2].data[0] & 0x60, 0x20); // last
        assert_eq!(dgs[2].data[0] & 0x0F, 7); // 8 characters
        assert_eq!(dgs[1].data[1] >> 4, 1);
    }
}
