use super::{Readings, Series, Sleep, Temperature};
use crate::readings::{InstantOutOfRange, Measurement, Sample, joules_from_calories};
use crate::time::UnixSeconds;

const LOWEST_STRESS_SCORE: u32 = 1;
const HIGHEST_STRESS_SCORE: u32 = 100;
const LOWEST_SKIN_DECI_CELSIUS: u16 = 250;
const HIGHEST_SKIN_DECI_CELSIUS: u16 = 450;

/// Item `i` covers `[i × interval, (i + 1) × interval)`; without an interval the items have no time.
pub(crate) fn step_samples(
    series: &Series,
    midnight: i64,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    series_samples(series, midnight, Measurement::StepCount)
}

/// The same layout as steps, for any series whose items are a count per interval.
pub(crate) fn series_samples(
    series: &Series,
    midnight: i64,
    measurement: fn(u32) -> Measurement,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let interval = i64::from(series.interval_seconds);
    if interval == 0 {
        return Ok(Vec::new());
    }
    (0..)
        .zip(&series.items)
        .map(|(index, &value)| span(midnight + index * interval, interval, measurement(value)))
        .collect()
}

/// The same layout as steps, with `deci_celsius` giving each raw item's scale (`None` for no reading); a value
/// outside 25 to 45 °C is no reading either, so a wrong scale drops readings rather than inventing them.
pub(crate) fn temperature_samples(
    temperature: &Temperature,
    midnight: i64,
    deci_celsius: fn(i32) -> Option<i32>,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let interval = i64::from(temperature.summary.interval_seconds);
    if interval == 0 {
        return Ok(Vec::new());
    }
    (0..)
        .zip(&temperature.items)
        .filter_map(|(index, &raw)| {
            deci_celsius(raw)
                .and_then(skin_temperature)
                .map(|measurement| span(midnight + index * interval, interval, measurement))
        })
        .collect()
}

fn skin_temperature(deci_celsius: i32) -> Option<Measurement> {
    u16::try_from(deci_celsius)
        .ok()
        .filter(|deci_celsius| {
            (LOWEST_SKIN_DECI_CELSIUS..=HIGHEST_SKIN_DECI_CELSIUS).contains(deci_celsius)
        })
        .map(|deci_celsius| Measurement::SkinTemperature { deci_celsius })
}

/// Calories per interval as energy of unstated kind; an interval with none burned gives no sample.
pub(crate) fn energy_samples(
    series: &Series,
    midnight: i64,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let samples = series_samples(series, midnight, energy_burned)?;
    Ok(samples
        .into_iter()
        .filter(|sample| sample.measurement != energy_burned(0))
        .collect())
}

fn energy_burned(calories: u32) -> Measurement {
    Measurement::EnergyBurned {
        joules: joules_from_calories(calories),
    }
}

/// Each reading lasts one interval from its offset; a value above 255 yields no sample.
pub(crate) fn reading_samples(
    readings: &Readings,
    midnight: i64,
    measurement: fn(u8) -> Measurement,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let interval = i64::from(readings.summary.interval_seconds);
    readings
        .items
        .iter()
        .filter_map(|reading| {
            u8::try_from(reading.value).ok().map(|value| {
                span(
                    midnight + i64::from(reading.offset_seconds),
                    interval,
                    measurement(value),
                )
            })
        })
        .collect()
}

/// A score outside 1 to 100 is not a score; 0 means no reading.
pub(crate) fn stress_samples(
    readings: &Readings,
    midnight: i64,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let is_score = |value: u32| (LOWEST_STRESS_SCORE..=HIGHEST_STRESS_SCORE).contains(&value);
    let scored = Readings {
        summary: readings.summary,
        items: readings
            .items
            .iter()
            .filter(|reading| is_score(reading.value))
            .copied()
            .collect(),
    };
    reading_samples(&scored, midnight, stress_measurement)
}

fn stress_measurement(score: u8) -> Measurement {
    Measurement::Stress { score }
}

pub(crate) fn heart_rate_measurement(bpm: u8) -> Measurement {
    Measurement::HeartRate { bpm }
}

pub(crate) fn oxygen_measurement(percent: u8) -> Measurement {
    Measurement::OxygenSaturation { percent }
}

/// Segments follow each other from the sleep's start; an empty segment yields no sample.
pub(crate) fn sleep_samples(sleep: &Sleep) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut start = i64::from(sleep.start.0);
    let mut samples = Vec::new();
    for segment in sleep.segments.iter() {
        let duration = i64::from(segment.duration_seconds);
        if duration > 0 {
            samples.push(span(start, duration, Measurement::Sleep(segment.stage))?);
        }
        start += duration;
    }
    Ok(samples)
}

fn span(start: i64, length: i64, measurement: Measurement) -> Result<Sample, InstantOutOfRange> {
    Ok(Sample {
        start: instant(start)?,
        end: instant(start + length)?,
        measurement,
    })
}

fn instant(seconds: i64) -> Result<UnixSeconds, InstantOutOfRange> {
    u32::try_from(seconds)
        .map(UnixSeconds)
        .map_err(|_| InstantOutOfRange)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIDNIGHT_IN_INDIA: i64 = 1_795_890_600;

    #[test]
    fn gives_each_nonzero_calorie_item_as_joules_over_its_interval() {
        let calories = Series {
            interval_seconds: 300,
            total: 7_500,
            items: vec![0, 1_000, 2_150, 500],
        };

        assert_eq!(
            energy_samples(&calories, MIDNIGHT_IN_INDIA),
            Ok(vec![
                energy(MIDNIGHT_IN_INDIA + 300, 4_184),
                energy(MIDNIGHT_IN_INDIA + 600, 8_996),
                energy(MIDNIGHT_IN_INDIA + 900, 2_092),
            ])
        );
    }

    #[test]
    fn gives_calories_without_an_interval_no_time() {
        let calories = Series {
            interval_seconds: 0,
            total: 10,
            items: vec![10],
        };

        assert_eq!(energy_samples(&calories, MIDNIGHT_IN_INDIA), Ok(vec![]));
    }

    fn energy(start: i64, joules: u32) -> Sample {
        let start = u32::try_from(start).unwrap_or(0);
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + 300),
            measurement: Measurement::EnergyBurned { joules },
        }
    }

    #[test]
    fn gives_steps_without_an_interval_no_time() {
        let steps = Series {
            interval_seconds: 0,
            total: 10,
            items: vec![10],
        };

        assert_eq!(step_samples(&steps, MIDNIGHT_IN_INDIA), Ok(vec![]));
    }

    #[test]
    fn rejects_a_sample_past_2106() {
        let steps = Series {
            interval_seconds: 300,
            total: 10,
            items: vec![10],
        };

        assert_eq!(
            step_samples(&steps, i64::from(u32::MAX)),
            Err(InstantOutOfRange)
        );
    }
}
