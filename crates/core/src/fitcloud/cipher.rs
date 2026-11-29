use std::fmt;

use aes::Aes256;
use aes::cipher::{BlockCipherEncrypt, KeyInit};

const USER_ID_LENGTH: usize = 32;
const USER_ID_KEPT_BYTES: usize = 28;
const KEY_LENGTH: usize = 32;
const BLOCK_LENGTH: usize = 16;
const KEY_MASK: [u8; 8] = [0x4D, 0x4A, 0x42, 0x54, 0x55, 0xAA, 0xA5, 0x5A];
const IV_PREFIX: [u8; 7] = [0xD4, 0xEF, 0xF0, 0xD3, 0xF4, 0xE5, 0xF0];
const IV_SEPARATOR: u8 = 0xA1;

/// The app's account id as the watch stores it: the first 28 UTF-8 bytes, zero-padded to 32.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserId([u8; USER_ID_LENGTH]);

impl UserId {
    pub fn new(id: &str) -> Self {
        let kept = &id.as_bytes()[..id.len().min(USER_ID_KEPT_BYTES)];
        let mut padded = [0; USER_ID_LENGTH];
        padded[..kept.len()].copy_from_slice(kept);
        UserId(padded)
    }

    pub fn as_bytes(&self) -> &[u8; USER_ID_LENGTH] {
        &self.0
    }
}

/// The watch's Bluetooth address in printed order: `12:34:56:78:9A:BC` is `[0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacAddress(pub [u8; 6]);

/// Numbers frames; the phone counts its own from 1 on every connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceId(pub u16);

/// The AES-256 key derived from the user id and the watch address, so anyone who knows both can derive it.
pub struct SessionKey {
    cipher: Aes256,
    address: MacAddress,
}

impl SessionKey {
    pub fn new(user_id: &UserId, address: MacAddress) -> Self {
        SessionKey {
            cipher: Aes256::new(&derive_key(user_id, address).into()),
            address,
        }
    }

    /// XORs `bytes` from their first byte with the frame's one keystream block repeated; it encrypts and decrypts.
    pub fn apply(&self, sequence: SequenceId, bytes: &mut [u8]) {
        let keystream = encrypt_block(&self.cipher, initialization_vector(self.address, sequence));
        xor_repeating(bytes, &keystream);
    }
}

impl fmt::Debug for SessionKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionKey")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

/// `key[i] = user_id[i] ^ mask[i % 8] ^ address[i]`, where the address only covers the first six bytes.
fn derive_key(user_id: &UserId, address: MacAddress) -> [u8; KEY_LENGTH] {
    let address_bytes = address.0.iter().copied().chain(std::iter::repeat(0));
    let mut key = *user_id.as_bytes();
    key.iter_mut()
        .zip(KEY_MASK.iter().cycle())
        .zip(address_bytes)
        .for_each(|((byte, mask), address_byte)| *byte ^= mask ^ address_byte);
    key
}

/// `d4 ef f0 d3 f4 e5 f0 | address | a1 | sequence id u16 BE`.
fn initialization_vector(address: MacAddress, sequence: SequenceId) -> [u8; BLOCK_LENGTH] {
    let mut iv = [0; BLOCK_LENGTH];
    let (prefix, rest) = iv.split_at_mut(IV_PREFIX.len());
    let (address_bytes, rest) = rest.split_at_mut(address.0.len());
    let (separator, sequence_bytes) = rest.split_at_mut(1);
    prefix.copy_from_slice(&IV_PREFIX);
    address_bytes.copy_from_slice(&address.0);
    separator[0] = IV_SEPARATOR;
    sequence_bytes.copy_from_slice(&sequence.0.to_be_bytes());
    iv
}

fn encrypt_block(cipher: &Aes256, block: [u8; BLOCK_LENGTH]) -> [u8; BLOCK_LENGTH] {
    let mut block = block.into();
    cipher.encrypt_block(&mut block);
    block.into()
}

fn xor_repeating(bytes: &mut [u8], keystream: &[u8; BLOCK_LENGTH]) {
    bytes
        .iter_mut()
        .zip(keystream.iter().cycle())
        .for_each(|(byte, key_byte)| *byte ^= key_byte);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: MacAddress = MacAddress([0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]);

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn pads_the_user_id_with_zeros_to_32_bytes() {
        assert_eq!(
            UserId::new("noise-user-1234").as_bytes().to_vec(),
            hex("6e6f6973652d757365722d313233340000000000000000000000000000000000")
        );
    }

    #[test]
    fn keeps_only_the_first_28_bytes_of_a_long_user_id() {
        assert_eq!(
            UserId::new(&"a".repeat(30)).as_bytes()[24..],
            [0x61, 0x61, 0x61, 0x61, 0, 0, 0, 0]
        );
    }

    #[test]
    fn derives_the_key_from_the_user_id_mask_and_address() {
        assert_eq!(
            derive_key(&UserId::new("noise-user-1234"), ADDRESS).to_vec(),
            hex("31117d5faa3bd02928386f656799915a4d4a425455aaa55a4d4a425455aaa55a")
        );
    }

    #[test]
    fn builds_the_iv_from_the_address_and_sequence_id() {
        assert_eq!(
            initialization_vector(ADDRESS, SequenceId(0x0102)).to_vec(),
            hex("d4eff0d3f4e5f0123456789abca10102")
        );
    }

    #[test]
    fn encrypts_the_fips_197_aes_256_example_block() {
        let key: [u8; KEY_LENGTH] = std::array::from_fn(|index| index as u8);
        let plaintext = hex("00112233445566778899aabbccddeeff").try_into().unwrap();

        assert_eq!(
            encrypt_block(&Aes256::new(&key.into()), plaintext).to_vec(),
            hex("8ea2b7ca516745bfeafc49904b496089")
        );
    }

    #[test]
    fn repeats_the_keystream_block_without_advancing_it() {
        let keystream = std::array::from_fn(|index| 0x10 + index as u8);
        let mut bytes: Vec<u8> = (0..20).collect();
        xor_repeating(&mut bytes, &keystream);

        assert_eq!(bytes, [vec![0x10; 16], vec![0x00; 4]].concat());
    }

    #[test]
    fn seals_a_packet_with_the_frames_keystream() {
        let key = SessionKey::new(&UserId::new("noise-user-1234"), ADDRESS);
        let mut packet = hex("02001b0000");
        key.apply(SequenceId(1), &mut packet);

        assert_eq!(packet, hex("59cca149b6"));
    }

    #[test]
    fn hides_the_key_when_debug_printed() {
        let key = SessionKey::new(&UserId::new("noise-user-1234"), ADDRESS);

        assert_eq!(
            format!("{key:?}"),
            "SessionKey { address: MacAddress([18, 52, 86, 120, 154, 188]), .. }"
        );
    }
}
