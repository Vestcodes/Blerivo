use super::{
    Cmd, Message, MessageKind, activity_samples, decode_health_result, join_parts, success_response,
};
use crate::readings::{Measurement, Sample};
use crate::session::{LiveMeasurement, SessionError, UnsupportedMeasurement};
use crate::time::UtcOffset;

/// No watch reports a 0 as a heart rate or SpO2 reading, and the facts give no range for either.
const NO_READING: u8 = 0;

/// The measurements a pushed health result carries readings for.
pub(super) fn require_streamable(
    measurement: LiveMeasurement,
) -> Result<LiveMeasurement, UnsupportedMeasurement> {
    match measurement {
        LiveMeasurement::HeartRate
        | LiveMeasurement::OxygenSaturation
        | LiveMeasurement::Stress => Ok(measurement),
        unsupported => Err(UnsupportedMeasurement(unsupported)),
    }
}

/// What a live session does with the watch's own requests: it answers each with SUCCESS and turns a pushed health
/// result into the readings of the measurement the session streams.
pub(super) struct Pushes {
    measurement: LiveMeasurement,
    offset: UtcOffset,
    health_parts: Vec<Message>,
}

/// The answer to one watch request, and the readings its health result held.
pub(super) struct Heard {
    pub(super) answer: Vec<u8>,
    pub(super) samples: Vec<Sample>,
}

impl Pushes {
    /// `offset` places the readings as it does for the history, whose health result the watch pushes as it stores it.
    pub(super) fn new(measurement: LiveMeasurement, offset: UtcOffset) -> Self {
        Pushes {
            measurement,
            offset,
            health_parts: Vec::new(),
        }
    }

    /// `None` for a response, which a live session waits for none of after it starts streaming.
    pub(super) fn hear(&mut self, message: Message) -> Result<Option<Heard>, SessionError> {
        if message.kind != MessageKind::Request {
            return Ok(None);
        }
        let answer = success_response(message.cmd, message.session);
        let samples = match message.cmd {
            Cmd::MONITOR_HEALTH_ACTIVITIES => self.take_health_part(message)?,
            _ => Vec::new(),
        };
        Ok(Some(Heard { answer, samples }))
    }

    /// A result can come in several parts; its readings follow once the last has arrived.
    fn take_health_part(&mut self, part: Message) -> Result<Vec<Sample>, SessionError> {
        let is_new_result = self
            .health_parts
            .first()
            .is_some_and(|first| first.session != part.session);
        if is_new_result {
            self.health_parts.clear();
        }
        let total = part.total as usize;
        self.health_parts.push(part);
        if self.health_parts.len() < total {
            return Ok(Vec::new());
        }
        let value = join_parts(&self.health_parts);
        self.health_parts.clear();
        self.streamed_samples(&value?)
    }

    fn streamed_samples(&self, value: &[u8]) -> Result<Vec<Sample>, SessionError> {
        let mut samples = Vec::new();
        for activity in decode_health_result(value)? {
            samples.extend(activity_samples(&activity, self.offset)?);
        }
        samples.retain(|sample| is_streamed(self.measurement, &sample.measurement));
        Ok(samples)
    }
}

fn is_streamed(streamed: LiveMeasurement, measurement: &Measurement) -> bool {
    match (streamed, measurement) {
        (LiveMeasurement::HeartRate, Measurement::HeartRate { bpm }) => *bpm != NO_READING,
        (LiveMeasurement::OxygenSaturation, Measurement::OxygenSaturation { percent }) => {
            *percent != NO_READING
        }
        (LiveMeasurement::Stress, Measurement::Stress { .. }) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise_wear::MessageSession;
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const PUSH_SESSION: MessageSession = MessageSession(0x0A0B);
    const MIDNIGHT_IN_INDIA: u32 = 1_795_890_600;
    const HEART_RATE_RESULT: &str = concat!(
        "0a3e0a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8066a2208ac021078183c204b2a",
        "080880e101104818012a0808ace30110501801303a38c070"
    );
    const BLOOD_OXYGEN_RESULT: &str = concat!(
        "0a2e0a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd806721208901c1063185f20612a",
        "0708901c10611800"
    );
    const STRESS_RESULT: &str = concat!(
        "0a350a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8067a1908880e103c181420282a",
        "0808a099021028180232040a141e28"
    );

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn push(cmd: Cmd, session: MessageSession, value: Vec<u8>) -> Message {
        Message {
            kind: MessageKind::Request,
            cmd,
            session,
            total: 1,
            sn: 0,
            value,
        }
    }

    fn health_push(result: &str) -> Message {
        push(Cmd::MONITOR_HEALTH_ACTIVITIES, PUSH_SESSION, hex(result))
    }

    fn pushes(measurement: LiveMeasurement) -> Pushes {
        Pushes::new(measurement, INDIA)
    }

    fn samples_heard(measurement: LiveMeasurement, message: Message) -> Option<Vec<Sample>> {
        let heard = pushes(measurement).hear(message).ok()??;
        Some(heard.samples)
    }

    fn span(start: u32, length: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + length),
            measurement,
        }
    }

    #[test]
    fn streams_the_heart_rate_readings_of_a_pushed_result() {
        assert_eq!(
            samples_heard(LiveMeasurement::HeartRate, health_push(HEART_RATE_RESULT)),
            Some(vec![
                span(
                    MIDNIGHT_IN_INDIA + 28_800,
                    300,
                    Measurement::HeartRate { bpm: 72 }
                ),
                span(
                    MIDNIGHT_IN_INDIA + 29_100,
                    300,
                    Measurement::HeartRate { bpm: 80 }
                ),
            ])
        );
    }

    #[test]
    fn streams_the_spo2_readings_of_a_pushed_result() {
        assert_eq!(
            samples_heard(
                LiveMeasurement::OxygenSaturation,
                health_push(BLOOD_OXYGEN_RESULT)
            ),
            Some(vec![span(
                MIDNIGHT_IN_INDIA + 3_600,
                3_600,
                Measurement::OxygenSaturation { percent: 97 }
            )])
        );
    }

    #[test]
    fn streams_the_stress_readings_of_a_pushed_result() {
        assert_eq!(
            samples_heard(LiveMeasurement::Stress, health_push(STRESS_RESULT)),
            Some(vec![span(
                MIDNIGHT_IN_INDIA + 36_000,
                1_800,
                Measurement::Stress { score: 40 }
            )])
        );
    }

    #[test]
    fn streams_nothing_of_another_kind_in_a_pushed_result() {
        assert_eq!(
            samples_heard(LiveMeasurement::HeartRate, health_push(STRESS_RESULT)),
            Some(Vec::new())
        );
    }

    #[test]
    fn skips_a_heart_rate_of_zero() {
        assert!(!is_streamed(
            LiveMeasurement::HeartRate,
            &Measurement::HeartRate { bpm: 0 }
        ));
    }

    #[test]
    fn skips_a_spo2_of_zero() {
        assert!(!is_streamed(
            LiveMeasurement::OxygenSaturation,
            &Measurement::OxygenSaturation { percent: 0 }
        ));
    }

    #[test]
    fn keeps_a_spo2_of_88() {
        assert!(is_streamed(
            LiveMeasurement::OxygenSaturation,
            &Measurement::OxygenSaturation { percent: 88 }
        ));
    }

    #[test]
    fn answers_a_health_push_with_success_in_its_session() {
        let heard = pushes(LiveMeasurement::HeartRate)
            .hear(health_push(HEART_RATE_RESULT))
            .ok()
            .flatten();

        assert_eq!(
            heard.map(|heard| heard.answer),
            Some(success_response(
                Cmd::MONITOR_HEALTH_ACTIVITIES,
                PUSH_SESSION
            ))
        );
    }

    #[test]
    fn answers_a_sport_push_with_success_and_no_samples() {
        let sport = push(Cmd::MONITOR_SPORT_RECORD, PUSH_SESSION, Vec::new());
        let heard = pushes(LiveMeasurement::HeartRate)
            .hear(sport)
            .ok()
            .flatten();

        assert_eq!(
            heard.map(|heard| (heard.answer, heard.samples)),
            Some((
                success_response(Cmd::MONITOR_SPORT_RECORD, PUSH_SESSION),
                Vec::new()
            ))
        );
    }

    #[test]
    fn answers_any_other_watch_request() {
        let publish = push(Cmd::PROP_PUBLISH, PUSH_SESSION, Vec::new());
        let heard = pushes(LiveMeasurement::HeartRate)
            .hear(publish)
            .ok()
            .flatten();

        assert_eq!(
            heard.map(|heard| heard.answer),
            Some(success_response(Cmd::PROP_PUBLISH, PUSH_SESSION))
        );
    }

    #[test]
    fn does_not_answer_a_response() {
        let response = Message {
            kind: MessageKind::Response(crate::noise_wear::ResponseCode::Success),
            ..health_push(HEART_RATE_RESULT)
        };

        assert!(
            pushes(LiveMeasurement::HeartRate)
                .hear(response)
                .ok()
                .is_some_and(|heard| heard.is_none())
        );
    }

    #[test]
    fn waits_for_every_part_of_a_pushed_result() {
        let value = hex(HEART_RATE_RESULT);
        let (first, rest) = value.split_at(10);
        let part = |sn: u32, bytes: &[u8]| Message {
            total: 2,
            sn,
            ..push(Cmd::MONITOR_HEALTH_ACTIVITIES, PUSH_SESSION, bytes.to_vec())
        };
        let mut pushes = pushes(LiveMeasurement::HeartRate);
        let _ = pushes.hear(part(0, first));

        assert_eq!(
            pushes
                .hear(part(1, rest))
                .ok()
                .flatten()
                .map(|heard| heard.samples.len()),
            Some(2)
        );
    }

    #[test]
    fn gives_no_readings_before_the_last_part_arrives() {
        let part = Message {
            total: 2,
            ..health_push(HEART_RATE_RESULT)
        };

        assert_eq!(
            samples_heard(LiveMeasurement::HeartRate, part),
            Some(Vec::new())
        );
    }

    #[test]
    fn drops_the_parts_of_a_result_that_a_new_session_replaces() {
        let unfinished = Message {
            total: 2,
            ..health_push(STRESS_RESULT)
        };
        let next = Message {
            session: MessageSession(0x0C0D),
            ..health_push(HEART_RATE_RESULT)
        };
        let mut pushes = pushes(LiveMeasurement::HeartRate);
        let _ = pushes.hear(unfinished);

        assert_eq!(
            pushes
                .hear(next)
                .ok()
                .flatten()
                .map(|heard| heard.samples.len()),
            Some(2)
        );
    }

    #[test]
    fn refuses_a_measurement_a_health_push_does_not_carry() {
        assert_eq!(
            require_streamable(LiveMeasurement::Ecg),
            Err(UnsupportedMeasurement(LiveMeasurement::Ecg))
        );
    }

    #[test]
    fn streams_heart_rate_spo2_and_stress() {
        let streamable = [
            LiveMeasurement::HeartRate,
            LiveMeasurement::OxygenSaturation,
            LiveMeasurement::Stress,
        ];

        assert_eq!(streamable.map(require_streamable), streamable.map(Ok));
    }
}
