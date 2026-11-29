use super::Error;

const LARGEST_TWO_DIGITS: u8 = 99;
const DECIMAL_BASE: u8 = 10;
const NIBBLE_BITS: u8 = 4;

/// Two decimal digits, the tens in the high nibble.
pub(super) fn to_bcd(value: u8) -> Result<u8, Error> {
    if value > LARGEST_TWO_DIGITS {
        return Err(Error::BcdOutOfRange { value });
    }
    Ok(((value / DECIMAL_BASE) << NIBBLE_BITS) | (value % DECIMAL_BASE))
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
}
