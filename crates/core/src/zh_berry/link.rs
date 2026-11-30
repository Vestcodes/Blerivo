use super::Error;
use super::frame::{Packet, StreamReader, encode_ask, encode_private_frame, encode_sewear_frame};
use crate::session::{Characteristic, Request, Uuid};

const SERIAL_PORT: Uuid = Uuid::short(0x1101);
/// The RFCOMM socket, which the app presents as one characteristic named after the SPP service class.
pub(super) const SERIAL_STREAM: Characteristic = Characteristic {
    service: SERIAL_PORT,
    uuid: SERIAL_PORT,
};
const RING_SERVICE: Uuid = Uuid::short(0x6666);
pub(super) const RING_PROTOCOL: Characteristic = ring_characteristic(0x0050);
pub(super) const RING_NOTIFY: Characteristic = ring_characteristic(0x005E);
pub(super) const RING_WRITE: Characteristic = ring_characteristic(0x005F);
/// The MTU the vendor asks the ring for.
pub(super) const RING_MTU: u16 = 517;
const DEFAULT_MTU: u16 = 23;
const ATT_WRITE_OVERHEAD: u16 = 3;

const fn ring_characteristic(uuid: u16) -> Characteristic {
    Characteristic {
        service: RING_SERVICE,
        uuid: Uuid::short(uuid),
    }
}

/// Frames go out numbered, whole on the SPP socket or cut to the MTU on the ring;
/// the stream comes back split or glued and is cut into packets.
#[derive(Debug)]
pub(super) struct Link {
    inlet: Characteristic,
    outlet: Characteristic,
    write_size: usize,
    next_serial: u8,
    reader: StreamReader,
}

impl Link {
    pub(super) fn serial() -> Self {
        Link::new(SERIAL_STREAM, SERIAL_STREAM, usize::MAX)
    }

    /// The ring's write type is unsettled: the vendor never sets one, so this writes without response.
    pub(super) fn ring() -> Self {
        Link::new(RING_NOTIFY, RING_WRITE, write_size(DEFAULT_MTU))
    }

    fn new(inlet: Characteristic, outlet: Characteristic, write_size: usize) -> Self {
        Link {
            inlet,
            outlet,
            write_size,
            next_serial: 0,
            reader: StreamReader::default(),
        }
    }

    /// Where the watch's bytes arrive.
    pub(super) fn inlet(&self) -> Characteristic {
        self.inlet
    }

    pub(super) fn adopt_mtu(&mut self, mtu: u16) {
        self.write_size = write_size(mtu);
    }

    pub(super) fn send_private(&mut self, command: &[u8]) -> Result<Vec<Request>, Error> {
        let frame = encode_private_frame(self.take_serial(), command)?;
        Ok(self.writes(&frame))
    }

    pub(super) fn send_sewear(&mut self, sewear: &[u8]) -> Result<Vec<Request>, Error> {
        let frame = encode_sewear_frame(self.take_serial(), sewear)?;
        Ok(self.writes(&frame))
    }

    /// The serial of the frame sent last, which the watch's acknowledgement echoes.
    pub(super) fn last_serial(&self) -> u8 {
        self.next_serial.wrapping_sub(1)
    }

    /// Acknowledges a watch frame by its serial.
    pub(super) fn ask(&self, serial: u8) -> Vec<Request> {
        self.writes(&encode_ask(serial))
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

    fn writes(&self, frame: &[u8]) -> Vec<Request> {
        frame
            .chunks(self.write_size)
            .map(|piece| Request::Write {
                characteristic: self.outlet,
                value: piece.to_vec(),
                with_response: false,
            })
            .collect()
    }
}

/// An ATT write carries the MTU less its header; below the default MTU the vendor still writes 20 bytes.
fn write_size(mtu: u16) -> usize {
    usize::from(mtu.max(DEFAULT_MTU) - ATT_WRITE_OVERHEAD)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_lengths(requests: Vec<Request>) -> Vec<usize> {
        requests
            .into_iter()
            .map(|request| match request {
                Request::Write { value, .. } => value.len(),
                _ => 0,
            })
            .collect()
    }

    #[test]
    fn wraps_the_serial_after_255() {
        let mut link = Link {
            next_serial: 0xFF,
            ..Link::serial()
        };
        let _ = link.send_private(&[]);

        assert_eq!(link.next_serial, 0x00);
    }

    #[test]
    fn keeps_the_packets_before_an_unknown_head() {
        let mut link = Link::serial();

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
        let mut link = Link::serial();

        assert!(
            link.receive(&[
                0x11, 0x11, 0x48, 0x5A, 0x09, 0x02, 0x0F, 0x02, 0x00, 0x2C, 0x01
            ])
            .is_err()
        );
    }

    #[test]
    fn sends_a_frame_whole_on_the_serial_port() {
        let mut link = Link::serial();

        assert_eq!(
            link.send_sewear(&[0; 600]).map(write_lengths),
            Ok(vec![609])
        );
    }

    #[test]
    fn cuts_a_frame_into_20_byte_writes_before_the_ring_mtu_is_agreed() {
        let mut link = Link::ring();

        assert_eq!(
            link.send_sewear(&[0; 32]).map(write_lengths),
            Ok(vec![20, 20, 1])
        );
    }

    #[test]
    fn cuts_a_frame_into_writes_of_the_agreed_mtu_less_3() {
        let mut link = Link::ring();
        link.adopt_mtu(RING_MTU);

        assert_eq!(
            link.send_sewear(&[0; 600]).map(write_lengths),
            Ok(vec![514, 95])
        );
    }

    #[test]
    fn writes_20_bytes_when_the_mtu_is_below_the_default() {
        let mut link = Link::ring();
        link.adopt_mtu(20);

        assert_eq!(link.send_sewear(&[0; 11]).map(write_lengths), Ok(vec![20]));
    }
}
