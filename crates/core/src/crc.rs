//! Checksums shared by several protocols.

const CRC_16_ARC_REFLECTED_POLYNOMIAL: u16 = 0xA001;

/// CRC-16/ARC: reflected polynomial 0x8005, initial value 0, no final XOR.
pub fn crc16_arc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0u16, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte), |crc, _| {
            if crc & 1 == 1 {
                (crc >> 1) ^ CRC_16_ARC_REFLECTED_POLYNOMIAL
            } else {
                crc >> 1
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_the_crc_16_arc_check_value() {
        assert_eq!(crc16_arc(b"123456789"), 0xBB3D);
    }
}
