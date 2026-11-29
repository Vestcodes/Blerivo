use super::Error;

const PHONE_HEAD: [u8; 4] = [0x66, 0x66, 0x48, 0x5A];
const WATCH_HEAD: [u8; 4] = [0x88, 0x88, 0x48, 0x5A];
const ASK_HEAD: [u8; 4] = [0x99, 0x99, 0x48, 0x5A];
const FILE_HEADER_HEAD: [u8; 4] = [0x11, 0x11, 0x48, 0x5A];
const CHUNK_HEAD_TAIL: [u8; 2] = [0x48, 0x5A];
const HEAD_LENGTH: usize = 4;
const HEADER_LENGTH: usize = 9;
const ASK_LENGTH: usize = 8;
const CHUNK_HEADER_LENGTH: usize = 6;
const SERIAL_OFFSET: usize = 4;
const EVENT_OFFSET: usize = 5;
const TYPE_OFFSET: usize = 6;
const LENGTH_OFFSET: usize = 7;
const ASK_ERROR_OFFSET: usize = 5;
const CHUNK_LENGTH_OFFSET: usize = 3;
const FILE_PREFIX_LENGTH: usize = 12;
const PROTOBUF_EVENT: u8 = 1;
const BIG_DATA_EVENT: u8 = 2;
const PRIVATE_EVENT: u8 = 3;
const LOG_EVENT: u8 = 4;
const PROTOBUF_REQUEST_TYPE: u8 = 3;
const PRIVATE_REQUEST_TYPE: u8 = 2;
const NO_ERROR: u8 = 0;
pub(super) const SPORT_FILE: u8 = 7;
pub(super) const DAILY_FILE: u8 = 15;
const DAILY_CHUNK: u8 = 0x22;
const SPORT_CHUNK: u8 = 0x33;
const LOG_CHUNK: u8 = 0x44;
const RECORDING_CHUNK: u8 = 0x55;
const AI_VOICE_CHUNK: u8 = 0x66;
const QUICK_REPLY_VOICE_CHUNK: u8 = 0x77;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Protobuf,
    BigData,
    Private,
    Log,
    Other(u8),
}

impl From<u8> for Event {
    fn from(code: u8) -> Self {
        match code {
            PROTOBUF_EVENT => Event::Protobuf,
            BIG_DATA_EVENT => Event::BigData,
            PRIVATE_EVENT => Event::Private,
            LOG_EVENT => Event::Log,
            other => Event::Other(other),
        }
    }
}

/// Who opened the exchange: the watch answers a phone request under the phone's head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Initiator {
    Phone,
    Watch,
}

/// `[head 4][serial][event][type][length u16 LE][data]`; type is 3 on protobuf, 2 on private.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub initiator: Initiator,
    pub serial: u8,
    pub event: Event,
    pub frame_type: u8,
    pub data: Vec<u8>,
}

/// The watch's acknowledgement of a phone frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    pub serial: u8,
    pub error: u8,
}

/// Log files keep their raw code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    Sport,
    Daily,
    Other(u8),
}

impl From<u8> for FileType {
    fn from(code: u8) -> Self {
        match code {
            SPORT_FILE => FileType::Sport,
            DAILY_FILE => FileType::Daily,
            other => FileType::Other(other),
        }
    }
}

/// Opens a file the watch sends; `data` is the file's first bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHeader {
    pub serial: u8,
    pub file_type: FileType,
    pub file_length: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkKind {
    Daily,
    Sport,
    Log,
    Recording,
    AiVoice,
    QuickReplyVoice,
}

impl ChunkKind {
    fn from_head(code: u8) -> Option<Self> {
        match code {
            DAILY_CHUNK => Some(ChunkKind::Daily),
            SPORT_CHUNK => Some(ChunkKind::Sport),
            LOG_CHUNK => Some(ChunkKind::Log),
            RECORDING_CHUNK => Some(ChunkKind::Recording),
            AI_VOICE_CHUNK => Some(ChunkKind::AiVoice),
            QUICK_REPLY_VOICE_CHUNK => Some(ChunkKind::QuickReplyVoice),
            _ => None,
        }
    }
}

/// `[kind 48 5A][length u16 LE][unread byte][data]`; the facts leave open whether
/// `length` counts the unread byte, so it is read as the data alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChunk {
    pub kind: ChunkKind,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    Frame(Frame),
    Ask(Ask),
    FileHeader(FileHeader),
    FileChunk(FileChunk),
}

enum Head {
    Command(Initiator),
    Ask,
    FileHeader,
    Chunk(ChunkKind),
}

/// A phone frame carrying a SEWear protobuf.
pub fn encode_sewear_frame(serial: u8, sewear: &[u8]) -> Result<Vec<u8>, Error> {
    encode_frame(serial, PROTOBUF_EVENT, PROTOBUF_REQUEST_TYPE, sewear)
}

/// A phone frame carrying a private command.
pub fn encode_private_frame(serial: u8, command: &[u8]) -> Result<Vec<u8>, Error> {
    encode_frame(serial, PRIVATE_EVENT, PRIVATE_REQUEST_TYPE, command)
}

/// Sent for every watch frame, echoing its serial.
pub fn encode_ask(serial: u8) -> [u8; ASK_LENGTH] {
    let [first, second, third, fourth] = ASK_HEAD;
    [first, second, third, fourth, serial, NO_ERROR, 0x00, 0x00]
}

fn encode_frame(serial: u8, event: u8, frame_type: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
    let length =
        u16::try_from(data.len()).map_err(|_| Error::DataTooLong { length: data.len() })?;
    let mut frame = Vec::with_capacity(HEADER_LENGTH + data.len());
    frame.extend_from_slice(&PHONE_HEAD);
    frame.extend_from_slice(&[serial, event, frame_type]);
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(data);
    Ok(frame)
}

/// Cuts packets out of the SPP byte stream, where they arrive split or glued together.
#[derive(Debug, Default)]
pub struct StreamReader {
    pending: Vec<u8>,
}

impl StreamReader {
    pub fn push(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
    }

    /// The next complete packet, if one has arrived; an unknown head drops every pending byte.
    pub fn next_packet(&mut self) -> Result<Option<Packet>, Error> {
        let Some(head) = self.head()? else {
            return Ok(None);
        };
        let Some(length) = packet_length(&head, &self.pending) else {
            return Ok(None);
        };
        if self.pending.len() < length {
            return Ok(None);
        }
        let packet: Vec<u8> = self.pending.drain(..length).collect();
        decode_packet(head, &packet).map(Some)
    }

    fn head(&mut self) -> Result<Option<Head>, Error> {
        let Some(bytes) = self.pending.first_chunk::<HEAD_LENGTH>() else {
            return Ok(None);
        };
        let head = identify_head(*bytes);
        if head.is_err() {
            self.pending.clear();
        }
        head.map(Some)
    }
}

fn identify_head(bytes: [u8; HEAD_LENGTH]) -> Result<Head, Error> {
    match bytes {
        PHONE_HEAD => Ok(Head::Command(Initiator::Phone)),
        WATCH_HEAD => Ok(Head::Command(Initiator::Watch)),
        ASK_HEAD => Ok(Head::Ask),
        FILE_HEADER_HEAD => Ok(Head::FileHeader),
        [kind, second, third, _] if [second, third] == CHUNK_HEAD_TAIL => {
            ChunkKind::from_head(kind)
                .map(Head::Chunk)
                .ok_or(Error::UnknownHead { head: bytes })
        }
        _ => Err(Error::UnknownHead { head: bytes }),
    }
}

fn packet_length(head: &Head, bytes: &[u8]) -> Option<usize> {
    match head {
        Head::Ask => Some(ASK_LENGTH),
        Head::Command(_) | Head::FileHeader => {
            read_length(bytes, LENGTH_OFFSET).map(|length| HEADER_LENGTH + length)
        }
        Head::Chunk(_) => {
            read_length(bytes, CHUNK_LENGTH_OFFSET).map(|length| CHUNK_HEADER_LENGTH + length)
        }
    }
}

fn read_length(bytes: &[u8], offset: usize) -> Option<usize> {
    let length = bytes.get(offset..)?.first_chunk::<2>()?;
    Some(usize::from(u16::from_le_bytes(*length)))
}

fn decode_packet(head: Head, packet: &[u8]) -> Result<Packet, Error> {
    match head {
        Head::Command(initiator) => Ok(Packet::Frame(Frame {
            initiator,
            serial: packet[SERIAL_OFFSET],
            event: Event::from(packet[EVENT_OFFSET]),
            frame_type: packet[TYPE_OFFSET],
            data: packet[HEADER_LENGTH..].to_vec(),
        })),
        Head::Ask => Ok(Packet::Ask(Ask {
            serial: packet[SERIAL_OFFSET],
            error: packet[ASK_ERROR_OFFSET],
        })),
        Head::FileHeader => decode_file_header(packet).map(Packet::FileHeader),
        Head::Chunk(kind) => Ok(Packet::FileChunk(FileChunk {
            kind,
            data: packet[CHUNK_HEADER_LENGTH..].to_vec(),
        })),
    }
}

/// The data opens with the file length (u32 LE) and eight bytes the vendor never reads.
fn decode_file_header(packet: &[u8]) -> Result<FileHeader, Error> {
    let data = &packet[HEADER_LENGTH..];
    let (Some(file_length), Some(file_data)) =
        (data.first_chunk::<4>(), data.get(FILE_PREFIX_LENGTH..))
    else {
        return Err(Error::TooShort {
            what: "large-file header",
            length: data.len(),
            minimum: FILE_PREFIX_LENGTH,
        });
    };
    Ok(FileHeader {
        serial: packet[SERIAL_OFFSET],
        file_type: FileType::from(packet[TYPE_OFFSET]),
        file_length: u32::from_le_bytes(*file_length),
        data: file_data.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(bytes: &[u8]) -> Result<Vec<Packet>, Error> {
        let mut reader = StreamReader::default();
        reader.push(bytes);
        std::iter::from_fn(|| reader.next_packet().transpose()).collect()
    }

    #[test]
    fn encodes_the_documented_get_protocol_frame() {
        assert_eq!(
            encode_private_frame(0x07, &[0x01, 0x00, 0x00, 0x00]),
            Ok(vec![
                0x66, 0x66, 0x48, 0x5A, 0x07, 0x03, 0x02, 0x04, 0x00, 0x01, 0x00, 0x00, 0x00
            ])
        );
    }

    #[test]
    fn encodes_the_documented_unbind_frame() {
        assert_eq!(
            encode_sewear_frame(0x07, &[0x08, 0x01, 0x10, 0x07]),
            Ok(vec![
                0x66, 0x66, 0x48, 0x5A, 0x07, 0x01, 0x03, 0x04, 0x00, 0x08, 0x01, 0x10, 0x07
            ])
        );
    }

    #[test]
    fn rejects_data_longer_than_the_length_field() {
        assert_eq!(
            encode_sewear_frame(0x07, &[0; 65_536]),
            Err(Error::DataTooLong { length: 65_536 })
        );
    }

    #[test]
    fn encodes_the_documented_ask() {
        assert_eq!(
            encode_ask(0x2A),
            [0x99, 0x99, 0x48, 0x5A, 0x2A, 0x00, 0x00, 0x00]
        );
    }

    #[test]
    fn decodes_a_watch_initiated_frame() {
        assert_eq!(
            read_all(&[
                0x88, 0x88, 0x48, 0x5A, 0x05, 0x01, 0x03, 0x02, 0x00, 0x08, 0x0B
            ]),
            Ok(vec![Packet::Frame(Frame {
                initiator: Initiator::Watch,
                serial: 0x05,
                event: Event::Protobuf,
                frame_type: 0x03,
                data: vec![0x08, 0x0B],
            })])
        );
    }

    #[test]
    fn reads_a_reply_under_the_phone_head_as_phone_initiated() {
        let packets = read_all(&[0x66, 0x66, 0x48, 0x5A, 0x05, 0x03, 0x02, 0x00, 0x00]);

        assert!(matches!(
            packets.as_deref(),
            Ok([Packet::Frame(Frame {
                initiator: Initiator::Phone,
                ..
            })])
        ));
    }

    #[test]
    fn waits_for_a_frame_split_across_reads() {
        let mut reader = StreamReader::default();
        reader.push(&[0x88, 0x88, 0x48, 0x5A, 0x05, 0x01, 0x03, 0x02]);
        let first = reader.next_packet();
        reader.push(&[0x00, 0x08, 0x0B]);
        let second = reader.next_packet();

        assert_eq!(
            (first, second.map(|packet| packet.is_some())),
            (Ok(None), Ok(true))
        );
    }

    #[test]
    fn cuts_a_watch_ask_glued_to_the_next_frame() {
        assert_eq!(
            read_all(&[
                0x99, 0x99, 0x48, 0x5A, 0x07, 0x01, 0x00, 0x00, 0x88, 0x88, 0x48, 0x5A, 0x08, 0x01,
                0x03, 0x00, 0x00,
            ])
            .map(|packets| packets.len()),
            Ok(2)
        );
    }

    #[test]
    fn decodes_a_watch_ask_with_its_error_byte() {
        assert_eq!(
            read_all(&[0x99, 0x99, 0x48, 0x5A, 0x07, 0x01, 0x00, 0x00]),
            Ok(vec![Packet::Ask(Ask {
                serial: 0x07,
                error: 0x01
            })])
        );
    }

    #[test]
    fn decodes_a_large_file_header_after_its_twelve_byte_prefix() {
        let mut bytes = vec![0x11, 0x11, 0x48, 0x5A, 0x09, 0x02, 0x0F, 0x0E, 0x00];
        bytes.extend([0x2C, 0x01, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0xAA, 0xBB]);

        assert_eq!(
            read_all(&bytes),
            Ok(vec![Packet::FileHeader(FileHeader {
                serial: 0x09,
                file_type: FileType::Daily,
                file_length: 300,
                data: vec![0xAA, 0xBB],
            })])
        );
    }

    #[test]
    fn rejects_a_large_file_header_without_its_prefix() {
        assert_eq!(
            read_all(&[
                0x11, 0x11, 0x48, 0x5A, 0x09, 0x02, 0x0F, 0x02, 0x00, 0x2C, 0x01
            ]),
            Err(Error::TooShort {
                what: "large-file header",
                length: 2,
                minimum: 12
            })
        );
    }

    #[test]
    fn decodes_a_file_chunk_after_its_unread_byte() {
        assert_eq!(
            read_all(&[0x33, 0x48, 0x5A, 0x02, 0x00, 0xFF, 0xAA, 0xBB]),
            Ok(vec![Packet::FileChunk(FileChunk {
                kind: ChunkKind::Sport,
                data: vec![0xAA, 0xBB],
            })])
        );
    }

    #[test]
    fn maps_every_documented_chunk_head() {
        let kinds: Vec<_> = [0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]
            .into_iter()
            .map(ChunkKind::from_head)
            .collect();

        assert_eq!(
            kinds,
            vec![
                Some(ChunkKind::Daily),
                Some(ChunkKind::Sport),
                Some(ChunkKind::Log),
                Some(ChunkKind::Recording),
                Some(ChunkKind::AiVoice),
                Some(ChunkKind::QuickReplyVoice),
                None
            ]
        );
    }

    #[test]
    fn rejects_an_unknown_head() {
        assert_eq!(
            read_all(&[0x12, 0x34, 0x56, 0x78, 0x00]),
            Err(Error::UnknownHead {
                head: [0x12, 0x34, 0x56, 0x78]
            })
        );
    }

    #[test]
    fn drops_the_pending_bytes_after_an_unknown_head() {
        let mut reader = StreamReader::default();
        reader.push(&[
            0x12, 0x34, 0x56, 0x78, 0x99, 0x99, 0x48, 0x5A, 0x07, 0x00, 0x00, 0x00,
        ]);
        let _ = reader.next_packet();

        assert_eq!(reader.next_packet(), Ok(None));
    }

    #[test]
    fn maps_every_documented_event() {
        let events: Vec<_> = (1..=5).map(Event::from).collect();

        assert_eq!(
            events,
            vec![
                Event::Protobuf,
                Event::BigData,
                Event::Private,
                Event::Log,
                Event::Other(5)
            ]
        );
    }

    #[test]
    fn maps_the_sport_daily_and_log_file_types() {
        let types: Vec<_> = [7, 15, 9].into_iter().map(FileType::from).collect();

        assert_eq!(
            types,
            vec![FileType::Sport, FileType::Daily, FileType::Other(9)]
        );
    }
}
