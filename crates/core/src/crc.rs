//! Checksums shared by several protocols.

const CRC_16_REFLECTED_POLYNOMIAL: u16 = 0xA001;
const ARC_INITIAL: u16 = 0x0000;
const MODBUS_INITIAL: u16 = 0xFFFF;
const CRC_16_CCITT_POLYNOMIAL: u16 = 0x1021;
const CRC_16_CCITT_FALSE_INITIAL: u16 = 0xFFFF;
const CRC_16_TOP_BIT: u16 = 0x8000;
const BITS_PER_BYTE: u32 = 8;

/// CRC-16/ARC: reflected polynomial 0x8005, initial value 0, no final XOR.
pub fn crc16_arc(bytes: &[u8]) -> u16 {
    reflected_crc16(ARC_INITIAL, bytes)
}

/// CRC-16/MODBUS: CRC-16/ARC started from FFFF.
pub fn crc16_modbus(bytes: &[u8]) -> u16 {
    reflected_crc16(MODBUS_INITIAL, bytes)
}

fn reflected_crc16(initial: u16, bytes: &[u8]) -> u16 {
    bytes.iter().fold(initial, |crc, &byte| {
        (0..BITS_PER_BYTE).fold(crc ^ u16::from(byte), |crc, _| {
            if crc & 1 == 1 {
                (crc >> 1) ^ CRC_16_REFLECTED_POLYNOMIAL
            } else {
                crc >> 1
            }
        })
    })
}

/// CRC-16/CCITT-FALSE: polynomial 0x1021, initial value FFFF, no reflection, no final XOR.
pub fn crc16_ccitt_false(bytes: &[u8]) -> u16 {
    bytes.iter().fold(CRC_16_CCITT_FALSE_INITIAL, |crc, &byte| {
        (0..BITS_PER_BYTE).fold(crc ^ (u16::from(byte) << BITS_PER_BYTE), |crc, _| {
            if crc & CRC_16_TOP_BIT == CRC_16_TOP_BIT {
                (crc << 1) ^ CRC_16_CCITT_POLYNOMIAL
            } else {
                crc << 1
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

    #[test]
    fn computes_the_crc_16_modbus_check_value() {
        assert_eq!(crc16_modbus(b"123456789"), 0x4B37);
    }

    #[test]
    fn computes_the_crc_16_ccitt_false_check_value() {
        assert_eq!(crc16_ccitt_false(b"123456789"), 0x29B1);
    }
}
