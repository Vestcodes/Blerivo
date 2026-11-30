//! Time values shared by every protocol.

const MINUTES_PER_HOUR: u16 = 60;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_DAY: i64 = 86_400;
const YEARS_PER_ERA: i64 = 400;
const DAYS_PER_ERA: i64 = 146_097;
const DAYS_FROM_YEAR_ZERO_TO_EPOCH: i64 = 719_468;
const MONTHS_BEFORE_MARCH: i64 = 2;
const MONTHS_PER_YEAR: i64 = 12;
const DAYS_PER_COMMON_YEAR: i64 = 365;
const YEARS_PER_LEAP_CYCLE: i64 = 4;
const YEARS_PER_CENTURY: i64 = 100;
const DAYS_PER_LEAP_CYCLE: i64 = 1_461;
const DAYS_PER_CENTURY: i64 = 36_524;
const DAYS_PER_WEEK: i64 = 7;
const DAYS_FROM_MONDAY_TO_EPOCH_THURSDAY: i64 = 3;
const WEEK_FROM_MONDAY: [Weekday; 7] = [
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
    Weekday::Saturday,
    Weekday::Sunday,
];

/// Minutes since local midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MinuteOfDay(pub u16);

impl MinuteOfDay {
    pub fn at(hour: u16, minute: u16) -> Self {
        MinuteOfDay(hour * MINUTES_PER_HOUR + minute)
    }
}

/// Seconds since 1970-01-01T00:00:00Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnixSeconds(pub u32);

/// A calendar date without a time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl LocalDate {
    pub fn weekday(&self) -> Weekday {
        let days_from_monday = (self.days_since_epoch() + DAYS_FROM_MONDAY_TO_EPOCH_THURSDAY)
            .rem_euclid(DAYS_PER_WEEK);
        WEEK_FROM_MONDAY[days_from_monday as usize]
    }

    /// Days since 1970-01-01 in the proleptic Gregorian calendar (Howard Hinnant's days_from_civil).
    fn days_since_epoch(&self) -> i64 {
        let month = i64::from(self.month);
        let year = i64::from(self.year) - i64::from(month <= MONTHS_BEFORE_MARCH);
        let era = year.div_euclid(YEARS_PER_ERA);
        let year_of_era = year - era * YEARS_PER_ERA;
        let month_from_march =
            (month + MONTHS_PER_YEAR - MONTHS_BEFORE_MARCH - 1) % MONTHS_PER_YEAR;
        let day_of_year = days_before_month_from_march(month_from_march) + i64::from(self.day) - 1;
        let day_of_era = days_before_year_of_era(year_of_era) + day_of_year;
        era * DAYS_PER_ERA + day_of_era - DAYS_FROM_YEAR_ZERO_TO_EPOCH
    }

    /// The date `days` earlier.
    pub fn days_before(&self, days: u16) -> LocalDate {
        LocalDate::from_days_since_epoch(self.days_since_epoch() - i64::from(days))
    }

    /// The date `days` later.
    pub fn days_after(&self, days: u16) -> LocalDate {
        LocalDate::from_days_since_epoch(self.days_since_epoch() + i64::from(days))
    }

    /// Howard Hinnant's civil_from_days, the inverse of `days_since_epoch`.
    fn from_days_since_epoch(days: i64) -> LocalDate {
        let days_from_year_zero = days + DAYS_FROM_YEAR_ZERO_TO_EPOCH;
        let era = days_from_year_zero.div_euclid(DAYS_PER_ERA);
        let day_of_era = days_from_year_zero - era * DAYS_PER_ERA;
        let year_of_era = year_of_era(day_of_era);
        let day_of_year = day_of_era - days_before_year_of_era(year_of_era);
        let month_from_march = month_from_march_of(day_of_year);
        let month = (month_from_march + MONTHS_BEFORE_MARCH) % MONTHS_PER_YEAR + 1;
        let year = era * YEARS_PER_ERA + year_of_era + i64::from(month <= MONTHS_BEFORE_MARCH);
        let day = day_of_year - days_before_month_from_march(month_from_march) + 1;
        LocalDate {
            year: year as u16,
            month: month as u8,
            day: day as u8,
        }
    }
}

/// Days from the start of a 400-year era (1 March of year 0) to 1 March of one of its years.
fn days_before_year_of_era(year_of_era: i64) -> i64 {
    year_of_era * DAYS_PER_COMMON_YEAR + year_of_era / YEARS_PER_LEAP_CYCLE
        - year_of_era / YEARS_PER_CENTURY
}

/// The year within its era that holds a day of the era, discounting the leap days before it.
fn year_of_era(day_of_era: i64) -> i64 {
    (day_of_era - day_of_era / (DAYS_PER_LEAP_CYCLE - 1) + day_of_era / DAYS_PER_CENTURY
        - day_of_era / (DAYS_PER_ERA - 1))
        / DAYS_PER_COMMON_YEAR
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weekday {
    Monday = 0,
    Tuesday = 1,
    Wednesday = 2,
    Thursday = 3,
    Friday = 4,
    Saturday = 5,
    Sunday = 6,
}

impl Weekday {
    pub fn days_from_monday(self) -> u8 {
        self as u8
    }
}

/// Days from 1 March to the first of a month counted from March, following the 153-day five-month cycle.
fn days_before_month_from_march(month_from_march: i64) -> i64 {
    (153 * month_from_march + 2) / 5
}

/// The month counted from March that holds a day counted from 1 March, inverting the same cycle.
fn month_from_march_of(day_of_year: i64) -> i64 {
    (5 * day_of_year + 2) / 153
}

/// A local calendar day and the UTC offset in force on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDay {
    pub date: LocalDate,
    pub offset: UtcOffset,
}

impl LocalDay {
    /// The local day that contains the instant `at`.
    pub fn containing(at: UnixSeconds, offset: UtcOffset) -> LocalDay {
        let local_seconds = i64::from(at.0) + i64::from(offset.minutes) * SECONDS_PER_MINUTE;
        LocalDay {
            date: LocalDate::from_days_since_epoch(local_seconds.div_euclid(SECONDS_PER_DAY)),
            offset,
        }
    }

    /// The instant `minutes` after local midnight; minutes past a day run into the next one.
    pub fn instant(&self, minutes: u32) -> Option<UnixSeconds> {
        let local_seconds = self.date.days_since_epoch() * SECONDS_PER_DAY
            + i64::from(minutes) * SECONDS_PER_MINUTE;
        let utc_seconds = local_seconds - i64::from(self.offset.minutes) * SECONDS_PER_MINUTE;
        u32::try_from(utc_seconds).ok().map(UnixSeconds)
    }
}

/// A calendar date and wall-clock time without a time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl LocalDateTime {
    pub fn date(&self) -> LocalDate {
        LocalDate {
            year: self.year,
            month: self.month,
            day: self.day,
        }
    }

    pub fn minute_of_day(&self) -> MinuteOfDay {
        MinuteOfDay::at(u16::from(self.hour), u16::from(self.minute))
    }

    /// The instant this wall-clock time names at `offset`.
    pub fn instant(&self, offset: UtcOffset) -> Option<UnixSeconds> {
        let day = LocalDay {
            date: self.date(),
            offset,
        };
        let minute = day.instant(u32::from(self.minute_of_day().0))?;
        minute
            .0
            .checked_add(u32::from(self.second))
            .map(UnixSeconds)
    }
}

/// Offset from UTC in minutes, negative west of Greenwich.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcOffset {
    pub minutes: i16,
}

impl UtcOffset {
    pub fn is_negative(&self) -> bool {
        self.minutes < 0
    }

    pub fn whole_hours(&self) -> u16 {
        self.minutes.unsigned_abs() / MINUTES_PER_HOUR
    }

    pub fn remaining_minutes(&self) -> u16 {
        self.minutes.unsigned_abs() % MINUTES_PER_HOUR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn day(year: u16, month: u8, day: u8, offset: UtcOffset) -> LocalDay {
        LocalDay {
            date: LocalDate { year, month, day },
            offset,
        }
    }

    #[test]
    fn finds_the_local_day_containing_an_instant() {
        assert_eq!(
            LocalDay::containing(UnixSeconds(1_795_919_400), INDIA),
            day(2026, 11, 29, INDIA)
        );
    }

    #[test]
    fn anchors_a_local_minute_with_a_positive_offset() {
        assert_eq!(
            day(2026, 11, 29, INDIA).instant(8 * 60),
            Some(UnixSeconds(1_795_919_400))
        );
    }

    #[test]
    fn anchors_utc_midnight() {
        let utc = UtcOffset { minutes: 0 };

        assert_eq!(
            day(2026, 11, 29, utc).instant(0),
            Some(UnixSeconds(1_795_910_400))
        );
    }

    #[test]
    fn handles_a_leap_day_and_a_negative_offset() {
        let newfoundland = UtcOffset { minutes: -210 };

        assert_eq!(
            day(2000, 2, 29, newfoundland).instant(12 * 60),
            Some(UnixSeconds(951_838_200))
        );
    }

    #[test]
    fn runs_minutes_past_a_day_into_the_next_one() {
        assert_eq!(
            day(2026, 11, 29, INDIA).instant(24 * 60),
            Some(UnixSeconds(1_795_977_000))
        );
    }

    #[test]
    fn steps_back_over_a_year_boundary() {
        let new_year = LocalDate {
            year: 2026,
            month: 1,
            day: 1,
        };

        assert_eq!(
            new_year.days_before(1),
            LocalDate {
                year: 2025,
                month: 12,
                day: 31
            }
        );
    }

    #[test]
    fn steps_back_onto_a_leap_day() {
        let march_first = LocalDate {
            year: 2024,
            month: 3,
            day: 1,
        };

        assert_eq!(
            march_first.days_before(1),
            LocalDate {
                year: 2024,
                month: 2,
                day: 29
            }
        );
    }

    #[test]
    fn skips_the_leap_day_of_a_century_year_that_has_none() {
        let march_first = LocalDate {
            year: 2100,
            month: 3,
            day: 1,
        };

        assert_eq!(
            march_first.days_before(1),
            LocalDate {
                year: 2100,
                month: 2,
                day: 28
            }
        );
    }

    #[test]
    fn names_the_weekday_of_a_date() {
        let date = LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        };

        assert_eq!(date.weekday(), Weekday::Sunday);
    }

    #[test]
    fn names_the_weekday_of_a_date_before_1970() {
        let date = LocalDate {
            year: 1969,
            month: 12,
            day: 31,
        };

        assert_eq!(date.weekday(), Weekday::Wednesday);
    }

    #[test]
    fn counts_sunday_six_days_from_monday() {
        assert_eq!(Weekday::Sunday.days_from_monday(), 6);
    }

    #[test]
    fn has_no_instant_before_1970() {
        let utc = UtcOffset { minutes: 0 };

        assert_eq!(day(1969, 12, 31, utc).instant(0), None);
    }

    #[test]
    fn anchors_a_local_date_time_to_the_second() {
        let time = LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 8,
            minute: 0,
            second: 30,
        };

        assert_eq!(time.instant(INDIA), Some(UnixSeconds(1_795_919_430)));
    }

    #[test]
    fn has_no_instant_for_a_date_time_before_1970() {
        let time = LocalDateTime {
            year: 1969,
            month: 12,
            day: 31,
            hour: 23,
            minute: 59,
            second: 59,
        };

        assert_eq!(time.instant(UtcOffset { minutes: 0 }), None);
    }
}
