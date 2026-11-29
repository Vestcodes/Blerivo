use super::commands::SleepAlgorithm;
use super::records::{DeviceTime, SleepMode, SleepPoint};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SleepStage};
use crate::time::UtcOffset;

const MOVEMENT_RESCORE: SleepAlgorithm = SleepAlgorithm(0);
const SECONDS_PER_DAY: u64 = 86_400;
const NOON_TO_MIDNIGHT_SECONDS: u64 = 43_200;
const FEWEST_POINTS: usize = 2;
const NIGHT_BREAKING_GAP_SECONDS: u32 = 14_400;
const QUARTER_HOUR_SECONDS: u32 = 900;
const SHORT_GAP_SECONDS: u32 = 840;
const LONG_GAP_SECONDS: u32 = 960;
const MOST_STRONG_MOVES_ASLEEP: u8 = 2;
const MOST_SOFT_MOVES_DEEP: u8 = 2;
const MOST_SOFT_MOVES_LIGHT: u8 = 25;
const LAST_POINT_SECONDS: u32 = 60;

/// A stage from `at` until the next scored point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScoredPoint {
    at: DeviceTime,
    stage: SleepStage,
}

/// Scores each noon-to-noon night as boAt does; each stage lasts until the next and the last one a minute.
pub fn sleep_samples(
    points: &[SleepPoint],
    algorithm: SleepAlgorithm,
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut samples = Vec::new();
    for night in nights(points) {
        samples.extend(scored_samples(&score(&night, algorithm), offset)?);
    }
    Ok(samples)
}

/// Points sorted by time, split at local noon.
fn nights(points: &[SleepPoint]) -> Vec<Vec<SleepPoint>> {
    let mut sorted = points.to_vec();
    sorted.sort_by_key(|point| point.at);
    sorted
        .chunk_by(|earlier, later| night_of(earlier.at) == night_of(later.at))
        .map(<[SleepPoint]>::to_vec)
        .collect()
}

/// Days from 2000-01-01 to the morning that ends the night holding `at`.
fn night_of(at: DeviceTime) -> u64 {
    (u64::from(at.0) + NOON_TO_MIDNIGHT_SECONDS) / SECONDS_PER_DAY
}

fn score(night: &[SleepPoint], algorithm: SleepAlgorithm) -> Vec<ScoredPoint> {
    let kept = kept_points(night);
    match algorithm {
        MOVEMENT_RESCORE => MovementScore::of(kept),
        _ => watch_stages(kept),
    }
}

/// The points from the last start, or none for a night of one point or with a gap of four hours or more.
fn kept_points(night: &[SleepPoint]) -> &[SleepPoint] {
    if night.len() < FEWEST_POINTS {
        return &[];
    }
    let last_start = night
        .iter()
        .rposition(|point| point.mode == SleepMode::Start)
        .unwrap_or(0);
    let kept = &night[last_start..];
    let breaks_the_night = kept
        .windows(2)
        .any(|pair| seconds_between(pair[0].at, pair[1].at) >= NIGHT_BREAKING_GAP_SECONDS);
    if breaks_the_night { &[] } else { kept }
}

/// Watches that score their own sleep: their stages as sent, the last one held until an end.
fn watch_stages(kept: &[SleepPoint]) -> Vec<ScoredPoint> {
    let mut scored: Vec<ScoredPoint> = Vec::new();
    for point in kept {
        match point.mode {
            SleepMode::Deep => scored.push(scored_at(point.at, SleepStage::Deep)),
            SleepMode::Light => scored.push(scored_at(point.at, SleepStage::Light)),
            SleepMode::Awake => scored.push(scored_at(point.at, SleepStage::Awake)),
            SleepMode::End => {
                if let Some(last) = scored.last() {
                    scored.push(scored_at(point.at, last.stage));
                }
            }
            _ => {}
        }
    }
    scored
}

/// The SDK's re-score from soft and strong movement counts for sleep algorithm 0.
#[derive(Default)]
struct MovementScore {
    scored: Vec<ScoredPoint>,
}

impl MovementScore {
    fn of(kept: &[SleepPoint]) -> Vec<ScoredPoint> {
        let mut score = MovementScore::default();
        for (index, point) in kept.iter().enumerate() {
            match point.mode {
                SleepMode::Start => score.start(point.at, kept.get(index + 1)),
                SleepMode::Awake => score.add_unless_last_is(point.at, SleepStage::Awake),
                SleepMode::Light => score.light(point),
                SleepMode::Deep => score.deep(point),
                _ => {}
            }
        }
        let opens_with_start = kept
            .first()
            .is_some_and(|first| first.mode == SleepMode::Start);
        if !opens_with_start {
            score.open_without_start();
        }
        score.scored
    }

    /// A start opens as light, then deep a quarter hour on when the next point is further away.
    fn start(&mut self, at: DeviceTime, next: Option<&SleepPoint>) {
        self.scored.push(scored_at(at, SleepStage::Light));
        if next.is_some_and(|next| seconds_between(at, next.at) > QUARTER_HOUR_SECONDS) {
            self.scored
                .push(scored_at(after(at, QUARTER_HOUR_SECONDS), SleepStage::Deep));
        }
    }

    fn light(&mut self, point: &SleepPoint) {
        let restless =
            point.strong > MOST_STRONG_MOVES_ASLEEP || point.soft > MOST_SOFT_MOVES_LIGHT;
        if restless {
            self.restage_last_quarter_hour(point.at, SleepStage::Awake);
        } else {
            self.add_unless_last_is(point.at, SleepStage::Light);
        }
    }

    fn deep(&mut self, point: &SleepPoint) {
        if point.strong > MOST_STRONG_MOVES_ASLEEP {
            self.wake_from_deep(point.at);
        } else if point.soft > MOST_SOFT_MOVES_DEEP {
            self.restage_last_quarter_hour(point.at, SleepStage::Light);
        } else if self.surfaces_from_deep(point.at) {
            self.scored.push(scored_at(point.at, SleepStage::Light));
        } else {
            self.add_unless_last_is(point.at, SleepStage::Deep);
        }
    }

    /// Adds the stage a quarter hour back after a long gap, or restages the last point after a short one.
    fn restage_last_quarter_hour(&mut self, at: DeviceTime, stage: SleepStage) {
        match self.gap_to(at) {
            Some(gap) if gap <= QUARTER_HOUR_SECONDS => self.restage_last(stage),
            _ => self
                .scored
                .push(scored_at(before(at, QUARTER_HOUR_SECONDS), stage)),
        }
    }

    fn wake_from_deep(&mut self, at: DeviceTime) {
        match self.gap_to(at) {
            Some(gap) if gap <= SHORT_GAP_SECONDS => self.restage_last(SleepStage::Awake),
            Some(gap) if gap <= LONG_GAP_SECONDS => {
                self.scored.push(scored_at(at, SleepStage::Awake));
            }
            _ => self.scored.push(scored_at(
                before(at, QUARTER_HOUR_SECONDS),
                SleepStage::Awake,
            )),
        }
    }

    /// Quiet deep more than 840 s after a deep point, or after a light point that followed deep, counts as light.
    fn surfaces_from_deep(&self, at: DeviceTime) -> bool {
        let long_gap = self.gap_to(at).is_some_and(|gap| gap > SHORT_GAP_SECONDS);
        let stages: Vec<SleepStage> = self.scored.iter().map(|point| point.stage).collect();
        let after_deep = matches!(stages.as_slice(), [.., SleepStage::Deep]);
        let after_deep_then_light = matches!(
            stages.as_slice(),
            [_, .., SleepStage::Deep, SleepStage::Light]
        );
        long_gap && (after_deep || after_deep_then_light)
    }

    /// With no start the first point opens the night as light, followed by deep a quarter hour on.
    fn open_without_start(&mut self) {
        let Some(first) = self.scored.first_mut() else {
            return;
        };
        first.stage = SleepStage::Light;
        let first_at = first.at;
        let quiet_quarter_hour = self
            .scored
            .get(1)
            .is_some_and(|second| seconds_between(first_at, second.at) > QUARTER_HOUR_SECONDS);
        if quiet_quarter_hour {
            self.scored.insert(
                1,
                scored_at(after(first_at, QUARTER_HOUR_SECONDS), SleepStage::Deep),
            );
        }
    }

    fn add_unless_last_is(&mut self, at: DeviceTime, stage: SleepStage) {
        if self.scored.last().is_some_and(|last| last.stage == stage) {
            return;
        }
        self.scored.push(scored_at(at, stage));
    }

    fn restage_last(&mut self, stage: SleepStage) {
        if let Some(last) = self.scored.last_mut() {
            last.stage = stage;
        }
    }

    fn gap_to(&self, at: DeviceTime) -> Option<u32> {
        self.scored.last().map(|last| seconds_between(last.at, at))
    }
}

fn scored_samples(
    scored: &[ScoredPoint],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    scored
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let end = scored
                .get(index + 1)
                .map_or(after(point.at, LAST_POINT_SECONDS), |next| next.at);
            Ok(Sample {
                start: point.at.instant(offset).ok_or(InstantOutOfRange)?,
                end: end.instant(offset).ok_or(InstantOutOfRange)?,
                measurement: Measurement::Sleep(point.stage),
            })
        })
        .collect()
}

fn scored_at(at: DeviceTime, stage: SleepStage) -> ScoredPoint {
    ScoredPoint { at, stage }
}

fn seconds_between(earlier: DeviceTime, later: DeviceTime) -> u32 {
    later.0.saturating_sub(earlier.0)
}

fn before(at: DeviceTime, seconds: u32) -> DeviceTime {
    DeviceTime(at.0.saturating_sub(seconds))
}

fn after(at: DeviceTime, seconds: u32) -> DeviceTime {
    DeviceTime(at.0.saturating_add(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;
    use SleepMode::{End, Rem, Start};
    use SleepStage::{Awake, Deep, Light};

    const NOVEMBER_28_2026_23_00_LOCAL: u32 = 849_222_000;
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn moving(seconds: u32, mode: SleepMode, soft: u8, strong: u8) -> SleepPoint {
        SleepPoint {
            at: DeviceTime(NOVEMBER_28_2026_23_00_LOCAL + seconds),
            mode,
            soft,
            strong,
        }
    }

    fn still(seconds: u32, mode: SleepMode) -> SleepPoint {
        moving(seconds, mode, 0, 0)
    }

    fn scored_with(algorithm: u8, points: &[SleepPoint]) -> Vec<(u32, SleepStage)> {
        score(points, SleepAlgorithm(algorithm))
            .iter()
            .map(|point| (point.at.0 - NOVEMBER_28_2026_23_00_LOCAL, point.stage))
            .collect()
    }

    fn rescored(points: &[SleepPoint]) -> Vec<(u32, SleepStage)> {
        scored_with(0, points)
    }

    #[test]
    fn opens_a_start_as_light_with_deep_a_quarter_hour_on() {
        let points = [still(0, Start), still(1_800, SleepMode::Awake)];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (900, Deep), (1_800, Awake)]
        );
    }

    #[test]
    fn adds_no_deep_when_the_point_after_the_start_is_a_quarter_hour_away() {
        let points = [still(0, Start), still(900, SleepMode::Awake)];

        assert_eq!(rescored(&points), vec![(0, Light), (900, Awake)]);
    }

    #[test]
    fn keeps_light_with_25_soft_moves() {
        let points = [
            still(0, Start),
            still(300, SleepMode::Awake),
            moving(600, SleepMode::Light, 25, 0),
        ];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (300, Awake), (600, Light)]
        );
    }

    #[test]
    fn keeps_light_with_2_strong_moves() {
        let points = [
            still(0, Start),
            still(300, SleepMode::Awake),
            moving(600, SleepMode::Light, 0, 2),
        ];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (300, Awake), (600, Light)]
        );
    }

    #[test]
    fn wakes_the_last_point_for_light_with_26_soft_moves_within_a_quarter_hour() {
        let points = [still(0, Start), moving(600, SleepMode::Light, 26, 0)];

        assert_eq!(rescored(&points), vec![(0, Awake)]);
    }

    #[test]
    fn adds_awake_a_quarter_hour_back_for_light_with_3_strong_moves_after_a_long_gap() {
        let points = [
            still(0, Start),
            still(300, SleepMode::Light),
            moving(1_300, SleepMode::Light, 0, 3),
        ];

        assert_eq!(rescored(&points), vec![(0, Light), (400, Awake)]);
    }

    #[test]
    fn wakes_the_last_point_for_restless_deep_840_s_on() {
        let points = [still(0, Start), moving(840, SleepMode::Deep, 0, 3)];

        assert_eq!(rescored(&points), vec![(0, Awake)]);
    }

    #[test]
    fn adds_awake_at_restless_deep_841_s_on() {
        let points = [still(0, Start), moving(841, SleepMode::Deep, 0, 3)];

        assert_eq!(rescored(&points), vec![(0, Light), (841, Awake)]);
    }

    #[test]
    fn adds_awake_at_restless_deep_960_s_on() {
        let points = [
            still(0, Start),
            still(300, SleepMode::Light),
            moving(960, SleepMode::Deep, 0, 3),
        ];

        assert_eq!(rescored(&points), vec![(0, Light), (960, Awake)]);
    }

    #[test]
    fn adds_awake_a_quarter_hour_back_for_restless_deep_961_s_on() {
        let points = [
            still(0, Start),
            still(300, SleepMode::Light),
            moving(961, SleepMode::Deep, 0, 3),
        ];

        assert_eq!(rescored(&points), vec![(0, Light), (61, Awake)]);
    }

    #[test]
    fn keeps_deep_with_2_strong_moves() {
        let points = [
            still(0, Start),
            still(300, SleepMode::Awake),
            moving(600, SleepMode::Deep, 0, 2),
        ];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (300, Awake), (600, Deep)]
        );
    }

    #[test]
    fn keeps_deep_with_2_soft_moves() {
        let points = [
            still(0, Start),
            still(300, SleepMode::Awake),
            moving(1_200, SleepMode::Deep, 2, 0),
        ];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (300, Awake), (1_200, Deep)]
        );
    }

    #[test]
    fn turns_the_last_point_light_for_deep_with_3_soft_moves_a_quarter_hour_on() {
        let points = [
            still(0, Start),
            still(300, SleepMode::Awake),
            moving(1_200, SleepMode::Deep, 3, 0),
        ];

        assert_eq!(rescored(&points), vec![(0, Light), (300, Light)]);
    }

    #[test]
    fn adds_light_a_quarter_hour_back_for_deep_with_3_soft_moves_after_a_longer_gap() {
        let points = [
            still(0, Start),
            still(300, SleepMode::Awake),
            moving(1_201, SleepMode::Deep, 3, 0),
        ];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (300, Awake), (301, Light)]
        );
    }

    #[test]
    fn surfaces_to_light_at_deep_841_s_after_deep() {
        let points = [
            still(0, Start),
            still(600, SleepMode::Deep),
            still(1_441, SleepMode::Deep),
        ];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (600, Deep), (1_441, Light)]
        );
    }

    #[test]
    fn stays_deep_at_deep_840_s_after_deep() {
        let points = [
            still(0, Start),
            still(600, SleepMode::Deep),
            still(1_440, SleepMode::Deep),
        ];

        assert_eq!(rescored(&points), vec![(0, Light), (600, Deep)]);
    }

    #[test]
    fn surfaces_to_light_again_at_deep_after_deep_then_light() {
        let points = [
            still(0, Start),
            still(1_800, SleepMode::Light),
            still(2_641, SleepMode::Deep),
        ];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (900, Deep), (1_800, Light), (2_641, Light)]
        );
    }

    #[test]
    fn stays_deep_after_deep_then_light_as_the_only_two_points() {
        let points = [
            still(0, SleepMode::Deep),
            still(300, SleepMode::Light),
            still(1_200, SleepMode::Deep),
        ];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (300, Light), (1_200, Deep)]
        );
    }

    #[test]
    fn adds_awake_once_for_two_awake_points() {
        let points = [
            still(0, Start),
            still(600, SleepMode::Awake),
            still(1_200, SleepMode::Awake),
        ];

        assert_eq!(rescored(&points), vec![(0, Light), (600, Awake)]);
    }

    #[test]
    fn opens_a_night_without_a_start_as_light_with_deep_a_quarter_hour_on() {
        let points = [still(0, SleepMode::Deep), still(1_200, SleepMode::Light)];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (900, Deep), (1_200, Light)]
        );
    }

    #[test]
    fn adds_no_deep_without_a_start_when_the_second_point_is_a_quarter_hour_away() {
        let points = [still(0, SleepMode::Awake), still(900, SleepMode::Light)];

        assert_eq!(rescored(&points), vec![(0, Light), (900, Light)]);
    }

    #[test]
    fn scores_from_the_last_start() {
        let points = [
            still(0, Start),
            still(600, SleepMode::Awake),
            still(1_200, Start),
            still(1_500, SleepMode::Light),
        ];

        assert_eq!(rescored(&points), vec![(1_200, Light)]);
    }

    #[test]
    fn scores_no_night_of_one_point() {
        assert_eq!(rescored(&[still(0, Start)]), Vec::new());
    }

    #[test]
    fn drops_a_night_with_a_four_hour_gap() {
        let points = [still(0, Start), still(14_400, SleepMode::Light)];

        assert_eq!(rescored(&points), Vec::new());
    }

    #[test]
    fn keeps_a_night_whose_gaps_stay_under_four_hours() {
        let points = [still(0, Start), still(14_399, SleepMode::Light)];

        assert_eq!(
            rescored(&points),
            vec![(0, Light), (900, Deep), (14_399, Light)]
        );
    }

    #[test]
    fn keeps_the_watch_stages_from_the_last_start_and_holds_the_last_until_the_end() {
        let points = [
            still(0, SleepMode::Deep),
            still(300, Start),
            still(600, SleepMode::Light),
            still(900, Rem),
            still(1_200, SleepMode::Deep),
            still(1_500, End),
        ];

        assert_eq!(
            scored_with(1, &points),
            vec![(600, Light), (1_200, Deep), (1_500, Deep)]
        );
    }

    #[test]
    fn splits_nights_at_local_noon() {
        let points = [
            SleepPoint {
                at: DeviceTime(849_182_399),
                ..still(0, SleepMode::Light)
            },
            SleepPoint {
                at: DeviceTime(849_182_400),
                ..still(0, SleepMode::Light)
            },
        ];

        assert_eq!(
            sleep_samples(&points, SleepAlgorithm(0), INDIA),
            Ok(Vec::new())
        );
    }

    #[test]
    fn scores_a_night_across_midnight_in_time_order_with_a_last_minute() {
        let points = [still(7_200, SleepMode::Light), still(0, Start)];
        let sleep = |start, end, stage| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        };

        assert_eq!(
            sleep_samples(&points, SleepAlgorithm(0), INDIA),
            Ok(vec![
                sleep(1_795_887_000, 1_795_887_900, Light),
                sleep(1_795_887_900, 1_795_894_200, Deep),
                sleep(1_795_894_200, 1_795_894_260, Light),
            ])
        );
    }

    #[test]
    fn rejects_a_night_past_2106() {
        let late = |at, mode| SleepPoint {
            at: DeviceTime(at),
            ..still(0, mode)
        };
        let points = [
            late(u32::MAX - 600, Start),
            late(u32::MAX, SleepMode::Light),
        ];

        assert_eq!(
            sleep_samples(&points, SleepAlgorithm(0), INDIA),
            Err(InstantOutOfRange)
        );
    }
}
