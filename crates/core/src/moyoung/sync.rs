use super::Error;
use super::categories::{decode_steps_category, half_hour_step_samples, steps_category_request};
use super::ecg::{
    EcgFrontEnd, EcgStatus, decode_ecg_status, is_ecg_status, stored_ecg_recording,
    stored_ecg_request,
};
use super::frame::Frame;
use super::heart_rate::{
    day_heart_rate_samples, decode_timed_heart_rate, heart_rate_ring_request, ring_heart_rates,
    timed_heart_rate_request,
};
use super::history::{
    history_heart_rate_request, history_sleep_request, history_steps_request, legacy_sleep_request,
    legacy_steps_request,
};
use super::parts::DayPart;
use super::records::{
    MeasurementRecords, blood_pressure_records_request, decode_measurement_records,
    heart_rate_records_request, spo2_records_request,
};
use super::sleep::{
    SleepRecord, decode_packed_sleep_records, decode_sleep_records, midnights_crossed,
    past_sleep_samples, sleep_samples, sleep_today_request,
};
use super::steps::{ActivityTotals, decode_slotted_totals, decode_today_activity};
use super::temperature::{
    TemperatureReply, TimingTemperatureState, decode_temperature_reply, half_day_temperatures,
    timed_temperature_request, timing_temperature_state_request, todays_half_days,
};
use super::vitals::{
    Vital, VitalRecord, decode_breath_rate_records, decode_hrv_records, decode_hrv_support,
    decode_stress_records, hrv_support_request, vital_records_request,
};
use crate::readings::{EcgRecording, InstantOutOfRange, Sample};
use crate::session::{Progress, Request, SessionError, TimerId};
use crate::time::{LocalDateTime, LocalDay, MinuteOfDay, UnixSeconds, UtcOffset};

const TODAY: u8 = 0;
const YESTERDAY: u8 = 1;
const MOST_HISTORY_DAYS: u8 = 6;
const SLEEP_DAY_START: MinuteOfDay = MinuteOfDay(20 * 60);
const LEGACY_DAY_CODE_LENGTH: usize = 1;
const HISTORY_HEADER_LENGTH: usize = 2;
const SCHEDULED_HEART_RATE_PARTS: usize = 4;
const HEART_RATE_RING_PARTS: usize = 20;
const TODAY_STEPS_PARTS: usize = 2;
const STEPS_PARTS: usize = 4;
const RECORD_REQUESTS: [fn() -> Vec<u8>; 3] = [
    heart_rate_records_request,
    blood_pressure_records_request,
    spo2_records_request,
];
/// The vendor queue's watchdog drops a frame left unanswered for 5 s; a watch may never answer an optional query.
const REPLY_TIMEOUT_MS: u32 = 5_000;
const DAY_IN_RANGE: &str = "history days stay within the seven the watch keeps";
const PART_IN_RANGE: &str = "part indexes stay within their series";

/// Days before today whose sleep the sync fetches, at most the six the watch keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryDays(u8);

impl HistoryDays {
    pub const fn new(days: u8) -> Self {
        if days > MOST_HISTORY_DAYS {
            HistoryDays(MOST_HISTORY_DAYS)
        } else {
            HistoryDays(days)
        }
    }
}

/// The phone's local time when the sync runs; earlier days are taken at the same offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PhoneClock {
    pub(super) now: LocalDateTime,
    pub(super) offset: UtcOffset,
}

impl PhoneClock {
    fn day(&self, days_ago: u16) -> LocalDay {
        LocalDay {
            date: self.now.date().days_before(days_ago),
            offset: self.offset,
        }
    }

    fn minute(&self) -> MinuteOfDay {
        self.now.minute_of_day()
    }

    /// From 20:00 the watch has started the next sleep day, so night N ended N - 1 days ago.
    fn days_since_night_ended(&self, nights_ago: u8) -> u16 {
        let nights_ago = u16::from(nights_ago);
        if self.minute() >= SLEEP_DAY_START {
            nights_ago.saturating_sub(1)
        } else {
            nights_ago
        }
    }

    fn instant(&self) -> Result<UnixSeconds, InstantOutOfRange> {
        self.now.instant(self.offset).ok_or(InstantOutOfRange)
    }

    /// The vendor app cuts today's series at the current time.
    fn until_now(&self, samples: Vec<Sample>) -> Result<Vec<Sample>, InstantOutOfRange> {
        let now = self.instant()?;
        Ok(samples
            .into_iter()
            .filter(|sample| sample.start < now)
            .collect())
    }
}

/// The history the vendor app pulls after the clock, in its order, limited to readings with documented units.
pub(super) struct HistorySync {
    plan: Plan,
    fetch: Fetch,
    /// Counts the steps passed, so the timer of an earlier step is told apart from the current one.
    steps_passed: u32,
}

#[derive(Debug, Clone, Copy)]
struct Plan {
    clock: PhoneClock,
    history_days: HistoryDays,
    stored_ecg: Option<EcgFrontEnd>,
}

enum Fetch {
    LastNight,
    EarlierNight(u8),
    DayTotals(u8),
    ScheduledHeartRate {
        form: HeartRateForm,
        parts: Vec<HeartRatePart>,
    },
    HeartRateRing(Vec<HeartRatePart>),
    StoredEcg {
        front_end: EcgFrontEnd,
        raw_samples: Vec<i32>,
    },
    HalfHourSteps(Vec<DayPart<u16>>),
    Records(usize),
    HrvSupport,
    HrvRecords,
    Stress,
    BreathRate,
    TemperatureState,
    ScheduledTemperature(Vec<TemperaturePart>),
    Done,
}

/// The watch answers the 0xB6 02 form, the 0x35 form or both; the sync follows whichever answers first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeartRateForm {
    Undecided,
    History,
    Timed,
}

type HeartRatePart = DayPart<Option<u8>>;
type TemperaturePart = DayPart<Option<u16>>;

enum Taken {
    Unanswered(Fetch),
    Answered {
        samples: Vec<Sample>,
        next: Fetch,
    },
    Recorded {
        ecg_recordings: Vec<EcgRecording>,
        next: Fetch,
    },
}

/// A query frame and how to read the reply that answers it.
struct Query<T> {
    frame: Vec<u8>,
    read: fn(&[u8]) -> Result<T, Error>,
}

impl HistorySync {
    /// `stored_ecg` names the front end when the watch keeps a stored ECG to read.
    pub(super) fn new(
        clock: PhoneClock,
        history_days: HistoryDays,
        stored_ecg: Option<EcgFrontEnd>,
    ) -> Self {
        HistorySync {
            plan: Plan {
                clock,
                history_days,
                stored_ecg,
            },
            fetch: Fetch::LastNight,
            steps_passed: 0,
        }
    }

    pub(super) fn is_done(&self) -> bool {
        matches!(self.fetch, Fetch::Done)
    }

    pub(super) fn queries(&self) -> Vec<Vec<u8>> {
        self.fetch.queries()
    }

    /// The readings of a reply to the current queries, or `None` for a frame that answers none of them.
    pub(super) fn take(&mut self, reply: &Frame) -> Result<Option<Progress>, SessionError> {
        let fetch = std::mem::replace(&mut self.fetch, Fetch::Done);
        match fetch.take(reply, self.plan)? {
            Taken::Unanswered(fetch) => {
                self.fetch = fetch;
                Ok(None)
            }
            Taken::Answered { samples, next } => {
                self.pass_to(next);
                Ok(Some(Progress {
                    samples,
                    ..Progress::default()
                }))
            }
            Taken::Recorded {
                ecg_recordings,
                next,
            } => {
                self.pass_to(next);
                Ok(Some(Progress {
                    ecg_recordings,
                    ..Progress::default()
                }))
            }
        }
    }

    fn pass_to(&mut self, next: Fetch) {
        self.fetch = next;
        self.steps_passed += 1;
    }

    /// Every request starts a timer, as a watch may never answer it.
    pub(super) fn timer(&self) -> Option<Request> {
        (!self.is_done()).then_some(Request::StartTimer {
            id: TimerId(self.steps_passed),
            milliseconds: REPLY_TIMEOUT_MS,
        })
    }

    /// Moves on from a step its watch left unanswered; the timer of an earlier step is stale.
    pub(super) fn time_out(&mut self, timer: TimerId) -> Option<Progress> {
        if timer != TimerId(self.steps_passed) || self.is_done() || self.is_receiving_stored_ecg() {
            return None;
        }
        let silent = std::mem::replace(&mut self.fetch, Fetch::Done);
        self.pass_to(silent.after_silence(self.plan));
        Some(Progress::default())
    }

    /// A stored ECG whose samples began to arrive is waiting only for its 0x6F reply.
    fn is_receiving_stored_ecg(&self) -> bool {
        matches!(&self.fetch, Fetch::StoredEcg { raw_samples, .. } if !raw_samples.is_empty())
    }

    /// Keeps the samples of an FEE7 or FEE8 notification while the stored ECG is on its way; drops them otherwise.
    pub(super) fn take_ecg_samples(&mut self, notification: &[u8]) -> Result<(), Error> {
        if let Fetch::StoredEcg {
            front_end,
            raw_samples,
        } = &mut self.fetch
        {
            raw_samples.extend(front_end.decode_samples(notification)?);
        }
        Ok(())
    }
}

impl Plan {
    fn after_night(&self, days_ago: u8) -> Fetch {
        if days_ago < self.history_days.0 {
            Fetch::EarlierNight(days_ago + 1)
        } else {
            self.after_nights()
        }
    }

    /// Day totals start at yesterday, as today's totals are still growing.
    fn after_nights(&self) -> Fetch {
        if self.history_days.0 >= YESTERDAY {
            Fetch::DayTotals(YESTERDAY)
        } else {
            self.after_day_totals_done()
        }
    }

    fn after_day_totals(&self, days_ago: u8) -> Fetch {
        if days_ago < self.history_days.0 {
            Fetch::DayTotals(days_ago + 1)
        } else {
            self.after_day_totals_done()
        }
    }

    fn after_day_totals_done(&self) -> Fetch {
        Fetch::ScheduledHeartRate {
            form: HeartRateForm::Undecided,
            parts: Vec::new(),
        }
    }

    /// Watches with FEE8 send their last stored ECG between the heart-rate ring and the 30-minute steps.
    fn after_heart_rate_ring(&self) -> Fetch {
        match self.stored_ecg {
            Some(front_end) => Fetch::StoredEcg {
                front_end,
                raw_samples: Vec::new(),
            },
            None => Fetch::HalfHourSteps(Vec::new()),
        }
    }
}

impl Fetch {
    fn queries(&self) -> Vec<Vec<u8>> {
        match self {
            Fetch::LastNight => frames(last_night_queries()),
            Fetch::EarlierNight(days_ago) => frames(earlier_night_queries(*days_ago)),
            Fetch::DayTotals(days_ago) => frames(day_totals_queries(*days_ago)),
            Fetch::ScheduledHeartRate { form, parts } => {
                frames(scheduled_heart_rate_queries(*form, next_index(parts)))
            }
            Fetch::HeartRateRing(parts) => frames(vec![heart_rate_ring_query(next_index(parts))]),
            Fetch::StoredEcg { .. } => vec![stored_ecg_request()],
            Fetch::HalfHourSteps(parts) => frames(vec![half_hour_steps_query(next_index(parts))]),
            Fetch::Records(position) => frames(vec![records_query(*position)]),
            Fetch::HrvSupport => frames(vec![hrv_support_query()]),
            Fetch::HrvRecords => frames(vec![hrv_query()]),
            Fetch::Stress => frames(vec![stress_query()]),
            Fetch::BreathRate => frames(vec![breath_rate_query()]),
            Fetch::TemperatureState => frames(vec![temperature_state_query()]),
            Fetch::ScheduledTemperature(parts) => {
                frames(vec![scheduled_temperature_query(next_index(parts))])
            }
            Fetch::Done => Vec::new(),
        }
    }

    /// The step after one the watch never answered; a series cut short gives up its remaining parts.
    fn after_silence(self, plan: Plan) -> Fetch {
        match self {
            Fetch::LastNight => plan.after_night(TODAY),
            Fetch::EarlierNight(days_ago) => plan.after_night(days_ago),
            Fetch::DayTotals(days_ago) => plan.after_day_totals(days_ago),
            Fetch::ScheduledHeartRate { .. } => Fetch::HeartRateRing(Vec::new()),
            Fetch::HeartRateRing(_) => plan.after_heart_rate_ring(),
            Fetch::StoredEcg { .. } => after_stored_ecg(),
            Fetch::HalfHourSteps(_) => Fetch::Records(0),
            Fetch::Records(position) => after_record(position),
            Fetch::HrvSupport | Fetch::HrvRecords => Fetch::Stress,
            Fetch::Stress => Fetch::BreathRate,
            Fetch::BreathRate => Fetch::TemperatureState,
            Fetch::TemperatureState | Fetch::ScheduledTemperature(_) | Fetch::Done => Fetch::Done,
        }
    }

    fn take(self, reply: &Frame, plan: Plan) -> Result<Taken, SessionError> {
        match self {
            Fetch::LastNight => take_last_night(reply, plan),
            Fetch::EarlierNight(days_ago) => take_earlier_night(days_ago, reply, plan),
            Fetch::DayTotals(days_ago) => take_day_totals(days_ago, reply, plan),
            Fetch::ScheduledHeartRate { form, parts } => {
                take_scheduled_heart_rate(form, parts, reply, plan)
            }
            Fetch::HeartRateRing(parts) => take_heart_rate_ring(parts, reply, plan),
            Fetch::StoredEcg {
                front_end,
                raw_samples,
            } => take_stored_ecg(front_end, raw_samples, reply),
            Fetch::HalfHourSteps(parts) => take_half_hour_steps(parts, reply, plan),
            Fetch::Records(position) => take_records(position, reply, plan),
            Fetch::HrvSupport => take_hrv_support(reply),
            Fetch::HrvRecords => take_hrv(reply, plan),
            Fetch::Stress => take_stress(reply, plan),
            Fetch::BreathRate => take_breath_rate(reply, plan),
            Fetch::TemperatureState => take_temperature_state(reply),
            Fetch::ScheduledTemperature(parts) => take_scheduled_temperature(parts, reply, plan),
            Fetch::Done => Ok(Taken::Unanswered(Fetch::Done)),
        }
    }
}

/// Last night's final sleeping record lasts until now, as the vendor app extends it to the phone clock.
fn take_last_night(reply: &Frame, plan: Plan) -> Result<Taken, SessionError> {
    let Some(records) = read_reply(last_night_queries(), reply)? else {
        return Ok(Taken::Unanswered(Fetch::LastNight));
    };
    let night = plan.clock.day(midnights_crossed(&records));
    Ok(Taken::Answered {
        samples: sleep_samples(night, &records, plan.clock.instant()?)?,
        next: plan.after_night(TODAY),
    })
}

/// Day N is the night that ends N days ago; its last record only ends the one before it.
fn take_earlier_night(days_ago: u8, reply: &Frame, plan: Plan) -> Result<Taken, SessionError> {
    let Some(records) = read_reply(earlier_night_queries(days_ago), reply)? else {
        return Ok(Taken::Unanswered(Fetch::EarlierNight(days_ago)));
    };
    let night = plan
        .clock
        .day(plan.clock.days_since_night_ended(days_ago) + midnights_crossed(&records));
    Ok(Taken::Answered {
        samples: past_sleep_samples(night, &records)?,
        next: plan.after_night(days_ago),
    })
}

/// A day's distance and kilocalories, which the vendor app reads as metres and activity energy.
fn take_day_totals(days_ago: u8, reply: &Frame, plan: Plan) -> Result<Taken, SessionError> {
    let Some(totals) = read_reply(day_totals_queries(days_ago), reply)? else {
        return Ok(Taken::Unanswered(Fetch::DayTotals(days_ago)));
    };
    let day = plan.clock.day(u16::from(days_ago));
    Ok(Taken::Answered {
        samples: totals.day_samples(day)?,
        next: plan.after_day_totals(days_ago),
    })
}

fn take_scheduled_heart_rate(
    form: HeartRateForm,
    mut parts: Vec<HeartRatePart>,
    reply: &Frame,
    plan: Plan,
) -> Result<Taken, SessionError> {
    let queries = scheduled_heart_rate_queries(form, next_index(&parts));
    let Some((answered_form, part)) = read_reply(queries, reply)? else {
        return Ok(Taken::Unanswered(Fetch::ScheduledHeartRate { form, parts }));
    };
    parts.push(part);
    if parts.len() < SCHEDULED_HEART_RATE_PARTS {
        let next = Fetch::ScheduledHeartRate {
            form: answered_form,
            parts,
        };
        return Ok(answered_without_samples(next));
    }
    let today = day_heart_rate_samples(plan.clock.day(TODAY.into()), &parts)?;
    Ok(Taken::Answered {
        samples: plan.clock.until_now(today)?,
        next: Fetch::HeartRateRing(Vec::new()),
    })
}

fn take_heart_rate_ring(
    mut parts: Vec<HeartRatePart>,
    reply: &Frame,
    plan: Plan,
) -> Result<Taken, SessionError> {
    let Some(part) = read_reply(vec![heart_rate_ring_query(next_index(&parts))], reply)? else {
        return Ok(Taken::Unanswered(Fetch::HeartRateRing(parts)));
    };
    parts.push(part);
    if parts.len() < HEART_RATE_RING_PARTS {
        return Ok(answered_without_samples(Fetch::HeartRateRing(parts)));
    }
    let ring = ring_heart_rates(&parts, plan.clock.minute());
    let today = plan.clock.day(TODAY.into());
    let yesterday = plan.clock.day(YESTERDAY.into());
    Ok(Taken::Answered {
        samples: ring.samples(today, yesterday)?,
        next: plan.after_heart_rate_ring(),
    })
}

/// The samples come first on FEE7 or FEE8; the 0x6F reply that follows ends the recording and, with status 1, dates it.
fn take_stored_ecg(
    front_end: EcgFrontEnd,
    raw_samples: Vec<i32>,
    reply: &Frame,
) -> Result<Taken, SessionError> {
    if !is_ecg_status(reply) {
        return Ok(Taken::Unanswered(Fetch::StoredEcg {
            front_end,
            raw_samples,
        }));
    }
    let ecg_recordings = match decode_ecg_status(&reply.payload)? {
        EcgStatus::StoredTransferComplete { stored_time } if !raw_samples.is_empty() => {
            vec![stored_ecg_recording(stored_time, raw_samples)]
        }
        _ => Vec::new(),
    };
    Ok(Taken::Recorded {
        ecg_recordings,
        next: after_stored_ecg(),
    })
}

fn after_stored_ecg() -> Fetch {
    Fetch::HalfHourSteps(Vec::new())
}

/// Parts 0 and 1 hold today's 30-minute steps and parts 2 and 3 yesterday's.
fn take_half_hour_steps(
    mut parts: Vec<DayPart<u16>>,
    reply: &Frame,
    plan: Plan,
) -> Result<Taken, SessionError> {
    let Some(part) = read_reply(vec![half_hour_steps_query(next_index(&parts))], reply)? else {
        return Ok(Taken::Unanswered(Fetch::HalfHourSteps(parts)));
    };
    parts.push(part);
    if parts.len() < STEPS_PARTS {
        return Ok(answered_without_samples(Fetch::HalfHourSteps(parts)));
    }
    let (today_parts, yesterday_parts) = parts.split_at(TODAY_STEPS_PARTS);
    let today = half_hour_step_samples(plan.clock.day(TODAY.into()), today_parts)?;
    let mut samples = plan.clock.until_now(today)?;
    samples.extend(half_hour_step_samples(
        plan.clock.day(YESTERDAY.into()),
        yesterday_parts,
    )?);
    Ok(Taken::Answered {
        samples,
        next: Fetch::Records(0),
    })
}

fn take_records(position: usize, reply: &Frame, plan: Plan) -> Result<Taken, SessionError> {
    let Some(records) = read_reply(vec![records_query(position)], reply)? else {
        return Ok(Taken::Unanswered(Fetch::Records(position)));
    };
    Ok(Taken::Answered {
        samples: records.samples(plan.clock.offset)?,
        next: after_record(position),
    })
}

fn after_record(position: usize) -> Fetch {
    let next_position = position + 1;
    if next_position < RECORD_REQUESTS.len() {
        Fetch::Records(next_position)
    } else {
        Fetch::HrvSupport
    }
}

/// The vendor app asks whether the watch measures HRV before it reads any.
fn take_hrv_support(reply: &Frame) -> Result<Taken, SessionError> {
    let Some(supported) = read_reply(vec![hrv_support_query()], reply)? else {
        return Ok(Taken::Unanswered(Fetch::HrvSupport));
    };
    let next = if supported {
        Fetch::HrvRecords
    } else {
        Fetch::Stress
    };
    Ok(answered_without_samples(next))
}

fn take_hrv(reply: &Frame, plan: Plan) -> Result<Taken, SessionError> {
    let Some(records) = read_reply(vec![hrv_query()], reply)? else {
        return Ok(Taken::Unanswered(Fetch::HrvRecords));
    };
    let samples = records
        .iter()
        .map(|record| record.hrv_sample(plan.clock.offset))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Taken::Answered {
        samples: samples.into_iter().flatten().collect(),
        next: Fetch::Stress,
    })
}

fn take_stress(reply: &Frame, plan: Plan) -> Result<Taken, SessionError> {
    let Some(records) = read_reply(vec![stress_query()], reply)? else {
        return Ok(Taken::Unanswered(Fetch::Stress));
    };
    let samples = records
        .iter()
        .map(|record| record.stress_sample(plan.clock.offset))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Taken::Answered {
        samples: samples.into_iter().flatten().collect(),
        next: Fetch::BreathRate,
    })
}

fn take_breath_rate(reply: &Frame, plan: Plan) -> Result<Taken, SessionError> {
    let Some(records) = read_reply(vec![breath_rate_query()], reply)? else {
        return Ok(Taken::Unanswered(Fetch::BreathRate));
    };
    let samples = records
        .iter()
        .map(|record| record.breath_rate_sample(plan.clock.offset))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Taken::Answered {
        samples: samples.into_iter().flatten().collect(),
        next: Fetch::TemperatureState,
    })
}

/// The vendor app reads scheduled temperatures only while the watch has them switched on.
fn take_temperature_state(reply: &Frame) -> Result<Taken, SessionError> {
    let Some(state) = read_reply(vec![temperature_state_query()], reply)? else {
        return Ok(Taken::Unanswered(Fetch::TemperatureState));
    };
    let next = match state {
        TimingTemperatureState::Enabled => Fetch::ScheduledTemperature(Vec::new()),
        TimingTemperatureState::NotAvailable | TimingTemperatureState::Disabled => Fetch::Done,
    };
    Ok(answered_without_samples(next))
}

/// Today's half days come as parts 0 and, after noon, 1; the series is cut at the current time.
fn take_scheduled_temperature(
    mut parts: Vec<TemperaturePart>,
    reply: &Frame,
    plan: Plan,
) -> Result<Taken, SessionError> {
    let query = vec![scheduled_temperature_query(next_index(&parts))];
    let Some(part) = read_reply(query, reply)? else {
        return Ok(Taken::Unanswered(Fetch::ScheduledTemperature(parts)));
    };
    parts.push(part);
    if parts.len() < todays_half_days(plan.clock.minute()) {
        return Ok(answered_without_samples(Fetch::ScheduledTemperature(parts)));
    }
    let today = plan.clock.day(TODAY.into());
    let samples = parts
        .iter()
        .map(|part| half_day_temperatures(part, plan.clock.minute()).samples(today))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Taken::Answered {
        samples: plan
            .clock
            .until_now(samples.into_iter().flatten().collect())?,
        next: Fetch::Done,
    })
}

fn answered_without_samples(next: Fetch) -> Taken {
    Taken::Answered {
        samples: Vec::new(),
        next,
    }
}

/// Reads a reply that answers one of the queries; it may answer at most one, as their payloads differ.
fn read_reply<T>(queries: Vec<Query<T>>, reply: &Frame) -> Result<Option<T>, Error> {
    queries
        .into_iter()
        .find(|query| reply.answers(&query.frame))
        .map(|query| (query.read)(&reply.payload))
        .transpose()
}

fn frames<T>(queries: Vec<Query<T>>) -> Vec<Vec<u8>> {
    queries.into_iter().map(|query| query.frame).collect()
}

/// Parts arrive in order, one reply per query, so the next index is the count so far.
fn next_index<T>(parts: &[DayPart<T>]) -> u8 {
    parts.len() as u8
}

fn last_night_queries() -> Vec<Query<Vec<SleepRecord>>> {
    vec![
        Query {
            frame: sleep_today_request(),
            read: decode_sleep_records,
        },
        history_night_query(TODAY),
    ]
}

/// 0x33 keeps only the two nights before last night; 0xB6 keeps all six.
fn earlier_night_queries(days_ago: u8) -> Vec<Query<Vec<SleepRecord>>> {
    let legacy = legacy_sleep_request(days_ago).ok().map(|frame| Query {
        frame,
        read: legacy_night_records,
    });
    legacy
        .into_iter()
        .chain([history_night_query(days_ago)])
        .collect()
}

/// 0x33 keeps only the three days up to the day before yesterday; 0xB6 keeps all seven.
fn day_totals_queries(days_ago: u8) -> Vec<Query<ActivityTotals>> {
    let legacy = legacy_steps_request(days_ago).ok().map(|frame| Query {
        frame,
        read: legacy_day_totals,
    });
    let history = Query {
        frame: history_steps_request(days_ago).expect(DAY_IN_RANGE),
        read: history_day_totals,
    };
    legacy.into_iter().chain([history]).collect()
}

fn legacy_day_totals(payload: &[u8]) -> Result<ActivityTotals, Error> {
    decode_today_activity(&payload[LEGACY_DAY_CODE_LENGTH..])
}

fn history_day_totals(payload: &[u8]) -> Result<ActivityTotals, Error> {
    decode_slotted_totals(&payload[HISTORY_HEADER_LENGTH..])
}

fn hrv_support_query() -> Query<bool> {
    Query {
        frame: hrv_support_request(),
        read: decode_hrv_support,
    }
}

fn hrv_query() -> Query<Vec<VitalRecord>> {
    Query {
        frame: vital_records_request(Vital::Hrv),
        read: decode_hrv_records,
    }
}

fn stress_query() -> Query<Vec<VitalRecord>> {
    Query {
        frame: vital_records_request(Vital::Stress),
        read: decode_stress_records,
    }
}

fn breath_rate_query() -> Query<Vec<VitalRecord>> {
    Query {
        frame: vital_records_request(Vital::BreathRate),
        read: decode_breath_rate_records,
    }
}

fn temperature_state_query() -> Query<TimingTemperatureState> {
    Query {
        frame: timing_temperature_state_request(),
        read: timing_state,
    }
}

fn timing_state(payload: &[u8]) -> Result<TimingTemperatureState, Error> {
    match decode_temperature_reply(payload)? {
        TemperatureReply::TimingState(state) => Ok(state),
        _ => Err(Error::UnexpectedSubcommand {
            subcommand: payload[0],
        }),
    }
}

fn scheduled_temperature_query(index: u8) -> Query<TemperaturePart> {
    Query {
        frame: timed_temperature_request(index).expect(PART_IN_RANGE),
        read: timed_temperature_part,
    }
}

fn timed_temperature_part(payload: &[u8]) -> Result<TemperaturePart, Error> {
    match decode_temperature_reply(payload)? {
        TemperatureReply::TimedPart(part) => Ok(part),
        _ => Err(Error::UnexpectedSubcommand {
            subcommand: payload[0],
        }),
    }
}

fn history_night_query(days_ago: u8) -> Query<Vec<SleepRecord>> {
    Query {
        frame: history_sleep_request(days_ago).expect(DAY_IN_RANGE),
        read: history_night_records,
    }
}

fn legacy_night_records(payload: &[u8]) -> Result<Vec<SleepRecord>, Error> {
    decode_sleep_records(&payload[LEGACY_DAY_CODE_LENGTH..])
}

fn history_night_records(payload: &[u8]) -> Result<Vec<SleepRecord>, Error> {
    decode_packed_sleep_records(&payload[HISTORY_HEADER_LENGTH..])
}

fn scheduled_heart_rate_queries(
    form: HeartRateForm,
    index: u8,
) -> Vec<Query<(HeartRateForm, HeartRatePart)>> {
    let history = Query {
        frame: history_heart_rate_request(TODAY, index).expect(PART_IN_RANGE),
        read: history_heart_rate_part,
    };
    let timed = Query {
        frame: timed_heart_rate_request(index).expect(PART_IN_RANGE),
        read: timed_heart_rate_part,
    };
    match form {
        HeartRateForm::Undecided => vec![history, timed],
        HeartRateForm::History => vec![history],
        HeartRateForm::Timed => vec![timed],
    }
}

fn history_heart_rate_part(payload: &[u8]) -> Result<(HeartRateForm, HeartRatePart), Error> {
    let part = decode_timed_heart_rate(&payload[HISTORY_HEADER_LENGTH..])?;
    Ok((HeartRateForm::History, part))
}

fn timed_heart_rate_part(payload: &[u8]) -> Result<(HeartRateForm, HeartRatePart), Error> {
    Ok((HeartRateForm::Timed, decode_timed_heart_rate(payload)?))
}

fn heart_rate_ring_query(index: u8) -> Query<HeartRatePart> {
    Query {
        frame: heart_rate_ring_request(index).expect(PART_IN_RANGE),
        read: decode_timed_heart_rate,
    }
}

fn half_hour_steps_query(index: u8) -> Query<DayPart<u16>> {
    Query {
        frame: steps_category_request(index).expect(PART_IN_RANGE),
        read: decode_steps_category,
    }
}

fn records_query(position: usize) -> Query<MeasurementRecords> {
    Query {
        frame: RECORD_REQUESTS[position](),
        read: decode_measurement_records,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::{Measurement, SleepStage};

    const NOVEMBER_29_2026: (u16, u8, u8) = (2026, 11, 29);
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn clock_at(hour: u8, minute: u8) -> PhoneClock {
        let (year, month, day) = NOVEMBER_29_2026;
        PhoneClock {
            now: LocalDateTime {
                year,
                month,
                day,
                hour,
                minute,
                second: 0,
            },
            offset: INDIA,
        }
    }

    fn sync_with_days(days: u8) -> HistorySync {
        HistorySync::new(clock_at(10, 0), HistoryDays::new(days), None)
    }

    fn reply(command: u8, payload: &[u8]) -> Frame {
        Frame {
            command,
            payload: payload.to_vec(),
        }
    }

    /// What a reply brings as samples: `None` for an error, `Some(None)` for a reply to no current query.
    fn take_samples(sync: &mut HistorySync, reply: &Frame) -> Option<Option<Vec<Sample>>> {
        let readings = sync.take(reply).ok()?;
        Some(readings.map(|readings| readings.samples))
    }

    fn answer(sync: &mut HistorySync, replies: &[Frame]) {
        for frame in replies {
            let _ = sync.take(frame);
        }
    }

    fn empty_last_night() -> Frame {
        reply(0x32, &[])
    }

    fn scheduled_parts() -> Vec<Frame> {
        (0..4).map(|index| reply(0x35, &[index, 72])).collect()
    }

    fn ring_parts() -> Vec<Frame> {
        (0..20).map(|index| reply(0x36, &[index])).collect()
    }

    #[test]
    fn extends_last_nights_final_sleeping_record_from_0xb6_to_now() {
        let mut sync = sync_with_days(0);
        let packed_deep_at_01_05 = reply(0xB6, &[0x01, 0x00, 0x12, 0x14]);

        assert_eq!(
            take_samples(&mut sync, &packed_deep_at_01_05),
            Some(Some(vec![Sample {
                start: UnixSeconds(1_795_894_500),
                end: UnixSeconds(1_795_926_600),
                measurement: Measurement::Sleep(SleepStage::Deep),
            }]))
        );
    }

    #[test]
    fn fails_on_a_malformed_reply_to_the_current_query() {
        let mut sync = sync_with_days(0);

        assert!(sync.take(&reply(0x32, &[0x01, 0x17, 0x0A, 0x02])).is_err());
    }

    #[test]
    fn asks_only_0xb6_for_a_night_0x33_does_not_keep() {
        assert_eq!(
            frames(earlier_night_queries(3)),
            vec![vec![0xFE, 0xEA, 0x10, 0x07, 0xB6, 0x01, 0x03]]
        );
    }

    #[test]
    fn dates_an_earlier_night_from_the_day_it_ends_without_extending_it() {
        let mut sync = sync_with_days(1);
        answer(&mut sync, &[empty_last_night()]);
        let light_at_23_00_deep_at_02_00 = reply(0x33, &[0x03, 0x01, 23, 0, 0x02, 2, 0]);

        assert_eq!(
            take_samples(&mut sync, &light_at_23_00_deep_at_02_00),
            Some(Some(vec![Sample {
                start: UnixSeconds(1_795_800_600),
                end: UnixSeconds(1_795_811_400),
                measurement: Measurement::Sleep(SleepStage::Light),
            }]))
        );
    }

    #[test]
    fn dates_an_earlier_night_one_day_later_from_20_00() {
        let mut sync = HistorySync::new(clock_at(20, 0), HistoryDays::new(1), None);
        answer(&mut sync, &[empty_last_night()]);
        let light_at_23_00_deep_at_02_00 = reply(0x33, &[0x03, 0x01, 23, 0, 0x02, 2, 0]);

        assert_eq!(
            take_samples(&mut sync, &light_at_23_00_deep_at_02_00),
            Some(Some(vec![Sample {
                start: UnixSeconds(1_795_887_000),
                end: UnixSeconds(1_795_897_800),
                measurement: Measurement::Sleep(SleepStage::Light),
            }]))
        );
    }

    #[test]
    fn keeps_the_sleep_day_until_19_59() {
        let mut sync = HistorySync::new(clock_at(19, 59), HistoryDays::new(1), None);
        answer(&mut sync, &[empty_last_night()]);
        let light_at_23_00_deep_at_02_00 = reply(0x33, &[0x03, 0x01, 23, 0, 0x02, 2, 0]);

        assert_eq!(
            take_samples(&mut sync, &light_at_23_00_deep_at_02_00)
                .flatten()
                .map(|samples| samples[0].start),
            Some(UnixSeconds(1_795_800_600))
        );
    }

    #[test]
    fn caps_history_days_at_the_six_the_watch_keeps() {
        assert_eq!(HistoryDays::new(9), HistoryDays(6));
    }

    #[test]
    fn asks_both_scheduled_heart_rate_forms_after_the_last_history_day() {
        let mut sync = sync_with_days(0);
        answer(&mut sync, &[empty_last_night()]);

        assert_eq!(
            sync.queries(),
            vec![
                vec![0xFE, 0xEA, 0x10, 0x08, 0xB6, 0x02, 0x00, 0x00],
                vec![0xFE, 0xEA, 0x10, 0x06, 0x35, 0x00],
            ]
        );
    }

    #[test]
    fn reads_the_0xb6_02_form_after_its_day_header() {
        let mut sync = sync_with_days(0);
        answer(&mut sync, &[empty_last_night()]);
        answer(
            &mut sync,
            &(0..4)
                .map(|index| reply(0xB6, &[0x02, 0x00, index, 72]))
                .collect::<Vec<_>>(),
        );

        assert_eq!(
            sync.queries(),
            vec![vec![0xFE, 0xEA, 0x10, 0x06, 0x36, 0x00]]
        );
    }

    #[test]
    fn cuts_todays_scheduled_heart_rates_at_now() {
        let mut sync = HistorySync::new(clock_at(0, 12), HistoryDays::new(0), None);
        answer(&mut sync, &[empty_last_night()]);
        let mut parts = scheduled_parts();
        let last = parts.pop().unwrap_or_else(|| reply(0x35, &[]));
        answer(&mut sync, &parts);

        assert_eq!(
            take_samples(&mut sync, &last)
                .flatten()
                .map(|samples| samples.len()),
            Some(3)
        );
    }

    #[test]
    fn asks_the_next_ring_part_until_part_19() {
        let mut sync = sync_with_days(0);
        answer(&mut sync, &[empty_last_night()]);
        answer(&mut sync, &scheduled_parts());
        answer(&mut sync, &ring_parts()[..19]);

        assert_eq!(
            sync.queries(),
            vec![vec![0xFE, 0xEA, 0x10, 0x06, 0x36, 0x13]]
        );
    }

    const STORED_ECG_QUERY: [u8; 6] = [0xFE, 0xEA, 0x10, 0x06, 0x6F, 0x02];
    const HALF_HOUR_STEPS_QUERY: [u8; 6] = [0xFE, 0xEA, 0x10, 0x06, 0x59, 0x00];
    const STORED_AT_MIDNIGHT_UTC: [u8; 5] = [0x01, 0x00, 0x6B, 0x0B, 0x6B];

    fn stored_ecg_on_its_way() -> HistorySync {
        let fetch = Fetch::StoredEcg {
            front_end: EcgFrontEnd::Ti,
            raw_samples: Vec::new(),
        };
        sync_at(fetch, 0)
    }

    fn take_ecg_recordings(sync: &mut HistorySync, reply: &Frame) -> Option<Vec<EcgRecording>> {
        let readings = sync.take(reply).ok().flatten()?;
        Some(readings.ecg_recordings)
    }

    #[test]
    fn asks_for_the_stored_ecg_after_the_ring_when_the_watch_keeps_one() {
        let mut sync = sync_at(Fetch::HeartRateRing(Vec::new()), 0);
        sync.plan.stored_ecg = Some(EcgFrontEnd::Ti);
        answer(&mut sync, &ring_parts());

        assert_eq!(sync.queries(), vec![STORED_ECG_QUERY.to_vec()]);
    }

    #[test]
    fn dates_the_stored_ecg_samples_by_the_0x6f_reply_that_follows_them() {
        let mut sync = stored_ecg_on_its_way();
        let _ = sync.take_ecg_samples(&[0xD4, 0xFE, 0x00, 0x02]);
        let _ = sync.take_ecg_samples(&[0x10, 0x00]);

        assert_eq!(
            take_ecg_recordings(&mut sync, &reply(0x6F, &STORED_AT_MIDNIGHT_UTC)),
            Some(vec![EcgRecording {
                start: UnixSeconds(1_795_910_400),
                sample_rate_hz: 125,
                raw_samples: vec![-300, 512, 16],
                microvolts_per_unit: None,
            }])
        );
    }

    #[test]
    fn keeps_no_recording_when_the_watch_reports_a_failure() {
        let mut sync = stored_ecg_on_its_way();
        let _ = sync.take_ecg_samples(&[0xD4, 0xFE]);

        assert_eq!(
            take_ecg_recordings(&mut sync, &reply(0x6F, &[0x02])),
            Some(Vec::new())
        );
    }

    #[test]
    fn keeps_no_recording_of_a_transfer_without_samples() {
        let mut sync = stored_ecg_on_its_way();

        assert_eq!(
            take_ecg_recordings(&mut sync, &reply(0x6F, &STORED_AT_MIDNIGHT_UTC)),
            Some(Vec::new())
        );
    }

    #[test]
    fn asks_for_the_half_hour_steps_once_the_ecg_ends() {
        let mut sync = stored_ecg_on_its_way();
        answer(&mut sync, &[reply(0x6F, &[0x02])]);

        assert_eq!(sync.queries(), vec![HALF_HOUR_STEPS_QUERY.to_vec()]);
    }

    #[test]
    fn waits_for_the_0x6f_reply_past_other_frames() {
        let mut sync = stored_ecg_on_its_way();

        assert_eq!(take_samples(&mut sync, &reply(0x59, &[0x00])), Some(None));
    }

    #[test]
    fn fails_on_an_ecg_notification_that_splits_a_sample() {
        let mut sync = stored_ecg_on_its_way();

        assert_eq!(
            sync.take_ecg_samples(&[0xD4]),
            Err(Error::InvalidRecordLength {
                length: 1,
                record_length: 2
            })
        );
    }

    #[test]
    fn starts_a_5_second_timer_with_the_stored_ecg_request() {
        assert_eq!(
            stored_ecg_on_its_way().timer(),
            Some(Request::StartTimer {
                id: TimerId(0),
                milliseconds: 5_000,
            })
        );
    }

    #[test]
    fn ends_the_stored_ecg_without_a_recording_when_its_timer_fires_first() {
        let mut sync = stored_ecg_on_its_way();

        assert_eq!(sync.time_out(TimerId(0)), Some(Progress::default()));
    }

    #[test]
    fn asks_for_the_half_hour_steps_once_the_stored_ecg_times_out() {
        let mut sync = stored_ecg_on_its_way();
        let _ = sync.time_out(TimerId(0));

        assert_eq!(sync.queries(), vec![HALF_HOUR_STEPS_QUERY.to_vec()]);
    }

    #[test]
    fn keeps_waiting_for_the_0x6f_reply_once_ecg_samples_arrived() {
        let mut sync = stored_ecg_on_its_way();
        let _ = sync.take_ecg_samples(&[0xD4, 0xFE]);

        assert_eq!(sync.time_out(TimerId(0)), None);
    }

    #[test]
    fn ignores_a_timer_it_did_not_start() {
        let mut sync = stored_ecg_on_its_way();

        assert_eq!(sync.time_out(TimerId(1)), None);
    }

    #[test]
    fn ignores_ecg_notifications_before_the_stored_ecg() {
        let mut sync = sync_at(Fetch::HeartRateRing(Vec::new()), 0);

        assert_eq!(sync.take_ecg_samples(&[0xD4]), Ok(()));
    }

    fn sync_at(fetch: Fetch, history_days: u8) -> HistorySync {
        HistorySync {
            plan: Plan {
                clock: clock_at(10, 0),
                history_days: HistoryDays::new(history_days),
                stored_ecg: None,
            },
            fetch,
            steps_passed: 0,
        }
    }

    const YESTERDAY_ONE_KM: [u8; 10] = [0x01, 0x10, 0x27, 0x00, 0xE8, 0x03, 0x00, 0x32, 0x00, 0x00];
    const YESTERDAY_ONE_KM_SLOTTED: [u8; 14] = [
        0x00, 0x01, 0x10, 0x27, 0x00, 0xAA, 0xE8, 0x03, 0x00, 0xBB, 0x32, 0x00, 0x00, 0xCC,
    ];

    fn yesterdays_distance() -> Sample {
        Sample {
            start: UnixSeconds(1_795_804_200),
            end: UnixSeconds(1_795_890_600),
            measurement: Measurement::Distance { meters: 1_000 },
        }
    }

    fn yesterdays_energy() -> Sample {
        Sample {
            measurement: Measurement::ActiveEnergy { joules: 209_200 },
            ..yesterdays_distance()
        }
    }

    #[test]
    fn asks_both_forms_of_yesterdays_day_totals_once_the_nights_are_in() {
        assert_eq!(
            sync_at(Fetch::DayTotals(1), 1).queries(),
            vec![
                vec![0xFE, 0xEA, 0x10, 0x06, 0x33, 0x01],
                vec![0xFE, 0xEA, 0x10, 0x07, 0xB6, 0x00, 0x01],
            ]
        );
    }

    #[test]
    fn asks_only_0xb6_for_day_totals_0x33_does_not_keep() {
        assert_eq!(
            frames(day_totals_queries(3)),
            vec![vec![0xFE, 0xEA, 0x10, 0x07, 0xB6, 0x00, 0x03]]
        );
    }

    #[test]
    fn reads_a_days_distance_and_energy_from_the_0x33_form() {
        let mut sync = sync_at(Fetch::DayTotals(1), 1);

        assert_eq!(
            take_samples(&mut sync, &reply(0x33, &YESTERDAY_ONE_KM)),
            Some(Some(vec![yesterdays_distance(), yesterdays_energy()]))
        );
    }

    #[test]
    fn reads_a_days_distance_and_energy_from_the_0xb6_form() {
        let mut sync = sync_at(Fetch::DayTotals(1), 1);

        assert_eq!(
            take_samples(&mut sync, &reply(0xB6, &YESTERDAY_ONE_KM_SLOTTED)),
            Some(Some(vec![yesterdays_distance(), yesterdays_energy()]))
        );
    }

    #[test]
    fn asks_the_next_days_totals_until_the_last_history_day() {
        let mut sync = sync_at(Fetch::DayTotals(1), 2);
        answer(&mut sync, &[reply(0x33, &YESTERDAY_ONE_KM)]);

        assert_eq!(
            sync.queries(),
            vec![
                vec![0xFE, 0xEA, 0x10, 0x06, 0x33, 0x02],
                vec![0xFE, 0xEA, 0x10, 0x07, 0xB6, 0x00, 0x02],
            ]
        );
    }

    #[test]
    fn asks_the_scheduled_heart_rate_after_the_last_day_total() {
        let mut sync = sync_at(Fetch::DayTotals(2), 2);
        answer(
            &mut sync,
            &[reply(
                0xB6,
                &[0x00, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            )],
        );

        assert_eq!(
            sync.queries(),
            vec![
                vec![0xFE, 0xEA, 0x10, 0x08, 0xB6, 0x02, 0x00, 0x00],
                vec![0xFE, 0xEA, 0x10, 0x06, 0x35, 0x00],
            ]
        );
    }

    #[test]
    fn ignores_a_day_total_of_another_day() {
        let mut sync = sync_at(Fetch::DayTotals(2), 2);

        assert_eq!(
            take_samples(&mut sync, &reply(0x33, &YESTERDAY_ONE_KM)),
            Some(None)
        );
    }

    #[test]
    fn reads_breath_rates_and_moves_to_the_scheduled_temperature_state() {
        let mut sync = sync_at(Fetch::BreathRate, 0);
        let breath_rate_16_at_08_00 = reply(0xB9, &[0x1A, 0x02, 0x07, 16, 0x00, 0x6B, 0x0B, 0x6B]);

        assert_eq!(
            (
                take_samples(&mut sync, &breath_rate_16_at_08_00),
                sync.queries()
            ),
            (
                Some(Some(vec![Sample {
                    start: UnixSeconds(1_795_919_400),
                    end: UnixSeconds(1_795_919_400),
                    measurement: Measurement::RespiratoryRate {
                        breaths_per_minute: 16
                    },
                }])),
                vec![vec![0xFE, 0xEA, 0x10, 0x06, 0x3B, 0x03]]
            )
        );
    }

    #[test]
    fn asks_for_breath_rates_after_the_stress_records() {
        assert_eq!(
            sync_at(Fetch::BreathRate, 0).queries(),
            vec![vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x1A, 0x02]]
        );
    }

    #[test]
    fn asks_whether_the_watch_has_hrv_after_the_last_measurement_records() {
        let mut sync = sync_at(Fetch::Records(RECORD_REQUESTS.len() - 1), 0);
        answer(&mut sync, &[reply(0xAB, &[0x02, 0x00])]);

        assert_eq!(
            sync.queries(),
            vec![vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x16, 0x04]]
        );
    }

    #[test]
    fn asks_for_hrv_records_when_the_watch_has_hrv() {
        let mut sync = sync_at(Fetch::HrvSupport, 0);
        answer(&mut sync, &[reply(0xB9, &[0x16, 0x04, 0x01])]);

        assert_eq!(
            sync.queries(),
            vec![vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x16, 0x02]]
        );
    }

    #[test]
    fn skips_to_stress_when_the_watch_has_no_hrv() {
        let mut sync = sync_at(Fetch::HrvSupport, 0);
        answer(&mut sync, &[reply(0xB9, &[0x16, 0x04, 0x00])]);

        assert_eq!(
            sync.queries(),
            vec![vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x11, 0x02]]
        );
    }

    #[test]
    fn leaves_the_hrv_support_step_on_a_stress_support_reply() {
        let mut sync = sync_at(Fetch::HrvSupport, 0);

        assert_eq!(
            take_samples(&mut sync, &reply(0xB9, &[0x11, 0x04, 0x01])),
            Some(None)
        );
    }

    #[test]
    fn keeps_the_hrv_records_from_1_to_249_and_moves_to_stress() {
        let mut sync = sync_at(Fetch::HrvRecords, 0);
        let hrv_0_48_and_250_at_08_00 = reply(
            0xB9,
            &[
                0x16, 0x02, 0x07, 0, 0x00, 0x6B, 0x0B, 0x6B, 48, 0x00, 0x6B, 0x0B, 0x6B, 250, 0x00,
                0x6B, 0x0B, 0x6B,
            ],
        );

        assert_eq!(
            (
                take_samples(&mut sync, &hrv_0_48_and_250_at_08_00),
                sync.queries()
            ),
            (
                Some(Some(vec![Sample {
                    start: UnixSeconds(1_795_919_400),
                    end: UnixSeconds(1_795_919_400),
                    measurement: Measurement::HeartRateVariability { milliseconds: 48 },
                }])),
                vec![vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x11, 0x02]]
            )
        );
    }

    #[test]
    fn leaves_the_hrv_step_on_a_stress_reply() {
        let mut sync = sync_at(Fetch::HrvRecords, 0);
        let stress = reply(0xB9, &[0x11, 0x02, 0x07, 45, 0x00, 0x6B, 0x0B, 0x6B]);

        assert_eq!(take_samples(&mut sync, &stress), Some(None));
    }

    #[test]
    fn keeps_the_scored_stress_records_and_moves_to_breath_rates() {
        let mut sync = sync_at(Fetch::Stress, 0);
        let scores_0_and_45_at_08_00 = reply(
            0xB9,
            &[
                0x11, 0x02, 0x07, 0x00, 0x00, 0x6B, 0x0B, 0x6B, 45, 0x00, 0x6B, 0x0B, 0x6B,
            ],
        );

        assert_eq!(
            (
                take_samples(&mut sync, &scores_0_and_45_at_08_00),
                sync.queries()
            ),
            (
                Some(Some(vec![Sample {
                    start: UnixSeconds(1_795_919_400),
                    end: UnixSeconds(1_795_919_400),
                    measurement: Measurement::Stress { score: 45 },
                }])),
                vec![vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x1A, 0x02]]
            )
        );
    }

    #[test]
    fn leaves_the_stress_step_on_a_breath_rate_reply() {
        let mut sync = sync_at(Fetch::Stress, 0);
        let breath_rate = reply(0xB9, &[0x1A, 0x02, 0x07, 16, 0x00, 0x6B, 0x0B, 0x6B]);

        assert_eq!(take_samples(&mut sync, &breath_rate), Some(None));
    }

    fn temperature_sample(start: u32, deci_celsius: u16) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + 1_800),
            measurement: Measurement::SkinTemperature { deci_celsius },
        }
    }

    #[test]
    fn asks_for_todays_first_half_day_once_scheduled_temperature_is_on() {
        let mut sync = sync_at(Fetch::TemperatureState, 0);
        answer(&mut sync, &[reply(0x3B, &[0x03, 0x01])]);

        assert_eq!(
            sync.queries(),
            vec![vec![0xFE, 0xEA, 0x10, 0x07, 0x3B, 0x04, 0x00]]
        );
    }

    #[test]
    fn finishes_when_scheduled_temperature_is_off() {
        let mut sync = sync_at(Fetch::TemperatureState, 0);
        answer(&mut sync, &[reply(0x3B, &[0x03, 0x00])]);

        assert!(sync.is_done());
    }

    #[test]
    fn finishes_when_scheduled_temperature_is_not_available() {
        let mut sync = sync_at(Fetch::TemperatureState, 0);
        answer(&mut sync, &[reply(0x3B, &[0x03, 0xFF])]);

        assert!(sync.is_done());
    }

    #[test]
    fn ignores_a_measurement_result_while_waiting_for_the_state() {
        let mut sync = sync_at(Fetch::TemperatureState, 0);

        assert_eq!(
            take_samples(&mut sync, &reply(0x3B, &[0x00, 0x6D, 0x01])),
            Some(None)
        );
    }

    #[test]
    fn reads_this_mornings_temperatures_before_noon_and_finishes() {
        let mut sync = sync_at(Fetch::ScheduledTemperature(Vec::new()), 0);
        let part_0 = reply(0x3B, &[0x04, 0x00, 0x6D, 0x01, 0x6E, 0x01, 0x00, 0x00]);

        assert_eq!(
            (take_samples(&mut sync, &part_0), sync.is_done()),
            (
                Some(Some(vec![
                    temperature_sample(1_795_890_600, 365),
                    temperature_sample(1_795_892_400, 366),
                ])),
                true
            )
        );
    }

    #[test]
    fn asks_for_this_morning_after_noon_and_cuts_the_afternoon_at_now() {
        let mut sync = HistorySync {
            plan: Plan {
                clock: clock_at(14, 0),
                history_days: HistoryDays::new(0),
                stored_ecg: None,
            },
            fetch: Fetch::ScheduledTemperature(Vec::new()),
            steps_passed: 0,
        };
        let afternoon_6_slots = reply(
            0x3B,
            &[
                0x04, 0x00, 0x6D, 0x01, 0x6D, 0x01, 0x6D, 0x01, 0x6D, 0x01, 0x6D, 0x01, 0x6D, 0x01,
            ],
        );
        let morning_367 = reply(0x3B, &[0x04, 0x01, 0x6F, 0x01]);
        answer(&mut sync, &[afternoon_6_slots]);
        let next_query = sync.queries();

        assert_eq!(
            (next_query, take_samples(&mut sync, &morning_367)),
            (
                vec![vec![0xFE, 0xEA, 0x10, 0x07, 0x3B, 0x04, 0x01]],
                Some(Some(vec![
                    temperature_sample(1_795_933_800, 365),
                    temperature_sample(1_795_935_600, 365),
                    temperature_sample(1_795_937_400, 365),
                    temperature_sample(1_795_939_200, 365),
                    temperature_sample(1_795_890_600, 367),
                ]))
            )
        );
    }
}
