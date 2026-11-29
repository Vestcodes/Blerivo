use super::Error;
use super::bytes::byte_at;

const SERIAL_OFFSET: usize = 0;
const COUNT_OFFSET: usize = 1;
const COUNTED_BYTES_OFFSET: usize = 2;

/// The packet with this serial, wherever it arrived.
pub(super) fn packet(packets: &[Vec<u8>], serial: u8) -> Result<&[u8], Error> {
    packets
        .iter()
        .find(|packet| packet.get(SERIAL_OFFSET) == Some(&serial))
        .map(Vec::as_slice)
        .ok_or(Error::MissingPacket { serial })
}

/// Packets from `first_serial` onwards, in the order they arrived.
pub(super) fn packets_from(packets: &[Vec<u8>], first_serial: u8) -> impl Iterator<Item = &[u8]> {
    packets.iter().map(Vec::as_slice).filter(move |packet| {
        packet
            .get(SERIAL_OFFSET)
            .is_some_and(|&serial| serial >= first_serial)
    })
}

/// The bytes after a packet's serial and count, as many as byte 1 counts.
pub(super) fn counted_bytes(packet: &[u8]) -> Result<&[u8], Error> {
    let end = COUNTED_BYTES_OFFSET + usize::from(byte_at(packet, COUNT_OFFSET)?);
    packet
        .get(COUNTED_BYTES_OFFSET..end)
        .ok_or(Error::PayloadTooShort {
            length: packet.len(),
            needed: end,
        })
}

/// The first `count` whole items across the item regions, or an error when they hold fewer.
pub(super) fn first_items<'a, const ITEM_LENGTH: usize>(
    regions: impl Iterator<Item = &'a [u8]>,
    count: usize,
) -> Result<Vec<[u8; ITEM_LENGTH]>, Error> {
    let items: Vec<[u8; ITEM_LENGTH]> = regions
        .flat_map(|region| region.as_chunks::<ITEM_LENGTH>().0.iter().copied())
        .take(count)
        .collect();
    if items.len() < count {
        return Err(Error::MissingItems {
            expected: count,
            actual: items.len(),
        });
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKETS: [[u8; 3]; 3] = [[1, 0xA1, 0xA2], [3, 0xC1, 0xC2], [2, 0xB1, 0xB2]];

    fn packets() -> Vec<Vec<u8>> {
        PACKETS.iter().map(|packet| packet.to_vec()).collect()
    }

    #[test]
    fn finds_a_packet_by_its_serial() {
        assert_eq!(packet(&packets(), 2), Ok(&[2, 0xB1, 0xB2][..]));
    }
}
