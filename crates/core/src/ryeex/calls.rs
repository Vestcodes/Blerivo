use super::{Channel, Cmd, Error, Message, MessageSession, join_parts, success_response};

const FIRST_MESSAGE_SESSION: u32 = 1;

/// Numbers the app's requests; the vendor app draws each at random below 1000000, a count from 1 stays there.
pub(super) struct MessageSessions(u32);

impl MessageSessions {
    pub(super) fn new() -> Self {
        MessageSessions(FIRST_MESSAGE_SESSION)
    }

    pub(super) fn take(&mut self) -> MessageSession {
        let session = MessageSession(self.0);
        self.0 += 1;
        session
    }
}

/// The response a step waits for, gathered part by part.
pub(super) struct PendingReply {
    cmd: Cmd,
    session: MessageSession,
    parts: Vec<Message>,
}

impl PendingReply {
    pub(super) fn new(cmd: Cmd, session: MessageSession) -> Self {
        PendingReply {
            cmd,
            session,
            parts: Vec::new(),
        }
    }

    /// The joined value once the last part is in; the vendor app drops responses to anything else.
    pub(super) fn take(&mut self, response: Message) -> Result<Option<Vec<u8>>, Error> {
        if self.is_answered_by(&response) {
            self.gather(response)
        } else {
            Ok(None)
        }
    }

    fn gather(&mut self, part: Message) -> Result<Option<Vec<u8>>, Error> {
        part.response_value(self.cmd, self.session)?;
        let total = usize::try_from(part.total).unwrap_or(usize::MAX);
        self.parts.retain(|gathered| gathered.sn != part.sn);
        self.parts.push(part);
        let is_complete = self.parts.len() >= total;
        is_complete.then(|| join_parts(&self.parts)).transpose()
    }

    fn is_answered_by(&self, response: &Message) -> bool {
        response.cmd == self.cmd && response.session == self.session
    }
}

/// Code 0 on the channel the request came on, except for those the vendor app leaves unanswered: the bind
/// confirmation, the GPS update (phone GPS is out of scope) and an unbind that came over RC4.
pub(super) fn answer_to(channel: Channel, request: &Message) -> Option<Vec<u8>> {
    match (request.cmd, channel) {
        (Cmd::APP_BIND_ACK_RESULT | Cmd::APP_SPORT_UPDATE, _) | (Cmd::APP_UNBIND, Channel::Rc4) => {
            None
        }
        (cmd, _) => Some(success_response(cmd, request.session)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ryeex::{MessageKind, ResponseCode};

    const SESSION: MessageSession = MessageSession(7);

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn message(kind: MessageKind, cmd: Cmd, session: MessageSession) -> Message {
        Message {
            kind,
            cmd,
            session,
            total: 1,
            sn: 0,
            value: Vec::new(),
        }
    }

    fn response(session: MessageSession, total: u32, sn: u32, value: &[u8]) -> Message {
        Message {
            total,
            sn,
            value: value.to_vec(),
            ..message(
                MessageKind::Response(ResponseCode::Success),
                Cmd::DEV_RESULT_HEALTH_DATA,
                session,
            )
        }
    }

    fn pending() -> PendingReply {
        PendingReply::new(Cmd::DEV_RESULT_HEALTH_DATA, SESSION)
    }

    fn watch_request(cmd: Cmd) -> Message {
        message(MessageKind::Request, cmd, MessageSession(55))
    }

    #[test]
    fn counts_message_sessions_from_1() {
        let mut sessions = MessageSessions::new();
        sessions.take();

        assert_eq!(sessions.take(), MessageSession(2));
    }

    #[test]
    fn hands_back_a_single_part_value() {
        assert_eq!(
            pending().take(response(SESSION, 1, 0, b"ab")),
            Ok(Some(b"ab".to_vec()))
        );
    }

    #[test]
    fn waits_for_the_remaining_parts() {
        assert_eq!(pending().take(response(SESSION, 2, 1, b"cd")), Ok(None));
    }

    #[test]
    fn joins_the_parts_in_sn_order() {
        let mut pending = pending();
        let _ = pending.take(response(SESSION, 2, 1, b"cd"));

        assert_eq!(
            pending.take(response(SESSION, 2, 0, b"ab")),
            Ok(Some(b"abcd".to_vec()))
        );
    }

    #[test]
    fn counts_a_repeated_part_once() {
        let mut pending = pending();
        let _ = pending.take(response(SESSION, 2, 1, b"cd"));

        assert_eq!(pending.take(response(SESSION, 2, 1, b"cd")), Ok(None));
    }

    #[test]
    fn ignores_a_response_from_another_session() {
        assert_eq!(
            pending().take(response(MessageSession(6), 1, 0, b"ab")),
            Ok(None)
        );
    }

    #[test]
    fn fails_on_a_rejected_response() {
        let rejected = message(
            MessageKind::Response(ResponseCode::Busy),
            Cmd::DEV_RESULT_HEALTH_DATA,
            SESSION,
        );

        assert_eq!(
            pending().take(rejected),
            Err(Error::Rejected {
                code: ResponseCode::Busy
            })
        );
    }

    #[test]
    fn answers_a_heartbeat_with_code_0() {
        assert_eq!(
            answer_to(Channel::Rc4, &watch_request(Cmd::CMD_HEARTBEAT_DATA)),
            Some(hex("080110b80818372a06080110001800"))
        );
    }

    #[test]
    fn leaves_the_bind_confirmation_unanswered() {
        assert_eq!(
            answer_to(Channel::Open, &watch_request(Cmd::APP_BIND_ACK_RESULT)),
            None
        );
    }

    #[test]
    fn leaves_a_gps_update_unanswered() {
        assert_eq!(
            answer_to(Channel::Rc4, &watch_request(Cmd::APP_SPORT_UPDATE)),
            None
        );
    }

    #[test]
    fn leaves_an_rc4_unbind_unanswered() {
        assert_eq!(
            answer_to(Channel::Rc4, &watch_request(Cmd::APP_UNBIND)),
            None
        );
    }

    #[test]
    fn answers_an_open_unbind() {
        assert!(answer_to(Channel::Open, &watch_request(Cmd::APP_UNBIND)).is_some());
    }
}
