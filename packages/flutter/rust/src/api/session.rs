use flutter_rust_bridge::frb;

use super::readings::{EcgRecording, Sample};
pub use blerivo_ffi::drivers::{
    FitCloudAuth, HourFormat, KahaHistory, KahaPhoneTypeCommand, MoyoungEcgFrontEnd,
    NoiseWearTimeZone, RyeexTimeZone, WiiteerDeviceType,
};
pub use blerivo_ffi::session::{
    Characteristic, Event, LiveMeasurement, LocalDateTime, Progress, Request, SessionError,
    SyncSettings, WatchSession,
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
    /// Start a timer and go on with the next request at once; report `TimerFired` with its id when it runs out.
    StartTimer {
        id: u32,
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
    TimerFired {
        id: u32,
    },
}

#[frb(mirror(Progress))]
pub struct _Progress {
    pub requests: Vec<Request>,
    pub samples: Vec<Sample>,
    pub ecg_recordings: Vec<EcgRecording>,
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

/// What a live session asks the watch to measure; a watch runs one measurement at a time.
#[frb(mirror(LiveMeasurement))]
pub enum _LiveMeasurement {
    HeartRate,
    OxygenSaturation,
    BloodPressure,
    Stress,
    HeartRateVariability,
    SkinTemperature,
    Ecg,
    /// Steps, distance and energy as the watch counts them through the day.
    Activity,
}

/// What every driver needs before it connects.
#[frb(mirror(SyncSettings))]
pub struct _SyncSettings {
    pub now: LocalDateTime,
    /// The offset in force now, daylight saving included.
    pub utc_offset_minutes: i16,
    /// Days before today to read; drivers whose watch decides what it sends ignore it.
    pub history_days: u8,
    /// Set it to stream this measurement live instead of reading the history.
    pub live_measurement: Option<LiveMeasurement>,
}

#[frb(mirror(HourFormat))]
pub enum _HourFormat {
    TwelveHour,
    TwentyFourHour,
}

/// The ECG chip of a Moyoung watch, as the vendor catalog's `is_ecg` names it: 1 TYHX, 2 TI.
#[frb(mirror(MoyoungEcgFrontEnd))]
pub enum _MoyoungEcgFrontEnd {
    Tyhx,
    Ti,
}

/// Whether the KaHa watch type takes the phone-type command after the clock.
#[frb(mirror(KahaPhoneTypeCommand))]
pub enum _KahaPhoneTypeCommand {
    Supported,
    Unsupported,
}

/// A history a KaHa watch keeps by day; which ones it keeps follows from its watch type.
#[frb(mirror(KahaHistory))]
pub enum _KahaHistory {
    Steps,
    Sleep,
    HeartRate,
    SkinTemperature,
    Spo2,
    Stress,
    Distance,
    Calories,
}

/// NoiseFit binds a FitCloud watch on a new pairing and logs in on every later connect.
#[frb(mirror(FitCloudAuth))]
pub enum _FitCloudAuth {
    Bind,
    Login,
}

/// The device type the Wiiteer watch's QR code names.
#[frb(mirror(WiiteerDeviceType))]
pub enum _WiiteerDeviceType {
    C16,
    N02,
    /// Keeps local standard time, so it takes the zone's offset without daylight saving.
    C16T {
        standard_offset_minutes: i16,
    },
}

/// The phone's time zone as a Ryeex clock push names it.
#[frb(mirror(RyeexTimeZone))]
pub struct _RyeexTimeZone {
    /// The IANA id, such as `Asia/Kolkata`.
    pub id: String,
    /// Whether daylight saving is in force now.
    pub daylight_saving: bool,
}

/// The phone's Java time zone, which a Noise_Wear watch takes with the clock.
#[frb(mirror(NoiseWearTimeZone))]
pub struct _NoiseWearTimeZone {
    pub id: String,
    /// The standard offset, without daylight saving.
    pub offset_seconds: i32,
    /// The zone's daylight-saving shift, whether or not it is in force now.
    pub dst_savings_seconds: u32,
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
    /// The bytes are not a state this driver saved; forget them and connect without.
    InvalidSavedState,
    /// The watch needs its 6-byte Bluetooth address, which iOS cannot read.
    InvalidBluetoothAddress,
    /// The system could not supply the random bytes a first bind needs.
    RandomnessUnavailable {
        message: String,
    },
    /// This watch cannot stream the measurement `live_measurement` asks for.
    UnsupportedMeasurement {
        measurement: LiveMeasurement,
    },
}

/// One conversation with one watch; feed it every Bluetooth event and run the requests it returns.
#[frb(external)]
#[allow(unused_variables)]
impl WatchSession {
    /// `function_bits` come from the watch's FEEA advertisement; with `ecg_front_end` from the vendor catalog, a
    /// watch with FEE8 hands over its stored ECG.
    #[frb(sync)]
    pub fn moyoung(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        function_bits: Option<u16>,
        ecg_front_end: Option<MoyoungEcgFrontEnd>,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn zh_navplus(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    /// `histories` are the ones the watch type keeps.
    #[frb(sync)]
    pub fn kaha(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        phone_type_command: KahaPhoneTypeCommand,
        histories: Vec<KahaHistory>,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn ido(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn sma(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    /// An unbound watch is bound with its `bluetooth_address`.
    #[frb(sync)]
    pub fn eastapex(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        bluetooth_address: Option<Vec<u8>>,
        hour_format: HourFormat,
    ) -> Result<WatchSession, SessionError> {
    }

    /// `user_id` is the app's account id; with `bluetooth_address` it keys the encryption the watch may switch on.
    #[frb(sync)]
    pub fn fitcloud(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        bluetooth_address: Option<Vec<u8>>,
        user_id: String,
        auth: FitCloudAuth,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn touchgui(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    /// `time_zone_id` is the phone's IANA id, such as `Asia/Kolkata`.
    #[frb(sync)]
    pub fn wiiteer(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        time_zone_id: String,
        hour_format: HourFormat,
        device_type: WiiteerDeviceType,
    ) -> Result<WatchSession, SessionError> {
    }

    /// A first bind needs the watch's `bluetooth_address`; later logins use the saved state instead.
    #[frb(sync)]
    pub fn ryeex(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        bluetooth_address: Option<Vec<u8>>,
        time_zone: RyeexTimeZone,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn noise_wear(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        time_zone: NoiseWearTimeZone,
        hour_format: HourFormat,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn yc_ute(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn appscomm(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    /// `user_id` is the app's user id, which the watch keeps once bound.
    #[frb(sync)]
    pub fn creek(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        user_id: Vec<u8>,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn qc_ring(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn jstyle_j1860(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    /// `account_id` is the app's user id, which the watch gets in clear on every connect.
    #[frb(sync)]
    pub fn rt_thread(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        account_id: String,
    ) -> Result<WatchSession, SessionError> {
    }

    /// Android only: the SPP socket goes in as characteristic 1101 of service 1101, its bytes as writes and notifications.
    #[frb(sync)]
    pub fn zh_berry(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
        phone_name: String,
        system_version: String,
    ) -> Result<WatchSession, SessionError> {
    }

    /// Berry-Ring: the ZH Berry frames over GATT service 6666, with the token alone in place of the phone's name.
    #[frb(sync)]
    pub fn zh_berry_ring(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn zh_apricot(
        settings: SyncSettings,
        saved_state: Option<Vec<u8>>,
    ) -> Result<WatchSession, SessionError> {
    }

    #[frb(sync)]
    pub fn handle(&self, event: Event) -> Result<Progress, SessionError> {}

    /// Bytes to store for this watch whenever they change, even if the sync later fails; pass them to the next session.
    #[frb(sync)]
    pub fn saved_state(&self) -> Option<Vec<u8>> {}

    /// Ends the session: run the requests that come back, which stop a live measurement, and go on handling events
    /// until `finished` is set.
    #[frb(sync)]
    pub fn stop(&self) -> Result<Progress, SessionError> {}
}
