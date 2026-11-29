use flutter_rust_bridge::frb;

use super::readings::Sample;
pub use blerivo_ffi::session::{
    Characteristic, Event, LocalDateTime, MoyoungConfig, Progress, Request, SessionError,
    WatchSession,
};

/// A GATT characteristic; UUIDs come back in the 36-character form and are accepted in 4, 8 or 36 characters.
#[frb(mirror(Characteristic))]
pub struct _Characteristic {
    pub service: String,
    pub uuid: String,
}

/// Run requests one at a time, in order, and report each completion with an [`Event`].
#[frb(mirror(Request))]
pub enum _Request {
    Subscribe {
        characteristic: Characteristic,
    },
    Read {
        characteristic: Characteristic,
    },
    Write {
        characteristic: Characteristic,
        value: Vec<u8>,
        with_response: bool,
    },
    /// On iOS, which picks the MTU itself, answer with `maximumWriteValueLength(for: .withoutResponse) + 3`.
    RequestMtu {
        mtu: u16,
    },
    /// Wait before the next request; no event follows.
    Pause {
        milliseconds: u32,
    },
}

#[frb(mirror(Event))]
pub enum _Event {
    /// Services are discovered; list every characteristic the watch has.
    Connected {
        characteristics: Vec<Characteristic>,
    },
    Subscribed {
        characteristic: Characteristic,
    },
    Read {
        characteristic: Characteristic,
        value: Vec<u8>,
    },
    Notified {
        characteristic: Characteristic,
        value: Vec<u8>,
    },
    Written {
        characteristic: Characteristic,
    },
    MtuChanged {
        mtu: u16,
    },
}

#[frb(mirror(Progress))]
pub struct _Progress {
    pub requests: Vec<Request>,
    pub samples: Vec<Sample>,
    pub finished: bool,
}

/// The phone's wall-clock time, without a time zone.
#[frb(mirror(LocalDateTime))]
pub struct _LocalDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

#[frb(mirror(MoyoungConfig))]
pub struct _MoyoungConfig {
    pub now: LocalDateTime,
    pub utc_offset_minutes: i16,
    /// When the watch was first bound, in milliseconds since 1970; on a first bind, now, kept once the sync finishes.
    pub bind_time_milliseconds: Option<u64>,
    /// The function bits of the watch's FEEA advertisement.
    pub function_bits: Option<u16>,
    pub history_days: u8,
}

#[frb(mirror(SessionError))]
pub enum _SessionError {
    InvalidUuid {
        value: String,
    },
    Watch {
        message: String,
    },
    /// An earlier call panicked; start a new session.
    Interrupted,
}

/// One conversation with one watch; feed it every Bluetooth event and run the requests it returns.
#[frb(external)]
#[allow(unused_variables)]
impl WatchSession {
    #[frb(sync)]
    pub fn moyoung(config: MoyoungConfig) -> WatchSession {}

    #[frb(sync)]
    pub fn handle(&self, event: Event) -> Result<Progress, SessionError> {}
}
