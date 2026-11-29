use super::history::later_slots;
use super::{Error, Payload, encode_command_frame};

const GET_STRESS_HISTORY: u8 = 0x37;
const GET_HRV_HISTORY: u8 = 0x39;
const NO_READING: u8 = 0;

/// One day of stress scores or HRV values in slot order, read unsigned where the vendor SDK reads signed bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodicHistory {
    pub day_offset: u8,
    /// The header's slot length, likely minutes; the vendor app ignores it and assumes 30.
    pub interval: u8,
    pub values: Vec<Option<u8>>,
}

/// Stress scores of the day `day_offset` days back (0 is today).
pub fn stress_history_request(day_offset: u8) -> Vec<u8> {
    encode_command_frame(GET_STRESS_HISTORY, &[day_offset])
        .expect("a one-byte payload always fits a frame")
}

/// HRV values of the day `day_offset` days back; their unit (likely milliseconds) and method are not stated.
pub fn hrv_history_request(day_offset: u8) -> Vec<u8> {
    encode_command_frame(GET_HRV_HISTORY, &[day_offset])
        .expect("a one-byte payload always fits a frame")
}

/// Header: frame count, then interval; frame 1: day offset and 12 slots; later frames: 13 slots; 0 is no reading.
pub fn decode_periodic_history(frames: &[Payload]) -> Result<PeriodicHistory, Error> {
    let [header, first, later @ ..] = frames else {
        return Err(Error::MissingDataFrame);
    };
    let [_, _, interval, ..] = *header;
    let [_, day_offset, first_slots @ ..] = *first;
    let values = first_slots
        .into_iter()
        .chain(later_slots(later))
        .map(|value| (value != NO_READING).then_some(value))
        .collect();
    Ok(PeriodicHistory {
        day_offset,
        interval,
        values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::frame::padded_payload;

    #[test]
    fn requests_todays_stress_as_documented() {
        assert_eq!(
            stress_history_request(0),
            vec![0x37, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x37]
        );
    }

    #[test]
    fn requests_hrv_with_the_day_offset() {
        assert_eq!(
            hrv_history_request(2),
            vec![0x39, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x3B]
        );
    }

    #[test]
    fn reads_the_interval_day_offset_and_slots_across_frames() {
        let frames = [
            padded_payload(&[0, 3, 30]),
            padded_payload(&[1, 2, 40]),
            padded_payload(&[2, 55]),
        ];
        let mut values = vec![None; 25];
        values[0] = Some(40);
        values[12] = Some(55);

        assert_eq!(
            decode_periodic_history(&frames),
            Ok(PeriodicHistory {
                day_offset: 2,
                interval: 30,
                values
            })
        );
    }

    #[test]
    fn rejects_a_reply_without_its_first_data_frame() {
        assert_eq!(
            decode_periodic_history(&[padded_payload(&[0, 1, 30])]),
            Err(Error::MissingDataFrame)
        );
    }
}
