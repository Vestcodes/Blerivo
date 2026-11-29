use super::message::value_response;
use super::{Cmd, Error, MessageSession};
use crate::protobuf::{decode_fields, encode_fixed32_field, encode_varint_field};
use crate::ryeex_family::{int32, number, text};

const VERSION_FIELD: u32 = 1;
const BATTERY_FIELD: u32 = 2;
const STEP_FIELD: u32 = 3;
const SPORTS_MODE_FIELD: u32 = 4;
const HEART_RATE_FIELD: u32 = 5;
const SESSION_ID_FIELD: u32 = 1;
const TYPE_FIELD: u32 = 2;
const DISTANCE_FIELD: u32 = 2;
const GPS_STATUS_FIELD: u32 = 3;

/// A CMD_HEARTBEAT_DATA push, which NoiseFit answers with `success_response` and drops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heartbeat {
    pub version: String,
    /// The vendor SDK files it as power, a percentage only by inference.
    pub battery: u32,
    pub steps: u32,
    /// The facts give no meaning for its values.
    pub sports_mode: i32,
    pub latest_heart_rate_bpm: u32,
}

pub fn decode_heartbeat(value: &[u8]) -> Result<Heartbeat, Error> {
    let fields = decode_fields(value)?;
    Ok(Heartbeat {
        version: text(&fields, VERSION_FIELD),
        battery: number(&fields, BATTERY_FIELD, "bat")?,
        steps: number(&fields, STEP_FIELD, "step")?,
        sports_mode: int32(&fields, SPORTS_MODE_FIELD, "sports_mode")?,
        latest_heart_rate_bpm: number(&fields, HEART_RATE_FIELD, "heart_rate_latest")?,
    })
}

/// The body of APP_SPORT_START, PAUSE, RESUME, STOP and UPDATE: a phone-GPS workout on the watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SportEvent {
    pub session_id: u32,
    pub sport_type: u32,
}

/// Answer start, pause, resume and stop with `success_response`, and an update with `answer_sport_update`.
pub fn decode_sport_event(value: &[u8]) -> Result<SportEvent, Error> {
    let fields = decode_fields(value)?;
    Ok(SportEvent {
        session_id: number(&fields, SESSION_ID_FIELD, "session_id")?,
        sport_type: number(&fields, TYPE_FIELD, "type")?,
    })
}

/// The phone's GPS distance since the previous update, in a unit the facts do not state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SportUpdate {
    pub session_id: u32,
    pub distance: f32,
    pub gps_on: bool,
}

/// The whole RbpMsg answering an APP_SPORT_UPDATE request in `session`, on the channel it came on.
pub fn answer_sport_update(session: MessageSession, update: &SportUpdate) -> Vec<u8> {
    let mut result = Vec::new();
    encode_varint_field(SESSION_ID_FIELD, u64::from(update.session_id), &mut result);
    encode_fixed32_field(DISTANCE_FIELD, update.distance.to_bits(), &mut result);
    encode_varint_field(GPS_STATUS_FIELD, u64::from(update.gps_on), &mut result);
    value_response(Cmd::APP_SPORT_UPDATE, session, &result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ryeex::decode_message;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn decodes_a_heartbeat() {
        assert_eq!(
            decode_heartbeat(&hex("0a05312e302e35105518f02e20002848")),
            Ok(Heartbeat {
                version: "1.0.5".to_string(),
                battery: 85,
                steps: 6_000,
                sports_mode: 0,
                latest_heart_rate_bpm: 72,
            })
        );
    }

    #[test]
    fn decodes_a_sport_event() {
        assert_eq!(
            decode_sport_event(&hex("08071001")),
            Ok(SportEvent {
                session_id: 7,
                sport_type: 1,
            })
        );
    }

    #[test]
    fn answers_a_sport_update_with_the_gps_distance() {
        let update = SportUpdate {
            session_id: 7,
            distance: 125.5,
            gps_on: true,
        };

        assert_eq!(
            answer_sport_update(MessageSession(123_456), &update),
            hex("080110fd0718c0c4072a1108011000180022090807150000fb421801")
        );
    }

    #[test]
    fn writes_gps_off_as_0() {
        let update = SportUpdate {
            session_id: 7,
            distance: 0.0,
            gps_on: false,
        };
        let answer = answer_sport_update(MessageSession(1), &update);

        assert_eq!(
            decode_message(&answer).map(|message| message.value),
            Ok(hex("080715000000001800"))
        );
    }
}
