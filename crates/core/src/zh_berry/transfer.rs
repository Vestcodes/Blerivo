use super::Error;
use super::frame::{FileHeader, FileType};

/// A whole file the watch sent: daily records, workouts or a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LargeFile {
    pub file_type: FileType,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
struct PartialFile {
    file_type: FileType,
    length: usize,
    bytes: Vec<u8>,
}

/// Joins a file from its header frame and the chunks after it, until the announced length is in.
#[derive(Debug, Default)]
pub struct LargeFileReceiver {
    file: Option<PartialFile>,
}

impl LargeFileReceiver {
    /// Opens a file, dropping any unfinished one; a short file may arrive whole in its header.
    pub fn start(&mut self, header: FileHeader) -> Option<LargeFile> {
        self.file = Some(PartialFile {
            file_type: header.file_type,
            length: header.file_length as usize,
            bytes: header.data,
        });
        self.take_if_complete()
    }

    /// Appends a chunk's data; route only the open file's chunk kind here.
    pub fn append(&mut self, data: &[u8]) -> Result<Option<LargeFile>, Error> {
        let file = self.file.as_mut().ok_or(Error::ChunkWithoutHeader)?;
        file.bytes.extend_from_slice(data);
        Ok(self.take_if_complete())
    }

    /// Bytes past the announced length are dropped.
    fn take_if_complete(&mut self) -> Option<LargeFile> {
        let file = self.file.take_if(|file| file.bytes.len() >= file.length)?;
        let mut bytes = file.bytes;
        bytes.truncate(file.length);
        Some(LargeFile {
            file_type: file.file_type,
            bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn daily_header(file_length: u32, data: &[u8]) -> FileHeader {
        FileHeader {
            serial: 1,
            file_type: FileType::Daily,
            file_length,
            data: data.to_vec(),
        }
    }

    #[test]
    fn completes_a_file_carried_whole_in_its_header() {
        let mut receiver = LargeFileReceiver::default();

        assert_eq!(
            receiver.start(daily_header(2, &[0xAA, 0xBB])),
            Some(LargeFile {
                file_type: FileType::Daily,
                bytes: vec![0xAA, 0xBB]
            })
        );
    }

    #[test]
    fn waits_for_chunks_until_the_announced_length_is_in() {
        let mut receiver = LargeFileReceiver::default();
        let opened = receiver.start(daily_header(4, &[0x01]));
        let partial = receiver.append(&[0x02]);
        let complete = receiver.append(&[0x03, 0x04]);

        assert_eq!(
            (
                opened,
                partial,
                complete.map(|file| file.map(|file| file.bytes))
            ),
            (None, Ok(None), Ok(Some(vec![0x01, 0x02, 0x03, 0x04])))
        );
    }

    #[test]
    fn drops_bytes_past_the_announced_length() {
        let mut receiver = LargeFileReceiver::default();
        receiver.start(daily_header(3, &[0x01]));

        assert_eq!(
            receiver
                .append(&[0x02, 0x03, 0x04])
                .map(|file| file.map(|file| file.bytes)),
            Ok(Some(vec![0x01, 0x02, 0x03]))
        );
    }

    #[test]
    fn rejects_a_chunk_before_any_header() {
        let mut receiver = LargeFileReceiver::default();

        assert_eq!(receiver.append(&[0x01]), Err(Error::ChunkWithoutHeader));
    }

    #[test]
    fn closes_the_file_once_it_is_complete() {
        let mut receiver = LargeFileReceiver::default();
        receiver.start(daily_header(1, &[0x01]));

        assert_eq!(receiver.append(&[0x02]), Err(Error::ChunkWithoutHeader));
    }
}
