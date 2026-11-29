use super::channel::{Channel, Inbound};
use super::delivery::Delivery;
use super::handshake::{BlockSize, LinkUp, LinkUpReply};
use super::packet::require_service_output;
use super::{AppMessage, Error, store_clock_request, time_sync_request};
use crate::readings::InstantOutOfRange;
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError, Uuid};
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
}

impl SessionConfig {
    fn instant(&self) -> Result<UnixSeconds, InstantOutOfRange> {
        self.now.instant(self.offset).ok_or(InstantOutOfRange)
    }

    fn instant_ms(&self) -> Result<u64, InstantOutOfRange> {
        Ok(u64::from(self.instant()?.0) * MILLISECONDS_PER_SECOND)
    }
}

/// One RT-Thread sync over the SDK's BLE mode (NoiseFit itself uses Classic SPP): link up, give the account id,
/// set the clock, flush the activity app.
pub struct RtThreadSession {
    config: SessionConfig,
    step: Step,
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
}

type Advance = Result<(Step, Progress), SessionError>;

impl RtThreadSession {
    pub fn new(config: SessionConfig) -> Self {
        RtThreadSession {
            config,
            step: Step::AwaitingServices,
        }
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
    fn take_chunk(&self, mut channel: Channel, stage: Stage, chunk: &[u8]) -> Advance {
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

    fn take(&self, mut channel: Channel, stage: Stage, inbound: Inbound) -> Advance {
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
                self.flush_activity(channel, block_size)
            }
            (Stage::FlushingActivity(mut flush), Inbound::Reply(reply)) => {
                let requests = flush.take_slice_reply(&mut channel, &reply)?;
                talking(channel, Stage::FlushingActivity(flush), requests)
            }
            (Stage::FlushingActivity(flush), Inbound::AppMessage(message))
                if flush.is_answered_by(&message) =>
            {
                Ok((Step::Finished, finished()))
            }
            (stage, _) => talking(channel, stage, Vec::new()),
        }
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

fn talking(channel: Channel, stage: Stage, requests: Vec<Request>) -> Advance {
    Ok((Step::Talking(channel, stage), requesting(requests)))
}

fn combined(first: Progress, then: Progress) -> Progress {
    Progress {
        requests: first.requests.into_iter().chain(then.requests).collect(),
        samples: first.samples.into_iter().chain(then.samples).collect(),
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
    use super::*;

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
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = RtThreadSession::new(config());
        conversation_events()
            .into_iter()
            .map(|(label, event)| {
                session
                    .handle(event)
                    .map(|progress| (label, progress))
                    .map_err(|error| format!("{label}: {error}"))
            })
            .collect()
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
    fn conversation_finishes_once_the_activity_app_answers_the_flush() {
        assert_eq!(
            progress_after("flush answer end"),
            Some(Progress {
                requests: vec![write("fc000e0d000100013340cd89fdcf")],
                samples: Vec::new(),
                finished: true,
            })
        );
    }
}
