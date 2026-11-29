use super::Error;

const CONTROL_MARKER: [u8; 2] = [0x00, 0x00];
const TYPE_OFFSET: usize = 2;
const PACKET_NUMBER_LENGTH: usize = 2;
pub(crate) const COMMAND_PACKET: u8 = 0x00;
pub(crate) const ACK_PACKET: u8 = 0x01;

/// One numbered slice of a transfer's payload, numbered from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPacket {
    pub number: u16,
    pub chunk: Vec<u8>,
}

impl DataPacket {
    pub fn encode(&self) -> Vec<u8> {
        [&self.number.to_le_bytes()[..], &self.chunk].concat()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferPacket<'a> {
    /// `00 00`, then the type byte; `value` is the whole packet for the protocol to read.
    Control {
        packet_type: u8,
        value: &'a [u8],
    },
    Data(DataPacket),
}

/// A value starting `00 00` is a control packet; anything else is a data packet, whose number is never 0.
pub fn decode_transfer_packet(value: &[u8]) -> Result<TransferPacket<'_>, Error> {
    let too_short = Error::PacketTooShort {
        length: value.len(),
    };
    let (head, chunk) = value
        .split_at_checked(PACKET_NUMBER_LENGTH)
        .ok_or(too_short.clone())?;
    if head != CONTROL_MARKER {
        return Ok(TransferPacket::Data(DataPacket {
            number: u16::from_le_bytes([head[0], head[1]]),
            chunk: chunk.to_vec(),
        }));
    }
    let &packet_type = value.get(TYPE_OFFSET).ok_or(too_short)?;
    Ok(TransferPacket::Control { packet_type, value })
}

pub(crate) fn control_header(packet_type: u8) -> Vec<u8> {
    [&CONTROL_MARKER[..], &[packet_type]].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn encodes_the_packet_number_low_byte_first() {
        let packet = DataPacket {
            number: 0x0102,
            chunk: hex("aa"),
        };

        assert_eq!(packet.encode(), hex("0201aa"));
    }

    #[test]
    fn decodes_a_data_packet() {
        assert_eq!(
            decode_transfer_packet(&hex("020035363738")),
            Ok(TransferPacket::Data(DataPacket {
                number: 2,
                chunk: hex("35363738"),
            }))
        );
    }

    #[test]
    fn hands_a_control_packet_back_with_its_type() {
        let value = hex("0000013412");

        assert_eq!(
            decode_transfer_packet(&value),
            Ok(TransferPacket::Control {
                packet_type: 0x01,
                value: &value,
            })
        );
    }

    #[test]
    fn rejects_a_value_shorter_than_a_packet_number() {
        assert_eq!(
            decode_transfer_packet(&[0x00]),
            Err(Error::PacketTooShort { length: 1 })
        );
    }

    #[test]
    fn rejects_a_control_marker_without_a_type() {
        assert_eq!(
            decode_transfer_packet(&[0x00, 0x00]),
            Err(Error::PacketTooShort { length: 2 })
        );
    }
}
