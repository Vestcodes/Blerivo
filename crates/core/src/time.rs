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
