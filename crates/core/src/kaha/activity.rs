use super::history::{FITNESS_CLASS, OLDEST_DAY_OFFSET};
use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample, joules_from_kilocalorie_parts};
use crate::time::{LocalDay, UnixSeconds};

const GET_DISTANCE_DAY: u8 = 0x2D;
const GET_CALORIE_DAY: u8 = 0x2E;
const INTERVAL_HEADER_LENGTH: usize = 2;
const VALUE_LENGTH: usize = 4;
const SECONDS_PER_MINUTE: u32 = 60;
const MINUTES_PER_DAY: u32 = 24 * 60;
const HUNDREDTHS_PER_KILOCALORIE: u32 = 100;

/// One float per interval of the day, the interval's length given in minutes.
#[derive(Debug, Clone, PartialEq)]
pub struct IntervalSeries {
    pub interval_minutes: u16,
    pub values: Vec<f32>,
}

/// Distance per interval for one day, `day_offset` days back (0 is today, 6 the oldest).
pub fn distance_day_request(day_offset: u8) -> Result<Vec<u8>, Error> {
    day_request(GET_DISTANCE_DAY, day_offset)
}

/// Calories per interval for one day, `day_offset` days back (0 is today, 6 the oldest).
pub fn calorie_day_request(day_offset: u8) -> Result<Vec<u8>, Error> {
    day_request(GET_CALORIE_DAY, day_offset)
}

fn day_request(command: u8, day_offset: u8) -> Result<Vec<u8>, Error> {
    if day_offset > OLDEST_DAY_OFFSET {
        return Err(Error::InvalidDayOffset { day_offset });
    }
    encode_frame(FITNESS_CLASS, command, &[day_offset])
}

/// The interval length as u16 little-endian, then one f32 little-endian per interval.
pub fn decode_interval_series(payload: &[u8]) -> Result<IntervalSeries, Error> {
    let Some((header, values)) = payload.split_first_chunk::<INTERVAL_HEADER_LENGTH>() else {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum: INTERVAL_HEADER_LENGTH,
        });
    };
    let interval_minutes = u16::from_le_bytes(*header);
    if interval_minutes == 0 {
        return Err(Error::InvalidInterval { interval_minutes });
    }
    if !values.len().is_multiple_of(VALUE_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: values.len(),
            record_length: VALUE_LENGTH,
        });
    }
    let (values, _) = values.as_chunks::<VALUE_LENGTH>();
    Ok(IntervalSeries {
        interval_minutes,
        values: values
            .iter()
            .map(|value| f32::from_le_bytes(*value))
            .collect(),
    })
}

/// Metres per interval from midnight; the watch truncates each to a whole metre, and a zero gives none.
pub fn distance_samples(
    day: LocalDay,
    series: &IntervalSeries,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    interval_samples(day, series, |metres| {
        let meters = metres as u32;
        (meters > 0).then_some(Measurement::Distance { meters })
    })
}

/// Kilocalories per interval from midnight, kept to hundredths; a zero gives none.
pub fn energy_samples(
    day: LocalDay,
    series: &IntervalSeries,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    interval_samples(day, series, |kilocalories| {
        let hundredths = (kilocalories * HUNDREDTHS_PER_KILOCALORIE as f32).round() as u32;
        (hundredths > 0).then(|| Measurement::ActiveEnergy {
            joules: joules_from_kilocalorie_parts(hundredths, HUNDREDTHS_PER_KILOCALORIE),
        })
    })
}

fn interval_samples(
    day: LocalDay,
    series: &IntervalSeries,
    measure: impl Fn(f32) -> Option<Measurement>,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let interval = u32::from(series.interval_minutes);
    (0..)
        .map(|index| index * interval)
        .take_while(|&minute| minute < MINUTES_PER_DAY)
        .zip(&series.values)
        .filter(|(_, value)| value.is_finite())
        .filter_map(|(minute, &value)| measure(value).map(|measurement| (minute, measurement)))
        .map(|(minute, measurement)| {
            let start = day.instant(minute).ok_or(InstantOutOfRange)?;
            let end = start.0 + interval * SECONDS_PER_MINUTE;
            Ok(Sample {
                start,
                end: UnixSeconds(end),
                measurement,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, UtcOffset};

    const NOVEMBER_29_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        offset: UtcOffset { minutes: 330 },
    };
    const MIDNIGHT: u32 = 1_795_890_600;
    const HOURLY: u16 = 60;

    fn series(values: &[f32]) -> IntervalSeries {
        IntervalSeries {
            interval_minutes: HOURLY,
            values: values.to_vec(),
        }
    }

    #[test]
    fn requests_distance_with_class_01_command_2d() {
        assert_eq!(
            distance_day_request(1),
            Ok(vec![0x01, 0x2D, 0x05, 0x00, 0x01])
        );
    }

    #[test]
    fn requests_calories_with_class_01_command_2e() {
        assert_eq!(
            calorie_day_request(0),
            Ok(vec![0x01, 0x2E, 0x05, 0x00, 0x00])
        );
    }

    #[test]
    fn rejects_a_day_older_than_six_days() {
        assert_eq!(
            distance_day_request(7),
            Err(Error::InvalidDayOffset { day_offset: 7 })
        );
    }

    #[test]
    fn decodes_the_interval_then_one_float_per_interval() {
        let payload = [0x3C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x50, 0x9A, 0x44];

        assert_eq!(decode_interval_series(&payload), Ok(series(&[0.0, 1234.5])));
    }

    #[test]
    fn rejects_a_reply_without_an_interval() {
        assert_eq!(
            decode_interval_series(&[0x3C]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn rejects_a_zero_minute_interval() {
        assert_eq!(
            decode_interval_series(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x00]),
            Err(Error::InvalidInterval {
                interval_minutes: 0
            })
        );
    }

    #[test]
    fn rejects_a_reply_that_splits_a_float() {
        assert_eq!(
            decode_interval_series(&[0x3C, 0x00, 0x00, 0x00, 0x00]),
            Err(Error::InvalidRecordLength {
                length: 3,
                record_length: 4
            })
        );
    }

    #[test]
    fn truncates_metres_and_places_each_interval_from_midnight() {
        assert_eq!(
            distance_samples(NOVEMBER_29_2026_IN_INDIA, &series(&[0.0, 1234.5])),
            Ok(vec![Sample {
                start: UnixSeconds(MIDNIGHT + 3_600),
                end: UnixSeconds(MIDNIGHT + 7_200),
                measurement: Measurement::Distance { meters: 1234 },
            }])
        );
    }

    #[test]
    fn skips_a_negative_or_missing_distance() {
        assert_eq!(
            distance_samples(NOVEMBER_29_2026_IN_INDIA, &series(&[-1.0, f32::NAN])),
            Ok(Vec::new())
        );
    }

    #[test]
    fn converts_kilocalories_to_joules() {
        assert_eq!(
            energy_samples(NOVEMBER_29_2026_IN_INDIA, &series(&[12.5, 0.25])).map(|samples| {
                samples
                    .iter()
                    .map(|sample| sample.measurement)
                    .collect::<Vec<_>>()
            }),
            Ok(vec![
                Measurement::ActiveEnergy { joules: 52_300 },
                Measurement::ActiveEnergy { joules: 1_046 },
            ])
        );
    }

    #[test]
    fn drops_intervals_past_the_end_of_the_day() {
        let long_series = IntervalSeries {
            interval_minutes: 720,
            values: vec![5.0, 6.0, 7.0],
        };

        assert_eq!(
            distance_samples(NOVEMBER_29_2026_IN_INDIA, &long_series).map(|samples| samples.len()),
            Ok(2)
        );
    }
}
