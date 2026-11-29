const READ_LENGTH: usize = 20;
const LIST_COUNT: usize = 13;
const GROUP_LENGTH: usize = 3;
const COMMAND_READ_LOWEST_LIST: u8 = 1;
const COMMAND_READ_TWO_BYTE_LIST: u8 = 7;
const DATA_READ_LOWEST_LIST: u8 = 8;

/// One feature flag: the bits `mask` of feature list `list` (1 to 13), set only when every masked bit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureBit {
    list: u8,
    mask: u32,
}

impl FeatureBit {
    const fn new(list: u8, mask: u32) -> Self {
        FeatureBit { list, mask }
    }
}

pub const HEART_RATE: FeatureBit = FeatureBit::new(1, 0x8_0000);
/// The watch withholds its data until the app binds an account id.
pub const ACCOUNT_BIND: FeatureBit = FeatureBit::new(5, 0x4);
pub const SPO2: FeatureBit = FeatureBit::new(5, 0x40);
pub const STRESS: FeatureBit = FeatureBit::new(6, 0x20);
pub const REM_SLEEP: FeatureBit = FeatureBit::new(7, 0x8);
/// Swim sessions are synced on their own before the other workouts.
pub const SWIM_HISTORY: FeatureBit = FeatureBit::new(9, 0x200);

pub(super) const STEP_RUN_WALK: FeatureBit = FeatureBit::new(1, 0x100);
pub(super) const F7_HEART_RATE: FeatureBit = FeatureBit::new(2, 0x4000);
pub(super) const DATED_HISTORY: FeatureBit = FeatureBit::new(4, 0x2000);
pub(super) const SECTIONS_SLEEP: FeatureBit = FeatureBit::new(4, 0x4_0000);
pub(super) const WORKOUT_EPOCH_END: FeatureBit = FeatureBit::new(5, 0x4_0000);
pub(super) const WORKOUT_DETAILS: FeatureBit = FeatureBit::new(7, 0x80);
pub(super) const EB_STEPS_AND_EC_SLEEP: FeatureBit = FeatureBit::new(8, 0x20);
pub(super) const FIVE_MINUTE_VITAL_BLOCKS: FeatureBit = FeatureBit::new(8, 0x200);
pub(super) const PER_MINUTE_VITALS: FeatureBit = FeatureBit::new(9, 0x1000);
pub(super) const SPORT_COUNTS: FeatureBit = FeatureBit::new(9, 0x1_0000);
pub(super) const FIVE_MINUTE_STRESS_BLOCKS: FeatureBit = FeatureBit::new(9, 0x4_0000);

/// The thirteen feature lists that pick every record layout the watch speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FeatureBits {
    lists: [u32; LIST_COUNT],
}

impl FeatureBits {
    /// From the GATT reads of 000033F1 (lists 7 to 1) and 000034F1 (max write length, lists 13 to 8);
    /// a read that is not 20 bytes leaves its lists clear, as the vendor SDK does.
    pub fn from_reads(command_read: &[u8], data_read: &[u8]) -> Self {
        let mut lists = [0; LIST_COUNT];
        if let Ok([high, low, groups @ ..]) = <&[u8; READ_LENGTH]>::try_from(command_read) {
            lists[list_index(COMMAND_READ_TWO_BYTE_LIST)] =
                u32::from(u16::from_be_bytes([*high, *low]));
            store_groups(&mut lists, groups, COMMAND_READ_LOWEST_LIST);
        }
        if let Ok([_, _, groups @ ..]) = <&[u8; READ_LENGTH]>::try_from(data_read) {
            store_groups(&mut lists, groups, DATA_READ_LOWEST_LIST);
        }
        FeatureBits { lists }
    }

    pub fn has(&self, bit: FeatureBit) -> bool {
        self.lists[list_index(bit.list)] & bit.mask == bit.mask
    }

    #[cfg(test)]
    pub(super) fn with(bits: &[FeatureBit]) -> Self {
        let mut lists = [0; LIST_COUNT];
        for bit in bits {
            lists[list_index(bit.list)] |= bit.mask;
        }
        FeatureBits { lists }
    }
}

/// Six 3-byte big-endian lists, the highest numbered first and `lowest_list` last.
fn store_groups(lists: &mut [u32; LIST_COUNT], groups: &[u8], lowest_list: u8) {
    let (groups, _) = groups.as_chunks::<GROUP_LENGTH>();
    for (list, [high, middle, low]) in (lowest_list..).zip(groups.iter().rev()) {
        lists[list_index(list)] = u32::from_be_bytes([0, *high, *middle, *low]);
    }
}

fn list_index(list: u8) -> usize {
    usize::from(list - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY_READ: [u8; READ_LENGTH] = [0; READ_LENGTH];

    fn command_read_with(offset: usize, bytes: &[u8]) -> [u8; READ_LENGTH] {
        let mut read = EMPTY_READ;
        read[offset..offset + bytes.len()].copy_from_slice(bytes);
        read
    }

    #[test]
    fn reads_list_1_from_the_last_three_bytes_of_the_command_read() {
        let read = command_read_with(17, &[0x08, 0x00, 0x00]);

        assert!(FeatureBits::from_reads(&read, &EMPTY_READ).has(HEART_RATE));
    }

    #[test]
    fn reads_list_6_from_bytes_2_to_4_of_the_command_read() {
        let read = command_read_with(2, &[0x00, 0x00, 0x20]);

        assert!(FeatureBits::from_reads(&read, &EMPTY_READ).has(STRESS));
    }

    #[test]
    fn reads_list_7_from_the_first_two_bytes_of_the_command_read() {
        let read = command_read_with(0, &[0x00, 0x08]);

        assert!(FeatureBits::from_reads(&read, &EMPTY_READ).has(REM_SLEEP));
    }

    #[test]
    fn reads_list_8_from_the_last_three_bytes_of_the_data_read() {
        let mut read = command_read_with(17, &[0x00, 0x00, 0x20]);
        read[..2].copy_from_slice(&[0x00, 0xF4]);

        assert!(FeatureBits::from_reads(&EMPTY_READ, &read).has(EB_STEPS_AND_EC_SLEEP));
    }

    #[test]
    fn needs_every_masked_bit() {
        let read = command_read_with(17, &[0x08, 0x00, 0x00]);
        let both = FeatureBit::new(1, 0x8_0100);

        assert!(!FeatureBits::from_reads(&read, &EMPTY_READ).has(both));
    }

    #[test]
    fn leaves_the_lists_of_a_read_of_another_length_clear() {
        let short_read = [0xFF; READ_LENGTH - 1];

        assert_eq!(
            FeatureBits::from_reads(&short_read, &short_read),
            FeatureBits::default()
        );
    }
}
