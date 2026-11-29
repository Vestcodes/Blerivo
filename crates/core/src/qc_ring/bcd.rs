use super::Error;

const LARGEST_TWO_DIGITS: u8 = 99;
const DECIMAL_BASE: u8 = 10;
const NIBBLE_BITS: u8 = 4;
const LOW_NIBBLE: u8 = 0x0F;
const LARGEST_DIGIT: u8 = 9;

/// Two decimal digits, the tens in the high nibble.
pub(super) fn to_bcd(value: u8) -> Result<u8, Error> {
    if value > LARGEST_TWO_DIGITS {
        return Err(Error::BcdOutOfRange { value });
    }
    Ok(((value / DECIMAL_BASE) << NIBBLE_BITS) | (value % DECIMAL_BASE))
}

pub(super) fn from_bcd(byte: u8) -> Result<u8, Error> {
    let tens = byte >> NIBBLE_BITS;
    let units = byte & LOW_NIBBLE;
    if tens > LARGEST_DIGIT || units > LARGEST_DIGIT {
        return Err(Error::InvalidBcd { byte });
    }
    Ok(tens * DECIMAL_BASE + units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_99_as_0x99() {
        assert_eq!(to_bcd(99), Ok(0x99));
    }

    #[test]
    fn rejects_a_value_above_two_digits() {
        assert_eq!(to_bcd(100), Err(Error::BcdOutOfRange { value: 100 }));
    }

    #[test]
    fn decodes_0x26_as_26() {
        assert_eq!(from_bcd(0x26), Ok(26));
    }

    #[test]
    fn rejects_a_units_nibble_above_9() {
        assert_eq!(from_bcd(0x1A), Err(Error::InvalidBcd { byte: 0x1A }));
    }

    #[test]
    fn rejects_a_tens_nibble_above_9() {
        assert_eq!(from_bcd(0xA1), Err(Error::InvalidBcd { byte: 0xA1 }));
    }
}
