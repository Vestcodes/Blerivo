use super::fields::{require_length, u32_le, whole_records};
use super::{Error, encode_frame};

const ECG_COMMAND: u8 = 0x6F;
const STOP: u8 = 0x00;
const START: u8 = 0x01;
const FETCH_STORED: u8 = 0x02;
const CANCELLED: u8 = 0;
const STORED_TRANSFER_COMPLETE: u8 = 1;
const FAILED: u8 = 2;
const MEASUREMENT_COMPLETE: u8 = 3;
const STORED_TIME_OFFSET: usize = 1;
const STORED_STATUS_LENGTH: usize = 5;
const TI_SAMPLE_LENGTH: usize = 2;
const TYHX_SAMPLE_LENGTH: usize = 4;

/// A 0x6F status from watches with FEE8; older watches send any 0x6F reply when a measurement ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EcgStatus {
    Cancelled,
    /// The vendor SDK reads `stored_time` as Unix seconds, without the GMT+8 shift of other timestamps.
    StoredTransferComplete {
        stored_time: u32,
    },
    Failed,
    MeasurementComplete,
    Unknown(u8),
}

/// Samples then stream on FEE7, or FEE8 on newer firmware.
pub fn ecg_start_command() -> Vec<u8> {
    ecg_command(START)
}

pub fn ecg_stop_command() -> Vec<u8> {
    ecg_command(STOP)
}

pub fn stored_ecg_request() -> Vec<u8> {
    ecg_command(FETCH_STORED)
}

fn ecg_command(action: u8) -> Vec<u8> {
    encode_frame(ECG_COMMAND, &[action]).expect("a one-byte payload always fits a frame")
}

pub fn decode_ecg_status(payload: &[u8]) -> Result<EcgStatus, Error> {
    let &status = payload.first().ok_or(Error::EmptyPayload)?;
    Ok(match status {
        CANCELLED => EcgStatus::Cancelled,
        STORED_TRANSFER_COMPLETE => {
            require_length(payload, STORED_STATUS_LENGTH)?;
            EcgStatus::StoredTransferComplete {
                stored_time: u32_le(payload, STORED_TIME_OFFSET),
            }
        }
        FAILED => EcgStatus::Failed,
        MEASUREMENT_COMPLETE => EcgStatus::MeasurementComplete,
        other => EcgStatus::Unknown(other),
    })
}

/// A TI front end (catalog is_ecg 2) sends signed 16-bit LE samples; scale and rate are not stated.
pub fn decode_ti_ecg_samples(value: &[u8]) -> Result<Vec<i16>, Error> {
    Ok(whole_records::<TI_SAMPLE_LENGTH>(value)?
        .iter()
        .map(|bytes| i16::from_le_bytes(*bytes))
        .collect())
}

/// A TYHX front end (catalog is_ecg 1) sends unsigned 32-bit LE samples; scale and rate are not stated.
pub fn decode_tyhx_ecg_samples(value: &[u8]) -> Result<Vec<u32>, Error> {
    Ok(whole_records::<TYHX_SAMPLE_LENGTH>(value)?
        .iter()
        .map(|bytes| u32::from_le_bytes(*bytes))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_an_ecg_with_01() {
        assert_eq!(
            ecg_start_command(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x6F, 0x01]
        );
    }

    #[test]
    fn stops_an_ecg_with_00() {
        assert_eq!(ecg_stop_command(), vec![0xFE, 0xEA, 0x10, 0x06, 0x6F, 0x00]);
    }

    #[test]
    fn fetches_the_stored_ecg_with_02() {
        assert_eq!(
            stored_ecg_request(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x6F, 0x02]
        );
    }

    #[test]
    fn reads_status_0_as_cancelled() {
        assert_eq!(decode_ecg_status(&[0x00]), Ok(EcgStatus::Cancelled));
    }

    #[test]
    fn reads_the_stored_time_of_a_completed_transfer() {
        assert_eq!(
            decode_ecg_status(&[0x01, 0x00, 0x6B, 0x0B, 0x6B]),
            Ok(EcgStatus::StoredTransferComplete {
                stored_time: 1_795_910_400
            })
        );
    }

    #[test]
    fn rejects_a_completed_transfer_without_its_time() {
        assert_eq!(
            decode_ecg_status(&[0x01, 0x00]),
            Err(Error::PayloadTooShort {
                length: 2,
                minimum: 5
            })
        );
    }

    #[test]
    fn reads_status_2_as_failed() {
        assert_eq!(decode_ecg_status(&[0x02]), Ok(EcgStatus::Failed));
    }

    #[test]
    fn reads_status_3_as_measurement_complete() {
        assert_eq!(
            decode_ecg_status(&[0x03]),
            Ok(EcgStatus::MeasurementComplete)
        );
    }

    #[test]
    fn keeps_an_undocumented_status() {
        assert_eq!(decode_ecg_status(&[0x09]), Ok(EcgStatus::Unknown(9)));
    }

    #[test]
    fn rejects_an_empty_status() {
        assert_eq!(decode_ecg_status(&[]), Err(Error::EmptyPayload));
    }

    #[test]
    fn reads_ti_samples_as_signed_16_bit_little_endian() {
        assert_eq!(
            decode_ti_ecg_samples(&[0xD4, 0xFE, 0x00, 0x02]),
            Ok(vec![-300, 512])
        );
    }

    #[test]
    fn rejects_ti_bytes_that_split_a_sample() {
        assert_eq!(
            decode_ti_ecg_samples(&[0xD4, 0xFE, 0x00]),
            Err(Error::InvalidRecordLength {
                length: 3,
                record_length: 2
            })
        );
    }

    #[test]
    fn reads_tyhx_samples_as_unsigned_32_bit_little_endian() {
        assert_eq!(
            decode_tyhx_ecg_samples(&[0x45, 0x23, 0x01, 0x00]),
            Ok(vec![0x0001_2345])
        );
    }

    #[test]
    fn rejects_tyhx_bytes_that_split_a_sample() {
        assert_eq!(
            decode_tyhx_ecg_samples(&[0x45, 0x23]),
            Err(Error::InvalidRecordLength {
                length: 2,
                record_length: 4
            })
        );
    }
}
