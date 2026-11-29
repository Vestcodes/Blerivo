use crate::time::UnixSeconds;

/// One workout; `sport_type` is the vendor's code (1 outdoor run, 2 outdoor walk, ...) and `zone` the
/// time zone as the protocol records it.
#[derive(Debug, Clone, PartialEq)]
pub struct SportRecord<Zone> {
    pub session_id: u32,
    pub sport_type: u32,
    pub zone: Zone,
    pub start: UnixSeconds,
    pub end: UnixSeconds,
    pub duration_seconds: u32,
    pub totals: SportTotals,
    pub heart_rate: SportHeartRate,
    pub pace: SportPace,
    pub curve: SportCurve,
}

/// Calories in cal (1000 to a kcal); distance in metres only by inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SportTotals {
    pub calories_cal: u32,
    pub distance_m: u32,
    pub steps: u32,
}

/// Six zone durations; the vendor app adds the first two as warm-up, then fat burn, aerobic, anaerobic, extreme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SportHeartRate {
    pub max_bpm: u32,
    pub min_bpm: u32,
    pub average_bpm: u32,
    pub zone_seconds: Vec<u32>,
}

/// Values whose units the facts do not state.
#[derive(Debug, Clone, PartialEq)]
pub struct SportPace {
    pub step_frequency: u32,
    pub stride: u32,
    pub average_speed: f32,
    pub average_pace: u32,
    pub per_km: Vec<u32>,
}

/// Points `interval` apart, a unit the facts do not state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SportCurve {
    pub interval: u32,
    pub points: Vec<CurvePoint>,
}

/// On Noise_Wear a heart rate of 0 means no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurvePoint {
    pub heart_rate_bpm: i32,
    pub pace: i32,
}

/// A result with the session id of the record before it only adds curve points to that record.
pub fn merge_sport_records<Zone>(records: Vec<SportRecord<Zone>>) -> Vec<SportRecord<Zone>> {
    let mut merged: Vec<SportRecord<Zone>> = Vec::new();
    for record in records {
        match merged.last_mut() {
            Some(previous) if previous.session_id == record.session_id => {
                previous.curve.points.extend(record.curve.points);
            }
            _ => merged.push(record),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(session_id: u32, heart_rates: &[i32]) -> SportRecord<()> {
        SportRecord {
            session_id,
            sport_type: 1,
            zone: (),
            start: UnixSeconds(0),
            end: UnixSeconds(0),
            duration_seconds: 0,
            totals: SportTotals {
                calories_cal: 0,
                distance_m: 0,
                steps: 0,
            },
            heart_rate: SportHeartRate {
                max_bpm: 0,
                min_bpm: 0,
                average_bpm: 0,
                zone_seconds: vec![],
            },
            pace: SportPace {
                step_frequency: 0,
                stride: 0,
                average_speed: 0.0,
                average_pace: 0,
                per_km: vec![],
            },
            curve: SportCurve {
                interval: 60,
                points: heart_rates
                    .iter()
                    .map(|&heart_rate_bpm| CurvePoint {
                        heart_rate_bpm,
                        pace: 0,
                    })
                    .collect(),
            },
        }
    }

    #[test]
    fn adds_a_continuation_to_the_record_before_it() {
        let merged = merge_sport_records(vec![record(7, &[120, 0]), record(7, &[130])]);

        assert_eq!(merged, vec![record(7, &[120, 0, 130])]);
    }

    #[test]
    fn keeps_records_of_other_sessions_apart() {
        assert_eq!(
            merge_sport_records(vec![record(7, &[120]), record(8, &[130])]).len(),
            2
        );
    }
}
