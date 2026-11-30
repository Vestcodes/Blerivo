use super::channel::{Channel, Inbound};
use super::delivery::Delivery;
use super::handshake::{BlockSize, LinkUp, LinkUpReply};
use super::history::{HistoryStart, HistorySync, Window};
use super::live::LiveStream;
use super::packet::require_service_output;
use super::state::SyncCheckpoint;
use super::{AppMessage, Error, store_clock_request, time_sync_request, watch_event};
use crate::readings::{InstantOutOfRange, Sample};
use crate::session::{
    Characteristic, Event, LiveSettings, Progress, Request, SavedState, Session, SessionError,
    UnsupportedMeasurement, Uuid,
};
use crate::time::{LocalDateTime, UnixSeconds, UtcOffset};

const SERIAL_PORT_SERVICE: Uuid = Uuid::short(0x1101);
const REPLIES_UUID: u16 = 0xFF02;
const COMMANDS_UUID: u16 = 0xFF03;
const REPLIES: Characteristic = serial_port_characteristic(REPLIES_UUID);
const COMMANDS: Characteristic = serial_port_characteristic(COMMANDS_UUID);
const REQUESTED_MTU: u16 = 512;
const ACCOUNT_TASK_ID: i32 = 1;
const ACTIVITY_FLUSH_TASK_ID: i32 = 2;
const MILLISECONDS_PER_SECOND: u64 = 1_000;

/// What the phone knows before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, sent as the watch's time zone.
    pub offset: UtcOffset,
    /// The app's user id, which the vendor gives the watch in clear on every connect.
    pub account_id: String,
    /// Where the time series are read from; after a first sync, the checkpoint it saved.
    pub history_start: HistoryStart,
}

impl SessionConfig {
    fn instant(&self) -> Result<UnixSeconds, InstantOutOfRange> {
        self.now.instant(self.offset).ok_or(InstantOutOfRange)
    }

    fn instant_ms(&self) -> Result<u64, InstantOutOfRange> {
        Ok(u64::from(self.instant()?.0) * MILLISECONDS_PER_SECOND)
    }

    fn history_window(&self) -> Result<Window, InstantOutOfRange> {
        Window::new(self.history_start, self.now, self.offset)
    }
}

/// One RT-Thread history sync over the SDK's BLE mode (NoiseFit itself uses Classic SPP): link up, give the
/// account id, set the clock, flush the activity app, then read the time series. A live session sets the clock,
/// then streams one measurement instead.
pub struct RtThreadSession {
    config: SessionConfig,
    purpose: Purpose,
    step: Step,
    checkpoint: Option<SyncCheckpoint>,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveStream),
}

enum Step {
    AwaitingServices,
    ExchangingMtu,
    Talking(Channel, Stage),
    Finished,
}

/// What the conversation waits for once the link is up; the block size sizes the app message slices.
enum Stage {
    LinkingUp(LinkUp),
    SettingAccount(Delivery, BlockSize),
    SettingClock(BlockSize),
    StoringClock(BlockSize),
    FlushingActivity(Delivery),
    Syncing(HistorySync),
    Streaming(Streaming),
    Stopping(Delivery),
}

/// The measurement runs until the watch reports its result or the app stops it.
struct Streaming {
    stream: LiveStream,
    start: Delivery,
    block_size: BlockSize,
}

type Advance = Result<(Step, Progress), SessionError>;

impl RtThreadSession {
    pub fn new(config: SessionConfig) -> Self {
        RtThreadSession {
            config,
            purpose: Purpose::History,
            step: Step::AwaitingServices,
            checkpoint: None,
        }
    }

    /// Streams heart rate, SpO2 or stress until the watch reports its result or the app stops it.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        Ok(RtThreadSession {
            purpose: Purpose::Live(LiveStream::new(live)?),
            ..Self::new(config)
        })
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                connect(&characteristics)
            }
            (Step::ExchangingMtu, Event::MtuChanged { mtu }) => {
                let link_up = LinkUp::Opening;
                calling(
                    Channel::new(COMMANDS, mtu),
                    Stage::LinkingUp(link_up),
                    |id| link_up.request(id),
                )
            }
            (
                Step::Talking(channel, stage),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if characteristic == REPLIES => self.take_chunk(channel, stage, &value),
            (step, _) => unchanged(step),
        }
    }

    /// Answers to the watch's calls go first; the stage then takes what arrived, in order.
    fn take_chunk(&mut self, mut channel: Channel, stage: Stage, chunk: &[u8]) -> Advance {
        let (answers, inbound) = channel.receive(chunk)?;
        let mut step = Step::Talking(channel, stage);
        let mut progress = requesting(answers);
        for item in inbound {
            let Step::Talking(channel, stage) = step else {
                break;
            };
            let (next, more) = self.take(channel, stage, item)?;
            step = next;
            progress = combined(progress, more);
        }
        Ok((step, progress))
    }

    fn take(&mut self, mut channel: Channel, stage: Stage, inbound: Inbound) -> Advance {
        match (stage, inbound) {
            (Stage::LinkingUp(link_up), Inbound::Reply(reply)) => match link_up.take(&reply)? {
                LinkUpReply::Next(next) => {
                    calling(channel, Stage::LinkingUp(next), |id| next.request(id))
                }
                LinkUpReply::Linked(block_size) => self.set_account(channel, block_size),
            },
            (Stage::SettingAccount(mut account, block_size), Inbound::Reply(reply)) => {
                let requests = account.take_slice_reply(&mut channel, &reply)?;
                talking(
                    channel,
                    Stage::SettingAccount(account, block_size),
                    requests,
                )
            }
            (Stage::SettingAccount(account, block_size), Inbound::AppMessage(message))
                if account.is_answered_by(&message) =>
            {
                self.set_clock(channel, block_size)
            }
            (Stage::SettingClock(block_size), Inbound::Reply(reply)) => {
                require_service_output(&reply)?;
                self.store_clock(channel, block_size)
            }
            (Stage::StoringClock(block_size), Inbound::Reply(reply)) => {
                require_service_output(&reply)?;
                match self.purpose {
                    Purpose::History => self.flush_activity(channel, block_size),
                    Purpose::Live(stream) => self.start_streaming(channel, block_size, stream),
                }
            }
            (Stage::FlushingActivity(mut flush), Inbound::Reply(reply)) => {
                let requests = flush.take_slice_reply(&mut channel, &reply)?;
                talking(channel, Stage::FlushingActivity(flush), requests)
            }
            (Stage::FlushingActivity(flush), Inbound::AppMessage(message))
                if flush.is_answered_by(&message) =>
            {
                let history = HistorySync::new(self.config.history_window()?);
                request_history(channel, history, Vec::new())
            }
            (Stage::Syncing(history), Inbound::Reply(reply)) => match history.take(&reply)? {
                (samples, Some(history)) => request_history(channel, history, samples),
                (samples, None) => Ok((Step::Finished, self.finish(samples))),
            },
            (Stage::Streaming(mut streaming), Inbound::Reply(reply)) => {
                let requests = streaming.start.take_slice_reply(&mut channel, &reply)?;
                talking(channel, Stage::Streaming(streaming), requests)
            }
            (Stage::Streaming(streaming), Inbound::AppMessage(message)) => {
                let update = streaming.stream.take(watch_event(message)?)?;
                let progress = Progress {
                    samples: update.samples,
                    finished: update.is_final,
                    ..Progress::default()
                };
                if update.is_final {
                    return Ok((Step::Finished, progress));
                }
                Ok((
                    Step::Talking(channel, Stage::Streaming(streaming)),
                    progress,
                ))
            }
            (Stage::Stopping(mut stop), Inbound::Reply(reply)) => {
                let requests = stop.take_slice_reply(&mut channel, &reply)?;
                if requests.is_empty() {
                    return Ok((Step::Finished, finished()));
                }
                talking(channel, Stage::Stopping(stop), requests)
            }
            (stage, _) => talking(channel, stage, Vec::new()),
        }
    }

    fn start_streaming(
        &self,
        channel: Channel,
        block_size: BlockSize,
        stream: LiveStream,
    ) -> Advance {
        self.deliver(channel, &stream.start_message(), block_size, |start| {
            Stage::Streaming(Streaming {
                stream,
                start,
                block_size,
            })
        })
    }

    fn set_account(&self, channel: Channel, block_size: BlockSize) -> Advance {
        let message = AppMessage::set_account_id(&self.config.account_id, ACCOUNT_TASK_ID);
        self.deliver(channel, &message, block_size, |account| {
            Stage::SettingAccount(account, block_size)
        })
    }

    /// Past the message gate the firmware is past 2.4.0 too, so the clock goes through `time_sync_svc`.
    fn set_clock(&self, channel: Channel, block_size: BlockSize) -> Advance {
        let now = self.config.instant()?;
        calling(channel, Stage::SettingClock(block_size), |id| {
            time_sync_request(id, now, self.config.offset)
        })
    }

    fn store_clock(&self, channel: Channel, block_size: BlockSize) -> Advance {
        let now = self.config.instant()?;
        calling(channel, Stage::StoringClock(block_size), |id| {
            store_clock_request(id, now, self.config.offset)
        })
    }

    /// The activity app writes out what it holds before the time series are read.
    fn flush_activity(&self, channel: Channel, block_size: BlockSize) -> Advance {
        let message = AppMessage::fitness_sync(ACTIVITY_FLUSH_TASK_ID);
        self.deliver(channel, &message, block_size, Stage::FlushingActivity)
    }

    /// The vendor saves the time of a finished sync as the next one's checkpoint.
    fn finish(&mut self, samples: Vec<Sample>) -> Progress {
        self.checkpoint = Some(SyncCheckpoint(self.config.now.date()));
        Progress {
            samples,
            ..finished()
        }
    }

    fn deliver(
        &self,
        mut channel: Channel,
        message: &AppMessage,
        block_size: BlockSize,
        stage: impl FnOnce(Delivery) -> Stage,
    ) -> Advance {
        let slice_length = block_size.message_slice_length();
        let mut delivery = Delivery::new(message, slice_length, self.config.instant_ms()?);
        let requests = delivery.send_next_slice(&mut channel)?;
        talking(channel, stage(delivery), requests)
    }
}

impl Session for RtThreadSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    fn saved_state(&self) -> Option<SavedState> {
        self.checkpoint.map(SyncCheckpoint::to_saved_state)
    }

    /// A live measurement closes once the watch has kept the stop; anything else ends at once.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Talking(mut channel, Stage::Streaming(streaming)) =
            std::mem::replace(&mut self.step, Step::Finished)
        else {
            return Ok(finished());
        };
        let message = streaming.stream.stop_message();
        let slice_length = streaming.block_size.message_slice_length();
        let mut stop = Delivery::new(&message, slice_length, self.config.instant_ms()?);
        let requests = stop.send_next_slice(&mut channel)?;
        self.step = Step::Talking(channel, Stage::Stopping(stop));
        Ok(requesting(requests))
    }
}

/// The SDK's BLE mode subscribes to FF02, then asks for a 512-byte MTU.
fn connect(characteristics: &[Characteristic]) -> Advance {
    for short_uuid in [REPLIES_UUID, COMMANDS_UUID] {
        require(characteristics, short_uuid)?;
    }
    let requests = vec![
        Request::Subscribe(REPLIES),
        Request::RequestMtu { mtu: REQUESTED_MTU },
    ];
    Ok((Step::ExchangingMtu, requesting(requests)))
}

/// FitCloud uses the same short UUIDs under another service, so the service must match too.
fn require(characteristics: &[Characteristic], short_uuid: u16) -> Result<(), Error> {
    if characteristics.contains(&serial_port_characteristic(short_uuid)) {
        Ok(())
    } else {
        Err(Error::MissingCharacteristic { uuid: short_uuid })
    }
}

const fn serial_port_characteristic(short_uuid: u16) -> Characteristic {
    Characteristic {
        service: SERIAL_PORT_SERVICE,
        uuid: Uuid::short(short_uuid),
    }
}

fn calling(mut channel: Channel, stage: Stage, request: impl FnOnce(u8) -> Vec<u8>) -> Advance {
    let requests = channel.call(request)?;
    talking(channel, stage, requests)
}

fn request_history(mut channel: Channel, history: HistorySync, samples: Vec<Sample>) -> Advance {
    let requests = channel.call(|id| history.query(id))?;
    let progress = Progress {
        samples,
        ..requesting(requests)
    };
    Ok((Step::Talking(channel, Stage::Syncing(history)), progress))
}

fn talking(channel: Channel, stage: Stage, requests: Vec<Request>) -> Advance {
    Ok((Step::Talking(channel, stage), requesting(requests)))
}

fn combined(first: Progress, then: Progress) -> Progress {
    Progress {
        requests: first.requests.into_iter().chain(then.requests).collect(),
        samples: first.samples.into_iter().chain(then.samples).collect(),
        ecg_recordings: first
            .ecg_recordings
            .into_iter()
            .chain(then.ecg_recordings)
            .collect(),
        finished: then.finished,
    }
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
    use super::super::channel::tests::{watch_call, watch_slice};
    use super::super::{
        LinkAssembler, Packet, Ubjson, decode_packet, decode_service_call, decode_ubjson,
        encode_link_frame, encode_ubjson,
    };
    use super::*;
    use crate::readings::{Measurement, SleepStage};
    use crate::session::LiveMeasurement;
    use crate::time::LocalDate;

    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const OTHER_SERVICE_FF02: Characteristic = Characteristic {
        service: Uuid::short(0xFEEA),
        uuid: Uuid::short(0xFF02),
    };
    const OTHER_SERVICE_FF03: Characteristic = Characteristic {
        service: Uuid::short(0xFEEA),
        uuid: Uuid::short(0xFF03),
    };
    const LINK_UP: &str = "fc001d0100010001001066666900018108005f6c696e6b5f7570be69cf";

    fn config() -> SessionConfig {
        SessionConfig {
            now: NOVEMBER_29_2026_10_AM,
            offset: UtcOffset { minutes: 330 },
            account_id: "user-7".to_owned(),
            history_start: HistoryStart::AfterCheckpoint(SyncCheckpoint(LocalDate {
                year: 2026,
                month: 11,
                day: 28,
            })),
        }
    }

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn notified(text: &str) -> Event {
        Event::Notified {
            characteristic: REPLIES,
            value: hex(text),
        }
    }

    fn write(text: &str) -> Request {
        Request::Write {
            characteristic: COMMANDS,
            value: hex(text),
            with_response: false,
        }
    }

    fn connected(characteristics: Vec<Characteristic>) -> Result<Progress, SessionError> {
        RtThreadSession::new(config()).handle(Event::Connected { characteristics })
    }

    fn missing_uuid(result: Result<Progress, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_watch_without_the_ff03_write_characteristic() {
        assert_eq!(
            missing_uuid(connected(vec![REPLIES])),
            Some(Error::MissingCharacteristic { uuid: 0xFF03 })
        );
    }

    #[test]
    fn rejects_ff02_and_ff03_under_another_service() {
        assert_eq!(
            missing_uuid(connected(vec![OTHER_SERVICE_FF02, OTHER_SERVICE_FF03])),
            Some(Error::MissingCharacteristic { uuid: 0xFF02 })
        );
    }

    #[test]
    fn subscribes_to_ff02_then_asks_for_a_512_byte_mtu() {
        assert_eq!(
            connected(vec![COMMANDS, REPLIES])
                .ok()
                .map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(REPLIES),
                Request::RequestMtu { mtu: 512 }
            ])
        );
    }

    #[test]
    fn ignores_ff02_before_the_mtu_is_known() {
        let mut session = RtThreadSession::new(config());
        let _ = session.handle(Event::Connected {
            characteristics: vec![REPLIES, COMMANDS],
        });

        assert_eq!(
            session.handle(notified(LINK_UP)).ok(),
            Some(Progress::default())
        );
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![OTHER_SERVICE_FF02, REPLIES, COMMANDS],
                },
            ),
            ("subscribed", Event::Subscribed(REPLIES)),
            ("mtu", Event::MtuChanged { mtu: 247 }),
            ("written", Event::Written(COMMANDS)),
            (
                "link up reply",
                notified("fc0012400001010000400400000000b930cf"),
            ),
            (
                "link up 2 reply",
                notified("fc000f410001010001407b7d6ff9cf"),
            ),
            (
                "zlib reply",
                notified(concat!(
                    "fc003542000101000240040500000081200046616c73650000000000000000000000000000000000",
                    "00000000000000000000e234cf",
                )),
            ),
            (
                "block size reply",
                notified(concat!(
                    "fc003543000101000340040300000081200035313200000000000000000000000000000000000000",
                    "00000000000000000000cb61cf",
                )),
            ),
            (
                "late link up reply",
                notified("fc001244000101000040040000000076c1cf"),
            ),
            (
                "version reply head",
                notified("fc0035450001010004400405000000812000322e"),
            ),
            (
                "version reply tail",
                notified("342e33000000000000000000000000000000000000000000000000000000de4ccf"),
            ),
            (
                "account slice kept",
                notified("fc000f4600010100054055cd7bc2cf"),
            ),
            (
                "account answer",
                notified(concat!(
                    "fc00eb470001010030106d73675f73656e645f75626a736f6e00017b550466726f6d535517636f6d",
                    "2e7265616c7468726561642e53657474696e67735502746f53550570686f6e655504626f64797b55",
                    "037461675355076d6573736167655507636f6e74656e747b550361707053550d6c6f63616c2e636f",
                    "6e74726f6c5505746f74616c55375505696e6465785537550974696d657374616d704c000001a225",
                    "91294055036d73675b24552355375355347b2264617461223a207b227374617465223a20307d2c20",
                    "22696e74656e74223a2032303730302c20227461736b4964223a20317d7d7d7d2adccf",
                )),
            ),
            ("clock reply", notified("fc000f480001010006407b7d4b92cf")),
            (
                "corrupted frame",
                notified("fc000f490001010007407b7dd89ecf"),
            ),
            ("clock stored", notified("fc000f4a0001010007407b7dd78acf")),
            (
                "flush slice kept",
                notified("fc000f4b00010100084055cd4798cf"),
            ),
            (
                "battery notice",
                notified(concat!(
                    "fc01014c0001010031106d73675f73656e645f75626a736f6e00017b550466726f6d535517636f6d",
                    "2e7265616c7468726561642e53657474696e67735502746f53550570686f6e655504626f64797b55",
                    "037461675355076d6573736167655507636f6e74656e747b550361707053550d6c6f63616c2e636f",
                    "6e74726f6c5505746f74616c554d5505696e646578554d550974696d657374616d704c000001a225",
                    "91294055036d73675b245523554d53554a7b2264617461223a207b2262617474657279223a203830",
                    "2c20226368617267655374617465223a20307d2c2022696e74656e74223a2032303330302c202274",
                    "61736b4964223a202d317d7d7d7de059cf",
                )),
            ),
            (
                "flush answer start",
                notified(concat!(
                    "fc00be4d0001010032106d73675f73656e645f75626a736f6e00017b550466726f6d535517636f6d",
                    "2e7265616c7468726561642e53657474696e67735502746f53550570686f6e655504626f64797b55",
                    "037461675355076d6573736167655507636f6e74656e747b550361707053550d6c6f63616c2e636f",
                    "6e74726f6c5505746f74616c552d5505696e646578550a550974696d657374616d704c000001a225",
                    "91294055036d73675b245523550a53552a7b2264617461227d7d7db8a9cf",
                )),
            ),
            (
                "flush answer end",
                notified(concat!(
                    "fc00d74e0001010033106d73675f73656e645f75626a736f6e00017b550466726f6d535517636f6d",
                    "2e7265616c7468726561642e53657474696e67735502746f53550570686f6e655504626f64797b55",
                    "037461675355076d6573736167655507636f6e74656e747b550361707053550d6c6f63616c2e636f",
                    "6e74726f6c5505746f74616c552d5505696e646578552d550974696d657374616d704c000001a225",
                    "91294055036d73675b24552355233a207b7d2c2022696e74656e74223a2033303330302c20227461",
                    "736b4964223a20327d7d7d7daa62cf",
                )),
            ),
            (
                "motion page 1",
                notified(concat!(
                    "fc0097500001010009407b5506726573756c745500550b6275665f69735f66756c6c545505636f75",
                    "6e74550155077265636f7264735b7b550274736c6b0b803655016453554b7b227354223a20313739",
                    "353931353833302c2022734c223a205b31302c20302c2031325d2c2022634c223a205b3530302c20",
                    "302c203630305d2c2022644c223a205b382c20302c20395d7d7d5d7d75b5cf",
                )),
            ),
            (
                "motion page 2",
                notified(concat!(
                    "fc008151000101000a407b5506726573756c745500550b6275665f69735f66756c6c465505636f75",
                    "6e74550155077265636f7264735b7b550274736c6b0b8e465501645355357b227354223a20313739",
                    "353931393433302c2022734c223a205b355d2c2022634c223a205b3235305d2c2022644c223a205b",
                    "345d7d7d5d7d0d2fcf",
                )),
            ),
            (
                "heart rate page",
                notified(concat!(
                    "fc005b52000101000b407b5506726573756c745500550b6275665f69735f66756c6c465505636f75",
                    "6e74550255077265636f7264735b7b550274736c6b0ba34055016455487d7b550274736c6b0ba6c4",
                    "550164554b7d5d7d1205cf",
                )),
            ),
            (
                "no spo2 file",
                notified("fc001953000101000c407b5506726573756c7469fe7d518ecf"),
            ),
            (
                "stress count",
                notified("fc002254000101000d407b5506726573756c7455005505636f756e7455047d5f42cf"),
            ),
            (
                "stress page",
                notified(concat!(
                    "fc00fc55000101000e407b5506726573756c745500550b6275665f69735f66756c6c465505636f75",
                    "6e74550455077265636f7264735b7b550274736c6b0ba02055016453551f7b2273636f7265223a20",
                    "34302c20226d65617375726554797065223a20317d7d7b550274736c6b0ba3a455016453551e7b22",
                    "73636f7265223a20302c20226d65617375726554797065223a20317d7d7b550274736c6b0ba59855",
                    "01645355207b2273636f7265223a203130312c20226d65617375726554797065223a20317d7d7b55",
                    "0274736c6b0ba7f05501645355207b2273636f7265223a203130302c20226d656173757265547970",
                    "65223a20317d7d5d7d8758cf",
                )),
            ),
            (
                "sleep count",
                notified("fc002256000101000f407b5506726573756c7455005505636f756e7455077d96decf"),
            ),
            (
                "sleep page 1",
                notified(concat!(
                    "fc015b570001010010407b5506726573756c745500550b6275665f69735f66756c6c465505636f75",
                    "6e74550255077265636f7264735b7b550274736c6b0b37705501645355f37b2274797065223a2030",
                    "2c20226177616b65223a20302c20226579655f6d6f7665223a20302c20226c696768745f736c6565",
                    "70223a2036302c2022646565705f736c656570223a2036302c202273636f7265223a2038302c2022",
                    "656e7465725f736c6565705f7374616d70223a20313739353839303030302c2022657869745f736c",
                    "6565705f7374616d70223a20313739353839373230302c2022737461746573223a205b7b2274696d",
                    "657374616d70223a20313739353839303030302c202276616c7565223a20327d2c207b2274696d65",
                    "7374616d70223a20313739353839333630302c202276616c7565223a20337d5d7d7d7b550274736c",
                    "6b0b377055016453550b7b2274797065223a20317d7d5d7dd184cf",
                )),
            ),
            (
                "sleep page 2",
                notified(concat!(
                    "fc003b580001010011407b5506726573756c745500550b6275665f69735f66756c6c465505636f75",
                    "6e74550055077265636f7264735b5d7d4c45cf",
                )),
            ),
            (
                "resting heart rate reply",
                notified(concat!(
                    "fc0088590001010012407b226865617274726174652e6872546f6461794c696d69744f626a656374",
                    "223a207b2261766572616765486561727452617465223a2037302c20226d61784865617274526174",
                    "65223a203132302c20226d696e486561727452617465223a2035302c202272657374696e67486561",
                    "727452617465223a2035387d7d5272cf",
                )),
            ),
        ]
    }

    const LIVE_CLOCK_SECONDS: u32 = 1_796_000_000;

    fn live_clock() -> UnixSeconds {
        UnixSeconds(LIVE_CLOCK_SECONDS)
    }

    fn live_session(
        measurement: LiveMeasurement,
    ) -> Result<RtThreadSession, UnsupportedMeasurement> {
        let live = LiveSettings {
            measurement,
            clock: live_clock,
        };
        RtThreadSession::live(config(), live)
    }

    /// Plays the handshake up to the stored clock, which starts the measurement; hands back its requests.
    fn start_live(measurement: LiveMeasurement) -> (RtThreadSession, Progress) {
        let mut session = live_session(measurement).expect("a supported measurement");
        let mut progress = Progress::default();
        for (label, event) in conversation_events() {
            progress = session.handle(event).expect("the handshake goes through");
            if label == "clock stored" {
                break;
            }
        }
        (session, progress)
    }

    fn streaming(measurement: LiveMeasurement) -> RtThreadSession {
        start_live(measurement).0
    }

    /// The writes of a progress joined back into the one frame they carry.
    fn written_packet(progress: &Progress) -> Packet {
        let bytes: Vec<u8> = progress
            .requests
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        let frame = LinkAssembler::default()
            .push(&bytes)
            .remove(0)
            .expect("a whole frame");
        decode_packet(&frame.payload).expect("a packet")
    }

    /// The JSON text of the app message a progress writes.
    fn sent_message_text(progress: &Progress) -> String {
        let call = decode_service_call(&written_packet(progress).body).expect("a service call");
        let envelope = decode_ubjson(&call.input).expect("an envelope");
        let Some(Ubjson::Bytes(text)) = envelope
            .get("body")
            .and_then(|body| body.get("content"))
            .and_then(|content| content.get("msg"))
        else {
            panic!("no message text");
        };
        String::from_utf8(text.clone()).expect("JSON text")
    }

    fn watch_notice(intent: u32, data: &str) -> Event {
        let text = format!(r#"{{"data": {data}, "intent": {intent}, "taskId": -1}}"#);
        let slice = encode_ubjson(&Ubjson::String(text));
        let total = i64::try_from(slice.len()).expect("a short message");
        let input = watch_slice(total, total, &slice);
        Event::Notified {
            characteristic: REPLIES,
            value: watch_call(0x21, b"msg_send_ubjson", &input),
        }
    }

    fn kept_by_watch(packet_id: u8) -> Event {
        let packet = [&[0x01, 0x01, 0x00, packet_id, 0x40][..], &[b'U', 0xCD]].concat();
        Event::Notified {
            characteristic: REPLIES,
            value: encode_link_frame(0x30, &packet).expect("a short frame"),
        }
    }

    fn live_progress(measurement: LiveMeasurement, event: Event) -> Progress {
        streaming(measurement)
            .handle(event)
            .expect("the event is taken")
    }

    fn live_sample(measurement: Measurement) -> Sample {
        Sample {
            start: live_clock(),
            end: live_clock(),
            measurement,
        }
    }

    #[test]
    fn refuses_a_live_measurement_the_watch_cannot_stream() {
        assert_eq!(
            live_session(LiveMeasurement::Activity).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Activity))
        );
    }

    #[test]
    fn starts_a_live_spo2_measurement_once_the_clock_is_stored() {
        assert_eq!(
            sent_message_text(&start_live(LiveMeasurement::OxygenSaturation).1),
            r#"{"data": {"enable": 1}, "intent": 30700, "taskId": 3}"#
        );
    }

    #[test]
    fn starts_a_live_stress_measurement_once_the_clock_is_stored() {
        assert_eq!(
            sent_message_text(&start_live(LiveMeasurement::Stress).1),
            r#"{"data": {"enable": 1}, "intent": 30200, "taskId": 3}"#
        );
    }

    #[test]
    fn starts_live_heart_rate_without_speaking() {
        assert_eq!(
            sent_message_text(&start_live(LiveMeasurement::HeartRate).1),
            r#"{"data": {"enable": 1, "speak": 0}, "intent": 30500, "taskId": -1}"#
        );
    }

    #[test]
    fn dates_a_live_heart_rate_by_the_clock() {
        let progress = live_progress(
            LiveMeasurement::HeartRate,
            watch_notice(30_503, r#"{"heartRate": 72}"#),
        );

        assert_eq!(
            progress.samples,
            vec![live_sample(Measurement::HeartRate { bpm: 72 })]
        );
    }

    #[test]
    fn keeps_streaming_after_a_live_heart_rate() {
        let progress = live_progress(
            LiveMeasurement::HeartRate,
            watch_notice(30_503, r#"{"heartRate": 72}"#),
        );

        assert!(!progress.finished);
    }

    #[test]
    fn dates_a_live_spo2_value_by_the_clock() {
        let progress = live_progress(
            LiveMeasurement::OxygenSaturation,
            watch_notice(30_701, r#"{"bloodOxygen": 97}"#),
        );

        assert_eq!(
            progress.samples,
            vec![live_sample(Measurement::OxygenSaturation { percent: 97 })]
        );
    }

    #[test]
    fn keeps_streaming_after_a_live_spo2_value() {
        let progress = live_progress(
            LiveMeasurement::OxygenSaturation,
            watch_notice(30_701, r#"{"bloodOxygen": 97}"#),
        );

        assert!(!progress.finished);
    }

    #[test]
    fn takes_the_spo2_result_as_the_last_sample() {
        let progress = live_progress(
            LiveMeasurement::OxygenSaturation,
            watch_notice(30_702, r#"{"bloodOxygen": 96, "timestamp": 1795926000}"#),
        );

        assert_eq!(
            progress.samples,
            vec![live_sample(Measurement::OxygenSaturation { percent: 96 })]
        );
    }

    #[test]
    fn finishes_when_the_watch_reports_the_spo2_result() {
        let progress = live_progress(
            LiveMeasurement::OxygenSaturation,
            watch_notice(30_702, r#"{"bloodOxygen": 96}"#),
        );

        assert!(progress.finished);
    }

    #[test]
    fn takes_the_stress_report_as_the_sample() {
        let progress = live_progress(
            LiveMeasurement::Stress,
            watch_notice(30_204, r#"{"score": 42, "grade": 1}"#),
        );

        assert_eq!(
            progress.samples,
            vec![live_sample(Measurement::Stress { score: 42 })]
        );
    }

    #[test]
    fn finishes_when_the_watch_reports_the_stress_result() {
        let progress = live_progress(
            LiveMeasurement::Stress,
            watch_notice(30_204, r#"{"score": 42, "grade": 1}"#),
        );

        assert!(progress.finished);
    }

    #[test]
    fn drops_a_stress_score_of_zero_which_means_no_reading() {
        let progress = live_progress(
            LiveMeasurement::Stress,
            watch_notice(30_204, r#"{"score": 0, "grade": 0}"#),
        );

        assert_eq!(progress.samples, Vec::new());
    }

    #[test]
    fn ignores_a_reading_of_another_measurement() {
        let progress = live_progress(
            LiveMeasurement::HeartRate,
            watch_notice(30_701, r#"{"bloodOxygen": 97}"#),
        );

        assert_eq!(progress.samples, Vec::new());
    }

    #[test]
    fn sends_the_stop_once_stopped_while_streaming() {
        let stopped = streaming(LiveMeasurement::HeartRate).stop();

        assert_eq!(
            stopped.map(|progress| sent_message_text(&progress)).ok(),
            Some(
                r#"{"data": {"enable": 0, "speak": 0}, "intent": 30500, "taskId": -1}"#.to_owned()
            )
        );
    }

    #[test]
    fn stops_a_spo2_measurement_with_enable_zero() {
        let stopped = streaming(LiveMeasurement::OxygenSaturation).stop();

        assert_eq!(
            stopped.map(|progress| sent_message_text(&progress)).ok(),
            Some(r#"{"data": {"enable": 0}, "intent": 30700, "taskId": 3}"#.to_owned())
        );
    }

    #[test]
    fn waits_for_the_watch_to_keep_the_stop() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        session.stop().expect("the stop goes out");

        assert_eq!(
            session
                .handle(Event::Written(COMMANDS))
                .map(|progress| progress.finished)
                .ok(),
            Some(false)
        );
    }

    #[test]
    fn finishes_once_the_watch_keeps_the_stop() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        let stop = session.stop().expect("the stop goes out");

        assert_eq!(
            session
                .handle(kept_by_watch(written_packet(&stop).packet_id))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_before_streaming() {
        let mut session = live_session(LiveMeasurement::HeartRate).expect("heart rate streams");

        assert_eq!(
            session.stop().map(|progress| progress.finished).ok(),
            Some(true)
        );
    }

    type Transcript = Vec<(&'static str, Progress)>;

    /// Plays the conversation up to and including `last`; an error ends it and names the event that caused it.
    fn converse_until(last: &str) -> Result<(RtThreadSession, Transcript), String> {
        let mut session = RtThreadSession::new(config());
        let mut transcript = Vec::new();
        for (label, event) in conversation_events() {
            let progress = session
                .handle(event)
                .map_err(|error| format!("{label}: {error}"))?;
            transcript.push((label, progress));
            if label == last {
                break;
            }
        }
        Ok((session, transcript))
    }

    fn converse() -> Result<Transcript, String> {
        converse_until("").map(|(_, transcript)| transcript)
    }

    fn progress_after(label: &str) -> Option<Progress> {
        converse()
            .ok()?
            .into_iter()
            .find(|(event, _)| *event == label)
            .map(|(_, progress)| progress)
    }

    fn written_lengths(progress: Progress) -> Vec<usize> {
        progress
            .requests
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.len()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn conversation_opens_the_link_with_the_documented_first_frame() {
        assert_eq!(
            progress_after("mtu").map(|progress| progress.requests),
            Some(vec![write(LINK_UP)])
        );
    }

    #[test]
    fn conversation_cuts_the_account_message_to_the_mtu_once_the_version_is_whole() {
        assert_eq!(
            progress_after("version reply tail").map(written_lengths),
            Some(vec![242, 13])
        );
    }

    #[test]
    fn conversation_answers_the_account_reply_then_sets_the_clock() {
        assert_eq!(
            progress_after("account answer").map(|progress| progress.requests),
            Some(vec![
                write("fc000e07000100013040cdf68dcf"),
                write(concat!(
                    "fc00590800010001061074696d655f73796e635f73766300017b226d696e7574655f6f6666736574",
                    "223a2033302c202274696d657374616d70223a20313739353932363630302c202274696d657a6f6e",
                    "65223a20357d3037cf",
                )),
            ])
        );
    }

    #[test]
    fn conversation_answers_a_notice_it_does_not_wait_for() {
        assert_eq!(
            progress_after("battery notice").map(|progress| progress.requests),
            Some(vec![write("fc000e0b000100013140cd63dccf")])
        );
    }

    #[test]
    fn conversation_ignores_what_no_step_waits_for() {
        let ignored = [
            "subscribed",
            "written",
            "late link up reply",
            "version reply head",
            "corrupted frame",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_reads_every_motion_record_once_the_activity_app_answers_the_flush() {
        assert_eq!(
            progress_after("flush answer end").map(|progress| progress.requests),
            Some(vec![
                write("fc000e0d000100013340cd89fdcf"),
                write(concat!(
                    "fc00b30e000100010910747364625f717565727900017b5504706174685355222f646174612f7368",
                    "6172652f73797374656d2f61637469766974795f6d6f74696f6e550466726f6d6c6b087aa8550274",
                    "6f6c6b0baa485505696e64657855005505636f756e7469ff55085f6576656e744964535524303030",
                    "30303030302d303030302d343030302d383030302d30303030303030303030303055075f6d6f6475",
                    "6c6553550a747364625f71756572797ddffacf",
                )),
            ])
        );
    }

    #[test]
    fn conversation_asks_for_more_motion_while_the_buffer_was_full() {
        assert_eq!(
            progress_after("motion page 1").map(|progress| progress.requests),
            Some(vec![write(concat!(
                "fc00b30f000100010a10747364625f717565727900017b5504706174685355222f646174612f7368",
                "6172652f73797374656d2f61637469766974795f6d6f74696f6e550466726f6d6c6b087aa8550274",
                "6f6c6b0baa485505696e64657855015505636f756e7469ff55085f6576656e744964535524303030",
                "30303030302d303030302d343030302d383030302d30303030303030303030303055075f6d6f6475",
                "6c6553550a747364625f71756572797d7e0ecf",
            ))])
        );
    }

    #[test]
    fn conversation_counts_stress_once_the_last_spo2_file_is_read() {
        assert_eq!(
            progress_after("no spo2 file").map(|progress| progress.requests),
            Some(vec![write(concat!(
                "fc006012000100010d10747364625f71756572795f636f756e7400017b5504706174685355222f64",
                "6174612f73686172652f73797374656d2f61637469766974795f737472657373550466726f6d6c6b",
                "087aa85502746f6c6b0baa487d3c07cf",
            ))])
        );
    }

    #[test]
    fn conversation_reads_stress_thirty_records_a_page() {
        assert_eq!(
            progress_after("stress count").map(|progress| progress.requests),
            Some(vec![write(concat!(
                "fc00b313000100010e10747364625f717565727900017b5504706174685355222f646174612f7368",
                "6172652f73797374656d2f61637469766974795f737472657373550466726f6d6c6b087aa8550274",
                "6f6c6b0baa485505696e64657855005505636f756e74551e55085f6576656e744964535524303030",
                "30303030302d303030302d343030302d383030302d30303030303030303030303055075f6d6f6475",
                "6c6553550a747364625f71756572797d900dcf",
            ))])
        );
    }

    #[test]
    fn conversation_counts_sleep_once_the_stress_page_is_read() {
        assert_eq!(
            progress_after("stress page").map(|progress| progress.requests),
            Some(vec![write(concat!(
                "fc005f14000100010f10747364625f71756572795f636f756e7400017b5504706174685355212f64",
                "6174612f73686172652f73797374656d2f61637469766974795f736c656570550466726f6d6c6b08",
                "7aa85502746f6c6b0baa487dc435cf",
            ))])
        );
    }

    #[test]
    fn conversation_reads_sleep_five_sessions_a_page() {
        assert_eq!(
            progress_after("sleep page 1").map(|progress| progress.requests),
            Some(vec![write(concat!(
                "fc00b216000100011110747364625f717565727900017b5504706174685355212f646174612f7368",
                "6172652f73797374656d2f61637469766974795f736c656570550466726f6d6c6b087aa85502746f",
                "6c6b0baa485505696e64657855055505636f756e74550555085f6576656e74496453552430303030",
                "303030302d303030302d343030302d383030302d30303030303030303030303055075f6d6f64756c",
                "6553550a747364625f71756572797deec5cf",
            ))])
        );
    }

    #[test]
    fn conversation_reads_the_resting_heart_rate_after_the_last_sleep_page() {
        assert_eq!(
            progress_after("sleep page 2").map(|progress| (progress.requests, progress.finished)),
            Some((
                vec![write(concat!(
                    "fc004e170001000112107376635f73797374656d73746f726167655f67657400017b226b65797322",
                    "3a205b226865617274726174652e6872546f6461794c696d69744f626a656374225d7d95ffcf",
                ))],
                false
            ))
        );
    }

    #[test]
    fn conversation_finishes_after_the_resting_heart_rate() {
        assert_eq!(
            progress_after("resting heart rate reply")
                .map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    #[test]
    fn conversation_turns_the_history_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });

        assert_eq!(
            samples,
            Ok(vec![
                sample(1_795_915_740, 1_795_915_800, Measurement::StepCount(10)),
                sample(1_795_915_800, 1_795_915_860, Measurement::StepCount(0)),
                sample(1_795_915_860, 1_795_915_920, Measurement::StepCount(12)),
                sample(
                    1_795_915_740,
                    1_795_915_800,
                    Measurement::Distance { meters: 8 }
                ),
                sample(
                    1_795_915_800,
                    1_795_915_860,
                    Measurement::Distance { meters: 0 }
                ),
                sample(
                    1_795_915_860,
                    1_795_915_920,
                    Measurement::Distance { meters: 9 }
                ),
                sample(
                    1_795_915_740,
                    1_795_915_800,
                    Measurement::ActiveEnergy { joules: 2092 }
                ),
                sample(
                    1_795_915_800,
                    1_795_915_860,
                    Measurement::ActiveEnergy { joules: 0 }
                ),
                sample(
                    1_795_915_860,
                    1_795_915_920,
                    Measurement::ActiveEnergy { joules: 2510 }
                ),
                sample(1_795_919_340, 1_795_919_400, Measurement::StepCount(5)),
                sample(
                    1_795_919_340,
                    1_795_919_400,
                    Measurement::Distance { meters: 4 }
                ),
                sample(
                    1_795_919_340,
                    1_795_919_400,
                    Measurement::ActiveEnergy { joules: 1046 }
                ),
                sample(
                    1_795_924_800,
                    1_795_924_800,
                    Measurement::HeartRate { bpm: 72 }
                ),
                sample(
                    1_795_925_700,
                    1_795_925_700,
                    Measurement::HeartRate { bpm: 75 }
                ),
                sample(
                    1_795_924_000,
                    1_795_924_000,
                    Measurement::Stress { score: 40 }
                ),
                sample(
                    1_795_926_000,
                    1_795_926_000,
                    Measurement::Stress { score: 100 }
                ),
                sample(
                    1795890000,
                    1795893600,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    1_795_893_600,
                    1_795_897_200,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(
                    1_795_890_600,
                    1_795_977_000,
                    Measurement::RestingHeartRate { bpm: 58 }
                ),
            ])
        );
    }

    #[test]
    fn keeps_no_checkpoint_until_the_resting_heart_rate_is_read() {
        assert_eq!(
            converse_until("sleep page 2")
                .ok()
                .map(|(session, _)| session.saved_state()),
            Some(None)
        );
    }

    #[test]
    fn saves_the_sync_date_as_the_next_checkpoint() {
        assert_eq!(
            converse_until("resting heart rate reply")
                .ok()
                .map(|(session, _)| session.saved_state()),
            Some(Some(SavedState(vec![0x01, 0xEA, 0x07, 0x0B, 0x1D])))
        );
    }
}
