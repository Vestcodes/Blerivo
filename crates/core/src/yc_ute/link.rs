use super::{Channel, Command, Error};
use crate::session::{Characteristic, Request, Uuid};

const MAIN_WRITE: Uuid = Uuid::short(0x33F1);
const MAIN_NOTIFY: Uuid = Uuid::short(0x33F2);
const BULK_WRITE: Uuid = Uuid::short(0x34F1);
const BULK_NOTIFY: Uuid = Uuid::short(0x34F2);
const UTE_NOTIFY: Uuid = Uuid(0x5F78_DF94_798C_46F5_990A_B3EB_6A06_5C88);
const SULOSE_60_NOTIFY: Uuid = Uuid::short(0x6002);
const SULOSE_61_NOTIFY: Uuid = Uuid::short(0x6102);
const WATCH_FACE_NOTIFY: Uuid = Uuid(0x0000_D186_8465_7169_6773_7986_8976_7073);
const FRK_OTA_NOTIFY: Uuid = Uuid(0x02F0_0000_0000_0000_0000_0000_0000_FF02);
const JIELI_NOTIFY: Uuid = Uuid::short(0xAE02);
const REQUIRED: [Uuid; 4] = [MAIN_WRITE, MAIN_NOTIFY, BULK_WRITE, BULK_NOTIFY];
/// The vendor SDK enables every notify characteristic it knows, in this order.
const SUBSCRIPTION_ORDER: [Uuid; 8] = [
    MAIN_NOTIFY,
    BULK_NOTIFY,
    UTE_NOTIFY,
    SULOSE_60_NOTIFY,
    SULOSE_61_NOTIFY,
    WATCH_FACE_NOTIFY,
    FRK_OTA_NOTIFY,
    JIELI_NOTIFY,
];
const REPLIES: [Uuid; 2] = [MAIN_NOTIFY, BULK_NOTIFY];

/// The two command channels; health commands are at most 20 bytes, so each goes in one write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Link {
    main: Characteristic,
    bulk: Characteristic,
}

impl Link {
    pub(super) fn find(characteristics: &[Characteristic]) -> Result<Self, Error> {
        for uuid in REQUIRED {
            require(characteristics, uuid)?;
        }
        Ok(Link {
            main: require(characteristics, MAIN_WRITE)?,
            bulk: require(characteristics, BULK_WRITE)?,
        })
    }

    pub(super) fn characteristic(&self, channel: Channel) -> Characteristic {
        match channel {
            Channel::Main => self.main,
            Channel::Bulk => self.bulk,
        }
    }

    /// Feature lists are read from the write characteristics themselves.
    pub(super) fn read(&self, channel: Channel) -> Request {
        Request::Read(self.characteristic(channel))
    }

    /// The facts give 000033F1 the default write type, with response, and leave 000034F1's unstated.
    pub(super) fn send(&self, command: &Command) -> Request {
        Request::Write {
            characteristic: self.characteristic(command.channel),
            value: command.bytes.clone(),
            with_response: true,
        }
    }
}

pub(super) fn subscriptions(characteristics: &[Characteristic]) -> Vec<Request> {
    SUBSCRIPTION_ORDER
        .iter()
        .filter_map(|uuid| find(characteristics, *uuid))
        .map(Request::Subscribe)
        .collect()
}

/// Replies may come back on either notify characteristic, whichever channel took the command.
pub(super) fn is_reply(characteristic: Characteristic) -> bool {
    REPLIES.contains(&characteristic.uuid)
}

fn find(characteristics: &[Characteristic], uuid: Uuid) -> Option<Characteristic> {
    characteristics
        .iter()
        .copied()
        .find(|characteristic| characteristic.uuid == uuid)
}

fn require(characteristics: &[Characteristic], uuid: Uuid) -> Result<Characteristic, Error> {
    find(characteristics, uuid).ok_or(Error::MissingCharacteristic { uuid })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE_A: Uuid = Uuid::short(0x55FF);
    const SERVICE_B: Uuid = Uuid::short(0x56FF);

    fn on(service: Uuid, uuid: Uuid) -> Characteristic {
        Characteristic { service, uuid }
    }

    fn link() -> Link {
        Link {
            main: on(SERVICE_A, MAIN_WRITE),
            bulk: on(SERVICE_B, BULK_WRITE),
        }
    }

    #[test]
    fn rejects_a_watch_without_the_bulk_notify_characteristic() {
        let characteristics = [
            on(SERVICE_A, MAIN_WRITE),
            on(SERVICE_A, MAIN_NOTIFY),
            on(SERVICE_B, BULK_WRITE),
        ];

        assert_eq!(
            Link::find(&characteristics),
            Err(Error::MissingCharacteristic { uuid: BULK_NOTIFY })
        );
    }

    #[test]
    fn writes_a_bulk_command_to_34f1_with_response() {
        let command = Command::bulk(vec![0xEB, 0x02, 0xFA]);

        assert_eq!(
            link().send(&command),
            Request::Write {
                characteristic: on(SERVICE_B, BULK_WRITE),
                value: vec![0xEB, 0x02, 0xFA],
                with_response: true,
            }
        );
    }
}
