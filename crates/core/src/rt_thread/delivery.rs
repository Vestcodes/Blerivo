use std::collections::VecDeque;

use super::channel::Channel;
use super::{
    AppMessage, Error, WatchMessage, app_message_request, app_message_slices, decode_slice_delivery,
};
use crate::session::Request;

/// One app message on its way: a call per slice, each kept before the next, then the app's answer.
pub(super) struct Delivery {
    slices: VecDeque<Vec<u8>>,
    intent: i64,
    task_id: i64,
}

impl Delivery {
    pub(super) fn new(message: &AppMessage, slice_length: usize, sent_at_ms: u64) -> Self {
        Delivery {
            slices: app_message_slices(message, slice_length, sent_at_ms).into(),
            intent: i64::from(message.intent),
            task_id: i64::from(message.task_id),
        }
    }

    /// No writes once every slice is out.
    pub(super) fn send_next_slice(&mut self, channel: &mut Channel) -> Result<Vec<Request>, Error> {
        match self.slices.pop_front() {
            Some(slice) => channel.call(|packet_id| app_message_request(packet_id, &slice)),
            None => Ok(Vec::new()),
        }
    }

    /// Anything but 205 stops the send.
    pub(super) fn take_slice_reply(
        &mut self,
        channel: &mut Channel,
        reply: &[u8],
    ) -> Result<Vec<Request>, Error> {
        if decode_slice_delivery(reply)? {
            self.send_next_slice(channel)
        } else {
            Err(Error::MessageRefused)
        }
    }

    pub(super) fn is_answered_by(&self, message: &WatchMessage) -> bool {
        message.intent == self.intent && message.task_id == self.task_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Characteristic, Uuid};
    use serde_json::Value;

    const COMMANDS: Characteristic = Characteristic {
        service: Uuid::short(0x1101),
        uuid: Uuid::short(0xFF03),
    };
    const DELIVERED: [u8; 2] = [b'U', 0xCD];

    fn delivery(slice_length: usize) -> (Delivery, Channel) {
        let mut channel = Channel::new(COMMANDS, 512);
        let mut delivery = Delivery::new(&AppMessage::fitness_sync(2), slice_length, 0);
        let _ = delivery.send_next_slice(&mut channel);
        (delivery, channel)
    }

    fn answer(intent: i64, task_id: i64) -> WatchMessage {
        WatchMessage {
            intent,
            task_id,
            data: Value::Null,
        }
    }

    #[test]
    fn sends_the_next_slice_once_the_watch_keeps_one() {
        let (mut delivery, mut channel) = delivery(20);

        assert_eq!(
            delivery
                .take_slice_reply(&mut channel, &DELIVERED)
                .map(|requests| requests.len()),
            Ok(1)
        );
    }

    #[test]
    fn writes_nothing_once_the_last_slice_is_kept() {
        let (mut delivery, mut channel) = delivery(4_000);

        assert_eq!(
            delivery.take_slice_reply(&mut channel, &DELIVERED),
            Ok(Vec::new())
        );
    }

    #[test]
    fn stops_when_the_watch_refuses_a_slice() {
        let (mut delivery, mut channel) = delivery(20);

        assert_eq!(
            delivery.take_slice_reply(&mut channel, &[b'U', 0xCC]),
            Err(Error::MessageRefused)
        );
    }

    #[test]
    fn takes_the_answer_with_the_same_intent_and_task_id() {
        let (delivery, _) = delivery(4_000);

        assert!(delivery.is_answered_by(&answer(30_300, 2)));
    }

    #[test]
    fn ignores_a_notification_of_the_same_intent() {
        let (delivery, _) = delivery(4_000);

        assert!(!delivery.is_answered_by(&answer(30_300, -1)));
    }

    #[test]
    fn ignores_another_intent_with_the_same_task_id() {
        let (delivery, _) = delivery(4_000);

        assert!(!delivery.is_answered_by(&answer(20_300, 2)));
    }
}
