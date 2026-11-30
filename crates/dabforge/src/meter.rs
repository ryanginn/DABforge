//! Whether a station that arrives encoded has sound, when nobody tells: its audio is decoded here
//! just to hear it. Stations cut out of a partner's mux and stations sent as plain EDI come
//! without the levels an encoder of ours would report.

use magicdab_codecs::aac::AacDecoder;
use magicdab_dab::dabplus::SuperframeDecoder;

/// Frames (24 ms each) without one decoded access unit after which the audio counts as one that
/// cannot be judged here: about six seconds.
const UNKNOWN_AFTER: u32 = 250;

pub struct Meter {
    superframes: SuperframeDecoder,
    aac: Option<([u8; 2], AacDecoder)>,
    pcm: Vec<f32>,
    undecoded: u32,
}

impl Meter {
    pub fn new(bitrate: u32) -> Self {
        Self { superframes: SuperframeDecoder::new(bitrate as u16), aac: None, pcm: Vec::new(), undecoded: 0 }
    }

    /// One frame of the sub-channel. The peaks (left, right, 0..32767) of the audio it completed,
    /// when it completed some.
    pub fn push(&mut self, frame: &[u8]) -> Option<(i16, i16)> {
        let mut peaks: Option<(f32, f32)> = None;
        let (aac, pcm) = (&mut self.aac, &mut self.pcm);
        self.superframes.push(frame, |format, au| {
            if !au.crc_ok {
                return;
            }
            let asc = format.audio_specific_config();
            if aac.as_ref().is_none_or(|(a, _)| *a != asc) {
                *aac = AacDecoder::new(&asc).ok().map(|d| (asc, d));
            }
            let Some((_, decoder)) = aac else { return };
            pcm.clear();
            let Ok(info) = decoder.decode(au.data, pcm) else { return };
            let channels = (info.channels as usize).max(1);
            let (mut l, mut r) = peaks.unwrap_or((0.0, 0.0));
            for f in pcm.chunks_exact(channels) {
                l = l.max(f[0].abs());
                r = r.max(f[channels.min(2) - 1].abs());
            }
            peaks = Some((l, r));
        });
        match peaks {
            Some((l, r)) => {
                self.undecoded = 0;
                let int = |v: f32| (v.min(1.0) * 32767.0) as i16;
                Some((int(l), int(r)))
            }
            None => {
                self.undecoded = self.undecoded.saturating_add(1);
                None
            }
        }
    }

    /// Nothing of it decodes (another kind of audio, or data): its sound cannot be judged.
    pub fn unknown(&self) -> bool {
        self.undecoded > UNKNOWN_AFTER
    }
}

/// Notes in a queue what is known of the sound of a frame: `levels` as told by its encoder, else
/// as heard by `meter`. Sound that cannot be judged counts as there.
pub fn note(q: &mut dabforge_mux::input::Queue, levels: Option<(i16, i16)>, heard: Option<(i16, i16)>, unknown: bool) {
    match levels.or(heard) {
        Some((l, r)) => {
            q.level = (l, r);
            // above -50 dBFS
            if l.max(r) > 100 {
                q.last_sound = Some(std::time::Instant::now());
            }
        }
        None if unknown => q.last_sound = Some(std::time::Instant::now()),
        None => {}
    }
}
