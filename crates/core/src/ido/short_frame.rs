use super::Error;

const MAX_FRAME_LENGTH: usize = 20;
const COMMAND_AND_KEY_LENGTH: usize = 2;
const HEALTH_SYNC_COMMAND: u8 = 0x08;
const ACTIVITY_SYNC_COMMAND: u8 = 0x09;

/// The characteristic of service 0AF0 that a write goes to, by its 16-bit UUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteCharacteristic {
    Commands = 0x0AF6,
    HealthSync = 0x0AF1,
}

impl WriteCharacteristic {
    pub fn uuid16(self) -> u16 {
        self as u16
    }
}

/// Short frames of the 08 and 09 sync commands go to 0AF1; every other write, long frame chunks included, to 0AF6.
pub fn write_characteristic(write: &[u8]) -> WriteCharacteristic {
    match write.first() {
        Some(&HEALTH_SYNC_COMMAND | &ACTIVITY_SYNC_COMMAND) => WriteCharacteristic::HealthSync,
        _ => WriteCharacteristic::Commands,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortFrame {
    pub command: u8,
    pub key: u8,
    pub payload: Vec<u8>,
}

impl ShortFrame {
    /// A reply carries the command and key of its request, which is how the vendor queue matches them.
    pub fn answers(&self, request: &[u8]) -> bool {
        request.starts_with(&[self.command, self.key])
    }
}

/// `[command][key][payload]` in at most 20 bytes, with no length field or checksum.
pub fn encode_short_frame(command: u8, key: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    if COMMAND_AND_KEY_LENGTH + payload.len() > MAX_FRAME_LENGTH {
        return Err(Error::PayloadTooLong {
            length: payload.len(),
        });
    }
    Ok([&[command, key], payload].concat())
}

/// Pads a notification under 20 bytes with zeros first, as the vendor library does; route `33` chunks elsewhere.
pub fn decode_short_frame(notification: &[u8]) -> ShortFrame {
    let mut frame = notification.to_vec();
    if frame.len() < MAX_FRAME_LENGTH {
        frame.resize(MAX_FRAME_LENGTH, 0);
    }
    ShortFrame {
        command: frame[0],
        key: frame[1],
        payload: frame.split_off(COMMAND_AND_KEY_LENGTH),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_documented_basic_info_request() {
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
    fn routes_08_and_09_frames_to_0af1_and_the_rest_to_0af6() {
        let characteristics: Vec<u16> = [0x08, 0x09, 0x07, 0x0A, 0x33]
            .into_iter()
            .map(|command| write_characteristic(&[command, 0x01]).uuid16())
            .collect();

        assert_eq!(
            characteristics,
            vec![0x0AF1, 0x0AF1, 0x0AF6, 0x0AF6, 0x0AF6]
        );
    }

    #[test]
    fn pads_a_short_notification_to_20_bytes() {
        let mut payload = vec![0x55];
        payload.resize(18, 0);

        assert_eq!(
            decode_short_frame(&[0x02, 0x01, 0x55]),
            ShortFrame {
                command: 0x02,
                key: 0x01,
                payload,
            }
        );
    }

    #[test]
    fn answers_the_request_with_its_command_and_key() {
        let set_time_ack = decode_short_frame(&[0x03, 0x01]);

        assert_eq!(
            [
                set_time_ack.answers(&[0x03, 0x01, 0xEA, 0x07]),
                set_time_ack.answers(&[0x03, 0x10, 0x01])
            ],
            [true, false]
        );
    }

    #[test]
    fn keeps_every_byte_of_a_notification_beyond_20_bytes() {
        assert_eq!(decode_short_frame(&[0x01; 30]).payload.len(), 28);
    }
}
