use super::Error;

const SERIAL_OFFSET: usize = 0;
const FIRST_ITEM_SERIAL: u8 = 3;

/// The packet of a health day with this serial: 1 is the header, 2 the summary.
pub(super) fn packet(packets: &[Vec<u8>], serial: u8) -> Result<&[u8], Error> {
    packets
        .iter()
        .find(|packet| packet.get(SERIAL_OFFSET) == Some(&serial))
        .map(Vec::as_slice)
        .ok_or(Error::MissingPacket { serial })
}

/// Item packets, serial 3 onwards, in the order they arrived.
pub(super) fn item_packets(packets: &[Vec<u8>]) -> impl Iterator<Item = &[u8]> {
    packets.iter().map(Vec::as_slice).filter(|packet| {
        packet
            .first()
            .is_some_and(|&serial| serial >= FIRST_ITEM_SERIAL)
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
