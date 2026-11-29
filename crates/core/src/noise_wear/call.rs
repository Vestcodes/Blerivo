use super::{Cmd, Error, Message, MessageKind, MessageSession, join_parts};

/// One command waiting for its response, whose value may come in several Msg parts.
pub(super) struct Call {
    cmd: Cmd,
    session: MessageSession,
    parts: Vec<Message>,
}

impl Call {
    pub(super) fn new(cmd: Cmd, session: MessageSession) -> Self {
        Call {
            cmd,
            session,
            parts: Vec::new(),
        }
    }

    /// The joined value once every part has arrived; the vendor SDK drops watch requests and other sessions.
    pub(super) fn take(&mut self, message: Message) -> Option<Result<Vec<u8>, Error>> {
        let is_response = matches!(message.kind, MessageKind::Response(_));
        let answers = is_response && message.cmd == self.cmd && message.session == self.session;
        answers.then(|| self.collect(message)).flatten()
    }

    fn collect(&mut self, part: Message) -> Option<Result<Vec<u8>, Error>> {
        if let Err(rejected) = part.response_value(self.cmd, self.session) {
            return Some(Err(rejected));
        }
        let total = part.total as usize;
        self.parts.push(part);
        (self.parts.len() == total).then(|| join_parts(&self.parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise_wear::ResponseCode;

    const SESSION: MessageSession = MessageSession(0x1234);

    fn response(code: ResponseCode, total: u32, sn: u32, value: &[u8]) -> Message {
        Message {
            kind: MessageKind::Response(code),
            cmd: Cmd::FETCH_HEALTH_DATA,
            session: SESSION,
            total,
            sn,
            value: value.to_vec(),
        }
    }

    fn call() -> Call {
        Call::new(Cmd::FETCH_HEALTH_DATA, SESSION)
    }

    #[test]
    fn answers_with_the_value_of_a_single_part() {
        assert_eq!(
            call().take(response(ResponseCode::Success, 1, 0, b"ab")),
            Some(Ok(b"ab".to_vec()))
        );
    }

    #[test]
    fn waits_for_every_part_then_joins_them_in_sn_order() {
        let mut call = call();
        call.take(response(ResponseCode::Success, 2, 1, b"cd"));

        assert_eq!(
            call.take(response(ResponseCode::Success, 2, 0, b"ab")),
            Some(Ok(b"abcd".to_vec()))
        );
    }

    #[test]
    fn reports_a_rejected_response() {
        assert_eq!(
            call().take(response(ResponseCode::NotFound, 1, 0, b"")),
            Some(Err(Error::Rejected {
                code: ResponseCode::NotFound
            }))
        );
    }

    #[test]
    fn ignores_a_response_from_another_session() {
        let other = Message {
            session: MessageSession(0x4321),
            ..response(ResponseCode::Success, 1, 0, b"ab")
        };

        assert_eq!(call().take(other), None);
    }

    #[test]
    fn ignores_a_response_to_another_command() {
        let other = Message {
            cmd: Cmd::FETCH_SPORT_DATA,
            ..response(ResponseCode::Success, 1, 0, b"ab")
        };

        assert_eq!(call().take(other), None);
    }

    #[test]
    fn ignores_a_watch_request_with_the_same_cmd_and_session() {
        let request = Message {
            kind: MessageKind::Request,
            ..response(ResponseCode::Success, 1, 0, b"ab")
        };

        assert_eq!(call().take(request), None);
    }
}
