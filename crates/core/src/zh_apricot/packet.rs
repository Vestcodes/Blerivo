use std::collections::BTreeMap;

use super::Error;

pub const DEFAULT_PACKET_SIZE: usize = 244;
pub const READY_FRAME: [u8; 6] = [0x00, 0x00, 0x01, 0x01, 0x00, 0x00];
pub const RECEIVED_FRAME: [u8; 6] = [0x00, 0x00, 0x01, 0x00, 0x00, 0x00];

const INDEX_LENGTH: usize = 2;
const CONTROL_FRAME_LENGTH: usize = 6;
const HEADER_PREFIX: [u8; 4] = [0x00, 0x00, 0x00, 0x00];
const CONTROL_PREFIX: [u8; 3] = [0x00, 0x00, 0x01];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlFrame {
    Received,
    Ready,
    Busy,
    Done,
    Resend { index: u16 },
}

/// The writes for one command on 6F02: a count header, then 1-based indexed slices of the SEWear.
pub fn command_writes(sewear: &[u8], packet_size: usize) -> Result<Vec<Vec<u8>>, Error> {
    let chunk_size = packet_size
        .checked_sub(INDEX_LENGTH)
        .filter(|size| *size > 0)
        .ok_or(Error::InvalidPacketSize { size: packet_size })?;
    let chunks: Vec<&[u8]> = sewear.chunks(chunk_size).collect();
    let packet_count = u8::try_from(chunks.len()).map_err(|_| Error::TooManyPackets {
        count: chunks.len(),
    })?;
    let header = vec![0x00, 0x00, 0x00, 0x00, packet_count, 0x00];
    let packets = (1u16..).zip(chunks).map(|(index, chunk)| {
        let mut packet = index.to_le_bytes().to_vec();
        packet.extend_from_slice(chunk);
        packet
    });
    Ok(std::iter::once(header).chain(packets).collect())
}

/// Control frames are `00 00 01 0x 00 00`; a resend request carries the packet index.
pub fn decode_control_frame(bytes: &[u8]) -> Result<ControlFrame, Error> {
    let [0x00, 0x00, 0x01, kind, low, high] = bytes else {
        return Err(Error::UnknownControlFrame);
    };
    match kind {
        0x00 => Ok(ControlFrame::Received),
        0x01 => Ok(ControlFrame::Ready),
        0x02 => Ok(ControlFrame::Busy),
        0x03 => Ok(ControlFrame::Done),
        0x05 => Ok(ControlFrame::Resend {
            index: u16::from_le_bytes([*low, *high]),
        }),
        _ => Err(Error::UnknownControlFrame),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferEvent {
    /// Answer with [`READY_FRAME`] on the same characteristic.
    HeaderReceived {
        packet_count: u16,
    },
    PacketStored,
    /// Every packet arrived: the joined SEWear. Answer with [`RECEIVED_FRAME`].
    Complete(Vec<u8>),
}

/// Joins a watch-to-phone transfer on 6F01 or 6F03 by packet index.
#[derive(Debug, Default)]
pub struct TransferReceiver {
    packet_count: Option<u16>,
    packets: BTreeMap<u16, Vec<u8>>,
}

impl TransferReceiver {
    pub fn push(&mut self, bytes: &[u8]) -> Result<TransferEvent, Error> {
        if bytes.len() < INDEX_LENGTH {
            return Err(Error::PacketTooShort {
                length: bytes.len(),
            });
        }
        if bytes.starts_with(&CONTROL_PREFIX) {
            return Err(Error::UnexpectedControlFrame);
        }
        if bytes.starts_with(&HEADER_PREFIX) && bytes.len() == CONTROL_FRAME_LENGTH {
            return Ok(self.start(u16::from_le_bytes([bytes[4], bytes[5]])));
        }
        self.store(bytes)
    }

    fn start(&mut self, packet_count: u16) -> TransferEvent {
        self.packet_count = Some(packet_count);
        self.packets.clear();
        TransferEvent::HeaderReceived { packet_count }
    }

    fn store(&mut self, bytes: &[u8]) -> Result<TransferEvent, Error> {
        let packet_count = self.packet_count.ok_or(Error::PacketWithoutHeader)?;
        let index = u16::from_le_bytes([bytes[0], bytes[1]]);
        if index == 0 || index > packet_count {
            return Err(Error::PacketIndexOutOfRange {
                index,
                packet_count,
            });
        }
        self.packets.insert(index, bytes[INDEX_LENGTH..].to_vec());
        if self.packets.len() < usize::from(packet_count) {
            return Ok(TransferEvent::PacketStored);
        }
        self.packet_count = None;
        let joined = std::mem::take(&mut self.packets)
            .into_values()
            .flatten()
            .collect();
        Ok(TransferEvent::Complete(joined))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_a_short_command_as_a_header_and_one_packet() {
        assert_eq!(
            command_writes(&[0x08, 0x21], DEFAULT_PACKET_SIZE),
            Ok(vec![vec![0, 0, 0, 0, 1, 0], vec![1, 0, 0x08, 0x21]])
        );
    }

    #[test]
    fn slices_a_long_command_into_indexed_packets() {
        assert_eq!(
            command_writes(&[0xA1, 0xA2, 0xA3, 0xA4, 0xA5], 4),
            Ok(vec![
                vec![0, 0, 0, 0, 3, 0],
                vec![1, 0, 0xA1, 0xA2],
                vec![2, 0, 0xA3, 0xA4],
                vec![3, 0, 0xA5],
            ])
        );
    }

    #[test]
    fn rejects_a_command_needing_more_than_255_packets() {
        assert_eq!(
            command_writes(&[0; 256], 3),
            Err(Error::TooManyPackets { count: 256 })
        );
    }

    #[test]
    fn rejects_a_packet_size_with_no_room_for_data() {
        assert_eq!(
            command_writes(&[0x08], 2),
            Err(Error::InvalidPacketSize { size: 2 })
        );
    }

    #[test]
    fn decodes_every_control_frame() {
        let frames: Vec<_> = [
            [0, 0, 1, 0, 0, 0],
            [0, 0, 1, 1, 0, 0],
            [0, 0, 1, 2, 0, 0],
            [0, 0, 1, 3, 0, 0],
            [0, 0, 1, 5, 2, 1],
        ]
        .iter()
        .map(|frame| decode_control_frame(frame))
        .collect();

        assert_eq!(
            frames,
            vec![
                Ok(ControlFrame::Received),
                Ok(ControlFrame::Ready),
                Ok(ControlFrame::Busy),
                Ok(ControlFrame::Done),
                Ok(ControlFrame::Resend { index: 0x0102 }),
            ]
        );
    }

    #[test]
    fn rejects_an_unknown_control_frame() {
        assert_eq!(
            decode_control_frame(&[0, 0, 1, 4, 0, 0]),
            Err(Error::UnknownControlFrame)
        );
    }

    #[test]
    fn joins_reply_packets_in_index_order_whatever_order_they_arrive_in() {
        let mut receiver = TransferReceiver::default();
        let events = [
            receiver.push(&[0, 0, 0, 0, 2, 0]),
            receiver.push(&[2, 0, 0xCC]),
            receiver.push(&[1, 0, 0xAA, 0xBB]),
        ];

        assert_eq!(
            events,
            [
                Ok(TransferEvent::HeaderReceived { packet_count: 2 }),
                Ok(TransferEvent::PacketStored),
                Ok(TransferEvent::Complete(vec![0xAA, 0xBB, 0xCC])),
            ]
        );
    }

    #[test]
    fn rejects_a_packet_before_any_header() {
        let mut receiver = TransferReceiver::default();

        assert_eq!(
            receiver.push(&[1, 0, 0xAA]),
            Err(Error::PacketWithoutHeader)
        );
    }

    #[test]
    fn rejects_a_packet_index_beyond_the_announced_count() {
        let mut receiver = TransferReceiver::default();
        let _ = receiver.push(&[0, 0, 0, 0, 1, 0]);

        assert_eq!(
            receiver.push(&[2, 0, 0xAA]),
            Err(Error::PacketIndexOutOfRange {
                index: 2,
                packet_count: 1
            })
        );
    }

    #[test]
    fn rejects_a_control_frame_on_the_data_characteristic() {
        let mut receiver = TransferReceiver::default();

        assert_eq!(
            receiver.push(&READY_FRAME),
            Err(Error::UnexpectedControlFrame)
        );
    }
}
