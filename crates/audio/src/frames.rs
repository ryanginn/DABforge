//! Finding whole frames in a compressed stream: MPEG audio (MP3/MP2) and ADTS (AAC).

/// Length of the MPEG audio frame starting at `b`, or None if `b` does not start one.
pub fn mpeg_frame_len(b: &[u8]) -> Option<usize> {
    if b.len() < 4 || b[0] != 0xFF || b[1] & 0xE0 != 0xE0 {
        return None;
    }
    let version = (b[1] >> 3) & 0x03; // 0: 2.5, 2: 2, 3: 1
    let layer = (b[1] >> 1) & 0x03; // 1: III, 2: II, 3: I
    let br_idx = (b[2] >> 4) as usize;
    let sr_idx = ((b[2] >> 2) & 0x03) as usize;
    let pad = ((b[2] >> 1) & 1) as usize;
    if version == 1 || layer == 0 || br_idx == 0 || br_idx == 15 || sr_idx == 3 {
        return None;
    }
    const BR_V1_L1: [u32; 15] = [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448];
    const BR_V1_L2: [u32; 15] = [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384];
    const BR_V1_L3: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const BR_V2_L1: [u32; 15] = [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256];
    const BR_V2_L23: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    const SR: [[u32; 3]; 4] = [[11025, 12000, 8000], [0, 0, 0], [22050, 24000, 16000], [44100, 48000, 32000]];
    let v1 = version == 3;
    let kbps = match (v1, layer) {
        (true, 3) => BR_V1_L1[br_idx],
        (true, 2) => BR_V1_L2[br_idx],
        (true, _) => BR_V1_L3[br_idx],
        (false, 3) => BR_V2_L1[br_idx],
        (false, _) => BR_V2_L23[br_idx],
    } as usize;
    let sr = SR[version as usize][sr_idx] as usize;
    let len = match layer {
        3 => (12 * kbps * 1000 / sr + pad) * 4,
        2 => 144 * kbps * 1000 / sr + pad,
        _ => (if v1 { 144 } else { 72 }) * kbps * 1000 / sr + pad,
    };
    (len >= 4).then_some(len)
}

/// Length of the ADTS frame at `b` (header included) and its header length.
pub fn adts_frame_len(b: &[u8]) -> Option<(usize, usize)> {
    if b.len() < 7 || b[0] != 0xFF || b[1] & 0xF6 != 0xF0 {
        return None;
    }
    let len = (((b[3] & 0x03) as usize) << 11) | ((b[4] as usize) << 3) | ((b[5] >> 5) as usize);
    let header = if b[1] & 0x01 == 0 { 9 } else { 7 };
    (len > header).then_some((len, header))
}

/// AudioSpecificConfig (2 bytes) of an ADTS header.
pub fn adts_asc(b: &[u8]) -> [u8; 2] {
    let profile = ((b[2] >> 6) & 0x03) + 1; // object type
    let sr_idx = (b[2] >> 2) & 0x0F;
    let ch = ((b[2] & 0x01) << 2) | (b[3] >> 6);
    [(profile << 3) | (sr_idx >> 1), ((sr_idx & 1) << 7) | (ch << 3)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mp3_and_adts() {
        // MPEG-1 Layer III, 128 kbps, 44.1 kHz, no padding: 417 bytes
        assert_eq!(mpeg_frame_len(&[0xFF, 0xFB, 0x90, 0x00]), Some(417));
        // 48 kHz 320 kbps: 960
        assert_eq!(mpeg_frame_len(&[0xFF, 0xFB, 0xE4, 0x00]), Some(960));
        // ADTS AAC-LC 44.1 kHz stereo, frame 0x174 bytes, no CRC
        let h = [0xFF, 0xF1, 0x50, 0x80, 0x2E, 0x9F, 0xFC];
        assert_eq!(adts_frame_len(&h), Some((0x174, 7)));
        assert_eq!(adts_asc(&h), [0x12, 0x10]);
    }
}
