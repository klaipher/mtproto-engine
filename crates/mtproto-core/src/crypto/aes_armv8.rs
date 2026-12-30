//! AES-256 for MTProto's AES-256-IGE with the ARMv8 Cryptography Extension (little-endian aarch64).
//!
//! Every MTProto 2.0 message is encrypted with its own key, derived from its msg_key, so every message
//! needs a fresh AES-256 key schedule, and an incoming one the decryption schedule as well. The `aes`
//! crate (0.8.4 with `--cfg aes_armv8`) builds it one 32-bit word at a time through memory: 52
//! dependent load-XOR-store steps, each S-box word moved into a vector register and back; it then
//! copies the schedule, applies AESIMC to the copy and wipes the original. That was 10.4% of the
//! reactor thread with many small calls (2026-12-03 integrated profile, RUST-HP-09). Here:
//!
//! - The round keys come two at a time, in vector registers (FIPS-197 §5.2, Nk = 8). AESE with an
//!   all-zero round key is SubBytes then ShiftRows; on a vector whose four words are equal ShiftRows
//!   moves nothing, so it gives SubWord of that word in all four. One TBL puts RotWord of the previous
//!   key's last word into all four words (one DUP the word itself, for the SubWord-only half), and two
//!   EXT/EOR pairs make the running XOR of the words two keys back. No memory traffic.
//! - The decryption keys are AESIMC of the encryption keys in reverse order (the equivalent inverse
//!   cipher, FIPS-197 §5.3.5); each AESIMC can run as soon as its encryption key exists. Nothing is
//!   copied.
//! - IGE is serial: each block waits for the one before. AESE/AESD XOR their two operands before
//!   anything else, so the chaining block the previous step just produced is the first instruction's
//!   state, with no EOR, and its round-key operand is the input block XORed with the real first round
//!   key, which is ready early; the last round key is XORed into the other chaining block, also off the
//!   serial path. The state is always the destination operand (see `aese_mc`).
//!
//! Round keys and chaining blocks are wiped when the decryptor is dropped and at the end of an
//! encryption, as the `aes` crate's `zeroize` feature wipes its schedules. Without the instructions,
//! and on other architectures, `aes_ige` uses the `aes` crate.
//!
//! Measured on an Apple M4 with the App Store code generation (fat LTO, apple-a12), per call, against
//! the `aes` crate: a new decryption schedule and one block 528 -> 71 cycles, a new encryption schedule
//! and one block 324 -> 42; `decrypt_message` of a 16-byte body 1107 -> 746 cycles, of 512 KB -3%
//! (the msg_key SHA-256 then sets the pace); AES-256-IGE alone 2.12 -> 1.88 cycles/byte decrypting,
//! 2.13 -> 1.97 encrypting. Tests: FIPS-197 and SP 800-38A known answers, every round key against a
//! FIPS-197 reference for 28,000 keys, and the IGE tests in `aes_ige`.

use core::arch::aarch64::{
    uint8x16_t, vaesimcq_u8, vdupq_laneq_u32, vdupq_n_u8, vdupq_n_u32, veorq_u8, vextq_u8, vqtbl1q_u8,
    vreinterpretq_p128_u8, vreinterpretq_u8_p128, vreinterpretq_u8_u32, vreinterpretq_u32_u8,
};
use core::arch::asm;
use zeroize::Zeroize;

/// AES-256 has 14 rounds, so 15 round keys.
const ROUND_KEYS: usize = 15;

type RoundKeys = [uint8x16_t; ROUND_KEYS];

/// TBL indices that put RotWord of a vector's last word (bytes 12..16) into all four words.
const ROT_LAST_WORD: [u8; 16] = [13, 14, 15, 12, 13, 14, 15, 12, 13, 14, 15, 12, 13, 14, 15, 12];

/// Rcon of AES-256's seven key pairs (x^(i-1) in GF(2^8)), as a word whose first byte it is.
const RCON: [u32; 7] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40];

/// Whether this CPU has the AES instructions: a compile-time `true` where the target guarantees them
/// (every Apple target; the iOS build also pins `-Ctarget-cpu=apple-a12`), otherwise asked from the
/// OS once and cached by std (an Android phone may lack them).
#[inline(always)]
pub(super) fn available() -> bool {
    cfg!(target_feature = "aes") || std::arch::is_aarch64_feature_detected!("aes")
}

// Loads and stores through `u128`: no pointer intrinsic, and the same single LDR and STR of a vector
// register once inlined (little-endian only, as this module is).

#[inline]
#[target_feature(enable = "aes")]
fn load(bytes: &[u8; 16]) -> uint8x16_t {
    vreinterpretq_u8_p128(u128::from_le_bytes(*bytes))
}

#[inline]
#[target_feature(enable = "aes")]
fn store(bytes: &mut [u8; 16], value: uint8x16_t) {
    *bytes = vreinterpretq_p128_u8(value).to_le_bytes();
}

/// The two chaining blocks of a 32-byte IGE IV: (c_prev, p_prev).
#[inline]
#[target_feature(enable = "aes")]
fn load_pair(bytes: &[u8; 32]) -> (uint8x16_t, uint8x16_t) {
    let (blocks, _) = bytes.as_chunks::<16>();
    (load(&blocks[0]), load(&blocks[1]))
}

/// The running XOR of a round key's words: [w0, w0^w1, w0^w1^w2, w0^w1^w2^w3].
#[inline]
#[target_feature(enable = "aes")]
fn running_xor(words: uint8x16_t) -> uint8x16_t {
    let zero = vdupq_n_u8(0);
    let words = veorq_u8(words, vextq_u8::<12>(zero, words));
    veorq_u8(words, vextq_u8::<8>(zero, words))
}

/// FIPS-197 §5.2 key expansion of a 256-bit key, two round keys per step.
#[inline]
#[target_feature(enable = "aes")]
fn encryption_keys(key: &[u8; 32]) -> RoundKeys {
    let (first, second) = load_pair(key);
    let rot_last = load(&ROT_LAST_WORD);
    let zero = vdupq_n_u8(0);
    let mut keys = [first; ROUND_KEYS];
    keys[1] = second;
    for (step, rcon) in RCON.into_iter().enumerate() {
        let i = 2 * step + 2;
        // w[8k..8k+4]: the running XOR of the words eight back, each XORed with
        // SubWord(RotWord(w[8k-1])) ^ Rcon. Only the AESE result is on the serial path.
        let known = veorq_u8(running_xor(keys[i - 2]), vreinterpretq_u8_u32(vdupq_n_u32(rcon)));
        keys[i] = veorq_u8(known, aese(vqtbl1q_u8(keys[i - 1], rot_last), zero));
        if i + 1 < ROUND_KEYS {
            // w[8k+4..8k+8]: the same with SubWord(w[8k+3]) and no rotation or Rcon.
            let last = vreinterpretq_u8_u32(vdupq_laneq_u32::<3>(vreinterpretq_u32_u8(keys[i])));
            keys[i + 1] = veorq_u8(running_xor(keys[i - 1]), aese(last, zero));
        }
    }
    keys
}

/// The equivalent inverse cipher's keys (FIPS-197 §5.3.5) in the order AESD takes them: the last
/// encryption key, AESIMC of encryption keys 13 down to 1, then the first.
#[inline]
#[target_feature(enable = "aes")]
fn decryption_keys(key: &[u8; 32]) -> RoundKeys {
    let encryption = encryption_keys(key);
    let mut decryption = encryption;
    decryption[0] = encryption[ROUND_KEYS - 1];
    for (inverse, key) in decryption[1..ROUND_KEYS - 1].iter_mut().zip(encryption[1..ROUND_KEYS - 1].iter().rev()) {
        *inverse = vaesimcq_u8(*key);
    }
    decryption[ROUND_KEYS - 1] = encryption[0];
    decryption
}

// The rounds are `asm!`, one block per AESE+AESMC or AESD+AESIMC pair, for two reasons. The state
// must be the AES instruction's destination operand (Vd): on Apple cores a value that arrives through
// the other operand (Vn) waits longer, and LLVM treats the two operands as interchangeable, so with the
// intrinsics it put IGE's chaining block into Vn (M4, 512 KB: decryption 2.04 cycles/byte with Vn,
// 1.88 with Vd). And one block keeps each pair adjacent, so the core fuses it (as the `aes` crate's
// armv8 backend does).

/// AESE then AESMC: one full encryption round on `state`.
#[inline]
#[target_feature(enable = "aes")]
fn aese_mc(mut state: uint8x16_t, key: uint8x16_t) -> uint8x16_t {
    // SAFETY: register-only AES instructions, which this function's target feature provides.
    unsafe {
        asm!(
            "aese {s:v}.16b, {k:v}.16b",
            "aesmc {s:v}.16b, {s:v}.16b",
            s = inout(vreg) state,
            k = in(vreg) key,
            options(pure, nomem, nostack, preserves_flags),
        );
    }
    state
}

/// AESE alone: the last encryption round before the last AddRoundKey, and SubWord in the key expansion.
#[inline]
#[target_feature(enable = "aes")]
fn aese(mut state: uint8x16_t, key: uint8x16_t) -> uint8x16_t {
    // SAFETY: as in `aese_mc`.
    unsafe {
        asm!(
            "aese {s:v}.16b, {k:v}.16b",
            s = inout(vreg) state,
            k = in(vreg) key,
            options(pure, nomem, nostack, preserves_flags),
        );
    }
    state
}

/// AESD then AESIMC: one full round of the equivalent inverse cipher on `state`.
#[inline]
#[target_feature(enable = "aes")]
fn aesd_imc(mut state: uint8x16_t, key: uint8x16_t) -> uint8x16_t {
    // SAFETY: as in `aese_mc`.
    unsafe {
        asm!(
            "aesd {s:v}.16b, {k:v}.16b",
            "aesimc {s:v}.16b, {s:v}.16b",
            s = inout(vreg) state,
            k = in(vreg) key,
            options(pure, nomem, nostack, preserves_flags),
        );
    }
    state
}

/// AESD alone: the last decryption round, before the last AddRoundKey.
#[inline]
#[target_feature(enable = "aes")]
fn aesd(mut state: uint8x16_t, key: uint8x16_t) -> uint8x16_t {
    // SAFETY: as in `aese_mc`.
    unsafe {
        asm!(
            "aesd {s:v}.16b, {k:v}.16b",
            s = inout(vreg) state,
            k = in(vreg) key,
            options(pure, nomem, nostack, preserves_flags),
        );
    }
    state
}

/// One IGE encryption step: the ciphertext of plaintext block `p` after the blocks `c_prev`, `p_prev`.
#[inline]
#[target_feature(enable = "aes")]
fn encrypt_block(keys: &RoundKeys, p: uint8x16_t, c_prev: uint8x16_t, p_prev: uint8x16_t) -> uint8x16_t {
    // AESE XORs its operands first, so AESE(c_prev, p ^ k0) is round 1 of E(p ^ c_prev): c_prev, which
    // the previous step has just produced, goes straight into the state register with no EOR, and
    // p ^ k0 is ready long before.
    let mut x = aese_mc(c_prev, veorq_u8(p, keys[0]));
    for key in &keys[1..ROUND_KEYS - 2] {
        x = aese_mc(x, *key);
    }
    x = aese(x, keys[ROUND_KEYS - 2]);
    veorq_u8(x, veorq_u8(keys[ROUND_KEYS - 1], p_prev))
}

/// One IGE decryption step: the plaintext of ciphertext block `c` after the blocks `c_prev`, `p_prev`.
#[inline]
#[target_feature(enable = "aes")]
fn decrypt_block(keys: &RoundKeys, c: uint8x16_t, c_prev: uint8x16_t, p_prev: uint8x16_t) -> uint8x16_t {
    // As in `encrypt_block`: p_prev, the previous step's output, is the state; c ^ k0 the key.
    let mut x = aesd_imc(p_prev, veorq_u8(c, keys[0]));
    for key in &keys[1..ROUND_KEYS - 2] {
        x = aesd_imc(x, *key);
    }
    x = aesd(x, keys[ROUND_KEYS - 2]);
    veorq_u8(x, veorq_u8(keys[ROUND_KEYS - 1], c_prev))
}

/// AES-256-IGE decryption state: the decryption round keys and the two chaining blocks. One exists
/// only on a CPU with the AES instructions.
///
/// `repr(C)` with the round keys between the chaining blocks. Side by side, LLVM saved both with one
/// 32-byte STP at the end of a piece and reloaded them with one LDP at the start of the next, and that
/// reload held up the serial chain at every piece of `message::decrypt_and_hash`, as if the store were
/// not forwarded (M4, 512 KB in 256-byte pieces: 2.13 cycles/byte side by side, 2.05 apart). Apart,
/// each is saved and reloaded on its own.
#[repr(C)]
pub(super) struct IgeDecryptor {
    c_prev: uint8x16_t,
    keys: RoundKeys,
    p_prev: uint8x16_t,
}

impl IgeDecryptor {
    /// `None` on a CPU without the AES instructions.
    #[inline]
    pub(super) fn new(key: &[u8; 32], iv: &[u8; 32]) -> Option<Self> {
        if !available() {
            return None;
        }
        // SAFETY: the CPU has the AES instructions (just checked).
        Some(unsafe { Self::create(key, iv) })
    }

    #[inline]
    #[target_feature(enable = "aes")]
    fn create(key: &[u8; 32], iv: &[u8; 32]) -> Self {
        let (c_prev, p_prev) = load_pair(iv);
        Self { keys: decryption_keys(key), c_prev, p_prev }
    }

    /// Decrypts `input` into `output` (the same length, a multiple of 16), continuing the chain.
    #[inline]
    pub(super) fn decrypt(&mut self, input: &[u8], output: &mut [u8]) {
        debug_assert!(input.len() == output.len() && input.len().is_multiple_of(16));
        // SAFETY: an `IgeDecryptor` exists only on a CPU with the AES instructions (`new`).
        unsafe { self.decrypt_blocks(input.as_chunks::<16>().0, output.as_chunks_mut::<16>().0) }
    }

    /// Decrypts `data` (a multiple of 16 bytes) in place, continuing the chain.
    #[inline]
    pub(super) fn decrypt_in_place(&mut self, data: &mut [u8]) {
        debug_assert!(data.len().is_multiple_of(16));
        // SAFETY: an `IgeDecryptor` exists only on a CPU with the AES instructions (`new`).
        unsafe { self.decrypt_blocks_in_place(data.as_chunks_mut::<16>().0) }
    }

    /// The round keys, read from `self` on every call. Volatile loads keep the decryptor's own field,
    /// which `drop` wipes, the keys' only copy in memory: otherwise the compiler keeps a spilled copy
    /// of its own across the caller's hash calls between pieces (`message::decrypt_and_hash`), and
    /// nothing wipes that one.
    #[inline]
    #[target_feature(enable = "aes")]
    fn keys(&self) -> RoundKeys {
        let mut keys = [vdupq_n_u8(0); ROUND_KEYS];
        for (key, stored) in keys.iter_mut().zip(&self.keys) {
            // SAFETY: `stored` is a valid, aligned, initialized round key.
            *key = unsafe { core::ptr::read_volatile(stored) };
        }
        keys
    }

    #[inline]
    #[target_feature(enable = "aes")]
    fn decrypt_blocks(&mut self, input: &[[u8; 16]], output: &mut [[u8; 16]]) {
        let keys = self.keys();
        let (mut c_prev, mut p_prev) = (self.c_prev, self.p_prev);
        for (block, out) in input.iter().zip(output) {
            let c = load(block);
            let p = decrypt_block(&keys, c, c_prev, p_prev);
            store(out, p);
            (c_prev, p_prev) = (c, p);
        }
        (self.c_prev, self.p_prev) = (c_prev, p_prev);
    }

    #[inline]
    #[target_feature(enable = "aes")]
    fn decrypt_blocks_in_place(&mut self, blocks: &mut [[u8; 16]]) {
        let keys = self.keys();
        let (mut c_prev, mut p_prev) = (self.c_prev, self.p_prev);
        for block in blocks {
            let c = load(block);
            let p = decrypt_block(&keys, c, c_prev, p_prev);
            store(block, p);
            (c_prev, p_prev) = (c, p);
        }
        (self.c_prev, self.p_prev) = (c_prev, p_prev);
    }
}

impl Drop for IgeDecryptor {
    fn drop(&mut self) {
        self.keys.zeroize();
        self.c_prev.zeroize();
        self.p_prev.zeroize();
    }
}

/// AES-256-IGE encryption of `data` (a multiple of 16 bytes) in place. `false`, with `data`
/// untouched, on a CPU without the AES instructions.
#[inline]
pub(super) fn ige_encrypt(key: &[u8; 32], iv: &[u8; 32], data: &mut [u8]) -> bool {
    debug_assert!(data.len().is_multiple_of(16));
    if !available() {
        return false;
    }
    // SAFETY: the CPU has the AES instructions (just checked).
    unsafe { encrypt_blocks_in_place(key, iv, data.as_chunks_mut::<16>().0) };
    true
}

#[inline]
#[target_feature(enable = "aes")]
fn encrypt_blocks_in_place(key: &[u8; 32], iv: &[u8; 32], blocks: &mut [[u8; 16]]) {
    let mut keys = encryption_keys(key);
    let (mut c_prev, mut p_prev) = load_pair(iv);
    for block in blocks {
        let p = load(block);
        let c = encrypt_block(&keys, p, c_prev, p_prev);
        store(block, c);
        (c_prev, p_prev) = (c, p);
    }
    keys.zeroize();
    p_prev.zeroize();
}

/// Round keys as bytes, in FIPS-197 order.
#[cfg(test)]
type RoundKeyBytes = [[u8; 16]; ROUND_KEYS];

#[cfg(test)]
#[target_feature(enable = "aes")]
fn to_bytes(keys: &RoundKeys) -> RoundKeyBytes {
    let mut out = [[0u8; 16]; ROUND_KEYS];
    for (bytes, key) in out.iter_mut().zip(keys) {
        store(bytes, *key);
    }
    out
}

#[cfg(test)]
#[target_feature(enable = "aes")]
fn round_key_bytes(key: &[u8; 32]) -> (RoundKeyBytes, RoundKeyBytes) {
    (to_bytes(&encryption_keys(key)), to_bytes(&decryption_keys(key)))
}

/// The encryption and decryption round keys of `key` (the decryption keys in the order AESD takes
/// them), or `None` without the AES instructions.
#[cfg(test)]
pub(super) fn round_keys(key: &[u8; 32]) -> Option<(RoundKeyBytes, RoundKeyBytes)> {
    if !available() {
        return None;
    }
    // SAFETY: the CPU has the AES instructions (just checked).
    Some(unsafe { round_key_bytes(key) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{SecureRandom, XorShiftRandom};
    use aes::Aes256;
    use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};

    fn hex16(text: &str) -> [u8; 16] {
        hex::decode(text).unwrap().try_into().unwrap()
    }

    fn hex32(text: &str) -> [u8; 32] {
        hex::decode(text).unwrap().try_into().unwrap()
    }

    /// FIPS-197 Appendix A.3: the AES-256 cipher key and its expansion, as 15 round keys.
    const FIPS197_A3_KEY: &str = "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4";
    const FIPS197_A3_ROUND_KEYS: [&str; ROUND_KEYS] = [
        "603deb1015ca71be2b73aef0857d7781",
        "1f352c073b6108d72d9810a30914dff4",
        "9ba354118e6925afa51a8b5f2067fcde",
        "a8b09c1a93d194cdbe49846eb75d5b9a",
        "d59aecb85bf3c917fee94248de8ebe96",
        "b5a9328a2678a647983122292f6c79b3",
        "812c81addadf48ba24360af2fab8b464",
        "98c5bfc9bebd198e268c3ba709e04214",
        "68007bacb2df331696e939e46c518d80",
        "c814e20476a9fb8a5025c02d59c58239",
        "de1369676ccc5a71fa2563959674ee15",
        "5886ca5d2e2f31d77e0af1fa27cf73c3",
        "749c47ab18501ddae2757e4f7401905a",
        "cafaaae3e4d59b349adf6acebd10190d",
        "fe4890d1e6188d0b046df344706c631e",
    ];

    // --- A reference AES-256 key schedule written straight from FIPS-197, sharing nothing with the
    // code under test: the S-box is computed from its definition (inverse in GF(2^8), then the affine
    // map), not taken from a table.

    fn gf_mul(mut a: u8, mut b: u8) -> u8 {
        let mut product = 0;
        while b != 0 {
            if b & 1 != 0 {
                product ^= a;
            }
            let carry = a & 0x80;
            a <<= 1;
            if carry != 0 {
                a ^= 0x1b;
            }
            b >>= 1;
        }
        product
    }

    fn sbox(x: u8) -> u8 {
        // x^254 is the multiplicative inverse (0 for 0).
        let mut inverse = 1u8;
        for _ in 0..254 {
            inverse = gf_mul(inverse, x);
        }
        if x == 0 {
            inverse = 0;
        }
        inverse
            ^ inverse.rotate_left(1)
            ^ inverse.rotate_left(2)
            ^ inverse.rotate_left(3)
            ^ inverse.rotate_left(4)
            ^ 0x63
    }

    fn sbox_table() -> [u8; 256] {
        core::array::from_fn(|x| sbox(x as u8))
    }

    /// FIPS-197 §5.2 KeyExpansion for Nk = 8, Nr = 14.
    fn reference_encryption_keys(table: &[u8; 256], key: &[u8; 32]) -> [[u8; 16]; ROUND_KEYS] {
        let mut words = [[0u8; 4]; 4 * ROUND_KEYS];
        for (i, word) in words.iter_mut().take(8).enumerate() {
            word.copy_from_slice(&key[4 * i..4 * i + 4]);
        }
        let mut rcon = 1u8;
        for i in 8..4 * ROUND_KEYS {
            let mut temp = words[i - 1];
            if i % 8 == 0 {
                temp = [
                    table[temp[1] as usize],
                    table[temp[2] as usize],
                    table[temp[3] as usize],
                    table[temp[0] as usize],
                ];
                temp[0] ^= rcon;
                rcon = gf_mul(rcon, 2);
            } else if i % 8 == 4 {
                temp = temp.map(|byte| table[byte as usize]);
            }
            words[i] = core::array::from_fn(|b| words[i - 8][b] ^ temp[b]);
        }
        core::array::from_fn(|round| core::array::from_fn(|byte| words[4 * round + byte / 4][byte % 4]))
    }

    /// FIPS-197 §5.3.3 InvMixColumns of one round key (column c is bytes 4c..4c+4).
    fn inv_mix_columns(block: [u8; 16]) -> [u8; 16] {
        let mut out = [0u8; 16];
        for column in 0..4 {
            let s: [u8; 4] = block[4 * column..4 * column + 4].try_into().unwrap();
            let row =
                |a: u8, b: u8, c: u8, d: u8| gf_mul(a, s[0]) ^ gf_mul(b, s[1]) ^ gf_mul(c, s[2]) ^ gf_mul(d, s[3]);
            out[4 * column] = row(0x0e, 0x0b, 0x0d, 0x09);
            out[4 * column + 1] = row(0x09, 0x0e, 0x0b, 0x0d);
            out[4 * column + 2] = row(0x0d, 0x09, 0x0e, 0x0b);
            out[4 * column + 3] = row(0x0b, 0x0d, 0x09, 0x0e);
        }
        out
    }

    /// FIPS-197 §5.3.5, the equivalent inverse cipher's keys in the order AESD uses them: the last
    /// encryption key, InvMixColumns of keys 13 down to 1, then the first key.
    fn reference_decryption_keys(encryption: &[[u8; 16]; ROUND_KEYS]) -> [[u8; 16]; ROUND_KEYS] {
        core::array::from_fn(|round| match round {
            0 => encryption[ROUND_KEYS - 1],
            r if r == ROUND_KEYS - 1 => encryption[0],
            r => inv_mix_columns(encryption[ROUND_KEYS - 1 - r]),
        })
    }

    #[test]
    fn the_reference_s_box_and_inverse_mix_columns_are_fips_197() {
        let table = sbox_table();
        // FIPS-197 Figure 7: S-box entries.
        assert_eq!([table[0x00], table[0x01], table[0x53], table[0xff]], [0x63, 0x7c, 0xed, 0x16]);
        // InvMixColumns undoes MixColumns (FIPS-197 §5.1.3 column example: d4 bf 5d 30 -> 04 66 81 e5).
        let mixed = hex16("046681e5e0cb199a48f8d37a2806264c");
        assert_eq!(inv_mix_columns(mixed), hex16("d4bf5d30e0b452aeb84111f11e2798e5"));
    }

    #[test]
    fn fips_197_a3_key_expansion_in_vector_registers() {
        let key = hex32(FIPS197_A3_KEY);
        let expected = FIPS197_A3_ROUND_KEYS.map(hex16);
        assert_eq!(reference_encryption_keys(&sbox_table(), &key), expected, "reference");
        let Some((encryption, decryption)) = round_keys(&key) else { return };
        assert_eq!(encryption, expected);
        assert_eq!(decryption, reference_decryption_keys(&expected));
    }

    /// Every encryption and decryption round key equals the FIPS-197 reference, for keys with every
    /// byte value in every position and for random keys.
    #[test]
    fn every_round_key_matches_the_reference_for_many_keys() {
        if !available() {
            return;
        }
        let table = sbox_table();
        let mut keys: Vec<[u8; 32]> = vec![[0x00; 32], [0xff; 32]];
        for position in 0..32 {
            for value in 0..=255u8 {
                let mut key = [0x5a; 32];
                key[position] = value;
                keys.push(key);
            }
        }
        let mut rng = XorShiftRandom::new(0x4145_534b_5331);
        keys.extend((0..20_000).map(|_| rng.array::<32>()));
        for key in keys {
            let expected = reference_encryption_keys(&table, &key);
            let (encryption, decryption) = round_keys(&key).unwrap();
            assert_eq!(encryption, expected, "{}", hex::encode(key));
            assert_eq!(decryption, reference_decryption_keys(&expected), "{}", hex::encode(key));
        }
    }

    fn ige_blocks_encrypt(key: &[u8; 32], blocks: &[u8]) -> Vec<u8> {
        // IGE with an all-zero IV encrypts the first block as plain AES; one block per call keeps it so.
        blocks
            .chunks(16)
            .flat_map(|block| {
                let mut data = block.to_vec();
                assert!(ige_encrypt(key, &[0; 32], &mut data));
                data
            })
            .collect()
    }

    fn ige_blocks_decrypt(key: &[u8; 32], blocks: &[u8]) -> Vec<u8> {
        blocks
            .chunks(16)
            .flat_map(|block| {
                let mut data = block.to_vec();
                IgeDecryptor::new(key, &[0; 32]).unwrap().decrypt_in_place(&mut data);
                data
            })
            .collect()
    }

    /// FIPS-197 Appendix C.3 and NIST SP 800-38A F.1.5/F.1.6 (ECB-AES256): plain AES-256 blocks.
    #[test]
    fn aes_256_known_answers() {
        if !available() {
            return;
        }
        let cases = [
            (
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
                "00112233445566778899aabbccddeeff",
                "8ea2b7ca516745bfeafc49904b496089",
            ),
            (
                FIPS197_A3_KEY,
                "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e5130c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710",
                "f3eed1bdb5d2a03c064b5a7e3db181f8591ccb10d410ed26dc5ba74a31362870b6ed21b99ca6f4f9f153e7b1beafed1d23304b7a39f9f3ff067d8d8f9e24ecc7",
            ),
        ];
        for (key, plain, cipher) in cases {
            let key = hex32(key);
            let plain = hex::decode(plain).unwrap();
            let cipher = hex::decode(cipher).unwrap();
            assert_eq!(ige_blocks_encrypt(&key, &plain), cipher);
            assert_eq!(ige_blocks_decrypt(&key, &cipher), plain);
            let rustcrypto = Aes256::new(GenericArray::from_slice(&key));
            for (p, c) in plain.chunks(16).zip(cipher.chunks(16)) {
                let mut block = GenericArray::clone_from_slice(p);
                rustcrypto.encrypt_block(&mut block);
                assert_eq!(block.as_slice(), c, "RustCrypto agrees with the vector");
            }
        }
    }

    /// Single blocks against RustCrypto's `aes` for random keys and blocks, both directions.
    #[test]
    fn single_blocks_match_rustcrypto_for_random_keys() {
        if !available() {
            return;
        }
        let mut rng = XorShiftRandom::new(0x1ce_b10c);
        for _ in 0..20_000 {
            let key: [u8; 32] = rng.array();
            let block: [u8; 16] = rng.array();
            let rustcrypto = Aes256::new(GenericArray::from_slice(&key));
            let mut encrypted = GenericArray::from(block);
            rustcrypto.encrypt_block(&mut encrypted);
            let mut decrypted = GenericArray::from(block);
            rustcrypto.decrypt_block(&mut decrypted);
            assert_eq!(ige_blocks_encrypt(&key, &block), encrypted.as_slice(), "{}", hex::encode(key));
            assert_eq!(ige_blocks_decrypt(&key, &block), decrypted.as_slice(), "{}", hex::encode(key));
        }
    }
}
