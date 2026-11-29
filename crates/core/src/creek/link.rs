use super::frame::HEADER_LENGTH;
use super::{Error, Sequence, packet_size, split_packets};
use crate::session::{Characteristic, Request, Uuid};

const SERVICE_TEXT: &str = "00000ff0";
const COMMANDS_TEXT: &str = "0001";
const REPLIES_TEXT: &str = "0002";
const UUID_HYPHEN_POSITIONS: [usize; 4] = [8, 13, 18, 23];
const PACKET_SIZE_BEFORE_TRANSFER_SIZE: usize = 180;

/// How messages reach the watch: the message counter, the packet size, and the writes still running.
pub(super) struct Link {
    commands: Characteristic,
    replies: Characteristic,
    sequence: Sequence,
    packet_size: usize,
    unfinished_writes: usize,
}

impl Link {
    /// The vendor SDK takes the first characteristics of service 0x0FF0 whose UUID text contains 0001 and 0002.
    pub(super) fn for_watch(characteristics: &[Characteristic]) -> Result<Self, Error> {
        Ok(Link {
            commands: find(characteristics, COMMANDS_TEXT)?,
            replies: find(characteristics, REPLIES_TEXT)?,
            sequence: Sequence::default(),
            packet_size: PACKET_SIZE_BEFORE_TRANSFER_SIZE,
            unfinished_writes: 0,
        })
    }

    pub(super) fn replies(&self) -> Characteristic {
        self.replies
    }

    pub(super) fn carries_replies(&self, characteristic: Characteristic) -> bool {
        characteristic == self.replies
    }

    pub(super) fn writes_to(&self, characteristic: Characteristic) -> bool {
        characteristic == self.commands
    }

    pub(super) fn with_transfer_size(self, transfer_size: u32) -> Result<Self, Error> {
        let size = packet_size(transfer_size);
        if size < HEADER_LENGTH {
            return Err(Error::TransferSizeTooSmall { transfer_size });
        }
        Ok(Link {
            packet_size: size,
            ..self
        })
    }

    /// Packets are 180 bytes until the transfer-size reply; writes go without response, as the facts infer.
    pub(super) fn send(&mut self, message: impl FnOnce(Sequence) -> Vec<u8>) -> Vec<Request> {
        let frame = message(self.sequence);
        self.sequence = self.sequence.next();
        let packets = split_packets(&frame, self.packet_size);
        self.unfinished_writes += packets.len();
        packets
            .into_iter()
            .map(|value| Request::Write {
                characteristic: self.commands,
                value,
                with_response: false,
            })
            .collect()
    }

    pub(super) fn written(&mut self) {
        self.unfinished_writes = self.unfinished_writes.saturating_sub(1);
    }

    pub(super) fn is_idle(&self) -> bool {
        self.unfinished_writes == 0
    }
}

fn find(characteristics: &[Characteristic], text: &'static str) -> Result<Characteristic, Error> {
    characteristics
        .iter()
        .copied()
        .find(|characteristic| {
            uuid_text(characteristic.service).contains(SERVICE_TEXT)
                && uuid_text(characteristic.uuid).contains(text)
        })
        .ok_or(Error::MissingCharacteristic { contains: text })
}

/// The lowercase 8-4-4-4-12 text the vendor SDK searches.
fn uuid_text(uuid: Uuid) -> String {
    let mut text = format!("{:032x}", uuid.0);
    for position in UUID_HYPHEN_POSITIONS {
        text.insert(position, '-');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREEK_SERVICE: Uuid = Uuid::short(0x0FF0);
    const COMMANDS: Characteristic = Characteristic {
        service: CREEK_SERVICE,
        uuid: Uuid::short(0x0001),
    };
    const REPLIES: Characteristic = Characteristic {
        service: CREEK_SERVICE,
        uuid: Uuid::short(0x0002),
    };

    fn link() -> Result<Link, Error> {
        Link::for_watch(&[COMMANDS, REPLIES])
    }

    #[test]
    fn rejects_a_watch_without_the_0002_reply_characteristic() {
        assert_eq!(
            Link::for_watch(&[COMMANDS]).err(),
            Some(Error::MissingCharacteristic { contains: "0002" })
        );
    }

    #[test]
    fn skips_a_0001_characteristic_of_another_service() {
        let elsewhere = Characteristic {
            service: Uuid::short(0x180A),
            uuid: Uuid::short(0x0001),
        };
        let link = Link::for_watch(&[elsewhere, COMMANDS, REPLIES]);

        assert_eq!(link.map(|link| link.commands), Ok(COMMANDS));
    }

    #[test]
    fn reads_the_hyphens_so_fff1_on_the_sig_base_is_not_0001() {
        let fff1 = Characteristic {
            service: CREEK_SERVICE,
            uuid: Uuid::short(0xFFF1),
        };

        assert_eq!(
            Link::for_watch(&[fff1, REPLIES]).err(),
            Some(Error::MissingCharacteristic { contains: "0001" })
        );
    }

    #[test]
    fn rejects_a_transfer_size_whose_packets_cannot_hold_the_header() {
        assert_eq!(
            link().and_then(|link| link.with_transfer_size(12)).err(),
            Some(Error::TransferSizeTooSmall { transfer_size: 12 })
        );
    }

    #[test]
    fn accepts_a_transfer_size_whose_packets_just_hold_the_header() {
        let link = link().and_then(|link| link.with_transfer_size(13));

        assert_eq!(link.map(|link| link.packet_size), Ok(11));
    }

    #[test]
    fn cuts_a_message_into_180_byte_packets_before_the_transfer_size() {
        let Ok(mut link) = link() else {
            panic!("expected a link");
        };
        let lengths: Vec<usize> = link
            .send(|_| vec![0xC1; 200])
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.len()),
                _ => None,
            })
            .collect();

        assert_eq!(lengths, vec![180, 22]);
    }
}
