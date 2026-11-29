use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use super::{DataPacket, Error};

const FIRST_PACKET_NUMBER: u16 = 1;

/// What to write after a watch ack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextWrites {
    /// These data packets, one write each, in order.
    Packets(Vec<Vec<u8>>),
    /// The watch has every packet.
    Done,
}

/// A payload cut into data packets numbered from 1, each encoded for its own write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberedPackets {
    total: u16,
    packets: Vec<Vec<u8>>,
}

impl NumberedPackets {
    /// `chunk_length` must not be 0; the last chunk is the shorter one.
    pub fn new(payload: &[u8], chunk_length: usize) -> Result<Self, Error> {
        let count = payload.len().div_ceil(chunk_length);
        let total = u16::try_from(count).map_err(|_| Error::TooManyPackets { count })?;
        let packets = payload
            .chunks(chunk_length)
            .zip(packet_numbers(total))
            .map(|(chunk, number)| {
                DataPacket {
                    number,
                    chunk: chunk.to_vec(),
                }
                .encode()
            })
            .collect();
        Ok(NumberedPackets { total, packets })
    }

    pub fn total(&self) -> u16 {
        self.total
    }

    pub fn all(&self) -> Vec<Vec<u8>> {
        self.packets.clone()
    }

    pub fn listed(&self, numbers: &[u16]) -> Result<Vec<Vec<u8>>, Error> {
        numbers
            .iter()
            .map(|&number| {
                packet_index(number, self.total).map(|index| self.packets[index].clone())
            })
            .collect()
    }
}

/// The data packets of one transfer, kept until every number from 1 to the announced total has arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reassembly {
    total: u16,
    chunks: BTreeMap<u16, Vec<u8>>,
}

impl Reassembly {
    pub fn new(total: u16) -> Self {
        Reassembly {
            total,
            chunks: BTreeMap::new(),
        }
    }

    /// The joined chunks once the last missing packet arrives; a repeated number replaces the earlier chunk.
    pub fn push(&mut self, packet: DataPacket) -> Result<Option<Vec<u8>>, Error> {
        packet_index(packet.number, self.total)?;
        self.chunks.insert(packet.number, packet.chunk);
        let complete = self.chunks.len() == usize::from(self.total);
        Ok(complete.then(|| self.chunks.values().flatten().copied().collect()))
    }

    pub fn missing(&self) -> Vec<u16> {
        packet_numbers(self.total)
            .filter(|number| !self.chunks.contains_key(number))
            .collect()
    }
}

pub(crate) fn packet_numbers(total: u16) -> RangeInclusive<u16> {
    FIRST_PACKET_NUMBER..=total
}

fn packet_index(number: u16, total: u16) -> Result<usize, Error> {
    packet_numbers(total)
        .contains(&number)
        .then(|| usize::from(number - FIRST_PACKET_NUMBER))
        .ok_or(Error::PacketNumberOutOfRange { number, total })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECK_PAYLOAD: &[u8] = b"123456789";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn four_byte_packets() -> NumberedPackets {
        NumberedPackets::new(CHECK_PAYLOAD, 4).unwrap()
    }

    fn data(number: u16, chunk: &str) -> DataPacket {
        DataPacket {
            number,
            chunk: hex(chunk),
        }
    }

    #[test]
    fn counts_the_shorter_last_chunk() {
        assert_eq!(four_byte_packets().total(), 3);
    }

    #[test]
    fn numbers_every_chunk_from_1() {
        assert_eq!(
            four_byte_packets().all(),
            vec![hex("010031323334"), hex("020035363738"), hex("030039")]
        );
    }

    #[test]
    fn picks_the_listed_packets() {
        assert_eq!(four_byte_packets().listed(&[3]), Ok(vec![hex("030039")]));
    }

    #[test]
    fn rejects_a_listed_packet_never_cut() {
        assert_eq!(
            four_byte_packets().listed(&[4]),
            Err(Error::PacketNumberOutOfRange {
                number: 4,
                total: 3
            })
        );
    }

    #[test]
    fn rejects_a_payload_needing_more_than_65535_packets() {
        assert_eq!(
            NumberedPackets::new(&[0; 65_536], 1),
            Err(Error::TooManyPackets { count: 65_536 })
        );
    }

    #[test]
    fn waits_until_every_packet_has_arrived() {
        let mut reassembly = Reassembly::new(3);

        assert_eq!(reassembly.push(data(3, "39")), Ok(None));
    }

    #[test]
    fn joins_packets_in_number_order_whatever_order_they_arrive_in() {
        let mut reassembly = Reassembly::new(3);
        reassembly.push(data(3, "39")).unwrap();
        reassembly.push(data(1, "31323334")).unwrap();

        assert_eq!(
            reassembly.push(data(2, "35363738")),
            Ok(Some(CHECK_PAYLOAD.to_vec()))
        );
    }

    #[test]
    fn lists_the_numbers_still_missing() {
        let mut reassembly = Reassembly::new(3);
        reassembly.push(data(2, "35363738")).unwrap();

        assert_eq!(reassembly.missing(), vec![1, 3]);
    }

    #[test]
    fn rejects_a_packet_number_0() {
        let mut reassembly = Reassembly::new(3);

        assert_eq!(
            reassembly.push(data(0, "00")),
            Err(Error::PacketNumberOutOfRange {
                number: 0,
                total: 3
            })
        );
    }

    #[test]
    fn rejects_a_packet_beyond_the_announced_total() {
        let mut reassembly = Reassembly::new(3);

        assert_eq!(
            reassembly.push(data(4, "00")),
            Err(Error::PacketNumberOutOfRange {
                number: 4,
                total: 3
            })
        );
    }
}
