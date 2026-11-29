use super::Error;
use super::frame::{WriteChannel, write_channel};
use crate::session::{Characteristic, Request, Uuid};

const MAIN_SERVICE: Uuid = Uuid::short(0x27F0);
const LEGACY_SERVICE: Uuid = Uuid::short(0x0AF0);
const SIDE_SERVICE: Uuid = Uuid::short(0x2760);
const SUBSCRIBED_SERVICES: [Uuid; 3] = [LEGACY_SERVICE, MAIN_SERVICE, SIDE_SERVICE];
const WRITE_CHANNELS: [WriteChannel; 3] = [
    WriteChannel::HealthSync,
    WriteChannel::Commands,
    WriteChannel::Workouts,
];
const LOG_EXPORT: u16 = 0x2761;
const LOG_STREAM: Characteristic = Characteristic {
    service: SIDE_SERVICE,
    uuid: Uuid::short(0x2762),
};

/// The vendor subscribes every notify characteristic of 0AF0, 27F0 and 2760; the contract carries no properties,
/// so this subscribes every characteristic there that is not one of their write characteristics.
pub(super) fn subscriptions(characteristics: &[Characteristic]) -> Vec<Request> {
    SUBSCRIBED_SERVICES
        .iter()
        .flat_map(|service| {
            characteristics
                .iter()
                .filter(move |characteristic| characteristic.service == *service)
        })
        .filter(|characteristic| !is_write_characteristic(characteristic.uuid))
        .map(|characteristic| Request::Subscribe(*characteristic))
        .collect()
}

fn is_write_characteristic(uuid: Uuid) -> bool {
    WRITE_CHANNELS
        .iter()
        .flat_map(|channel| [channel.uuid16(), channel.legacy_uuid16()])
        .chain([LOG_EXPORT])
        .any(|short_uuid| Uuid::short(short_uuid) == uuid)
}

/// Every reply arrives on some notify characteristic except the device log stream.
pub(super) fn carries_replies(characteristic: Characteristic) -> bool {
    characteristic != LOG_STREAM
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteService {
    Main,
    Legacy,
}

impl WriteService {
    fn uuid16(self, channel: WriteChannel) -> u16 {
        match self {
            WriteService::Main => channel.uuid16(),
            WriteService::Legacy => channel.legacy_uuid16(),
        }
    }

    fn characteristic(self, channel: WriteChannel) -> Characteristic {
        let service = match (self, channel) {
            (_, WriteChannel::Workouts) => SIDE_SERVICE,
            (WriteService::Main, _) => MAIN_SERVICE,
            (WriteService::Legacy, _) => LEGACY_SERVICE,
        };
        Characteristic {
            service,
            uuid: Uuid::short(self.uuid16(channel)),
        }
    }

    fn require(
        self,
        characteristics: &[Characteristic],
        channel: WriteChannel,
    ) -> Result<(), Error> {
        characteristics
            .contains(&self.characteristic(channel))
            .then_some(())
            .ok_or(Error::MissingCharacteristic {
                uuid: self.uuid16(channel),
            })
    }
}

/// How frames reach the watch: the service that carries the writes and the write type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Link {
    service: WriteService,
}

impl Link {
    /// Writes go to 27F0 when the watch has it, else to the legacy 0AF0.
    pub(super) fn for_watch(characteristics: &[Characteristic]) -> Result<Self, Error> {
        let has_main_service = characteristics
            .iter()
            .any(|characteristic| characteristic.service == MAIN_SERVICE);
        let service = if has_main_service {
            WriteService::Main
        } else {
            WriteService::Legacy
        };
        for channel in [WriteChannel::HealthSync, WriteChannel::Commands] {
            service.require(characteristics, channel)?;
        }
        Ok(Link { service })
    }

    /// The vendor writes every frame without response.
    pub(super) fn send(&self, value: Vec<u8>) -> Request {
        Request::Write {
            characteristic: self.service.characteristic(write_channel(&value)),
            value,
            with_response: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN_SYNC: Characteristic = on(MAIN_SERVICE, 0x27F6);
    const MAIN_COMMANDS: Characteristic = on(MAIN_SERVICE, 0x27F1);
    const MAIN_NOTIFY: Characteristic = on(MAIN_SERVICE, 0x27F2);
    const LEGACY_SYNC: Characteristic = on(LEGACY_SERVICE, 0x0AF6);
    const LEGACY_COMMANDS: Characteristic = on(LEGACY_SERVICE, 0x0AF1);
    const LEGACY_NOTIFY: Characteristic = on(LEGACY_SERVICE, 0x0AF2);
    const LOG_EXPORT_WRITE: Characteristic = on(SIDE_SERVICE, 0x2761);
    const WORKOUT_WRITE: Characteristic = on(SIDE_SERVICE, 0x2763);
    const BATTERY_LEVEL: Characteristic = on(Uuid::short(0x180F), 0x2A19);

    const fn on(service: Uuid, uuid: u16) -> Characteristic {
        Characteristic {
            service,
            uuid: Uuid::short(uuid),
        }
    }

    fn written_to(request: &Request) -> Option<Characteristic> {
        match request {
            Request::Write { characteristic, .. } => Some(*characteristic),
            _ => None,
        }
    }

    #[test]
    fn subscribes_every_other_characteristic_of_the_three_services_legacy_first() {
        let characteristics = [
            BATTERY_LEVEL,
            MAIN_SYNC,
            MAIN_COMMANDS,
            MAIN_NOTIFY,
            LOG_EXPORT_WRITE,
            LOG_STREAM,
            WORKOUT_WRITE,
            LEGACY_SYNC,
            LEGACY_COMMANDS,
            LEGACY_NOTIFY,
        ];

        assert_eq!(
            subscriptions(&characteristics),
            [LEGACY_NOTIFY, MAIN_NOTIFY, LOG_STREAM].map(Request::Subscribe)
        );
    }

    #[test]
    fn writes_commands_and_health_sync_to_their_27f0_characteristics() {
        let link = Link::for_watch(&[LEGACY_SYNC, LEGACY_COMMANDS, MAIN_SYNC, MAIN_COMMANDS]);
        let requests = link.map(|link| [link.send(vec![0x02, 0x01]), link.send(vec![0x08, 0x01])]);

        assert_eq!(
            requests.map(|requests| requests.each_ref().map(written_to)),
            Ok([Some(MAIN_COMMANDS), Some(MAIN_SYNC)])
        );
    }

    #[test]
    fn writes_to_the_legacy_service_without_27f0() {
        let link = Link::for_watch(&[LEGACY_SYNC, LEGACY_COMMANDS]);

        assert_eq!(
            link.map(|link| link.send(vec![0x02, 0x01])),
            Ok(Request::Write {
                characteristic: LEGACY_COMMANDS,
                value: vec![0x02, 0x01],
                with_response: false,
            })
        );
    }
}
