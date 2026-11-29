use super::Error;

pub(super) fn require_length(payload: &[u8], minimum: usize) -> Result<(), Error> {
    if payload.len() < minimum {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum,
        });
    }
    Ok(())
}

pub(super) fn require_exact_length(payload: &[u8], expected: usize) -> Result<(), Error> {
    if payload.len() != expected {
        return Err(Error::UnexpectedPayloadLength {
            length: payload.len(),
            expected,
        });
    }
    Ok(())
}

pub(super) fn u16_le(payload: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([payload[offset], payload[offset + 1]])
}

pub(super) fn u32_le(payload: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        payload[offset],
        payload[offset + 1],
        payload[offset + 2],
        payload[offset + 3],
    ])
}

/// Whether the payload reaches a trailing field that only some watches send.
pub(super) fn has_field(payload: &[u8], offset: usize, length: usize) -> bool {
    payload.len() >= offset + length
}
