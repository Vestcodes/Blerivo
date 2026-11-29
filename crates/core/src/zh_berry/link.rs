use super::Error;
use super::frame::{Packet, StreamReader, encode_ask, encode_private_frame, encode_sewear_frame};
use crate::session::{Characteristic, Request, Uuid};

const SERIAL_PORT: Uuid = Uuid::short(0x1101);
/// The RFCOMM socket, which the app presents as one characteristic named after the SPP service class.
pub(super) const SERIAL_STREAM: Characteristic = Characteristic {
    service: SERIAL_PORT,
    uuid: SERIAL_PORT,
};

/// Frames go out whole and numbered; the stream comes back split or glued and is cut into packets.
#[derive(Debug, Default)]
pub(super) struct Link {
    next_serial: u8,
    reader: StreamReader,
}

impl Link {
    pub(super) fn send_private(&mut self, command: &[u8]) -> Result<Request, Error> {
        encode_private_frame(self.take_serial(), command).map(write)
    }

    pub(super) fn send_sewear(&mut self, sewear: &[u8]) -> Result<Request, Error> {
        encode_sewear_frame(self.take_serial(), sewear).map(write)
    }

    /// Acknowledges a watch frame by its serial.
    pub(super) fn ask(&self, serial: u8) -> Request {
        write(encode_ask(serial).to_vec())
    }

    /// The packets the bytes complete; an unknown head drops the bytes pending, so reading stops there.
    pub(super) fn receive(&mut self, bytes: &[u8]) -> Result<Vec<Packet>, Error> {
        self.reader.push(bytes);
        let mut packets = Vec::new();
        loop {
            match self.reader.next_packet() {
                Ok(Some(packet)) => packets.push(packet),
                Ok(None) | Err(Error::UnknownHead { .. }) => return Ok(packets),
                Err(error) => return Err(error),
            }
        }
    }

    /// The phone counts its frames from 0 and wraps after 255.
    fn take_serial(&mut self) -> u8 {
        let serial = self.next_serial;
        self.next_serial = serial.wrapping_add(1);
        serial
    }
}

fn write(value: Vec<u8>) -> Request {
    Request::Write {
        characteristic: SERIAL_STREAM,
        value,
        with_response: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zh_berry::{Ask, Frame, Initiator};

    fn written(value: &[u8]) -> Request {
        Request::Write {
            characteristic: SERIAL_STREAM,
            value: value.to_vec(),
            with_response: false,
        }
    }

    #[test]
    fn writes_a_whole_frame_to_the_socket_without_response() {
        assert_eq!(
            Link::default().send_private(&[0x01, 0x00, 0x00, 0x00]),
            Ok(written(&[
                0x66, 0x66, 0x48, 0x5A, 0x00, 0x03, 0x02, 0x04, 0x00, 0x01, 0x00, 0x00, 0x00
            ]))
        );
    }

    #[test]
    fn numbers_each_frame_after_the_one_before() {
        let mut link = Link::default();
        let _ = link.send_private(&[0x01, 0x00, 0x00, 0x00]);

        assert_eq!(
            link.send_sewear(&[0x08, 0x02, 0x10, 0x00]),
            Ok(written(&[
                0x66, 0x66, 0x48, 0x5A, 0x01, 0x01, 0x03, 0x04, 0x00, 0x08, 0x02, 0x10, 0x00
            ]))
        );
    }

    #[test]
    fn wraps_the_serial_after_255() {
        let mut link = Link {
            next_serial: 0xFF,
            ..Link::default()
        };
        let _ = link.send_private(&[]);

        assert_eq!(link.next_serial, 0x00);
    }

    #[test]
    fn asks_a_watch_frame_by_its_serial() {
        assert_eq!(
            Link::default().ask(0x2A),
            written(&[0x99, 0x99, 0x48, 0x5A, 0x2A, 0x00, 0x00, 0x00])
        );
    }

    #[test]
    fn cuts_every_packet_glued_in_one_read() {
        let mut link = Link::default();

        assert_eq!(
            link.receive(&[
                0x99, 0x99, 0x48, 0x5A, 0x00, 0x00, 0x00, 0x00, 0x88, 0x88, 0x48, 0x5A, 0x07, 0x01,
                0x03, 0x00, 0x00,
            ]),
            Ok(vec![
                Packet::Ask(Ask {
                    serial: 0x00,
                    error: 0x00
                }),
                Packet::Frame(Frame {
                    initiator: Initiator::Watch,
                    serial: 0x07,
                    event: crate::zh_berry::Event::Protobuf,
                    frame_type: 0x03,
                    data: Vec::new(),
                }),
            ])
        );
    }

    #[test]
    fn keeps_the_packets_before_an_unknown_head() {
        let mut link = Link::default();

        assert_eq!(
            link.receive(&[
                0x99, 0x99, 0x48, 0x5A, 0x00, 0x00, 0x00, 0x00, 0x12, 0x34, 0x56, 0x78
            ])
            .map(|packets| packets.len()),
            Ok(1)
        );
    }

    #[test]
    fn passes_on_a_malformed_large_file_header() {
        let mut link = Link::default();

        assert!(
            link.receive(&[
                0x11, 0x11, 0x48, 0x5A, 0x09, 0x02, 0x0F, 0x02, 0x00, 0x2C, 0x01
            ])
            .is_err()
        );
    }
}
