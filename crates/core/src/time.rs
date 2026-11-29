//! Time values shared by every protocol.

const MINUTES_PER_HOUR: u16 = 60;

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
