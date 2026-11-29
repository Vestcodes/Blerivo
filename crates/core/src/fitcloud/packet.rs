use super::Error;

const PHONE_VERSION: u8 = 0x00;
const PACKET_HEADER_LENGTH: usize = 2;

/// One key of a command and its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub command: u8,
    pub key: u8,
    pub value: Vec<u8>,
}

impl Packet {
    /// The value, once the packet is known to be `command`/`key`.
    pub(super) fn value_of(&self, command: u8, key: u8) -> Result<&[u8], Error> {
        if !self.is(command, key) {
            return Err(Error::UnexpectedPacket {
                command: self.command,
                key: self.key,
            });
        }
        Ok(&self.value)
    }

    pub(super) fn is(&self, command: u8, key: u8) -> bool {
        (self.command, self.key) == (command, key)
    }
}

/// A decoder's reading of a packet that may answer another request: `None` when the packet is not the decoder's.
pub(super) fn answer<T>(decoded: Result<T, Error>) -> Result<Option<T>, Error> {
    match decoded {
        Err(Error::UnexpectedPacket { .. }) => Ok(None),
        decoded => decoded.map(Some),
    }
}

/// `[command][version 00][key][value length u16 BE][value]`; the phone sends one key per packet.
pub fn encode_packet(command: u8, key: u8, value: &[u8]) -> Result<Vec<u8>, Error> {
    let length = u16::try_from(value.len()).map_err(|_| Error::PayloadTooLong {
        length: value.len(),
    })?;
    let mut packet = vec![command, PHONE_VERSION, key];
    packet.extend_from_slice(&length.to_be_bytes());
    packet.extend_from_slice(value);
    Ok(packet)
}

/// A watch packet may carry several keys after `[command][version]`; each becomes its own packet.
pub fn decode_packets(payload: &[u8]) -> Result<Vec<Packet>, Error> {
    let [command, _version, keys @ ..] = payload else {
        return Err(Error::PacketTooShort {
            length: payload.len(),
        });
    };
    let mut keys = keys;
    let mut packets = Vec::new();
    while !keys.is_empty() {
        let (packet, rest) = split_key(*command, keys)?;
        packets.push(packet);
        keys = rest;
    }
    Ok(packets)
}

fn split_key(command: u8, bytes: &[u8]) -> Result<(Packet, &[u8]), Error> {
    let [key, high, low, rest @ ..] = bytes else {
        return Err(Error::PacketTooShort {
            length: PACKET_HEADER_LENGTH + bytes.len(),
        });
    };
    let declared = usize::from(u16::from_be_bytes([*high, *low]));
    if declared > rest.len() {
        return Err(Error::ValueOverrun {
            key: *key,
            declared,
            available: rest.len(),
        });
    }
    let (value, rest) = rest.split_at(declared);
    let packet = Packet {
        command,
        key: *key,
        value: value.to_vec(),
    };
    Ok((packet, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_the_documented_battery_query() {
        assert_eq!(
            encode_packet(0x02, 0x1B, &[]),
            Ok(vec![0x02, 0x00, 0x1B, 0x00, 0x00])
        );
    }

    #[test]
    fn encodes_the_value_after_its_big_endian_length() {
        assert_eq!(
            encode_packet(0x02, 0x50, &[0x00, 0x00, 0x00, 0x07]),
            Ok(vec![0x02, 0x00, 0x50, 0x00, 0x04, 0x00, 0x00, 0x00, 0x07])
        );
    }

    #[test]
    fn rejects_a_value_beyond_a_u16_length() {
        assert_eq!(
            encode_packet(0x02, 0x50, &vec![0; 65_536]),
            Err(Error::PayloadTooLong { length: 65_536 })
        );
    }

    #[test]
    fn rejects_a_packet_with_another_command_or_key() {
        let packet = Packet {
            command: 0x02,
            key: 0x1C,
            value: vec![],
        };

        assert_eq!(
            packet.value_of(0x02, 0x21),
            Err(Error::UnexpectedPacket {
                command: 0x02,
                key: 0x1C
            })
        );
    }

    #[test]
    fn reads_a_packet_for_another_request_as_no_answer() {
        let decoded: Result<(), Error> = Err(Error::UnexpectedPacket {
            command: 0x02,
            key: 0x1C,
        });

        assert_eq!(answer(decoded), Ok(None));
    }

    #[test]
    fn keeps_a_decoding_error_of_the_expected_packet() {
        let decoded: Result<(), Error> = Err(Error::Rejected { status: 1 });

        assert_eq!(answer(decoded), Err(Error::Rejected { status: 1 }));
    }

    #[test]
    fn splits_every_key_of_a_watch_packet() {
        let payload = [0x02, 0x10, 0x1C, 0x00, 0x01, 0x55, 0x1D, 0x00, 0x00];

        assert_eq!(
            decode_packets(&payload),
            Ok(vec![
                Packet {
                    command: 0x02,
                    key: 0x1C,
                    value: vec![0x55]
                },
                Packet {
                    command: 0x02,
                    key: 0x1D,
                    value: vec![]
                },
            ])
        );
    }

    #[test]
    fn rejects_a_packet_without_command_and_version() {
        assert_eq!(
            decode_packets(&[0x02]),
            Err(Error::PacketTooShort { length: 1 })
        );
    }

    #[test]
    fn rejects_a_key_cut_before_its_length() {
        assert_eq!(
            decode_packets(&[0x02, 0x00, 0x1C, 0x00]),
            Err(Error::PacketTooShort { length: 4 })
        );
    }

    #[test]
    fn rejects_a_value_longer_than_the_bytes_left() {
        assert_eq!(
            decode_packets(&[0x02, 0x00, 0x1C, 0x00, 0x03, 0x55]),
            Err(Error::ValueOverrun {
                key: 0x1C,
                declared: 3,
                available: 1
            })
        );
    }
}
