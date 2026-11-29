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

pub(super) fn u16_be(payload: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([payload[offset], payload[offset + 1]])
}

pub(super) fn u32_be(payload: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        payload[offset],
        payload[offset + 1],
        payload[offset + 2],
        payload[offset + 3],
    ])
}
