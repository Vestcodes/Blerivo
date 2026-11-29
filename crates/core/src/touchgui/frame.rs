use super::Error;
use crate::long_frame::is_long_frame_chunk;

const MAX_SHORT_FRAME_LENGTH: usize = 20;
const COMMAND_AND_KEY_LENGTH: usize = 2;
const HEALTH_SYNC_COMMAND: u8 = 0x08;
const ACTIVITY_SYNC_COMMAND: u8 = 0x09;
const WORKOUT_COMMAND: u8 = 0x20;
const SYNC_COUNTS_REQUEST: [u8; 2] = [0x02, 0xF3];

/// MTU 247 less the ATT header: `crate::long_frame` writes are cut to this length; receive with `push_verified`.
pub const LONG_FRAME_WRITE_LENGTH: usize = 244;

/// Where a write goes; every notify characteristic is subscribed and replies are matched by their bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteChannel {
    HealthSync,
    Commands,
    Workouts,
}

impl WriteChannel {
    /// The characteristic on service 27F0, or on side service 2760 for workouts.
    pub fn uuid16(self) -> u16 {
        match self {
            WriteChannel::HealthSync => 0x27F6,
            WriteChannel::Commands => 0x27F1,
            WriteChannel::Workouts => 0x2763,
        }
    }

    /// The characteristic on legacy service 0AF0, used when 27F0 is absent; workouts stay on 2760.
    pub fn legacy_uuid16(self) -> u16 {
        match self {
            WriteChannel::HealthSync => 0x0AF6,
            WriteChannel::Commands => 0x0AF1,
            WriteChannel::Workouts => 0x2763,
        }
    }
}

/// Health sync (08, 09, 02 F3) and long frame chunks take the sync channel, 20 workout commands their own.
pub fn write_channel(write: &[u8]) -> WriteChannel {
    if write.first() == Some(&WORKOUT_COMMAND) {
        return WriteChannel::Workouts;
    }
    let health_sync = matches!(
        write.first(),
        Some(&HEALTH_SYNC_COMMAND | &ACTIVITY_SYNC_COMMAND)
    );
    if health_sync || write.starts_with(&SYNC_COUNTS_REQUEST) || is_long_frame_chunk(write) {
        WriteChannel::HealthSync
    } else {
        WriteChannel::Commands
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortFrame {
    pub command: u8,
    pub key: u8,
    pub payload: Vec<u8>,
}

impl ShortFrame {
    /// A reply carries the command and key of its request.
    pub(super) fn answers(&self, request: &[u8]) -> bool {
        request.starts_with(&[self.command, self.key])
    }
}

/// `[command][key][payload]` in at most 20 bytes, with no length field or checksum.
pub fn encode_short_frame(command: u8, key: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    if COMMAND_AND_KEY_LENGTH + payload.len() > MAX_SHORT_FRAME_LENGTH {
        return Err(Error::PayloadTooLong {
            length: payload.len(),
        });
    }
    Ok([&[command, key], payload].concat())
}

/// Workout data notifications may run past 20 bytes, up to the MTU; route `33` chunks to a long frame assembler.
pub fn decode_short_frame(notification: &[u8]) -> Result<ShortFrame, Error> {
    let [command, key, payload @ ..] = notification else {
        return Err(Error::FrameTooShort {
            length: notification.len(),
        });
    };
    Ok(ShortFrame {
        command: *command,
        key: *key,
        payload: payload.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANNELS: [WriteChannel; 3] = [
        WriteChannel::HealthSync,
        WriteChannel::Commands,
        WriteChannel::Workouts,
    ];

    #[test]
    fn builds_the_documented_device_info_request() {
        assert_eq!(encode_short_frame(0x02, 0x01, &[]), Ok(vec![0x02, 0x01]));
    }

    #[test]
    fn rejects_a_frame_beyond_20_bytes() {
        assert_eq!(
            encode_short_frame(0x03, 0x01, &[0; 19]),
            Err(Error::PayloadTooLong { length: 19 })
        );
    }

    #[test]
    fn routes_each_write_to_its_documented_channel() {
        let writes: [&[u8]; 7] = [
            &[0x08, 0x01],
            &[0x09, 0x07],
            &[0x02, 0xF3],
            &[0x33, 0xDA],
            &[0x20, 0x01],
            &[0x02, 0x01],
            &[0x04, 0x01],
        ];
        let channels: Vec<WriteChannel> = writes.into_iter().map(write_channel).collect();

        assert_eq!(
            channels,
            vec![
                WriteChannel::HealthSync,
                WriteChannel::HealthSync,
                WriteChannel::HealthSync,
                WriteChannel::HealthSync,
                WriteChannel::Workouts,
                WriteChannel::Commands,
                WriteChannel::Commands,
            ]
        );
    }

    #[test]
    fn names_the_characteristics_of_service_27f0() {
        let uuids: Vec<u16> = CHANNELS.into_iter().map(WriteChannel::uuid16).collect();

        assert_eq!(uuids, vec![0x27F6, 0x27F1, 0x2763]);
    }

    #[test]
    fn names_the_characteristics_of_the_legacy_service() {
        let uuids: Vec<u16> = CHANNELS
            .into_iter()
            .map(WriteChannel::legacy_uuid16)
            .collect();

        assert_eq!(uuids, vec![0x0AF6, 0x0AF1, 0x2763]);
    }

    #[test]
    fn splits_a_notification_into_command_key_and_payload() {
        assert_eq!(
            decode_short_frame(&[0x04, 0x01, 0x00, 0x00]),
            Ok(ShortFrame {
                command: 0x04,
                key: 0x01,
                payload: vec![0x00, 0x00],
            })
        );
    }

    #[test]
    fn answers_only_a_request_with_its_command_and_key() {
        let reply = ShortFrame {
            command: 0x08,
            key: 0x03,
            payload: vec![0x02],
        };

        assert_eq!(
            [&[0x08, 0x03, 0x01][..], &[0x08, 0x04, 0x01], &[0x02, 0x03]]
                .map(|request| reply.answers(request)),
            [true, false, false]
        );
    }

    #[test]
    fn rejects_a_notification_without_a_key() {
        assert_eq!(
            decode_short_frame(&[0x04]),
            Err(Error::FrameTooShort { length: 1 })
        );
    }
}
