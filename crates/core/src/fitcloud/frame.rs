use super::{Error, SequenceId, SessionKey};
use crate::crc::crc16_arc;

const MAGIC: u8 = 0xAB;
const HEADER_LENGTH: usize = 8;
const FLAGS_OFFSET: usize = 1;
const NO_FLAGS: u8 = 0x00;
const ACK_FLAG: u8 = 0x10;
const ERROR_FLAG: u8 = 0x20;
const ENCRYPTED_FLAG: u8 = 0x40;
const MAX_RECEIVED_PAYLOAD: usize = 1024;
const MAX_BATCH_SIZE: usize = 188;
const ATT_HEADER_LENGTH: u16 = 3;

/// How the phone sends: plain until the watch marks a data frame 0x40, then encrypted both ways.
pub trait Protection {
    fn flags(&self) -> u8;
    fn protect(&self, sequence: SequenceId, payload: &mut [u8]);
}

/// Bind and login always go plain, and they switch an encrypted session back to plain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plain;

impl Protection for Plain {
    fn flags(&self) -> u8 {
        NO_FLAGS
    }

    fn protect(&self, _sequence: SequenceId, _payload: &mut [u8]) {}
}

/// Marks frames 0x40, the flag's documented meaning; hardware has not yet shown the watch requires it.
impl Protection for SessionKey {
    fn flags(&self) -> u8 {
        ENCRYPTED_FLAG
    }

    fn protect(&self, sequence: SequenceId, payload: &mut [u8]) {
        self.apply(sequence, payload);
    }
}

/// Bytes per FF02 write: `min(188, MTU - 3)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchSize(usize);

impl BatchSize {
    /// The 23-byte BLE default MTU, used when the MTU request fails.
    pub const DEFAULT: BatchSize = BatchSize(20);

    /// An MTU below the BLE minimum of 23 counts as 23.
    pub fn for_mtu(mtu: u16) -> Self {
        let usable = usize::from(mtu.saturating_sub(ATT_HEADER_LENGTH));
        BatchSize(usable.clamp(Self::DEFAULT.0, MAX_BATCH_SIZE))
    }
}

/// Frames a packet as `[AB][flags][length u16 BE][CRC-16/ARC of the plaintext u16 BE][sequence id u16 BE]` and
/// splits it into FF02 writes. Like the vendor SDK, it restarts the keystream at every write (the first write's
/// payload part, then each later write); hardware must confirm the watch decrypts per write, as the two only
/// agree with the watch's whole-payload keystream when writes are multiples of 16 bytes.
pub fn frame_writes(
    protection: &impl Protection,
    sequence: SequenceId,
    packet: &[u8],
    batch: BatchSize,
) -> Result<Vec<Vec<u8>>, Error> {
    let header = header(protection.flags(), sequence, packet)?;
    let (first, rest) = packet.split_at(packet.len().min(batch.0 - HEADER_LENGTH));
    let mut first_write = header.to_vec();
    first_write.extend(protected(protection, sequence, first));
    let later_writes = rest
        .chunks(batch.0)
        .map(|chunk| protected(protection, sequence, chunk));
    Ok(std::iter::once(first_write).chain(later_writes).collect())
}

fn header(flags: u8, sequence: SequenceId, payload: &[u8]) -> Result<[u8; HEADER_LENGTH], Error> {
    let length = u16::try_from(payload.len()).map_err(|_| Error::PayloadTooLong {
        length: payload.len(),
    })?;
    let [length_high, length_low] = length.to_be_bytes();
    let [crc_high, crc_low] = crc16_arc(payload).to_be_bytes();
    let [sequence_high, sequence_low] = sequence.0.to_be_bytes();
    Ok([
        MAGIC,
        flags,
        length_high,
        length_low,
        crc_high,
        crc_low,
        sequence_high,
        sequence_low,
    ])
}

fn protected(protection: &impl Protection, sequence: SequenceId, chunk: &[u8]) -> Vec<u8> {
    let mut chunk = chunk.to_vec();
    protection.protect(sequence, &mut chunk);
    chunk
}

/// Acknowledges a complete watch frame by echoing its sequence id.
pub fn ack_frame(protection: &impl Protection, sequence: SequenceId) -> Vec<u8> {
    ack_with(ACK_FLAG | protection.flags(), sequence)
}

/// Asks the watch to resend a frame whose checksum failed or whose continuation stalled.
pub fn error_ack_frame(protection: &impl Protection, sequence: SequenceId) -> Vec<u8> {
    ack_with(ACK_FLAG | ERROR_FLAG | protection.flags(), sequence)
}

fn ack_with(flags: u8, sequence: SequenceId) -> Vec<u8> {
    let [sequence_high, sequence_low] = sequence.0.to_be_bytes();
    vec![MAGIC, flags, 0, 0, 0, 0, sequence_high, sequence_low]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    /// The watch took the phone frame with this sequence id.
    Ack(SequenceId),
    /// The watch refused the phone frame with this sequence id; the phone resends it.
    Rejected(SequenceId),
    Data(DataFrame),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataFrame {
    pub sequence: SequenceId,
    /// The watch's 0x40 flag, which decides whether everything after this frame is encrypted.
    pub encrypted: bool,
    /// The decrypted packet.
    pub payload: Vec<u8>,
}

/// Decodes one complete FF03 frame, decrypting the whole payload from keystream byte 0 when it is flagged 0x40.
pub fn decode_frame(key: &SessionKey, bytes: &[u8]) -> Result<Received, Error> {
    let declared = declared_frame_length(bytes)?;
    if bytes.len() != declared {
        return Err(Error::LengthMismatch {
            declared,
            actual: bytes.len(),
        });
    }
    let flags = bytes[FLAGS_OFFSET];
    let sequence = SequenceId(u16::from_be_bytes([bytes[6], bytes[7]]));
    if flags & ACK_FLAG != 0 {
        return decode_ack(flags, bytes, sequence);
    }
    let encrypted = flags & ENCRYPTED_FLAG != 0;
    let mut payload = bytes[HEADER_LENGTH..].to_vec();
    if encrypted {
        key.apply(sequence, &mut payload);
    }
    let declared_crc = u16::from_be_bytes([bytes[4], bytes[5]]);
    let computed_crc = crc16_arc(&payload);
    if declared_crc != computed_crc {
        return Err(Error::ChecksumMismatch {
            declared: declared_crc,
            computed: computed_crc,
        });
    }
    Ok(Received::Data(DataFrame {
        sequence,
        encrypted,
        payload,
    }))
}

/// An ACK has no length and no checksum.
fn decode_ack(flags: u8, bytes: &[u8], sequence: SequenceId) -> Result<Received, Error> {
    if bytes[2..6].iter().any(|&byte| byte != 0) {
        return Err(Error::MalformedAck);
    }
    if flags & ERROR_FLAG != 0 {
        return Ok(Received::Rejected(sequence));
    }
    Ok(Received::Ack(sequence))
}

fn declared_frame_length(bytes: &[u8]) -> Result<usize, Error> {
    if bytes.first() != Some(&MAGIC) {
        return Err(Error::MissingHeader);
    }
    if bytes.len() < HEADER_LENGTH {
        return Err(Error::FrameTooShort {
            length: bytes.len(),
        });
    }
    let payload_length = usize::from(u16::from_be_bytes([bytes[2], bytes[3]]));
    if payload_length > MAX_RECEIVED_PAYLOAD {
        return Err(Error::PayloadTooLong {
            length: payload_length,
        });
    }
    Ok(HEADER_LENGTH + payload_length)
}

/// Joins FF03 notifications: a frame starts with AB and ends at its declared length.
#[derive(Debug, Default)]
pub struct FrameReceiver {
    pending: Vec<u8>,
}

impl FrameReceiver {
    /// A frame has started and waits for the rest of its bytes.
    pub fn is_assembling(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn push(
        &mut self,
        key: &SessionKey,
        notification: &[u8],
    ) -> Result<Option<Received>, Error> {
        if self.pending.is_empty() && notification.first() != Some(&MAGIC) {
            return Err(Error::MissingHeader);
        }
        self.pending.extend_from_slice(notification);
        if self.pending.len() < HEADER_LENGTH {
            return Ok(None);
        }
        let declared =
            declared_frame_length(&self.pending).inspect_err(|_| self.pending.clear())?;
        if self.pending.len() < declared {
            return Ok(None);
        }
        let frame = std::mem::take(&mut self.pending);
        decode_frame(key, &frame).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fitcloud::{MacAddress, UserId};

    const BATTERY_QUERY: [u8; 5] = [0x02, 0x00, 0x1B, 0x00, 0x00];
    const BATTERY_REPLY: [u8; 8] = [0x02, 0x00, 0x1C, 0x00, 0x03, 0x00, 0x01, 0x5A];

    fn key() -> SessionKey {
        let address = MacAddress([0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]);
        SessionKey::new(&UserId::new("noise-user-1234"), address)
    }

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn frames_a_plain_packet_in_one_write() {
        assert_eq!(
            frame_writes(&Plain, SequenceId(1), &BATTERY_QUERY, BatchSize::DEFAULT),
            Ok(vec![hex("ab000005c709000102001b0000")])
        );
    }

    #[test]
    fn flags_and_encrypts_a_packet_with_the_checksum_of_the_plaintext() {
        assert_eq!(
            frame_writes(&key(), SequenceId(1), &BATTERY_QUERY, BatchSize::DEFAULT),
            Ok(vec![hex("ab400005c709000159cca149b6")])
        );
    }

    #[test]
    fn restarts_the_keystream_at_every_write() {
        assert_eq!(
            frame_writes(&key(), SequenceId(2), &[0; 30], BatchSize::DEFAULT),
            Ok(vec![
                hex("ab40001e00000002d3af3fce0e274389526e1b44"),
                hex("d3af3fce0e274389526e1b441c93c008d3af"),
            ])
        );
    }

    #[test]
    fn rejects_a_packet_beyond_a_u16_length() {
        assert_eq!(
            frame_writes(&Plain, SequenceId(1), &vec![0; 65_536], BatchSize::DEFAULT),
            Err(Error::PayloadTooLong { length: 65_536 })
        );
    }

    #[test]
    fn caps_the_batch_size_at_188_bytes() {
        assert_eq!(BatchSize::for_mtu(515), BatchSize(188));
    }

    #[test]
    fn leaves_three_bytes_of_the_mtu_for_the_att_header() {
        assert_eq!(BatchSize::for_mtu(100), BatchSize(97));
    }

    #[test]
    fn treats_an_mtu_below_the_ble_minimum_as_23() {
        assert_eq!(BatchSize::for_mtu(10), BatchSize::DEFAULT);
    }

    #[test]
    fn echoes_the_sequence_id_in_an_ack() {
        assert_eq!(
            ack_frame(&Plain, SequenceId(0x0102)),
            vec![0xAB, 0x10, 0, 0, 0, 0, 0x01, 0x02]
        );
    }

    #[test]
    fn marks_an_ack_0x40_while_encrypted() {
        assert_eq!(ack_frame(&key(), SequenceId(1))[1], 0x50);
    }

    #[test]
    fn flags_an_error_ack_0x30() {
        assert_eq!(error_ack_frame(&Plain, SequenceId(1))[1], 0x30);
    }

    #[test]
    fn decodes_a_watch_ack() {
        assert_eq!(
            decode_frame(&key(), &[0xAB, 0x10, 0, 0, 0, 0, 0x00, 0x07]),
            Ok(Received::Ack(SequenceId(7)))
        );
    }

    #[test]
    fn decodes_a_watch_error_ack_as_a_rejection() {
        assert_eq!(
            decode_frame(&key(), &[0xAB, 0x30, 0, 0, 0, 0, 0x00, 0x07]),
            Ok(Received::Rejected(SequenceId(7)))
        );
    }

    #[test]
    fn rejects_an_ack_with_a_checksum() {
        assert_eq!(
            decode_frame(&key(), &[0xAB, 0x10, 0, 0, 0x12, 0x34, 0x00, 0x07]),
            Err(Error::MalformedAck)
        );
    }

    #[test]
    fn decodes_a_plain_data_frame() {
        assert_eq!(
            decode_frame(&key(), &hex("ab0000086a02000502001c000300015a")),
            Ok(Received::Data(DataFrame {
                sequence: SequenceId(5),
                encrypted: false,
                payload: BATTERY_REPLY.to_vec(),
            }))
        );
    }

    #[test]
    fn decrypts_a_data_frame_flagged_0x40() {
        assert_eq!(
            decode_frame(&key(), &hex("ab4000086a020005af0ad0c13d7b8360")),
            Ok(Received::Data(DataFrame {
                sequence: SequenceId(5),
                encrypted: true,
                payload: BATTERY_REPLY.to_vec(),
            }))
        );
    }

    #[test]
    fn rejects_a_frame_whose_plaintext_fails_the_checksum() {
        let mut corrupted = hex("ab0000086a02000502001c000300015a");
        corrupted[15] = 0x5B;

        assert_eq!(
            decode_frame(&key(), &corrupted),
            Err(Error::ChecksumMismatch {
                declared: 0x6A02,
                computed: 0xAAC3
            })
        );
    }

    #[test]
    fn rejects_bytes_without_the_ab_header() {
        assert_eq!(
            decode_frame(&key(), &[0xAC, 0x10, 0, 0, 0, 0, 0, 1]),
            Err(Error::MissingHeader)
        );
    }

    #[test]
    fn rejects_bytes_shorter_than_the_header() {
        assert_eq!(
            decode_frame(&key(), &[0xAB, 0x10, 0, 0, 0, 0, 0]),
            Err(Error::FrameTooShort { length: 7 })
        );
    }

    #[test]
    fn rejects_a_frame_shorter_than_declared() {
        let frame = hex("ab0000086a02000502001c000300015a");

        assert_eq!(
            decode_frame(&key(), &frame[..15]),
            Err(Error::LengthMismatch {
                declared: 16,
                actual: 15
            })
        );
    }

    #[test]
    fn rejects_a_payload_over_1024_bytes() {
        assert_eq!(
            decode_frame(&key(), &[0xAB, 0x00, 0x04, 0x01, 0, 0, 0, 1]),
            Err(Error::PayloadTooLong { length: 1025 })
        );
    }

    #[test]
    fn joins_a_frame_split_across_notifications() {
        let frame = hex("ab0000086a02000502001c000300015a");
        let mut receiver = FrameReceiver::default();
        let first = receiver.push(&key(), &frame[..10]);
        let second = receiver.push(&key(), &frame[10..]);

        assert_eq!(
            (first, second),
            (Ok(None), decode_frame(&key(), &frame).map(Some))
        );
    }

    #[test]
    fn rejects_a_continuation_before_any_frame_start() {
        assert_eq!(
            FrameReceiver::default().push(&key(), &[0x02, 0x00]),
            Err(Error::MissingHeader)
        );
    }

    #[test]
    fn starts_over_after_an_oversized_frame() {
        let mut receiver = FrameReceiver::default();
        let _ = receiver.push(&key(), &[0xAB, 0x00, 0x04, 0x01, 0, 0, 0, 1]);

        assert_eq!(
            receiver.push(&key(), &[0xAB, 0x10, 0, 0, 0, 0, 0, 2]),
            Ok(Some(Received::Ack(SequenceId(2))))
        );
    }
}
