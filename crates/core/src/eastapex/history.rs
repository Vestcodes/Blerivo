use super::message::{command_frame, encode_uint};
use super::{Error, Frame};
use crate::protobuf::{decode_fields, find_varint};

const UPLOAD: u16 = 29;
const DATA_ACK: u16 = 3000;
const HISTORY_FLAG_FIELD: u32 = 1;
const ACK_REQUEST_ID_FIELD: u32 = 1;
const ACK_FLAG_FIELD: u32 = 2;

/// A history type to ask for, numbered as its request field; the watch likely uploads every pending type anyway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadKind {
    Activity = 1,
    Sleep = 2,
    HeartRate = 3,
    Workouts = 5,
    Spo2 = 6,
    Stress = 7,
    StepFrequency = 8,
}

/// The watch answers on 8801, then streams history frames on 8803; the vendor app asks for step frequency.
pub fn upload_request(kind: UploadKind) -> Vec<u8> {
    let field_number = kind as u32;
    let mut message = Vec::new();
    encode_uint(field_number, u64::from(field_number), &mut message);
    command_frame(UPLOAD, &message)
}

/// Written to 8803 as soon as a history frame is parsed, echoing its command and transfer flag.
pub fn history_ack(frame: &Frame) -> Result<Vec<u8>, Error> {
    let flag = find_varint(&decode_fields(&frame.payload)?, HISTORY_FLAG_FIELD).unwrap_or(0);
    let mut message = Vec::new();
    encode_uint(ACK_REQUEST_ID_FIELD, u64::from(frame.command), &mut message);
    encode_uint(ACK_FLAG_FIELD, flag, &mut message);
    Ok(command_frame(DATA_ACK, &message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_documented_step_frequency_upload_request() {
        assert_eq!(
            upload_request(UploadKind::StepFrequency),
            vec![0xEA, 0x04, 0x00, 0x1D, 0x00, 0x40, 0x08, 0xEF]
        );
    }

    #[test]
    fn asks_for_a_type_with_its_own_field_number() {
        assert_eq!(
            upload_request(UploadKind::Sleep),
            vec![0xEA, 0x04, 0x00, 0x1D, 0x00, 0x10, 0x02, 0xEF]
        );
    }

    #[test]
    fn builds_the_documented_ack_of_an_activity_frame_flagged_end() {
        let activity_end = Frame {
            command: 3001,
            payload: vec![0x08, 0x02],
        };

        assert_eq!(
            history_ack(&activity_end),
            Ok(vec![
                0xEA, 0x07, 0x00, 0xB8, 0x0B, 0x08, 0xB9, 0x17, 0x10, 0x02, 0xEF
            ])
        );
    }

    #[test]
    fn echoes_the_zero_begin_flag_by_leaving_it_out() {
        let sleep_begin = Frame {
            command: 3002,
            payload: vec![],
        };

        assert_eq!(
            history_ack(&sleep_begin),
            Ok(vec![0xEA, 0x05, 0x00, 0xB8, 0x0B, 0x08, 0xBA, 0x17, 0xEF])
        );
    }
}
