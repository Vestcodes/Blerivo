use super::packet::require_service_output;
use super::{
    DeviceProperty, Error, decode_device_property, decode_ffi_result, device_property_request,
    link_up_2_request, link_up_request,
};

const LARGEST_BLOCK_SIZE: usize = 999 * 39;
const MESSAGE_ENVELOPE_LENGTH: usize = 196;
const LAST_FFI_MESSAGE_FIRMWARE: [u32; 3] = [2, 4, 2];
const VERSION_SEPARATOR: char = '.';

/// The link-up calls in the vendor's order: `_link_up`, `_link_up2`, then three `_dev_info` properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LinkUp {
    Opening,
    Announcing,
    ReadingZlibSupport,
    ReadingBlockSize,
    ReadingVersion(BlockSize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LinkUpReply {
    Next(LinkUp),
    Linked(BlockSize),
}

/// The watch's `udbd.mtu`, capped at 999 * 39 as the stack caps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BlockSize(usize);

impl BlockSize {
    /// An app message slice leaves 196 bytes of the block for its envelope.
    pub(super) fn message_slice_length(self) -> usize {
        self.0 - MESSAGE_ENVELOPE_LENGTH
    }
}

impl LinkUp {
    pub(super) fn request(self, packet_id: u8) -> Vec<u8> {
        match self {
            LinkUp::Opening => link_up_request(packet_id),
            LinkUp::Announcing => link_up_2_request(packet_id),
            LinkUp::ReadingZlibSupport => {
                device_property_request(packet_id, DeviceProperty::ZlibDecompress)
            }
            LinkUp::ReadingBlockSize => {
                device_property_request(packet_id, DeviceProperty::BlockSize)
            }
            LinkUp::ReadingVersion(_) => {
                device_property_request(packet_id, DeviceProperty::ProtocolVersion)
            }
        }
    }

    /// The zlib answer is read and dropped: nothing in a history sync uses it.
    pub(super) fn take(self, reply: &[u8]) -> Result<LinkUpReply, Error> {
        match self {
            LinkUp::Opening => {
                decode_ffi_result(reply).map(|_| LinkUpReply::Next(LinkUp::Announcing))
            }
            LinkUp::Announcing => require_service_output(reply)
                .map(|()| LinkUpReply::Next(LinkUp::ReadingZlibSupport)),
            LinkUp::ReadingZlibSupport => {
                decode_device_property(reply).map(|_| LinkUpReply::Next(LinkUp::ReadingBlockSize))
            }
            LinkUp::ReadingBlockSize => decode_block_size(reply)
                .map(|block_size| LinkUpReply::Next(LinkUp::ReadingVersion(block_size))),
            LinkUp::ReadingVersion(block_size) => {
                require_message_firmware(reply).map(|()| LinkUpReply::Linked(block_size))
            }
        }
    }
}

/// A block too small to hold the message envelope leaves no room for a slice.
fn decode_block_size(reply: &[u8]) -> Result<BlockSize, Error> {
    let property = DeviceProperty::BlockSize;
    let text = decode_device_property(reply)?.ok_or(Error::MissingProperty(property))?;
    text.parse::<usize>()
        .ok()
        .filter(|size| *size > MESSAGE_ENVELOPE_LENGTH)
        .map(|size| BlockSize(size.min(LARGEST_BLOCK_SIZE)))
        .ok_or(Error::InvalidProperty(property))
}

/// Firmware 2.4.2 and older takes app messages through ffi `msg_recv`, whose layout the facts lack.
fn require_message_firmware(reply: &[u8]) -> Result<(), Error> {
    let property = DeviceProperty::ProtocolVersion;
    let version = decode_device_property(reply)?.ok_or(Error::MissingProperty(property))?;
    let parts = version
        .split(VERSION_SEPARATOR)
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Error::InvalidProperty(property))?;
    if parts.as_slice() > LAST_FFI_MESSAGE_FIRMWARE.as_slice() {
        Ok(())
    } else {
        Err(Error::FirmwareTooOld { version })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property_reply(text: &str) -> Vec<u8> {
        let length = text.len() as u8;
        let mut reply = vec![0x04, length, 0x00, 0x00, 0x00, 0x81, 0x20, 0x00];
        reply.extend_from_slice(text.as_bytes());
        reply.resize(40, 0x00);
        reply
    }

    fn version_reply(text: &str) -> Result<LinkUpReply, Error> {
        LinkUp::ReadingVersion(BlockSize(512)).take(&property_reply(text))
    }

    #[test]
    fn asks_the_three_properties_in_the_vendor_order() {
        let keys = [
            LinkUp::ReadingZlibSupport,
            LinkUp::ReadingBlockSize,
            LinkUp::ReadingVersion(BlockSize(512)),
        ]
        .map(|step| step.request(0)[25..33].to_vec());

        assert_eq!(
            keys,
            [
                b"udbd.zli".to_vec(),
                b"udbd.mtu".to_vec(),
                b"udbd.ver".to_vec()
            ]
        );
    }

    #[test]
    fn announces_the_phone_stack_once_the_link_is_open() {
        assert_eq!(
            LinkUp::Opening.take(&[0x04, 0x00, 0x00, 0x00, 0x00]),
            Ok(LinkUpReply::Next(LinkUp::Announcing))
        );
    }

    #[test]
    fn fails_when_the_watch_lacks_link_up_2() {
        assert_eq!(LinkUp::Announcing.take(&[]), Err(Error::ServiceNotFound));
    }

    #[test]
    fn reads_the_block_size_before_the_version() {
        assert_eq!(
            LinkUp::ReadingBlockSize.take(&property_reply("512")),
            Ok(LinkUpReply::Next(LinkUp::ReadingVersion(BlockSize(512))))
        );
    }

    #[test]
    fn caps_the_block_size_at_999_times_39() {
        assert_eq!(
            LinkUp::ReadingBlockSize.take(&property_reply("65535")),
            Ok(LinkUpReply::Next(LinkUp::ReadingVersion(BlockSize(38_961))))
        );
    }

    #[test]
    fn rejects_a_block_size_that_leaves_no_room_for_a_slice() {
        assert_eq!(
            LinkUp::ReadingBlockSize.take(&property_reply("196")),
            Err(Error::InvalidProperty(DeviceProperty::BlockSize))
        );
    }

    #[test]
    fn rejects_a_block_size_that_is_not_a_number() {
        assert_eq!(
            LinkUp::ReadingBlockSize.take(&property_reply("big")),
            Err(Error::InvalidProperty(DeviceProperty::BlockSize))
        );
    }

    #[test]
    fn rejects_a_watch_that_does_not_know_its_block_size() {
        assert_eq!(
            LinkUp::ReadingBlockSize.take(&property_reply("")),
            Err(Error::MissingProperty(DeviceProperty::BlockSize))
        );
    }

    #[test]
    fn links_firmware_newer_than_2_4_2() {
        assert_eq!(
            version_reply("2.4.3"),
            Ok(LinkUpReply::Linked(BlockSize(512)))
        );
    }

    #[test]
    fn links_a_longer_version_past_2_4_2() {
        assert_eq!(
            version_reply("2.4.2.1"),
            Ok(LinkUpReply::Linked(BlockSize(512)))
        );
    }

    #[test]
    fn rejects_firmware_2_4_2() {
        assert_eq!(
            version_reply("2.4.2"),
            Err(Error::FirmwareTooOld {
                version: "2.4.2".to_owned()
            })
        );
    }

    #[test]
    fn rejects_a_version_that_is_not_dotted_numbers() {
        assert_eq!(
            version_reply("2.x"),
            Err(Error::InvalidProperty(DeviceProperty::ProtocolVersion))
        );
    }

    #[test]
    fn leaves_196_bytes_of_the_block_for_the_message_envelope() {
        assert_eq!(BlockSize(512).message_slice_length(), 316);
    }
}
