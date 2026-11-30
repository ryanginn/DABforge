//! Capacity units (CU) of sub-channels, ETSI EN 300 401 clause 6.2.1 (EEP) and the UEP table.

use crate::{Profile, Protection};

/// Capacity of one Common Interleaved Frame in mode I.
pub const CU_PER_CIF: u32 = 864;

const UEP_BITRATE: [u16; 64] = [
    32, 32, 32, 32, 32, //
    48, 48, 48, 48, 48, //
    56, 56, 56, 56, //
    64, 64, 64, 64, 64, //
    80, 80, 80, 80, 80, //
    96, 96, 96, 96, 96, //
    112, 112, 112, 112, //
    128, 128, 128, 128, 128, //
    160, 160, 160, 160, 160, //
    192, 192, 192, 192, 192, //
    224, 224, 224, 224, 224, //
    256, 256, 256, 256, 256, //
    320, 320, 320, //
    384, 384, 384,
];

const UEP_LEVEL: [u8; 64] = [
    5, 4, 3, 2, 1, //
    5, 4, 3, 2, 1, //
    5, 4, 3, 2, //
    5, 4, 3, 2, 1, //
    5, 4, 3, 2, 1, //
    5, 4, 3, 2, 1, //
    5, 4, 3, 2, //
    5, 4, 3, 2, 1, //
    5, 4, 3, 2, 1, //
    5, 4, 3, 2, 1, //
    5, 4, 3, 2, 1, //
    5, 4, 3, 2, 1, //
    5, 4, 2, //
    5, 3, 1,
];

const UEP_SIZE: [u16; 64] = [
    16, 21, 24, 29, 35, 24, 29, 35, //
    42, 52, 29, 35, 42, 52, 32, 42, //
    48, 58, 70, 40, 52, 58, 70, 84, //
    48, 58, 70, 84, 104, 58, 70, 84, //
    104, 64, 84, 96, 116, 140, 80, 104, //
    116, 140, 168, 96, 116, 140, 168, 208, //
    116, 140, 168, 208, 232, 128, 168, 192, //
    232, 280, 160, 208, 280, 192, 280, 416,
];

/// Index of a bitrate/level pair in the UEP table (FIG 0/1 short form).
pub fn uep_index(bitrate: u32, level: u8) -> Option<u8> {
    (0..64).find(|&i| u32::from(UEP_BITRATE[i]) == bitrate && UEP_LEVEL[i] == level).map(|i| i as u8)
}

/// Size of a sub-channel in CU, or why the bitrate/protection pair is not allowed.
pub fn size_cu(bitrate: u32, p: Protection) -> Result<u32, String> {
    let idx = usize::from(p.level.clamp(1, 4) - 1);
    match p.profile {
        Profile::EepA => {
            if bitrate == 0 || bitrate % 8 != 0 {
                return Err(format!("EEP-A needs a multiple of 8 kbps, not {bitrate}"));
            }
            Ok(bitrate / 8 * [12, 8, 6, 4][idx])
        }
        Profile::EepB => {
            if bitrate == 0 || bitrate % 32 != 0 {
                return Err(format!("EEP-B needs a multiple of 32 kbps, not {bitrate}"));
            }
            Ok(bitrate / 32 * [27, 21, 18, 15][idx])
        }
        Profile::Uep => {
            (0..64).find(|&i| u32::from(UEP_BITRATE[i]) == bitrate && UEP_LEVEL[i] == p.level).map(|i| u32::from(UEP_SIZE[i])).ok_or_else(|| format!("UEP has no {bitrate} kbps at level {}", p.level))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cu(bitrate: u32, p: &str) -> u32 {
        size_cu(bitrate, p.parse().unwrap()).unwrap()
    }

    #[test]
    fn eep() {
        assert_eq!(cu(160, "1-A"), 240);
        assert_eq!(cu(192, "2-A"), 192);
        assert_eq!(cu(136, "3-A"), 102);
        assert_eq!(cu(104, "3-A"), 78);
        assert_eq!(cu(104, "4-A"), 52);
        assert_eq!(cu(64, "3-A"), 48);
        assert_eq!(cu(128, "1-B"), 108);
        assert!(size_cu(100, "3-A".parse().unwrap()).is_err());
        assert!(size_cu(48, "1-B".parse().unwrap()).is_err());
    }

    #[test]
    fn uep() {
        assert_eq!(cu(32, "UEP-5"), 16);
        assert_eq!(cu(128, "UEP-3"), 96);
        assert_eq!(cu(192, "UEP-3"), 140);
        assert_eq!(cu(384, "UEP-1"), 416);
        assert!(size_cu(384, "UEP-2".parse().unwrap()).is_err());
    }
}
