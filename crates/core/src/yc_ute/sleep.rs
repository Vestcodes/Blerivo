use std::mem::take;

use super::features::{EB_STEPS_AND_EC_SLEEP, SECTIONS_SLEEP};
use super::frame::{DATE_LENGTH, date_at, require_length, u16_at, unexpected};
use super::history::history_request;
use super::{Command, Error, FeatureBits};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SleepStage};
use crate::time::{LocalDate, LocalDateTime, LocalDay, MinuteOfDay, UtcOffset};

const SECTIONS_SLEEP_COMMAND: u8 = 0x31;
const SECTIONS_SEGMENTS: u8 = 0x32;
const CYWEE_SLEEP: u8 = 0xEC;
const LEGACY_SLEEP: u8 = 0xB3;
const NIGHT_HEADER: u8 = 0x01;
const SECTIONS_END: u8 = 0x02;
const CYWEE_SEGMENTS: u8 = 0x02;
const CYWEE_END: u8 = 0x03;
const REQUEST: u8 = 0xFA;
const LEGACY_START_HOUR: u8 = 18;
const HEADER_DATE_OFFSET: usize = 2;
const SEGMENT_LENGTH: usize = 6;
const SEGMENT_HOUR_OFFSET: usize = 0;
const SEGMENT_MINUTE_OFFSET: usize = 1;
const SEGMENT_STAGE_OFFSET: usize = 2;
const SEGMENT_MINUTES_OFFSET: usize = 4;
const SECTION_END_STAGE: u8 = 0xFF;
const DEEP_STAGE: u8 = 1;
const LAST_HOUR: u8 = 23;
const LAST_MINUTE: u8 = 59;
const NOON: MinuteOfDay = MinuteOfDay(720);

/// The sleep layout the feature bits pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepFormat {
    /// b3 fa; the vendor SDK has no parser for its replies.
    Legacy,
    /// 31 01 night headers with 32 segment frames.
    Sections,
    /// ec 01 night headers with ec 02 segments, naps and REM.
    Cywee,
}

impl From<&FeatureBits> for SleepFormat {
    fn from(features: &FeatureBits) -> Self {
        if features.has(EB_STEPS_AND_EC_SLEEP) {
            SleepFormat::Cywee
        } else if features.has(SECTIONS_SLEEP) {
            SleepFormat::Sections
        } else {
            SleepFormat::Legacy
        }
    }
}

/// 31 01 and ec 01 take no date; the legacy b3 fa sends 18:00 on `first_evening` when the watch takes a start.
pub fn sleep_history_request(features: &FeatureBits, first_evening: LocalDate) -> Command {
    match SleepFormat::from(features) {
        SleepFormat::Cywee => Command::main(vec![CYWEE_SLEEP, NIGHT_HEADER]),
        SleepFormat::Sections => Command::main(vec![SECTIONS_SLEEP_COMMAND, NIGHT_HEADER]),
        SleepFormat::Legacy => Command::main(history_request(
            features,
            &[LEGACY_SLEEP, REQUEST],
            evening_start(first_evening),
        )),
    }
}

fn evening_start(date: LocalDate) -> LocalDateTime {
    LocalDateTime {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: LEGACY_START_HOUR,
        minute: 0,
        second: 0,
    }
}

/// One night, dated by the morning it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepNight {
    pub date: LocalDate,
    /// The Cywee layout splits naps into their own sections; the Sections layout sends one.
    pub sections: Vec<Vec<SleepSegment>>,
}

/// A stage that starts at a wall-clock minute; it may run past midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSegment {
    pub starts_at: MinuteOfDay,
    pub minutes: u16,
    pub stage: SleepStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SleepReply {
    Sections,
    Cywee,
}

#[derive(Debug)]
struct OpenNight {
    date: LocalDate,
    segment_bytes: Vec<u8>,
}

/// Joins each night's segment frames, then splits them into 6-byte segments when the night closes.
#[derive(Debug)]
pub struct SleepSync {
    reply: SleepReply,
    open: Option<OpenNight>,
    nights: Vec<SleepNight>,
}

impl SleepSync {
    /// Fails for the legacy format, whose replies are not documented.
    pub fn new(features: &FeatureBits) -> Result<Self, Error> {
        let reply = match SleepFormat::from(features) {
            SleepFormat::Legacy => return Err(Error::NoReplyLayout),
            SleepFormat::Sections => SleepReply::Sections,
            SleepFormat::Cywee => SleepReply::Cywee,
        };
        Ok(SleepSync {
            reply,
            open: None,
            nights: Vec::new(),
        })
    }

    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<SleepNight>>, Error> {
        match (self.reply, frame) {
            (SleepReply::Sections, [SECTIONS_SLEEP_COMMAND, NIGHT_HEADER, ..])
            | (SleepReply::Cywee, [CYWEE_SLEEP, NIGHT_HEADER, ..]) => {
                self.open_night(frame)?;
                Ok(None)
            }
            (SleepReply::Sections, [SECTIONS_SEGMENTS, segments @ ..])
            | (SleepReply::Cywee, [CYWEE_SLEEP, CYWEE_SEGMENTS, segments @ ..]) => {
                let night = self.open.as_mut().ok_or(Error::ContinuationWithoutStart)?;
                night.segment_bytes.extend_from_slice(segments);
                Ok(None)
            }
            (SleepReply::Sections, [SECTIONS_SLEEP_COMMAND, SECTIONS_END, ..])
            | (SleepReply::Cywee, [CYWEE_SLEEP, CYWEE_END, ..]) => {
                self.close_night()?;
                Ok(Some(take(&mut self.nights)))
            }
            _ => Err(unexpected(frame)),
        }
    }

    fn open_night(&mut self, header: &[u8]) -> Result<(), Error> {
        require_length(header, HEADER_DATE_OFFSET + DATE_LENGTH)?;
        self.close_night()?;
        self.open = Some(OpenNight {
            date: date_at(header, HEADER_DATE_OFFSET),
            segment_bytes: Vec::new(),
        });
        Ok(())
    }

    fn close_night(&mut self) -> Result<(), Error> {
        if let Some(night) = self.open.take() {
            let segments = segments(&night.segment_bytes)?;
            self.nights.push(SleepNight {
                date: night.date,
                sections: self.reply.sections(segments),
            });
        }
        Ok(())
    }
}

impl SleepReply {
    fn sections(self, segments: &[[u8; SEGMENT_LENGTH]]) -> Vec<Vec<SleepSegment>> {
        match self {
            SleepReply::Sections => vec![segments.iter().map(segment).collect()],
            SleepReply::Cywee => cywee_sections(segments),
        }
    }
}

/// Drops segments with an impossible time, then closes a section at each ff stage.
fn cywee_sections(segments: &[[u8; SEGMENT_LENGTH]]) -> Vec<Vec<SleepSegment>> {
    segments
        .iter()
        .filter(|bytes| {
            bytes[SEGMENT_HOUR_OFFSET] <= LAST_HOUR && bytes[SEGMENT_MINUTE_OFFSET] <= LAST_MINUTE
        })
        .collect::<Vec<_>>()
        .split(|bytes| bytes[SEGMENT_STAGE_OFFSET] == SECTION_END_STAGE)
        .filter(|section| !section.is_empty())
        .map(|section| section.iter().map(|bytes| cywee_segment(bytes)).collect())
        .collect()
}

/// The EC parser floors the stage byte at deep, so 00 counts as deep.
fn cywee_segment(bytes: &[u8; SEGMENT_LENGTH]) -> SleepSegment {
    SleepSegment {
        stage: sleep_stage(bytes[SEGMENT_STAGE_OFFSET].max(DEEP_STAGE)),
        ..segment(bytes)
    }
}

fn segments(bytes: &[u8]) -> Result<&[[u8; SEGMENT_LENGTH]], Error> {
    let (segments, rest) = bytes.as_chunks::<SEGMENT_LENGTH>();
    if !rest.is_empty() {
        return Err(Error::InvalidRecordLength {
            length: bytes.len(),
            record_length: SEGMENT_LENGTH,
        });
    }
    Ok(segments)
}

/// start hour, start minute, stage, unused, minutes (u16).
fn segment(bytes: &[u8; SEGMENT_LENGTH]) -> SleepSegment {
    SleepSegment {
        starts_at: MinuteOfDay::at(
            u16::from(bytes[SEGMENT_HOUR_OFFSET]),
            u16::from(bytes[SEGMENT_MINUTE_OFFSET]),
        ),
        minutes: u16_at(bytes, SEGMENT_MINUTES_OFFSET),
        stage: sleep_stage(bytes[SEGMENT_STAGE_OFFSET]),
    }
}

fn sleep_stage(code: u8) -> SleepStage {
    match code {
        1 => SleepStage::Deep,
        2 => SleepStage::Light,
        3 => SleepStage::Awake,
        4 => SleepStage::Rem,
        other => SleepStage::Unknown(other),
    }
}

/// boAt lays each section's segments end to end from its first start; later start bytes are not used.
pub fn sleep_samples(
    nights: &[SleepNight],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut samples = Vec::new();
    for night in nights {
        for section in &night.sections {
            samples.extend(section_samples(night.date, section, offset)?);
        }
    }
    Ok(samples)
}

fn section_samples(
    night: LocalDate,
    section: &[SleepSegment],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let Some(first) = section.first() else {
        return Ok(Vec::new());
    };
    let day = LocalDay {
        date: day_of(night, first.starts_at),
        offset,
    };
    let mut minute = u32::from(first.starts_at.0);
    let mut samples = Vec::with_capacity(section.len());
    for segment in section {
        let end = minute + u32::from(segment.minutes);
        samples.push(Sample {
            start: day.instant(minute).ok_or(InstantOutOfRange)?,
            end: day.instant(end).ok_or(InstantOutOfRange)?,
            measurement: Measurement::Sleep(segment.stage),
        });
        minute = end;
    }
    Ok(samples)
}

/// A start from 12:00 falls on the evening before the morning that dates the night.
fn day_of(night: LocalDate, starts_at: MinuteOfDay) -> LocalDate {
    if starts_at < NOON {
        night
    } else {
        night.days_before(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;
    use crate::yc_ute::features::DATED_HISTORY;

    const NOVEMBER_28_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 28,
    };
    const SECTIONS_HEADER: [u8; 7] = [0x31, 0x01, 0x07, 0xEA, 0x0B, 0x1D, 0x03];
    const SECTIONS_END_FRAME: [u8; 2] = [0x31, 0x02];

    fn sections_sync() -> SleepSync {
        SleepSync::new(&FeatureBits::with(&[SECTIONS_SLEEP])).unwrap()
    }

    fn light(starts_at: u16, minutes: u16) -> SleepSegment {
        SleepSegment {
            starts_at: MinuteOfDay(starts_at),
            minutes,
            stage: SleepStage::Light,
        }
    }

    #[test]
    fn picks_the_sleep_format_from_the_feature_bits() {
        let formats = [
            FeatureBits::default(),
            FeatureBits::with(&[SECTIONS_SLEEP]),
            FeatureBits::with(&[SECTIONS_SLEEP, EB_STEPS_AND_EC_SLEEP]),
        ]
        .map(|features| SleepFormat::from(&features));

        assert_eq!(
            formats,
            [
                SleepFormat::Legacy,
                SleepFormat::Sections,
                SleepFormat::Cywee
            ]
        );
    }

    #[test]
    fn requests_sections_sleep_with_31_01() {
        let features = FeatureBits::with(&[SECTIONS_SLEEP, DATED_HISTORY]);

        assert_eq!(
            sleep_history_request(&features, NOVEMBER_28_2026),
            Command::main(vec![0x31, 0x01])
        );
    }

    #[test]
    fn requests_cywee_sleep_with_ec_01() {
        let features = FeatureBits::with(&[EB_STEPS_AND_EC_SLEEP]);

        assert_eq!(
            sleep_history_request(&features, NOVEMBER_28_2026),
            Command::main(vec![0xEC, 0x01])
        );
    }

    #[test]
    fn requests_legacy_sleep_from_18_00_on_the_first_evening() {
        let features = FeatureBits::with(&[DATED_HISTORY]);

        assert_eq!(
            sleep_history_request(&features, NOVEMBER_28_2026),
            Command::main(vec![0xB3, 0xFA, 0x07, 0xEA, 0x0B, 0x1C, 0x12, 0x00])
        );
    }

    #[test]
    fn requests_legacy_sleep_without_a_date() {
        assert_eq!(
            sleep_history_request(&FeatureBits::default(), NOVEMBER_28_2026),
            Command::main(vec![0xB3, 0xFA])
        );
    }

    #[test]
    fn refuses_to_sync_the_legacy_format() {
        assert_eq!(
            SleepSync::new(&FeatureBits::default()).err(),
            Some(Error::NoReplyLayout)
        );
    }

    #[test]
    fn joins_segments_split_across_32_frames() {
        let mut sync = sections_sync();
        let frames: [&[u8]; 3] = [
            &SECTIONS_HEADER,
            &[
                0x32, 0x17, 0x0A, 0x02, 0x00, 0x00, 0x32, 0x00, 0x00, 0x01, 0x00,
            ],
            &[0x32, 0x00, 0x5A, 0x01, 0x1E, 0x04, 0x00, 0x00, 0x14],
        ];
        for frame in frames {
            sync.push(frame).unwrap();
        }

        assert_eq!(
            sync.push(&SECTIONS_END_FRAME),
            Ok(Some(vec![SleepNight {
                date: LocalDate {
                    day: 29,
                    ..NOVEMBER_28_2026
                },
                sections: vec![vec![
                    light(1_390, 50),
                    SleepSegment {
                        starts_at: MinuteOfDay(0),
                        minutes: 90,
                        stage: SleepStage::Deep
                    },
                    SleepSegment {
                        starts_at: MinuteOfDay(90),
                        minutes: 20,
                        stage: SleepStage::Rem
                    },
                ]],
            }]))
        );
    }

    #[test]
    fn closes_a_night_when_the_next_header_arrives() {
        let mut sync = sections_sync();
        let segment = [0x32, 0x17, 0x0A, 0x02, 0x00, 0x00, 0x32];
        for frame in [&SECTIONS_HEADER[..], &segment, &SECTIONS_HEADER, &segment] {
            sync.push(frame).unwrap();
        }
        let nights = sync.push(&SECTIONS_END_FRAME).unwrap().unwrap();

        assert_eq!(nights.len(), 2);
    }

    #[test]
    fn ends_sections_sleep_on_an_end_frame_with_a_trailing_byte() {
        let mut sync = sections_sync();
        sync.push(&SECTIONS_HEADER).unwrap();

        assert_eq!(
            sync.push(&[0x31, 0x02, 0x00])
                .unwrap()
                .map(|nights| nights.len()),
            Some(1)
        );
    }

    #[test]
    fn ends_cywee_sleep_on_an_end_frame_with_a_trailing_byte() {
        let mut sync = SleepSync::new(&FeatureBits::with(&[EB_STEPS_AND_EC_SLEEP])).unwrap();
        sync.push(&[0xEC, 0x01, 0x07, 0xEA, 0x0B, 0x1D, 0x02])
            .unwrap();

        assert_eq!(
            sync.push(&[0xEC, 0x03, 0x00])
                .unwrap()
                .map(|nights| nights.len()),
            Some(1)
        );
    }

    #[test]
    fn splits_cywee_naps_at_ff_and_drops_impossible_times() {
        let mut sync = SleepSync::new(&FeatureBits::with(&[EB_STEPS_AND_EC_SLEEP])).unwrap();
        let segments = [
            0xEC, 0x02, 0x16, 0x00, 0x02, 0x00, 0x00, 0x3C, 0x17, 0x00, 0x03, 0x00, 0x00, 0x05,
            0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x18, 0x00, 0x02, 0x00, 0x00, 0x1E, 0x0D, 0x00,
            0x02, 0x00, 0x00, 0x28,
        ];
        for frame in [&[0xEC, 0x01, 0x07, 0xEA, 0x0B, 0x1D, 0x02][..], &segments] {
            sync.push(frame).unwrap();
        }
        let nights = sync.push(&[0xEC, 0x03]).unwrap().unwrap();

        assert_eq!(
            nights[0].sections,
            vec![
                vec![
                    light(1_320, 60),
                    SleepSegment {
                        starts_at: MinuteOfDay(1_380),
                        minutes: 5,
                        stage: SleepStage::Awake
                    }
                ],
                vec![light(780, 40)],
            ]
        );
    }

    #[test]
    fn counts_a_cywee_stage_00_as_deep() {
        let mut sync = SleepSync::new(&FeatureBits::with(&[EB_STEPS_AND_EC_SLEEP])).unwrap();
        let segment = [0xEC, 0x02, 0x01, 0x00, 0x00, 0x00, 0x00, 0x1E];
        for frame in [&[0xEC, 0x01, 0x07, 0xEA, 0x0B, 0x1D, 0x01][..], &segment] {
            sync.push(frame).unwrap();
        }
        let nights = sync.push(&[0xEC, 0x03]).unwrap().unwrap();

        assert_eq!(nights[0].sections[0][0].stage, SleepStage::Deep);
    }

    #[test]
    fn maps_every_documented_stage_code() {
        let stages: Vec<SleepStage> = (1..=5).map(sleep_stage).collect();

        assert_eq!(
            stages,
            vec![
                SleepStage::Deep,
                SleepStage::Light,
                SleepStage::Awake,
                SleepStage::Rem,
                SleepStage::Unknown(5)
            ]
        );
    }

    #[test]
    fn rejects_segments_before_a_night_header() {
        assert_eq!(
            sections_sync().push(&[0x32, 0x17]),
            Err(Error::ContinuationWithoutStart)
        );
    }

    #[test]
    fn rejects_a_night_that_ends_inside_a_segment() {
        let mut sync = sections_sync();
        for frame in [&SECTIONS_HEADER[..], &[0x32, 0x17, 0x0A, 0x02]] {
            sync.push(frame).unwrap();
        }

        assert_eq!(
            sync.push(&SECTIONS_END_FRAME),
            Err(Error::InvalidRecordLength {
                length: 3,
                record_length: 6
            })
        );
    }

    #[test]
    fn rejects_a_short_night_header() {
        assert_eq!(
            sections_sync().push(&SECTIONS_HEADER[..5]),
            Err(Error::FrameTooShort {
                length: 5,
                minimum: 6
            })
        );
    }

    #[test]
    fn rejects_a_frame_of_the_other_sleep_layout() {
        assert_eq!(
            sections_sync().push(&[0xEC, 0x03]),
            Err(Error::UnexpectedFrame {
                frame: vec![0xEC, 0x03]
            })
        );
    }

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn night_of(sections: Vec<Vec<SleepSegment>>) -> Vec<SleepNight> {
        vec![SleepNight {
            date: LocalDate {
                day: 29,
                ..NOVEMBER_28_2026
            },
            sections,
        }]
    }

    fn sleep(start: u32, end: u32, stage: SleepStage) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        }
    }

    #[test]
    fn places_a_start_at_noon_on_the_day_before_the_night_date() {
        let nights = night_of(vec![vec![light(720, 30)]]);

        assert_eq!(
            sleep_samples(&nights, INDIA),
            Ok(vec![sleep(1_795_847_400, 1_795_849_200, SleepStage::Light)])
        );
    }

    #[test]
    fn places_a_start_before_noon_on_the_night_date() {
        let nights = night_of(vec![vec![light(719, 30)]]);

        assert_eq!(
            sleep_samples(&nights, INDIA),
            Ok(vec![sleep(1_795_933_740, 1_795_935_540, SleepStage::Light)])
        );
    }

    #[test]
    fn lays_later_segments_end_to_end_from_the_first_start() {
        let deep_with_a_stray_start = SleepSegment {
            starts_at: MinuteOfDay(300),
            minutes: 90,
            stage: SleepStage::Deep,
        };
        let nights = night_of(vec![vec![light(1_380, 50), deep_with_a_stray_start]]);

        assert_eq!(
            sleep_samples(&nights, INDIA),
            Ok(vec![
                sleep(1_795_887_000, 1_795_890_000, SleepStage::Light),
                sleep(1_795_890_000, 1_795_895_400, SleepStage::Deep),
            ])
        );
    }

    #[test]
    fn anchors_each_nap_section_at_its_own_first_start() {
        let nights = night_of(vec![vec![light(1_320, 60)], vec![light(780, 40)]]);

        assert_eq!(
            sleep_samples(&nights, INDIA).map(|samples| samples[1]),
            Ok(sleep(1_795_851_000, 1_795_853_400, SleepStage::Light))
        );
    }

    #[test]
    fn rejects_a_night_that_starts_before_1970() {
        let nights = vec![SleepNight {
            date: LocalDate {
                year: 1970,
                month: 1,
                day: 1,
            },
            sections: vec![vec![light(720, 10)]],
        }];

        assert_eq!(
            sleep_samples(&nights, UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }
}
