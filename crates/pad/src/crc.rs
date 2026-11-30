/// CRC-16-CCITT (x^16 + x^12 + x^5 + 1), initial value 0xFFFF, result inverted: the CRC of data groups
/// (EN 300 401 clause 5.3.3.4).
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    !crc
}

/// `data` followed by its CRC, big endian.
pub fn with_crc(mut data: Vec<u8>) -> Vec<u8> {
    let c = crc16(&data);
    data.extend_from_slice(&c.to_be_bytes());
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_value() {
        // CRC-16/GENIBUS ("123456789") = 0xD64E: init 0xFFFF, poly 0x1021, inverted
        assert_eq!(crc16(b"123456789"), 0xD64E);
    }
}
