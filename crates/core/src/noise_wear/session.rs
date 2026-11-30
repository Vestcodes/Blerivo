use super::Error;
use super::call::Call;
use super::link::{Link, Sent, SessionNumbers};
use super::stream::{Pushes, require_streamable};
use super::sync::HealthSync;
use super::{
    AppKeyPair, BindDecision, BindState, ClockTime, Format, HourFormat, PairingKey, Plain,
    SealedMessage, TimeZone, bind_result, check_device_token, decode_bind_ack,
    decode_device_public_key, decode_device_status, decode_message, exchange_public_key,
    get_device_status, monitor_real_time_data, request_bind, sync_runtime, verify_token,
};
use crate::session::{
    Characteristic, Event, LiveMeasurement, LiveSettings, Progress, Request, SavedState, Session,
    SessionError, UnsupportedMeasurement, Uuid,
};
use crate::time::{LocalDateTime, UtcOffset};

const PACKETS_UUID: u16 = 0xB901;
const PACKETS: Characteristic = Characteristic {
    service: Uuid::short(0xB167),
    uuid: Uuid::short(PACKETS_UUID),
};
const SETTLE_BEFORE_SUBSCRIBING_MS: u32 = 100;

/// Whether the phone holds the key of an earlier bind.
#[derive(Debug)]
pub enum Pairing {
    /// The wearer approves the bind on the watch, so the app's timeout must leave them time (20 s by default).
    First(AppKeyPair),
    /// The key an earlier bind agreed, from the token the app stored.
    Reconnect(PairingKey),
}

impl Pairing {
    /// A new bind needs an unbound watch and a login a bound one; the vendor app stops otherwise.
    fn expected_bind_state(&self) -> BindState {
        match self {
            Pairing::First(_) => BindState::Unbound,
            Pairing::Reconnect(_) => BindState::Bound,
        }
    }
}

/// What the phone knows before it connects; the watch, not the phone, decides which days of history it holds.
#[derive(Debug)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now.
    pub offset: UtcOffset,
    /// The phone's Java time zone, which SYNC_RUNTIME sends with the clock.
    pub zone: TimeZone,
    pub hour_format: HourFormat,
    pub pairing: Pairing,
    pub session_numbers: SessionNumbers,
}

/// The phone clock and settings SYNC_RUNTIME carries.
struct PhoneClock {
    now: LocalDateTime,
    offset: UtcOffset,
    zone: TimeZone,
    hour_format: HourFormat,
}

impl PhoneClock {
    fn clock_time(&self) -> Result<ClockTime, Error> {
        Ok(ClockTime {
            now: self
                .now
                .instant(self.offset)
                .ok_or(Error::ClockOutOfRange)?,
            hour_format: self.hour_format,
            zone: self.zone.clone(),
        })
    }
}

/// One Noise_Wear sync: device status, a new bind or a token login, the clock, then the stored health blocks, or
/// the health results the watch pushes once asked to until stopped.
pub struct NoiseWearSession {
    clock: PhoneClock,
    purpose: Purpose,
    agreed_key: Option<PairingKey>,
    step: Step,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveMeasurement),
}

enum Step {
    AwaitingServices {
        pairing: Pairing,
        numbers: SessionNumbers,
    },
    Calling(Box<InFlight>),
    Streaming(Box<Streaming>),
    Finished,
}

/// A live session's link, the key every push is sealed with, and what it does with each push.
struct Streaming {
    link: Link,
    key: PairingKey,
    pushes: Pushes,
}

/// The link, the command waiting for its response, and what that command is for.
struct InFlight {
    link: Link,
    call: Call,
    stage: Stage,
}

/// What the command in flight is for, holding the keys the next command needs.
enum Stage {
    ReadingStatus(Pairing),
    RequestingBind(AppKeyPair),
    ExchangingKeys(AppKeyPair),
    VerifyingNewKey(PairingKey),
    VerifyingStoredKey(PairingKey),
    CompletingBind(PairingKey),
    SyncingRuntime(PairingKey),
    SyncingHealth(PairingKey, HealthSync),
    SubscribingToPushes(PairingKey, Pushes),
}

impl Stage {
    fn key(&self) -> Option<&PairingKey> {
        match self {
            Stage::ReadingStatus(Pairing::Reconnect(key))
            | Stage::VerifyingNewKey(key)
            | Stage::VerifyingStoredKey(key)
            | Stage::CompletingBind(key)
            | Stage::SyncingRuntime(key)
            | Stage::SyncingHealth(key, _)
            | Stage::SubscribingToPushes(key, _) => Some(key),
            Stage::ReadingStatus(Pairing::First(_))
            | Stage::RequestingBind(_)
            | Stage::ExchangingKeys(_) => None,
        }
    }

    /// Before a key exists every transfer is OPEN; after, its format byte says whether it is AES.
    fn open(&self, sealed: &SealedMessage) -> Result<Vec<u8>, Error> {
        match self.key() {
            Some(key) => sealed.message(key),
            None => sealed.plain_message(),
        }
    }
}

type Advance = Result<(Step, Progress), SessionError>;

impl NoiseWearSession {
    pub fn new(config: SessionConfig) -> Self {
        let SessionConfig {
            now,
            offset,
            zone,
            hour_format,
            pairing,
            session_numbers,
        } = config;
        NoiseWearSession {
            purpose: Purpose::History,
            clock: PhoneClock {
                now,
                offset,
                zone,
                hour_format,
            },
            agreed_key: None,
            step: Step::AwaitingServices {
                pairing,
                numbers: session_numbers,
            },
        }
    }

    /// Asks the watch to push its health results after the clock, and streams the readings of `measurement`.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let measurement = require_streamable(live.measurement)?;
        Ok(NoiseWearSession {
            purpose: Purpose::Live(measurement),
            ..Self::new(config)
        })
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (
                Step::Streaming(streaming),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if streaming.link.hears(characteristic) => take_push(*streaming, &value),
            (Step::AwaitingServices { pairing, numbers }, Event::Connected { characteristics }) => {
                connect(pairing, numbers, &characteristics)
            }
            (
                Step::Calling(in_flight),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if in_flight.link.hears(characteristic) => self.take_notification(*in_flight, &value),
            (step, _) => unchanged(step),
        }
    }

    fn take_notification(&mut self, in_flight: InFlight, value: &[u8]) -> Advance {
        let InFlight {
            mut link,
            mut call,
            stage,
        } = in_flight;
        let received = link.take(value)?;
        let answer = match &received.message {
            Some(sealed) => call.take(decode_message(&stage.open(sealed)?)?),
            None => None,
        };
        let Some(answer) = answer else {
            let step = Step::Calling(Box::new(InFlight { link, call, stage }));
            return Ok((step, requesting(received.writes)));
        };
        let (step, progress) = self.answered(link, stage, answer)?;
        let requests = [received.writes, progress.requests].concat();
        Ok((
            step,
            Progress {
                requests,
                ..progress
            },
        ))
    }

    fn answered(&mut self, link: Link, stage: Stage, answer: Result<Vec<u8>, Error>) -> Advance {
        match stage {
            Stage::ReadingStatus(pairing) => read_status(link, pairing, &answer?),
            Stage::RequestingBind(key_pair) => take_bind_decision(link, key_pair, &answer?),
            Stage::ExchangingKeys(key_pair) => agree_key(link, &key_pair, &answer?),
            Stage::VerifyingNewKey(key) => {
                check_device_token(&answer?, &key)?;
                complete_bind(link, key)
            }
            Stage::VerifyingStoredKey(key) => {
                check_device_token(&answer?, &key)?;
                self.send_runtime(link, key)
            }
            Stage::CompletingBind(key) => {
                answer?;
                self.agreed_key = Some(key.clone());
                self.send_runtime(link, key)
            }
            Stage::SyncingRuntime(key) => {
                answer?;
                self.begin_health(link, key)
            }
            Stage::SubscribingToPushes(key, pushes) => {
                answer?;
                Ok((
                    Step::Streaming(Box::new(Streaming { link, key, pushes })),
                    Progress::default(),
                ))
            }
            Stage::SyncingHealth(key, mut sync) => {
                let samples = sync.take(answer)?;
                let (step, progress) = sync_health(link, key, sync)?;
                Ok((
                    step,
                    Progress {
                        samples,
                        ..progress
                    },
                ))
            }
        }
    }

    fn begin_health(&self, mut link: Link, key: PairingKey) -> Advance {
        match self.purpose {
            Purpose::History => sync_health(link, key, HealthSync::new(self.clock.offset)),
            Purpose::Live(measurement) => {
                let sent = link.send(&monitor_real_time_data(), &key)?;
                let pushes = Pushes::new(measurement, self.clock.offset);
                Ok(calling(link, sent, Stage::SubscribingToPushes(key, pushes)))
            }
        }
    }

    fn send_runtime(&self, mut link: Link, key: PairingKey) -> Advance {
        let sent = link.send(&sync_runtime(&self.clock.clock_time()?), &key)?;
        Ok(calling(link, sent, Stage::SyncingRuntime(key)))
    }
}

impl Session for NoiseWearSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    fn saved_state(&self) -> Option<SavedState> {
        self.agreed_key.as_ref().map(PairingKey::to_saved_state)
    }
}

/// The vendor app waits 100 ms after discovery, subscribes to B901, then asks the device status.
fn connect(
    pairing: Pairing,
    numbers: SessionNumbers,
    characteristics: &[Characteristic],
) -> Advance {
    let mut link = Link::new(require_packets(characteristics)?, numbers);
    let sent = link.send(&get_device_status(), &Plain)?;
    let opening = vec![
        Request::Pause {
            milliseconds: SETTLE_BEFORE_SUBSCRIBING_MS,
        },
        Request::Subscribe(PACKETS),
    ];
    let (step, progress) = calling(link, sent, Stage::ReadingStatus(pairing));
    let requests = [opening, progress.requests].concat();
    Ok((step, requesting(requests)))
}

fn read_status(mut link: Link, pairing: Pairing, value: &[u8]) -> Advance {
    let status = decode_device_status(value)?;
    expect_bind_state(pairing.expected_bind_state(), status.bind.state)?;
    link.use_device_mtu(status.limits.device_mtu)?;
    match pairing {
        Pairing::First(key_pair) => {
            let sent = link.send(&request_bind(), &Plain)?;
            Ok(calling(link, sent, Stage::RequestingBind(key_pair)))
        }
        Pairing::Reconnect(key) => {
            let sent = link.send(&verify_token(&key), &Plain)?;
            Ok(calling(link, sent, Stage::VerifyingStoredKey(key)))
        }
    }
}

fn take_bind_decision(mut link: Link, key_pair: AppKeyPair, value: &[u8]) -> Advance {
    match decode_bind_ack(value)? {
        BindDecision::Approve => {
            let sent = link.send(&exchange_public_key(&key_pair), &Plain)?;
            Ok(calling(link, sent, Stage::ExchangingKeys(key_pair)))
        }
        decision => Err(Error::BindDeclined { decision }.into()),
    }
}

fn agree_key(mut link: Link, key_pair: &AppKeyPair, value: &[u8]) -> Advance {
    let key = key_pair.pairing_key(&decode_device_public_key(value)?)?;
    let sent = link.send(&verify_token(&key), &Plain)?;
    Ok(calling(link, sent, Stage::VerifyingNewKey(key)))
}

fn complete_bind(mut link: Link, key: PairingKey) -> Advance {
    let sent = link.send(&bind_result(), &key)?;
    Ok(calling(link, sent, Stage::CompletingBind(key)))
}

fn require_packets(characteristics: &[Characteristic]) -> Result<Characteristic, Error> {
    characteristics
        .iter()
        .copied()
        .find(|characteristic| *characteristic == PACKETS)
        .ok_or(Error::MissingCharacteristic { uuid: PACKETS_UUID })
}

fn expect_bind_state(expected: BindState, actual: BindState) -> Result<(), Error> {
    if expected == actual {
        Ok(())
    } else {
        Err(Error::UnexpectedBindState { expected, actual })
    }
}

/// The watch's requests each get SUCCESS in the format they came in; a health push also gives its readings.
fn take_push(streaming: Streaming, value: &[u8]) -> Advance {
    let Streaming {
        mut link,
        key,
        mut pushes,
    } = streaming;
    let received = link.take(value)?;
    let mut progress = requesting(received.writes);
    if let Some(sealed) = &received.message {
        let message = decode_message(&sealed.message(&key)?)?;
        if let Some(heard) = pushes.hear(message)? {
            let answer = match sealed.format {
                Format::Aes => link.reply(&heard.answer, &key)?,
                _ => link.reply(&heard.answer, &Plain)?,
            };
            progress.requests.extend(answer);
            progress.samples = heard.samples;
        }
    }
    Ok((
        Step::Streaming(Box::new(Streaming { link, key, pushes })),
        progress,
    ))
}

/// Sends the health pass's next command, or finishes once it has none.
fn sync_health(mut link: Link, key: PairingKey, sync: HealthSync) -> Advance {
    let Some(command) = sync.command()? else {
        return Ok((Step::Finished, finished()));
    };
    let sent = link.send(&command, &key)?;
    Ok(calling(link, sent, Stage::SyncingHealth(key, sync)))
}

fn calling(link: Link, sent: Sent, stage: Stage) -> (Step, Progress) {
    let step = Step::Calling(Box::new(InFlight {
        link,
        call: sent.call,
        stage,
    }));
    (step, requesting(sent.requests))
}

fn unchanged(step: Step) -> Advance {
    Ok((step, Progress::default()))
}

fn requesting(requests: Vec<Request>) -> Progress {
    Progress {
        requests,
        ..Progress::default()
    }
}

fn finished() -> Progress {
    Progress {
        finished: true,
        ..Progress::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise_wear::{
        Ack, AckCode, ChunkSize, Cmd, CommandPacket, IncomingTransfer, Message, MessageKind,
        MessageSession, NextWrites, OutgoingTransfer, Packet, Protection, Request as Command,
        ResponseCode, TransferSession, decode_packet, success_response,
    };
    use crate::readings::{Measurement, Sample};
    use crate::time::UnixSeconds;

    const RFC_5903_INITIATOR_SECRET: &str =
        "c88f01f510d9ac3f70a292daa2316de544e9aab8afe84049c62a9c57862d1433";
    const RFC_5903_SHARED_X: &str =
        "d6840f6b42f6edafd13116e0e12565202fef8e9ece7dce03812464d04b9442de";
    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const OTHER: Characteristic = Characteristic {
        service: Uuid::short(0xB167),
        uuid: Uuid::short(0xB902),
    };
    const STATUS_CMD_PACKET: &str = "0000000110000100";
    const BOUND_STATUS: [&str; 2] = [
        "0000000120000100",
        concat!(
            "01004a1e0864108020180120002a130801120f1a05312e302e302a040803101e4040",
            "6caf"
        ),
    ];
    const UNBOUND_STATUS: [&str; 2] = [
        "0000000120000100",
        concat!(
            "01004a1e0864108020180120002a130801120f1a05312e302e302a040802101e4040",
            "3d05"
        ),
    ];

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn stored_key() -> PairingKey {
        PairingKey::from_token(&hex(RFC_5903_SHARED_X)).unwrap()
    }

    fn fresh_key_pair() -> AppKeyPair {
        let secret = hex(RFC_5903_INITIATOR_SECRET).try_into().unwrap();
        AppKeyPair::from_secret(&secret).unwrap()
    }

    fn config(pairing: Pairing) -> SessionConfig {
        SessionConfig {
            now: NOVEMBER_29_2026_10_AM,
            offset: INDIA,
            zone: TimeZone {
                id: "Asia/Kolkata".to_string(),
                offset_seconds: 19_800,
                dst_savings_seconds: 0,
            },
            hour_format: HourFormat::Hour24,
            pairing,
            session_numbers: SessionNumbers::starting_at(0x1000),
        }
    }

    fn notified(value: &str) -> Event {
        Event::Notified {
            characteristic: PACKETS,
            value: hex(value),
        }
    }

    fn connected(pairing: Pairing) -> NoiseWearSession {
        let mut session = NoiseWearSession::new(config(pairing));
        let _ = session.handle(Event::Connected {
            characteristics: vec![PACKETS],
        });
        session
    }

    /// The progress after the last packet, or the first error.
    fn watch_sends(session: &mut NoiseWearSession, packets: &[&str]) -> Result<Progress, Error> {
        let mut last = Progress::default();
        for packet in packets {
            last = session.handle(notified(packet)).map_err(|error| {
                error
                    .downcast_ref::<Error>()
                    .cloned()
                    .expect("a noise_wear error")
            })?;
        }
        Ok(last)
    }

    fn write(value: &str) -> Request {
        Request::Write {
            characteristic: PACKETS,
            value: hex(value),
            with_response: false,
        }
    }

    fn writes(values: &[&str]) -> Vec<Request> {
        values.iter().map(|value| write(value)).collect()
    }

    #[test]
    fn rejects_a_watch_without_the_b901_characteristic() {
        let mut session = NoiseWearSession::new(config(Pairing::Reconnect(stored_key())));
        let result = session.handle(Event::Connected {
            characteristics: vec![OTHER],
        });

        assert_eq!(
            result
                .err()
                .and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::MissingCharacteristic { uuid: 0xB901 })
        );
    }

    #[test]
    fn fails_when_a_login_finds_the_watch_unbound() {
        let mut session = connected(Pairing::Reconnect(stored_key()));

        assert_eq!(
            watch_sends(&mut session, &UNBOUND_STATUS),
            Err(Error::UnexpectedBindState {
                expected: BindState::Bound,
                actual: BindState::Unbound
            })
        );
    }

    #[test]
    fn logs_in_by_verifying_the_stored_key_once_the_watch_reports_bound() {
        let mut session = connected(Pairing::Reconnect(stored_key()));
        let _ = watch_sends(&mut session, &BOUND_STATUS);

        assert_eq!(
            watch_sends(&mut session, &["0000010310010800"]).map(|progress| progress.requests),
            Ok(writes(&[concat!(
                "0100421f0868108220180120002a140a120a103d757a7dd597baa8d4aa7e1d3ef71ced",
                "832b"
            )]))
        );
    }

    #[test]
    fn fails_when_the_watch_proof_was_made_with_another_key() {
        let mut session = connected(Pairing::Reconnect(stored_key()));
        let _ = watch_sends(&mut session, &BOUND_STATUS);
        let app_probe_as_proof = [
            "0000000220000100",
            concat!(
                "01004a210868108220180120002a16080112120a103d757a7dd597baa8d4aa7e1d3ef71ced",
                "cd5b"
            ),
        ];

        assert_eq!(
            watch_sends(&mut session, &app_probe_as_proof),
            Err(Error::TokenMismatch)
        );
    }

    #[test]
    fn fails_when_the_wearer_cancels_the_bind() {
        let mut session = connected(Pairing::First(fresh_key_pair()));
        let _ = watch_sends(&mut session, &UNBOUND_STATUS);
        let cancel = [
            "0000000220000100",
            "01004a110865108220180120002a06080112020802a4fb",
        ];

        assert_eq!(
            watch_sends(&mut session, &cancel),
            Err(Error::BindDeclined {
                decision: BindDecision::Cancel
            })
        );
    }

    #[test]
    fn only_acks_a_reply_from_another_session() {
        let mut session = connected(Pairing::Reconnect(stored_key()));
        let other_session = [
            "0000000220000100",
            concat!(
                "01004a1e0864109913180120002a130801120f1a05312e302e302a040803101e4040",
                "171a"
            ),
        ];

        assert_eq!(
            watch_sends(&mut session, &other_session).map(|progress| progress.requests),
            Ok(writes(&["0000010220000800"]))
        );
    }

    #[test]
    fn ignores_a_notification_on_another_characteristic() {
        let mut session = connected(Pairing::Reconnect(stored_key()));
        let progress = session.handle(Event::Notified {
            characteristic: OTHER,
            value: hex(BOUND_STATUS[0]),
        });

        assert_eq!(progress.ok(), Some(Progress::default()));
    }

    #[test]
    fn refuses_a_phone_clock_past_2106() {
        let clock = PhoneClock {
            now: LocalDateTime {
                year: 2107,
                ..NOVEMBER_29_2026_10_AM
            },
            offset: INDIA,
            zone: config(Pairing::Reconnect(stored_key())).zone,
            hour_format: HourFormat::Hour12,
        };

        assert_eq!(clock.clock_time().err(), Some(Error::ClockOutOfRange));
    }

    #[test]
    fn keeps_the_stored_key_out_of_debug_output() {
        assert_eq!(
            format!("{:?}", Pairing::Reconnect(stored_key())),
            "Reconnect(PairingKey { .. })"
        );
    }

    const WATCH_PACKETS: [(&str, &str); 48] = [
        ("status ready", "0000010110010800"),
        ("status done", "0000010110000800"),
        ("status reply cmd", "0000000120000100"),
        ("status reply", UNBOUND_STATUS[1]),
        ("bind request ready", "0000010310010800"),
        ("bind request done", "0000010310000800"),
        ("bind request reply cmd", "0000000220000100"),
        (
            "bind request reply",
            "01004a110865108220180120002a06080112020801c7cb",
        ),
        ("public key ready", "0000010510010800"),
        ("public key lost", "0000010510050a000200"),
        ("public key done", "0000010510000800"),
        ("public key reply cmd", "0000000320000200"),
        (
            "public key reply part",
            concat!(
                "01004a510867108420180120002a46080112420a40d12dfb5289c8d4f81208b70270398c34",
                "2296970a0bccb74c736fc7554494bf6356fbf3ca366cc23e"
            ),
        ),
        (
            "public key reply",
            "02008157854c13c58d6aac23f046ada30f8353e74f33039872abd601",
        ),
        ("token ready", "0000010710010800"),
        ("token done", "0000010710000800"),
        ("token reply cmd", "0000000420000100"),
        (
            "token reply",
            concat!(
                "01004a210868108620180120002a16080112120a103b15746aca8ce5a98cd70b0a3b807fe8",
                "84f5"
            ),
        ),
        ("bind result ready", "0000010910010800"),
        ("bind result done", "0000010910000800"),
        ("bind result reply cmd", "0000000520010100"),
        (
            "bind result reply",
            "0100304b39518b53f1e5b9c44d716ebb2c734d",
        ),
        ("runtime ready", "0000010b10010800"),
        (
            "runtime done glued to the reply",
            "0000010b100008000000000620010100",
        ),
        ("runtime reply", "0100304839f09acb5bdda0e56d5b46b125abb308"),
        ("brief ready", "0000010d10010800"),
        ("battery push cmd", "0000000130010100"),
        (
            "battery push data",
            "01003856393c8b5bb1e5b9c44d7169b92ea20943873a",
        ),
        ("brief done", "0000010d10000800"),
        ("brief reply cmd", "0000000720010100"),
        (
            "brief reply",
            "0100305a399499cb5ddda0e56d5b46a325ab8b4c7b73535b7d2965818d945b8ccf8b",
        ),
        ("h1 ready", "0000010f10010800"),
        ("find phone", "0000022000"),
        ("h1 done", "0000010f10000800"),
        ("h1 reply cmd", "0000000820010500"),
        (
            "h1 reply 1",
            "010030d3333036d9c17398fc4c7b6c99a5a8914163f239605f211fb993d75bd47aa9f0b85533eb99c0fd986478b96267c62db19d6c4609964cb32e7d25",
        ),
        (
            "h1 reply 2",
            "0200b29723f64484e51acced2eff8278034396f0ee95dc82c95db1602076bc3bf28b00133aec8067b558bd330de78dfb138225d0098dfe21fd7bf69b74",
        ),
        (
            "h1 reply 3",
            "030004caee7dd0b8741b08c81b1fac37d999a6ef484a42f0b0a989117e1ca06f8d403d480fda9c3655c26bd1eb0a56681042db5c1a4a35f0334c3a4268",
        ),
        (
            "h1 reply 4",
            "0400b17c9a13ed6aae5ff211e2202d80d57f990203be9669992577d55eb29bc93cef8a8a8d9573e45c5b83629daf07ed2c5eb59c77c6c24c35f9ffa2f3",
        ),
        (
            "h1 reply 5",
            "05003054a519d61e15be3b7208a92e9aca5bfdf2b963678751382deed44d975cf152058670408816fcb33f3958cb155d",
        ),
        ("h2 ready", "0000011110010800"),
        ("h2 done", "0000011110000800"),
        ("h2 reply cmd", "0000000920010100"),
        ("h2 not found", "01003048399599cb41dda0e56d5b46b125a94f1a"),
        ("delete ready", "0000011310010800"),
        ("delete done", "0000011310000800"),
        ("delete reply cmd", "0000000a20010100"),
        ("delete reply", "01003048399799cb43dda0e56d5b46b125ab416e"),
    ];

    fn conversation_events() -> Vec<(String, Event)> {
        let opening = [
            (
                "connected",
                Event::Connected {
                    characteristics: vec![OTHER, PACKETS],
                },
            ),
            ("subscribed", Event::Subscribed(PACKETS)),
            ("written", Event::Written(PACKETS)),
        ];
        let watch_packets = WATCH_PACKETS
            .iter()
            .map(|&(label, value)| (label, notified(value)));
        opening
            .into_iter()
            .chain(watch_packets)
            .map(|(label, event)| (label.to_owned(), event))
            .collect()
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse(session: &mut NoiseWearSession) -> Result<Vec<(String, Progress)>, String> {
        conversation_events()
            .into_iter()
            .map(|(label, event)| {
                session
                    .handle(event)
                    .map(|progress| (label.clone(), progress))
                    .map_err(|error| format!("{label}: {error}"))
            })
            .collect()
    }

    fn first_bind() -> NoiseWearSession {
        NoiseWearSession::new(config(Pairing::First(fresh_key_pair())))
    }

    fn progress_after(label: &str) -> Option<Progress> {
        converse(&mut first_bind())
            .ok()?
            .into_iter()
            .find(|(event, _)| event == label)
            .map(|(_, progress)| progress)
    }

    fn requests_after(label: &str) -> Option<Vec<Request>> {
        progress_after(label).map(|progress| progress.requests)
    }

    #[test]
    fn conversation_subscribes_after_100_ms_then_opens_the_status_transfer() {
        assert_eq!(
            requests_after("connected"),
            Some(vec![
                Request::Pause { milliseconds: 100 },
                Request::Subscribe(PACKETS),
                write(STATUS_CMD_PACKET),
            ])
        );
    }

    #[test]
    fn conversation_writes_the_open_status_request_once_the_watch_is_ready() {
        assert_eq!(
            requests_after("status ready"),
            Some(writes(&["0100420d0864108020180120002a020a006e97"]))
        );
    }

    #[test]
    fn conversation_acks_the_status_then_asks_the_wearer_to_bind() {
        assert_eq!(
            requests_after("status reply"),
            Some(writes(&["0000010120000800", "0000000310000100"]))
        );
    }

    #[test]
    fn conversation_cuts_the_public_key_at_the_device_mtu() {
        assert_eq!(
            requests_after("public key ready"),
            Some(writes(&[
                concat!(
                    "0100424f0867108420180120002a440a420a40dad0b65394221cf9b051e1feca5787d098",
                    "dfe637fc90b9ef945d0c37725811805271a0461cdb8252d61f"
                ),
                "02001c456fa3e59ab1f45b33accf5f58389e0577b8990bb3ae16",
            ]))
        );
    }

    #[test]
    fn conversation_resends_only_the_packet_the_watch_lost() {
        assert_eq!(
            requests_after("public key lost"),
            Some(writes(&[
                "02001c456fa3e59ab1f45b33accf5f58389e0577b8990bb3ae16"
            ]))
        );
    }

    #[test]
    fn conversation_encrypts_the_bind_result_with_the_agreed_key() {
        assert_eq!(
            requests_after("bind result ready"),
            Some(writes(&[
                "0100385239518b53f1e5b9c44d7165b92aa2985272400959133f"
            ]))
        );
    }

    #[test]
    fn conversation_sends_the_phone_clock_encrypted() {
        assert_eq!(
            requests_after("runtime ready"),
            Some(writes(&[concat!(
                "0100387439f09acb5bdda0e56d5b4695278e9342797029747fe3d91d479038bf0192b1db",
                "782be38c8ea647bd11c8bebd7a4502cd784ea838"
            )]))
        );
    }

    #[test]
    fn conversation_acks_a_reply_whose_cmd_packet_is_glued_to_an_ack() {
        assert_eq!(
            requests_after("runtime done glued to the reply"),
            Some(writes(&["0000010620010800"]))
        );
    }

    #[test]
    fn conversation_only_acks_a_battery_push_while_waiting_for_the_brief() {
        assert_eq!(
            requests_after("battery push data"),
            Some(writes(&["0000010130000800"]))
        );
    }

    #[test]
    fn conversation_finishes_once_the_watch_confirms_the_delete() {
        assert_eq!(
            progress_after("delete reply"),
            Some(Progress {
                requests: writes(&["0000010a20000800"]),
                finished: true,
                ..Progress::default()
            })
        );
    }

    #[test]
    fn conversation_ignores_what_no_step_waits_for() {
        let ignored = ["subscribed", "written", "status done", "find phone"];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_turns_the_health_block_into_samples() {
        let samples = converse(&mut first_bind()).map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let span = |start: u32, length, measurement| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + length),
            measurement,
        };
        let steps = |start, count| span(start, 300, Measurement::StepCount(count));
        let meters = |start, meters| span(start, 300, Measurement::Distance { meters });
        let energy = |start, joules| span(start, 300, Measurement::EnergyBurned { joules });
        let stress = |start, score| span(start, 900, Measurement::Stress { score });

        assert_eq!(
            samples,
            Ok(vec![
                steps(1_795_890_600, 0),
                steps(1_795_890_900, 100),
                steps(1_795_891_200, 50),
                meters(1_795_890_600, 0),
                meters(1_795_890_900, 40),
                meters(1_795_891_200, 25),
                energy(1_795_890_900, 4_184),
                energy(1_795_891_200, 8_996),
                stress(1_795_919_400, 35),
                stress(1_795_922_100, 100),
                span(1_795_919_400, 300, Measurement::HeartRate { bpm: 72 }),
                span(
                    1_795_890_600,
                    86_400,
                    Measurement::RestingHeartRate { bpm: 58 }
                ),
            ])
        );
    }

    #[test]
    fn conversation_keeps_the_agreed_key_for_the_next_sync() {
        let mut session = first_bind();
        let _ = converse(&mut session);

        assert_eq!(
            session
                .saved_state()
                .and_then(|state| PairingKey::from_saved_state(&state).ok())
                .map(|key| key.token().to_vec()),
            Some(hex(RFC_5903_SHARED_X))
        );
    }

    const PUSH_SESSION: u16 = 0x0A0B;
    const HEART_RATE_PUSH: &str = concat!(
        "0a3e0a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8066a2208ac021078183c204b2a",
        "080880e101104818012a0808ace30110501801303a38c070"
    );
    const WATCH_TRANSFER: u16 = 0x3000;

    fn live_clock() -> UnixSeconds {
        UnixSeconds(1_796_000_000)
    }

    fn live_settings(measurement: LiveMeasurement) -> LiveSettings {
        LiveSettings {
            measurement,
            clock: live_clock,
        }
    }

    fn raw(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: PACKETS,
            value: value.to_vec(),
        }
    }

    /// A live first bind that has been played up to the reply to the runtime sync, whose progress it returns.
    fn live_after_runtime(measurement: LiveMeasurement) -> (NoiseWearSession, Progress) {
        let mut session = NoiseWearSession::live(
            config(Pairing::First(fresh_key_pair())),
            live_settings(measurement),
        )
        .expect("the measurement streams");
        let mut progress = Progress::default();
        for (label, event) in conversation_events() {
            progress = session.handle(event).expect("the conversation holds");
            if label == "runtime reply" {
                break;
            }
        }
        (session, progress)
    }

    fn opening_of(requests: &[Request]) -> Option<CommandPacket> {
        requests.iter().find_map(|request| match request {
            Request::Write { value, .. } => match decode_packet(value) {
                Ok(Packet::Command(opening)) => Some(opening),
                _ => None,
            },
            _ => None,
        })
    }

    /// The Msg the app writes once the watch is ready for the transfer that `requests` open; the watch then acks it.
    fn message_the_app_writes(
        session: &mut NoiseWearSession,
        requests: &[Request],
    ) -> Option<Message> {
        let opening = opening_of(requests)?;
        let mut incoming = IncomingTransfer::new(opening);
        let progress = session.handle(raw(&incoming.ready_ack())).ok()?;
        let sealed = progress.requests.iter().find_map(|request| match request {
            Request::Write { value, .. } => match decode_packet(value) {
                Ok(Packet::Data(packet)) => incoming.push(packet).ok().flatten(),
                _ => None,
            },
            _ => None,
        })?;
        let _ = session.handle(raw(&incoming.done_ack()));
        decode_message(&sealed.message(&stored_key()).ok()?).ok()
    }

    /// The watch sends `message` as one AES transfer; the progress after its last packet comes back.
    fn watch_sends_message(session: &mut NoiseWearSession, message: &[u8]) -> Progress {
        watch_sends_protected(session, &stored_key(), message)
    }

    fn watch_sends_protected(
        session: &mut NoiseWearSession,
        protection: &impl Protection,
        message: &[u8],
    ) -> Progress {
        let transfer = TransferSession(WATCH_TRANSFER);
        let outgoing = OutgoingTransfer::new(transfer, protection, message, ChunkSize::BLE_DEFAULT)
            .expect("the message fits");
        let ready = Ack {
            session: transfer,
            code: AckCode::Ready,
            packet_numbers: Vec::new(),
        };
        let Ok(NextWrites::Packets(packets)) = outgoing.on_ack(&ready) else {
            panic!("a ready ack releases the packets");
        };
        let mut progress = session
            .handle(raw(&outgoing.command_packet()))
            .expect("the opening is taken");
        for packet in packets {
            progress = session.handle(raw(&packet)).expect("the packet is taken");
        }
        progress
    }

    fn health_push_message(result: &str) -> Vec<u8> {
        let push = Command {
            cmd: Cmd::MONITOR_HEALTH_ACTIVITIES,
            body: hex(result),
        };
        push.parts(MessageSession(PUSH_SESSION)).remove(0)
    }

    /// A live heart-rate session that the watch has answered the subscription of.
    fn streaming_heart_rate() -> NoiseWearSession {
        let (mut session, progress) = live_after_runtime(LiveMeasurement::HeartRate);
        let subscription = message_the_app_writes(&mut session, &progress.requests)
            .expect("the app writes a subscription");
        let _ = watch_sends_message(
            &mut session,
            &success_response(Cmd::PROP_SET, subscription.session),
        );
        session
    }

    #[test]
    fn subscribes_to_the_health_and_sport_pushes_once_the_runtime_is_synced() {
        let (mut session, progress) = live_after_runtime(LiveMeasurement::HeartRate);

        assert_eq!(
            message_the_app_writes(&mut session, &progress.requests)
                .map(|message| (message.cmd, message.value)),
            Some((Cmd::PROP_SET, monitor_real_time_data().body))
        );
    }

    #[test]
    fn streams_the_heart_rate_the_watch_pushes() {
        let mut session = streaming_heart_rate();
        let progress = watch_sends_message(&mut session, &health_push_message(HEART_RATE_PUSH));

        assert_eq!(progress.samples.len(), 2);
    }

    #[test]
    fn answers_a_push_with_success_in_its_session_and_cmd() {
        let mut session = streaming_heart_rate();
        let progress = watch_sends_message(&mut session, &health_push_message(HEART_RATE_PUSH));

        assert_eq!(
            message_the_app_writes(&mut session, &progress.requests).map(|message| (
                message.kind,
                message.cmd,
                message.session
            )),
            Some((
                MessageKind::Response(ResponseCode::Success),
                Cmd::MONITOR_HEALTH_ACTIVITIES,
                MessageSession(PUSH_SESSION)
            ))
        );
    }

    #[test]
    fn answers_an_aes_push_in_aes() {
        let mut session = streaming_heart_rate();
        let progress = watch_sends_message(&mut session, &health_push_message(HEART_RATE_PUSH));

        assert_eq!(
            opening_of(&progress.requests).map(|opening| opening.format),
            Some(Format::Aes)
        );
    }

    #[test]
    fn answers_an_open_push_in_the_clear() {
        let mut session = streaming_heart_rate();
        let progress =
            watch_sends_protected(&mut session, &Plain, &health_push_message(HEART_RATE_PUSH));

        assert_eq!(
            opening_of(&progress.requests).map(|opening| opening.format),
            Some(Format::Open)
        );
    }

    #[test]
    fn finishes_only_when_stopped() {
        let mut session = streaming_heart_rate();
        let progress = watch_sends_message(&mut session, &health_push_message(HEART_RATE_PUSH));

        assert!(!progress.finished);
    }

    #[test]
    fn streams_nothing_before_the_subscription_is_answered() {
        let (mut session, _) = live_after_runtime(LiveMeasurement::HeartRate);
        let progress = watch_sends_message(&mut session, &health_push_message(HEART_RATE_PUSH));

        assert_eq!(progress.samples, Vec::new());
    }

    #[test]
    fn refuses_a_live_measurement_a_health_push_does_not_carry() {
        assert_eq!(
            NoiseWearSession::live(
                config(Pairing::Reconnect(stored_key())),
                live_settings(LiveMeasurement::BloodPressure)
            )
            .err(),
            Some(UnsupportedMeasurement(LiveMeasurement::BloodPressure))
        );
    }
}
