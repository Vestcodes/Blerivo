use super::{CommandFrame, Error, LargeDataAssembler, LargeDataFrame, decode_command_frame};
use crate::session::{Characteristic, Request, Uuid};

const COMMAND_WRITE: Uuid = Uuid(0x6E40_0002_B5A3_F393_E0A9_E50E_24DC_CA9E);
const COMMAND_NOTIFY: Uuid = Uuid(0x6E40_0003_B5A3_F393_E0A9_E50E_24DC_CA9E);
const LARGE_DATA_WRITE: Uuid = Uuid(0xDE5B_F72A_D711_4E47_AF26_65E3_012A_5DC7);
const LARGE_DATA_NOTIFY: Uuid = Uuid(0xDE5B_F729_D711_4E47_AF26_65E3_012A_5DC7);
/// The vendor SDK fixes the large-data write size at start-up, so the 2f package length never changes it.
const LARGE_DATA_CHUNK_LENGTH: usize = 20;
const SERVICE_DISCOVERED_DELAY_MS: u32 = 1_000;

/// What the session writes: a 16-byte command frame or a bc large-data frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outgoing {
    Command(Vec<u8>),
    LargeData(Vec<u8>),
}

/// A whole reply from either notify characteristic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Reply {
    Command(CommandFrame),
    LargeData(LargeDataFrame),
}

impl Reply {
    /// A reply answers a request sent on its own channel with the same command byte.
    pub(super) fn answers(&self, request: &Outgoing) -> bool {
        match (self, request) {
            (Reply::Command(reply), Outgoing::Command(request)) => reply.answers(request),
            (Reply::LargeData(reply), Outgoing::LargeData(request)) => reply.answers(request),
            _ => false,
        }
    }
}

/// The command and large-data channels; commands are written with response, large data without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Link {
    command_write: Characteristic,
    command_notify: Characteristic,
    large_data_write: Characteristic,
    large_data_notify: Characteristic,
}

impl Link {
    pub(super) fn for_ring(characteristics: &[Characteristic]) -> Result<Self, Error> {
        Ok(Link {
            command_write: require(characteristics, COMMAND_WRITE)?,
            command_notify: require(characteristics, COMMAND_NOTIFY)?,
            large_data_write: require(characteristics, LARGE_DATA_WRITE)?,
            large_data_notify: require(characteristics, LARGE_DATA_NOTIFY)?,
        })
    }

    /// Replies first; the vendor enables large data once its service-discovered broadcast fires a second later.
    pub(super) fn subscriptions(&self) -> Vec<Request> {
        vec![
            Request::Subscribe(self.command_notify),
            Request::Pause {
                milliseconds: SERVICE_DISCOVERED_DELAY_MS,
            },
            Request::Subscribe(self.large_data_notify),
        ]
    }

    pub(super) fn send(&self, outgoing: Outgoing) -> Vec<Request> {
        match outgoing {
            Outgoing::Command(frame) => vec![Request::Write {
                characteristic: self.command_write,
                value: frame,
                with_response: true,
            }],
            Outgoing::LargeData(frame) => frame
                .chunks(LARGE_DATA_CHUNK_LENGTH)
                .map(|chunk| Request::Write {
                    characteristic: self.large_data_write,
                    value: chunk.to_vec(),
                    with_response: false,
                })
                .collect(),
        }
    }
}

/// Joins notifications into replies. Like the vendor, it drops command frames with a bad length or sum and
/// keeps large-data frames whose CRC disagrees.
#[derive(Debug, Default)]
pub(super) struct Replies {
    large_data: LargeDataAssembler,
}

impl Replies {
    pub(super) fn push(&mut self, characteristic: Characteristic, value: &[u8]) -> Option<Reply> {
        match characteristic.uuid {
            COMMAND_NOTIFY => decode_command_frame(value).ok().map(Reply::Command),
            LARGE_DATA_NOTIFY => self.join_large_data(value),
            _ => None,
        }
    }

    fn join_large_data(&mut self, chunk: &[u8]) -> Option<Reply> {
        self.large_data
            .push(chunk)
            .ok()
            .flatten()
            .map(Reply::LargeData)
    }
}

fn require(characteristics: &[Characteristic], uuid: Uuid) -> Result<Characteristic, Error> {
    characteristics
        .iter()
        .copied()
        .find(|characteristic| characteristic.uuid == uuid)
        .ok_or(Error::MissingCharacteristic { uuid })
}

#[cfg(test)]
pub(super) mod fixtures {
    use super::*;

    const COMMAND_SERVICE: Uuid = Uuid(0x6E40_FFF0_B5A3_F393_E0A9_E50E_24DC_CA9E);
    const LARGE_DATA_SERVICE: Uuid = Uuid(0xDE5B_F728_D711_4E47_AF26_65E3_012A_5DC7);
    pub(in crate::qc_ring) const COMMANDS: Characteristic = Characteristic {
        service: COMMAND_SERVICE,
        uuid: COMMAND_WRITE,
    };
    pub(in crate::qc_ring) const REPLIES: Characteristic = Characteristic {
        service: COMMAND_SERVICE,
        uuid: COMMAND_NOTIFY,
    };
    pub(in crate::qc_ring) const LARGE_DATA_REQUESTS: Characteristic = Characteristic {
        service: LARGE_DATA_SERVICE,
        uuid: LARGE_DATA_WRITE,
    };
    pub(in crate::qc_ring) const LARGE_DATA_REPLIES: Characteristic = Characteristic {
        service: LARGE_DATA_SERVICE,
        uuid: LARGE_DATA_NOTIFY,
    };
    pub(in crate::qc_ring) const RING: [Characteristic; 4] =
        [COMMANDS, REPLIES, LARGE_DATA_REQUESTS, LARGE_DATA_REPLIES];
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;
    use crate::qc_ring::encode_command_frame;

    const FIRMWARE_REVISION: Characteristic = Characteristic {
        service: Uuid::short(0x180A),
        uuid: Uuid::short(0x2A26),
    };

    #[test]
    fn rejects_a_ring_without_the_large_data_write_characteristic() {
        assert_eq!(
            Link::for_ring(&[COMMANDS, REPLIES, LARGE_DATA_REPLIES]),
            Err(Error::MissingCharacteristic {
                uuid: LARGE_DATA_WRITE
            })
        );
    }

    #[test]
    fn cuts_large_data_into_20_byte_writes_without_response() {
        let requests = Link::for_ring(&RING)
            .unwrap()
            .send(Outgoing::LargeData(vec![0xBC; 21]));

        assert_eq!(
            requests[1],
            Request::Write {
                characteristic: LARGE_DATA_REQUESTS,
                value: vec![0xBC],
                with_response: false,
            }
        );
    }

    #[test]
    fn does_not_take_a_command_reply_as_the_answer_to_large_data() {
        let frame = encode_command_frame(0x27, &[]).unwrap();
        let reply = Reply::Command(decode_command_frame(&frame).unwrap());

        assert!(!reply.answers(&Outgoing::LargeData(vec![0xBC, 0x27])));
    }

    #[test]
    fn drops_a_large_data_chunk_that_starts_no_frame() {
        assert_eq!(Replies::default().push(LARGE_DATA_REPLIES, &[0x07]), None);
    }

    #[test]
    fn ignores_notifications_on_other_characteristics() {
        let frame = encode_command_frame(0x01, &[]).unwrap();

        assert_eq!(Replies::default().push(FIRMWARE_REVISION, &frame), None);
    }
}
