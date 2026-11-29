use super::Error;
use super::bytes::{byte_at, date_at, u16_at};
use super::packets::{first_items, packet, packets_from};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SleepStage};
use crate::time::{LocalDate, LocalDateTime, LocalDay, MinuteOfDay, UnixSeconds, UtcOffset};

const HEADER_SERIAL: u8 = 1;
const SUMMARY_SERIAL: u8 = 2;
const FIRST_ITEM_SERIAL: u8 = 3;
const DATE_OFFSET: usize = 2;
const WOKE_HOUR_OFFSET: usize = 6;
const WOKE_MINUTE_OFFSET: usize = 7;
const TOTAL_MINUTES_OFFSET: usize = 8;
const ITEM_COUNT_OFFSET: usize = 10;
const LIGHT_COUNT_OFFSET: usize = 2;
const DEEP_COUNT_OFFSET: usize = 3;
const WAKE_COUNT_OFFSET: usize = 4;
const LIGHT_MINUTES_OFFSET: usize = 5;
const DEEP_MINUTES_OFFSET: usize = 7;
const SCORE_OFFSET: usize = 9;
const REM_COUNT_OFFSET: usize = 10;
const REM_MINUTES_OFFSET: usize = 11;
const ITEMS_OFFSET: usize = 2;
const ITEM_LENGTH: usize = 2;

const AWAKE: u8 = 1;
const LIGHT: u8 = 2;
const DEEP: u8 = 3;
const REM: u8 = 4;
const SECONDS_PER_MINUTE: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSpan {
    pub stage: SleepStage,
    pub minutes: u8,
}

/// Spans run back to back from `woke_at` less `total_minutes`, as NoiseFit lays them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepNight {
    pub woke_at: LocalDateTime,
    pub total_minutes: u16,
    pub light_count: u8,
    pub light_minutes: u16,
    pub deep_count: u8,
    pub deep_minutes: u16,
    pub rem_count: u8,
    pub rem_minutes: u16,
    pub wake_count: u8,
    pub score: u8,
    pub spans: Vec<SleepSpan>,
}

impl SleepNight {
    /// Lays the spans end to end from `woke_at` less `total_minutes`; spans of no minutes give no sample.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let woke_at = self.woke_instant(offset)?;
        let mut start = woke_at
            .checked_sub(u32::from(self.total_minutes) * SECONDS_PER_MINUTE)
            .ok_or(InstantOutOfRange)?;
        let mut samples = Vec::with_capacity(self.spans.len());
        for span in &self.spans {
            let end = start
                .checked_add(u32::from(span.minutes) * SECONDS_PER_MINUTE)
                .ok_or(InstantOutOfRange)?;
            if end > start {
                samples.push(Sample {
                    start: UnixSeconds(start),
                    end: UnixSeconds(end),
                    measurement: Measurement::Sleep(span.stage),
                });
            }
            start = end;
        }
        Ok(samples)
    }

    fn woke_instant(&self, offset: UtcOffset) -> Result<u32, InstantOutOfRange> {
        let woke = self.woke_at;
        let day = LocalDay {
            date: LocalDate {
                year: woke.year,
                month: woke.month,
                day: woke.day,
            },
            offset,
        };
        let minute = MinuteOfDay::at(u16::from(woke.hour), u16::from(woke.minute));
        day.instant(u32::from(minute.0))
            .map(|instant| instant.0)
            .ok_or(InstantOutOfRange)
    }
}

/// The payloads of one 08 04 or 08 06 day, from serial 1 up to the 08 EE frame.
pub fn decode_sleep_night(packets: &[Vec<u8>]) -> Result<SleepNight, Error> {
    let header = packet(packets, HEADER_SERIAL)?;
    let summary = packet(packets, SUMMARY_SERIAL)?;
    let item_regions = packets_from(packets, FIRST_ITEM_SERIAL)
        .map(|packet| packet.get(ITEMS_OFFSET..).unwrap_or_default());
    let item_count = usize::from(byte_at(header, ITEM_COUNT_OFFSET)?);
    let spans = first_items::<ITEM_LENGTH>(item_regions, item_count)?
        .into_iter()
        .map(|[stage, minutes]| SleepSpan {
            stage: sleep_stage(stage),
            minutes,
        })
        .collect();
    Ok(SleepNight {
        woke_at: woke_at(header)?,
        total_minutes: u16_at(header, TOTAL_MINUTES_OFFSET)?,
        light_count: byte_at(summary, LIGHT_COUNT_OFFSET)?,
        light_minutes: u16_at(summary, LIGHT_MINUTES_OFFSET)?,
        deep_count: byte_at(summary, DEEP_COUNT_OFFSET)?,
        deep_minutes: u16_at(summary, DEEP_MINUTES_OFFSET)?,
        rem_count: byte_at(summary, REM_COUNT_OFFSET)?,
        rem_minutes: u16_at(summary, REM_MINUTES_OFFSET)?,
        wake_count: byte_at(summary, WAKE_COUNT_OFFSET)?,
        score: byte_at(summary, SCORE_OFFSET)?,
        spans,
    })
}

fn woke_at(header: &[u8]) -> Result<LocalDateTime, Error> {
    let date = date_at(header, DATE_OFFSET)?;
    Ok(LocalDateTime {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: byte_at(header, WOKE_HOUR_OFFSET)?,
        minute: byte_at(header, WOKE_MINUTE_OFFSET)?,
        second: 0,
    })
}

/// NoiseFit shows every other code as awake; those stay unknown here.
fn sleep_stage(code: u8) -> SleepStage {
    match code {
        AWAKE => SleepStage::Awake,
        LIGHT => SleepStage::Light,
        DEEP => SleepStage::Deep,
        REM => SleepStage::Rem,
        other => SleepStage::Unknown(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: [u8; 18] = [
        0x01, 0x0A, 0xEA, 0x07, 0x0B, 0x1D, 0x06, 0x1E, 0xA4, 0x01, 0x05, 0x03, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];
    const SUMMARY: [u8; 18] = [
        0x02, 0x0B, 0x02, 0x01, 0x01, 0xFF, 0x00, 0x5A, 0x00, 0x52, 0x01, 0x3C, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];
    const ITEMS: [u8; 18] = [
        0x03, 0x0A, 0x02, 0x78, 0x03, 0x5A, 0x04, 0x3C, 0x01, 0x0F, 0x02, 0x87, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];

    fn span(stage: SleepStage, minutes: u8) -> SleepSpan {
        SleepSpan { stage, minutes }
    }

    fn packets() -> Vec<Vec<u8>> {
        [HEADER, SUMMARY, ITEMS]
            .iter()
            .map(|packet| packet.to_vec())
            .collect()
    }

    #[test]
    fn decodes_a_night_with_its_totals_and_every_stage_code() {
        assert_eq!(
            decode_sleep_night(&packets()),
            Ok(SleepNight {
                woke_at: LocalDateTime {
                    year: 2026,
                    month: 11,
                    day: 29,
                    hour: 6,
                    minute: 30,
                    second: 0,
                },
                total_minutes: 420,
                light_count: 2,
                light_minutes: 255,
                deep_count: 1,
                deep_minutes: 90,
                rem_count: 1,
                rem_minutes: 60,
                wake_count: 1,
                score: 82,
                spans: vec![
                    span(SleepStage::Light, 120),
                    span(SleepStage::Deep, 90),
                    span(SleepStage::Rem, 60),
                    span(SleepStage::Awake, 15),
                    span(SleepStage::Light, 135),
                ],
            })
        );
    }

    #[test]
    fn lays_the_stages_back_to_back_up_to_waking() {
        let india = UtcOffset { minutes: 330 };
        let expected: Vec<Sample> = [
            (1_795_888_800, 1_795_896_000, SleepStage::Light),
            (1_795_896_000, 1_795_901_400, SleepStage::Deep),
            (1_795_901_400, 1_795_905_000, SleepStage::Rem),
            (1_795_905_000, 1_795_905_900, SleepStage::Awake),
            (1_795_905_900, 1_795_914_000, SleepStage::Light),
        ]
        .into_iter()
        .map(|(start, end, stage)| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        })
        .collect();

        assert_eq!(
            decode_sleep_night(&packets()).unwrap().samples(india),
            Ok(expected)
        );
    }

    #[test]
    fn skips_a_span_of_no_minutes() {
        let night = SleepNight {
            total_minutes: 10,
            spans: vec![span(SleepStage::Light, 0), span(SleepStage::Deep, 10)],
            ..decode_sleep_night(&packets()).unwrap()
        };

        assert_eq!(
            night
                .samples(UtcOffset { minutes: 0 })
                .map(|samples| samples.len()),
            Ok(1)
        );
    }

    #[test]
    fn rejects_a_night_that_starts_before_1970() {
        let night = SleepNight {
            woke_at: LocalDateTime {
                year: 1970,
                month: 1,
                day: 1,
                hour: 0,
                minute: 5,
                second: 0,
            },
            ..decode_sleep_night(&packets()).unwrap()
        };

        assert_eq!(
            night.samples(UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }

    #[test]
    fn keeps_an_undocumented_stage_code() {
        assert_eq!(sleep_stage(9), SleepStage::Unknown(9));
    }
}
