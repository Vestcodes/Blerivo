use super::Error;

const GET_PROTOCOL: u16 = 1;
const SET_USER_ID: u16 = 2;
const BIND: u16 = 3;
const BIND_SUCCESS: u16 = 4;
const COMMAND_HEADER_LENGTH: usize = 4;
const BIND_CONFIRMED: u8 = 1;
const USER_ID_SEPARATOR: u8 = 0xBB;
const MAX_TOKEN_LENGTH: usize = 100;
const MAX_PHONE_NAME_LENGTH: usize = 255;
const MAX_SYSTEM_VERSION_LENGTH: usize = 50;
const DEVICE_TYPE_OFFSET: usize = 4;
const VERSION_OFFSET: usize = 6;
const ALBUM_VERSION_OFFSET: usize = 12;
const PLATFORM_TYPE_OFFSET: usize = 13;
const ALBUM_RADIUS_OFFSET: usize = 14;
const PROTOCOL_FLAGS_OFFSET: usize = 16;
const PROTOCOL_INFO_LENGTH: usize = 17;
const VERSION_LENGTH: usize = 3;
const PROTOCOL_CHARACTERISTIC_LENGTH: usize = VERSION_OFFSET + VERSION_LENGTH;
const CLOUD_WATCH_FACE_STYLE_BIT: u8 = 0b1000_0000;
const TWENTY_FOUR_BIT_COLOUR_BIT: u8 = 0b0100_0000;
const DEVICE_MAC_OFFSET: usize = 9;
const CLASSIC_MAC_OFFSET: usize = 15;
const SERIAL_NUMBER_LENGTH_OFFSET: usize = 21;
const SERIAL_NUMBER_OFFSET: usize = 22;
const MAC_LENGTH: usize = 6;
const SAME_USER_BIT: u8 = 0b1000_0000;
const BOUND_BIT: u8 = 0b0100_0000;
const STATUS_OFFSET: usize = 4;
const STATUS_REPLY_LENGTH: usize = 5;
const BIND_ACCEPTED: u8 = 0;

/// The only protocol version the vendor app accepts; it disconnects from any other.
pub const SUPPORTED_PROTOCOL_VERSION: Version = Version {
    major: 1,
    minor: 0,
    patch: 0,
};

/// Sent as three bytes, patch first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub major: u8,
    pub minor: u8,
    pub patch: u8,
}

impl Version {
    fn from_wire(bytes: [u8; 3]) -> Self {
        let [patch, minor, major] = bytes;
        Version {
            major,
            minor,
            patch,
        }
    }
}

/// Reply to private 1; the facts leave bytes 9 to 11 undescribed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolInfo {
    pub device_type: u16,
    pub protocol_version: Version,
    pub album_version: u8,
    pub platform_type: u8,
    pub album_radius: u16,
    pub cloud_watch_face_style: bool,
    pub twenty_four_bit_colour: bool,
}

impl ProtocolInfo {
    pub fn is_supported(&self) -> bool {
        self.protocol_version == SUPPORTED_PROTOCOL_VERSION
    }
}

/// What the phone tells the watch in private 2; Berry-Ring sends an empty phone name and version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserIdentity {
    pub token: String,
    pub phone_name: String,
    pub system_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binding {
    Unbound,
    BoundToThisUser,
    BoundToAnotherUser,
}

impl Binding {
    fn from_flags(flags: u8) -> Self {
        if flags & BOUND_BIT == 0 {
            Binding::Unbound
        } else if flags & SAME_USER_BIT == 0 {
            Binding::BoundToAnotherUser
        } else {
            Binding::BoundToThisUser
        }
    }
}

/// Reply to private 2; MACs and the serial number are in display order, reversed from the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub device_type: u16,
    pub firmware_version: Version,
    pub device_mac: [u8; MAC_LENGTH],
    pub classic_mac: [u8; MAC_LENGTH],
    pub serial_number: Vec<u8>,
    pub binding: Binding,
}

/// 0 lets the phone confirm with private 4; the meanings of other codes are only inferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindStatus {
    Accepted,
    Refused { code: u8 },
}

/// The first command on a new link, then the heartbeat every 5 s while idle.
pub fn get_protocol_command() -> Vec<u8> {
    private_command(GET_PROTOCOL, &[])
}

/// Asks to bind; the wearer may have to confirm on the watch.
pub fn bind_command() -> Vec<u8> {
    private_command(BIND, &[])
}

pub fn bind_success_command() -> Vec<u8> {
    private_command(BIND_SUCCESS, &[BIND_CONFIRMED])
}

/// The vendor strips whitespace from the phone name before sending it.
pub fn set_user_id_command(identity: &UserIdentity) -> Result<Vec<u8>, Error> {
    let phone_name: String = identity.phone_name.split_whitespace().collect();
    let mut data = Vec::new();
    push_text(&mut data, "token", &identity.token, MAX_TOKEN_LENGTH)?;
    data.push(USER_ID_SEPARATOR);
    push_text(&mut data, "phone_name", &phone_name, MAX_PHONE_NAME_LENGTH)?;
    push_text(
        &mut data,
        "system_version",
        &identity.system_version,
        MAX_SYSTEM_VERSION_LENGTH,
    )?;
    Ok(private_command(SET_USER_ID, &data))
}

fn push_text(
    data: &mut Vec<u8>,
    field: &'static str,
    text: &str,
    maximum: usize,
) -> Result<(), Error> {
    if !text.is_ascii() {
        return Err(Error::TextNotAscii { field });
    }
    let length = u8::try_from(text.len())
        .ok()
        .filter(|_| text.len() <= maximum)
        .ok_or(Error::TextTooLong {
            field,
            length: text.len(),
            maximum,
        })?;
    data.push(length);
    data.extend_from_slice(text.as_bytes());
    Ok(())
}

/// `[command id u16 LE][data length u16 LE][data]`.
fn private_command(id: u16, data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(data.len()).expect("private commands carry a few hundred bytes");
    let mut command = id.to_le_bytes().to_vec();
    command.extend_from_slice(&length.to_le_bytes());
    command.extend_from_slice(data);
    command
}

pub fn decode_protocol_info(command: &[u8]) -> Result<ProtocolInfo, Error> {
    let reply = private_reply(command, GET_PROTOCOL)?;
    require_length(reply, "protocol info", PROTOCOL_INFO_LENGTH)?;
    let flags = reply[PROTOCOL_FLAGS_OFFSET];
    Ok(ProtocolInfo {
        device_type: u16_at(reply, DEVICE_TYPE_OFFSET),
        protocol_version: version_at(reply),
        album_version: reply[ALBUM_VERSION_OFFSET],
        platform_type: reply[PLATFORM_TYPE_OFFSET],
        album_radius: u16_at(reply, ALBUM_RADIUS_OFFSET),
        cloud_watch_face_style: flags & CLOUD_WATCH_FACE_STYLE_BIT != 0,
        twenty_four_bit_colour: flags & TWENTY_FOUR_BIT_COLOUR_BIT != 0,
    })
}

/// Berry-Ring's protocol characteristic 0050 carries the version at bytes 6 to 8; the vendor reads nothing else.
pub fn decode_protocol_characteristic(value: &[u8]) -> Result<Version, Error> {
    require_length(
        value,
        "protocol characteristic",
        PROTOCOL_CHARACTERISTIC_LENGTH,
    )?;
    Ok(version_at(value))
}

/// The bind flags follow the serial number, whose length comes first.
pub fn decode_device_identity(command: &[u8]) -> Result<DeviceIdentity, Error> {
    let reply = private_reply(command, SET_USER_ID)?;
    require_length(reply, "device identity", SERIAL_NUMBER_OFFSET)?;
    let flags_offset = SERIAL_NUMBER_OFFSET + usize::from(reply[SERIAL_NUMBER_LENGTH_OFFSET]);
    require_length(reply, "device identity", flags_offset + 1)?;
    Ok(DeviceIdentity {
        device_type: u16_at(reply, DEVICE_TYPE_OFFSET),
        firmware_version: version_at(reply),
        device_mac: mac_at(reply, DEVICE_MAC_OFFSET),
        classic_mac: mac_at(reply, CLASSIC_MAC_OFFSET),
        serial_number: reply[SERIAL_NUMBER_OFFSET..flags_offset]
            .iter()
            .rev()
            .copied()
            .collect(),
        binding: Binding::from_flags(reply[flags_offset]),
    })
}

pub fn decode_bind_status(command: &[u8]) -> Result<BindStatus, Error> {
    let status = status_reply(command, BIND)?;
    Ok(if status == BIND_ACCEPTED {
        BindStatus::Accepted
    } else {
        BindStatus::Refused { code: status }
    })
}

/// The vendor app treats any status as bound; the codes are not documented.
pub fn decode_bind_success_status(command: &[u8]) -> Result<u8, Error> {
    status_reply(command, BIND_SUCCESS)
}

fn status_reply(command: &[u8], expected: u16) -> Result<u8, Error> {
    let reply = private_reply(command, expected)?;
    require_length(reply, "status reply", STATUS_REPLY_LENGTH)?;
    Ok(reply[STATUS_OFFSET])
}

/// The command up to its declared length; offsets count from the command id.
fn private_reply(command: &[u8], expected: u16) -> Result<&[u8], Error> {
    require_length(command, "private command", COMMAND_HEADER_LENGTH)?;
    let id = u16_at(command, 0);
    if id != expected {
        return Err(Error::UnexpectedPrivateCommand {
            expected,
            actual: id,
        });
    }
    let length = COMMAND_HEADER_LENGTH + usize::from(u16_at(command, 2));
    require_length(command, "private command", length)?;
    Ok(&command[..length])
}

fn require_length(bytes: &[u8], what: &'static str, minimum: usize) -> Result<(), Error> {
    if bytes.len() < minimum {
        return Err(Error::TooShort {
            what,
            length: bytes.len(),
            minimum,
        });
    }
    Ok(())
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn version_at(bytes: &[u8]) -> Version {
    Version::from_wire([
        bytes[VERSION_OFFSET],
        bytes[VERSION_OFFSET + 1],
        bytes[VERSION_OFFSET + 2],
    ])
}

fn mac_at(bytes: &[u8], offset: usize) -> [u8; MAC_LENGTH] {
    let mut mac = [0; MAC_LENGTH];
    mac.copy_from_slice(&bytes[offset..offset + MAC_LENGTH]);
    mac.reverse();
    mac
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROTOCOL_INFO: [u8; 17] = [
        0x01, 0x00, 0x0D, 0x00, 0x34, 0x12, 0x01, 0x02, 0x03, 0x00, 0x00, 0x00, 0x02, 0x05, 0xE9,
        0x00, 0x80,
    ];

    const DEVICE_IDENTITY: [u8; 25] = [
        0x02, 0x00, 0x15, 0x00, 0x34, 0x12, 0x00, 0x00, 0x01, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06,
        0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x02, 0xAB, 0xCD, 0xC0,
    ];

    #[test]
    fn encodes_the_documented_protocol_and_bind_commands() {
        assert_eq!(
            (
                get_protocol_command(),
                bind_command(),
                bind_success_command()
            ),
            (
                vec![0x01, 0x00, 0x00, 0x00],
                vec![0x03, 0x00, 0x00, 0x00],
                vec![0x04, 0x00, 0x01, 0x00, 0x01]
            )
        );
    }

    #[test]
    fn reads_the_ring_protocol_version_patch_first_from_byte_6() {
        assert_eq!(
            decode_protocol_characteristic(&[0, 0, 0, 0, 0, 0, 0x03, 0x02, 0x01]),
            Ok(Version {
                major: 1,
                minor: 2,
                patch: 3
            })
        );
    }

    #[test]
    fn rejects_a_ring_protocol_value_that_ends_before_the_version() {
        assert_eq!(
            decode_protocol_characteristic(&[0; 8]),
            Err(Error::TooShort {
                what: "protocol characteristic",
                length: 8,
                minimum: 9
            })
        );
    }

    #[test]
    fn sends_the_token_separator_phone_name_and_version() {
        let identity = UserIdentity {
            token: "abc".into(),
            phone_name: "Pixel 9".into(),
            system_version: "15".into(),
        };

        assert_eq!(
            set_user_id_command(&identity),
            Ok(vec![
                0x02, 0x00, 0x0F, 0x00, 0x03, 0x61, 0x62, 0x63, 0xBB, 0x06, 0x50, 0x69, 0x78, 0x65,
                0x6C, 0x39, 0x02, 0x31, 0x35
            ])
        );
    }

    #[test]
    fn rejects_a_token_longer_than_100_characters() {
        let identity = UserIdentity {
            token: "t".repeat(101),
            phone_name: String::new(),
            system_version: String::new(),
        };

        assert_eq!(
            set_user_id_command(&identity),
            Err(Error::TextTooLong {
                field: "token",
                length: 101,
                maximum: 100
            })
        );
    }

    #[test]
    fn rejects_a_phone_name_longer_than_its_length_byte() {
        let identity = UserIdentity {
            token: String::new(),
            phone_name: "p".repeat(256),
            system_version: String::new(),
        };

        assert_eq!(
            set_user_id_command(&identity),
            Err(Error::TextTooLong {
                field: "phone_name",
                length: 256,
                maximum: 255
            })
        );
    }

    #[test]
    fn rejects_text_that_is_not_ascii() {
        let identity = UserIdentity {
            token: "abc".into(),
            phone_name: String::new(),
            system_version: "fünf".into(),
        };

        assert_eq!(
            set_user_id_command(&identity),
            Err(Error::TextNotAscii {
                field: "system_version"
            })
        );
    }

    #[test]
    fn decodes_the_protocol_info() {
        assert_eq!(
            decode_protocol_info(&PROTOCOL_INFO),
            Ok(ProtocolInfo {
                device_type: 0x1234,
                protocol_version: Version {
                    major: 3,
                    minor: 2,
                    patch: 1
                },
                album_version: 2,
                platform_type: 5,
                album_radius: 233,
                cloud_watch_face_style: true,
                twenty_four_bit_colour: false,
            })
        );
    }

    #[test]
    fn supports_only_protocol_1_0_0() {
        let mut info = decode_protocol_info(&PROTOCOL_INFO).unwrap();
        info.protocol_version = SUPPORTED_PROTOCOL_VERSION;
        let supported = info.is_supported();
        info.protocol_version.patch = 1;

        assert_eq!((supported, info.is_supported()), (true, false));
    }

    #[test]
    fn rejects_protocol_info_without_its_flags() {
        let mut short = PROTOCOL_INFO[..16].to_vec();
        short[2] = 0x0C;

        assert_eq!(
            decode_protocol_info(&short),
            Err(Error::TooShort {
                what: "protocol info",
                length: 16,
                minimum: 17
            })
        );
    }

    #[test]
    fn rejects_a_reply_to_another_private_command() {
        assert_eq!(
            decode_protocol_info(&DEVICE_IDENTITY),
            Err(Error::UnexpectedPrivateCommand {
                expected: 1,
                actual: 2
            })
        );
    }

    #[test]
    fn rejects_a_reply_shorter_than_its_declared_length() {
        assert_eq!(
            decode_protocol_info(&PROTOCOL_INFO[..10]),
            Err(Error::TooShort {
                what: "private command",
                length: 10,
                minimum: 17
            })
        );
    }

    #[test]
    fn decodes_the_device_identity_in_display_order() {
        assert_eq!(
            decode_device_identity(&DEVICE_IDENTITY),
            Ok(DeviceIdentity {
                device_type: 0x1234,
                firmware_version: Version {
                    major: 1,
                    minor: 0,
                    patch: 0
                },
                device_mac: [0x06, 0x05, 0x04, 0x03, 0x02, 0x01],
                classic_mac: [0x16, 0x15, 0x14, 0x13, 0x12, 0x11],
                serial_number: vec![0xCD, 0xAB],
                binding: Binding::BoundToThisUser,
            })
        );
    }

    #[test]
    fn rejects_a_device_identity_without_its_bind_flags() {
        let mut short = DEVICE_IDENTITY[..24].to_vec();
        short[2] = 0x14;

        assert_eq!(
            decode_device_identity(&short),
            Err(Error::TooShort {
                what: "device identity",
                length: 24,
                minimum: 25
            })
        );
    }

    #[test]
    fn reads_the_bind_flags_bound_bit_first() {
        let bindings: Vec<_> = [0x00, 0x80, 0x40, 0xC0]
            .into_iter()
            .map(Binding::from_flags)
            .collect();

        assert_eq!(
            bindings,
            vec![
                Binding::Unbound,
                Binding::Unbound,
                Binding::BoundToAnotherUser,
                Binding::BoundToThisUser
            ]
        );
    }

    #[test]
    fn accepts_bind_status_0_and_keeps_other_codes() {
        let statuses = (
            decode_bind_status(&[0x03, 0x00, 0x01, 0x00, 0x00]),
            decode_bind_status(&[0x03, 0x00, 0x01, 0x00, 0x03]),
        );

        assert_eq!(
            statuses,
            (
                Ok(BindStatus::Accepted),
                Ok(BindStatus::Refused { code: 3 })
            )
        );
    }

    #[test]
    fn reads_the_bind_success_status() {
        assert_eq!(
            decode_bind_success_status(&[0x04, 0x00, 0x01, 0x00, 0x02]),
            Ok(2)
        );
    }

    #[test]
    fn rejects_a_status_reply_without_its_status() {
        assert_eq!(
            decode_bind_status(&[0x03, 0x00, 0x00, 0x00]),
            Err(Error::TooShort {
                what: "status reply",
                length: 4,
                minimum: 5
            })
        );
    }
}
