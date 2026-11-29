//! Appscomm, the protocol behind NoiseFit's Hybrid, ColorFit Nav and ColorFit Vision watches.

mod commands;
mod error;
mod fields;
mod frame;
mod history;
mod link;
mod session;
mod workouts;

pub use commands::{
    Ack, AckStatus, LIVE_HEART_RATE, Sex, UserProfile, battery_request, bind_end_request,
    bind_start_request, check_init_request, decode_ack, decode_battery, decode_device_time,
    decode_init_state, decode_live_heart_rate, device_time_request, qr_code_bind_start_request,
    set_time_command, set_user_info_command,
};
pub use error::Error;
pub use frame::{END_OF_COMMAND, Frame, FrameAssembler, Request, decode_frame, encode_frame};
pub use history::{
    DataCounts, HeartRateCounts, HeartRateRecord, SleepMark, SleepRecord, SportRecord,
    StressRecord, WatchSeconds, data_counts_request, decode_data_counts, decode_heart_rate_counts,
    decode_heart_rate_record, decode_sleep_record, decode_sport_record, decode_stress_record,
    delete_heart_rate_records_request, delete_stress_records_request, heart_rate_count_request,
    heart_rate_records_request, sleep_records_request, sport_records_request,
    stress_records_request, vision_heart_rate_records_request, vision_sleep_records_request,
};
pub use session::{AppscommSession, Pairing, SessionConfig};
pub use workouts::{
    GpsPoint, Workout, WorkoutDetails, decode_gps_count, decode_gps_point, decode_workout,
    decode_workout_count, delete_gps_request, delete_workouts_request, gps_count_request,
    gps_points_request, workout_count_request, workouts_request,
};
