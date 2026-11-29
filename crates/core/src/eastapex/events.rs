use super::message::number;
use super::{Error, Frame, PieceSize};
use crate::protobuf::{decode_fields, find_varint};

const PHONE_OPS: u16 = 2001;
const MTU_REPORT: u16 = 2006;
const OPERATION_FIELD: u32 = 1;
const MTU_FIELD: u32 = 1;
const HISTORY_UPLOAD_FINISHED: u64 = 8;

/// What the watch reports on 8802.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEvent {
    /// Write later frames in pieces of this size.
    MtuReported(PieceSize),
    /// Every history frame of the upload has arrived on 8803.
    HistoryUploadFinished,
    /// A `phone_ops` request not decoded here, such as find phone or camera.
    PhoneOperation { operation: u64 },
    /// A report not decoded here, such as music, notifications or real-time data.
    Other { command: u16 },
}

pub fn decode_event(frame: &Frame) -> Result<WatchEvent, Error> {
    match frame.command {
        MTU_REPORT => mtu_report(&frame.payload),
        PHONE_OPS => phone_operation(&frame.payload),
        command => Ok(WatchEvent::Other { command }),
    }
}

fn mtu_report(payload: &[u8]) -> Result<WatchEvent, Error> {
    let mtu = number(&decode_fields(payload)?, MTU_FIELD, "mtu_value")?;
    Ok(WatchEvent::MtuReported(PieceSize::after_mtu_report(mtu)?))
}

fn phone_operation(payload: &[u8]) -> Result<WatchEvent, Error> {
    match find_varint(&decode_fields(payload)?, OPERATION_FIELD).unwrap_or(0) {
        HISTORY_UPLOAD_FINISHED => Ok(WatchEvent::HistoryUploadFinished),
        operation => Ok(WatchEvent::PhoneOperation { operation }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(command: u16, payload: &[u8]) -> Result<WatchEvent, Error> {
        decode_event(&Frame {
            command,
            payload: payload.to_vec(),
        })
    }

    #[test]
    fn turns_an_mtu_report_into_a_piece_size() {
        assert_eq!(
            event(2006, &[0x08, 0x64]),
            Ok(WatchEvent::MtuReported(
                PieceSize::after_mtu_report(100).unwrap()
            ))
        );
    }

    #[test]
    fn reads_the_end_of_the_history_upload() {
        assert_eq!(
            event(2001, &[0x08, 0x08]),
            Ok(WatchEvent::HistoryUploadFinished)
        );
    }

    #[test]
    fn keeps_another_phone_operation_as_its_code() {
        assert_eq!(
            event(2001, &[]),
            Ok(WatchEvent::PhoneOperation { operation: 0 })
        );
    }

    #[test]
    fn keeps_a_report_not_decoded_here_as_its_command() {
        assert_eq!(event(2007, &[]), Ok(WatchEvent::Other { command: 2007 }));
    }
}
