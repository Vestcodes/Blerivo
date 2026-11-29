/// The write characteristic a command goes to; its replies come back on the paired notify characteristic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Writes to 000033F1, answered on 000033F2.
    Main,
    /// Writes to 000034F1, answered on 000034F2.
    Bulk,
}

/// A raw frame with no header or checksum: byte 0 is the command, byte 1 usually the sub-command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub channel: Channel,
    pub bytes: Vec<u8>,
}

impl Command {
    pub(super) fn main(bytes: Vec<u8>) -> Self {
        Command {
            channel: Channel::Main,
            bytes,
        }
    }
}
