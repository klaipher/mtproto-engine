#![forbid(unsafe_code)]

use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};
use aes::{Aes256, Aes256Dec, Aes256Enc};
use zeroize::Zeroize;

use super::CryptoError;
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
use super::aes_armv8;

// Every MTProto 2.0 message has its own AES key, so the one-shot functions and `AesIgeDecryptor`
// build a key schedule per message. On aarch64 with the AES instructions (every Apple device) they
// run `aes_armv8`: the schedule made in vector registers and IGE chains with the chaining XOR folded
// into the AES instructions (see that module). Elsewhere, and on a CPU without the instructions, they
// run the `aes` crate below. `AesIge` (the handshake's streaming form, both directions) always uses
// the `aes` crate.
//
// IGE chains every block through the one before it, so these loops are bound by the latency of one
// AES chain, not by throughput. The chaining values stay in vector registers: `xor_block` is a
// byte-wise XOR that LLVM lowers to one `eor.16b`, where the former u128 XOR went through a pair of
// general-purpose registers and added two cross-domain moves to every block's critical path
// (Apple M4, 512 KB, nanogram-ios code generation: decryption 2.94 -> 2.11 cycles/byte, encryption
// 3.09 -> 2.22).

pub struct AesIge {
    cipher: Aes256,
    iv: [u8; 32],
}

impl AesIge {
    pub fn new(key: &[u8; 32], iv: &[u8; 32]) -> Self {
        Self { cipher: Aes256::new(GenericArray::from_slice(key)), iv: *iv }
    }

    pub fn iv(&self) -> &[u8; 32] {
        &self.iv
    }

    pub fn encrypt(&mut self, data: &mut [u8]) -> Result<(), CryptoError> {
        if !data.len().is_multiple_of(16) {
            return Err(CryptoError::UnalignedLength(data.len()));
        }
        let mut c_prev = block_from(&self.iv[..16]);
        let mut p_prev = block_from(&self.iv[16..]);
        for chunk in data.chunks_exact_mut(16) {
            let plain = block_from(chunk);
            let mut x = GenericArray::from(xor_block(&plain, &c_prev));
            self.cipher.encrypt_block(&mut x);
            let cipher_block = xor_block(&x.into(), &p_prev);
            chunk.copy_from_slice(&cipher_block);
            c_prev = cipher_block;
            p_prev = plain;
        }
        self.iv[..16].copy_from_slice(&c_prev);
        self.iv[16..].copy_from_slice(&p_prev);
        Ok(())
    }

    pub fn decrypt(&mut self, data: &mut [u8]) -> Result<(), CryptoError> {
        if !data.len().is_multiple_of(16) {
            return Err(CryptoError::UnalignedLength(data.len()));
        }
        let mut c_prev = block_from(&self.iv[..16]);
        let mut p_prev = block_from(&self.iv[16..]);
        for chunk in data.chunks_exact_mut(16) {
            let cipher_block = block_from(chunk);
            let mut x = GenericArray::from(xor_block(&cipher_block, &p_prev));
            self.cipher.decrypt_block(&mut x);
            let plain = xor_block(&x.into(), &c_prev);
            chunk.copy_from_slice(&plain);
            c_prev = cipher_block;
            p_prev = plain;
        }
        self.iv[..16].copy_from_slice(&c_prev);
        self.iv[16..].copy_from_slice(&p_prev);
        Ok(())
    }
}

impl Drop for AesIge {
    fn drop(&mut self) {
        self.iv.zeroize();
    }
}

/// AES-256-IGE decryption from one buffer into another that keeps its chaining state between calls,
/// so a message can be decrypted piece by piece and each piece used (hashed) while it is still in the
/// L1 cache. `message::decrypt_message` feeds every piece to SHA-256 right away: the hash then runs in
/// the shadow of IGE's serial AES chain instead of after it. The round keys and the chaining blocks
/// are wiped when it is dropped.
pub struct AesIgeDecryptor(Decryptor);

// Not boxed: a decryptor lives on the stack for one message, and the large variant (the `aes` crate's
// schedule with its software fallback) is never built on a CPU with the AES instructions.
#[allow(clippy::large_enum_variant)]
enum Decryptor {
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    Armv8(aes_armv8::IgeDecryptor),
    Portable(PortableDecryptor),
}

impl AesIgeDecryptor {
    #[inline]
    pub fn new(key: &[u8; 32], iv: &[u8; 32]) -> Self {
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        if let Some(decryptor) = aes_armv8::IgeDecryptor::new(key, iv) {
            return Self(Decryptor::Armv8(decryptor));
        }
        Self(Decryptor::Portable(PortableDecryptor::new(key, iv)))
    }

    /// The `aes` crate's form, whatever the CPU: the reference the ARMv8 one is tested against.
    #[cfg(test)]
    fn portable(key: &[u8; 32], iv: &[u8; 32]) -> Self {
        Self(Decryptor::Portable(PortableDecryptor::new(key, iv)))
    }

    /// Decrypts `input` into `output`, which must have the same length, a multiple of 16; the
    /// chaining continues from the previous call.
    #[inline]
    pub fn decrypt(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), CryptoError> {
        if !input.len().is_multiple_of(16) {
            return Err(CryptoError::UnalignedLength(input.len()));
        }
        if output.len() != input.len() {
            return Err(CryptoError::LengthMismatch { input: input.len(), output: output.len() });
        }
        match &mut self.0 {
            #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
            Decryptor::Armv8(decryptor) => decryptor.decrypt(input, output),
            Decryptor::Portable(decryptor) => decryptor.decrypt(input, output),
        }
        Ok(())
    }

    /// `data`'s length is a multiple of 16 (checked by the caller).
    #[inline]
    fn decrypt_in_place(&mut self, data: &mut [u8]) {
        match &mut self.0 {
            #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
            Decryptor::Armv8(decryptor) => decryptor.decrypt_in_place(data),
            Decryptor::Portable(decryptor) => decryptor.decrypt_in_place(data),
        }
    }
}

/// `AesIgeDecryptor` with the `aes` crate.
struct PortableDecryptor {
    cipher: Aes256Dec,
    c_prev: [u8; 16],
    p_prev: [u8; 16],
}

impl PortableDecryptor {
    fn new(key: &[u8; 32], iv: &[u8; 32]) -> Self {
        Self {
            cipher: Aes256Dec::new(GenericArray::from_slice(key)),
            c_prev: block_from(&iv[..16]),
            p_prev: block_from(&iv[16..]),
        }
    }

    /// `input` and `output` have the same length, a multiple of 16 (checked by the caller).
    fn decrypt(&mut self, input: &[u8], output: &mut [u8]) {
        let mut c_prev = self.c_prev;
        let mut p_prev = self.p_prev;
        for (chunk, out) in input.chunks_exact(16).zip(output.chunks_exact_mut(16)) {
            let cipher_block = block_from(chunk);
            let mut x = GenericArray::from(xor_block(&cipher_block, &p_prev));
            self.cipher.decrypt_block(&mut x);
            let plain = xor_block(&x.into(), &c_prev);
            out.copy_from_slice(&plain);
            c_prev = cipher_block;
            p_prev = plain;
        }
        self.c_prev = c_prev;
        self.p_prev = p_prev;
    }

    /// `data`'s length is a multiple of 16 (checked by the caller).
    fn decrypt_in_place(&mut self, data: &mut [u8]) {
        let mut c_prev = self.c_prev;
        let mut p_prev = self.p_prev;
        for chunk in data.chunks_exact_mut(16) {
            let cipher_block = block_from(chunk);
            let mut x = GenericArray::from(xor_block(&cipher_block, &p_prev));
            self.cipher.decrypt_block(&mut x);
            let plain = xor_block(&x.into(), &c_prev);
            chunk.copy_from_slice(&plain);
            c_prev = cipher_block;
            p_prev = plain;
        }
        self.c_prev = c_prev;
        self.p_prev = p_prev;
    }
}

impl Drop for PortableDecryptor {
    fn drop(&mut self) {
        self.c_prev.zeroize();
        self.p_prev.zeroize();
    }
}

pub fn aes_ige_encrypt(key: &[u8; 32], iv: &[u8; 32], data: &mut [u8]) -> Result<(), CryptoError> {
    if !data.len().is_multiple_of(16) {
        return Err(CryptoError::UnalignedLength(data.len()));
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    if aes_armv8::ige_encrypt(key, iv, data) {
        return Ok(());
    }
    portable_encrypt(key, iv, data);
    Ok(())
}

pub fn aes_ige_decrypt(key: &[u8; 32], iv: &[u8; 32], data: &mut [u8]) -> Result<(), CryptoError> {
    if !data.len().is_multiple_of(16) {
        return Err(CryptoError::UnalignedLength(data.len()));
    }
    AesIgeDecryptor::new(key, iv).decrypt_in_place(data);
    Ok(())
}

/// `aes_ige_encrypt` with the `aes` crate; `data`'s length is a multiple of 16.
fn portable_encrypt(key: &[u8; 32], iv: &[u8; 32], data: &mut [u8]) {
    let cipher = Aes256Enc::new(GenericArray::from_slice(key));
    let mut c_prev = block_from(&iv[..16]);
    let mut p_prev = block_from(&iv[16..]);
    for chunk in data.chunks_exact_mut(16) {
        let plain = block_from(chunk);
        let mut x = GenericArray::from(xor_block(&plain, &c_prev));
        cipher.encrypt_block(&mut x);
        let cipher_block = xor_block(&x.into(), &p_prev);
        chunk.copy_from_slice(&cipher_block);
        c_prev = cipher_block;
        p_prev = plain;
    }
}

#[inline(always)]
fn block_from(slice: &[u8]) -> [u8; 16] {
    let mut block = [0u8; 16];
    block.copy_from_slice(slice);
    block
}

#[inline(always)]
fn xor_block(a: &[u8; 16], b: &[u8; 16]) -> [u8; 16] {
    core::array::from_fn(|i| a[i] ^ b[i])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{SecureRandom, XorShiftRandom};
    use aes::Aes128;
    use proptest::prelude::*;

    /// IGE as the IGE paper and OpenSSL define it, over any block cipher, one block at a time: the
    /// IV's first half is the "previous ciphertext", its second half the "previous plaintext".
    fn reference_ige<C: BlockEncrypt + BlockDecrypt>(cipher: &C, iv: &[u8; 32], data: &[u8], encrypt: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len());
        let mut c_prev = iv[..16].to_vec();
        let mut p_prev = iv[16..].to_vec();
        for chunk in data.chunks(16) {
            if encrypt {
                let mut x: Vec<u8> = chunk.iter().zip(&c_prev).map(|(a, b)| a ^ b).collect();
                cipher.encrypt_block(GenericArray::from_mut_slice(&mut x));
                let c: Vec<u8> = x.iter().zip(&p_prev).map(|(a, b)| a ^ b).collect();
                out.extend_from_slice(&c);
                c_prev = c;
                p_prev = chunk.to_vec();
            } else {
                let mut x: Vec<u8> = chunk.iter().zip(&p_prev).map(|(a, b)| a ^ b).collect();
                cipher.decrypt_block(GenericArray::from_mut_slice(&mut x));
                let p: Vec<u8> = x.iter().zip(&c_prev).map(|(a, b)| a ^ b).collect();
                out.extend_from_slice(&p);
                p_prev = p;
                c_prev = chunk.to_vec();
            }
        }
        out
    }

    fn reference_ige_encrypt(key: &[u8; 32], iv: &[u8; 32], data: &[u8]) -> Vec<u8> {
        reference_ige(&Aes256::new(GenericArray::from_slice(key)), iv, data, true)
    }

    fn reference_ige_decrypt(key: &[u8; 32], iv: &[u8; 32], data: &[u8]) -> Vec<u8> {
        reference_ige(&Aes256::new(GenericArray::from_slice(key)), iv, data, false)
    }

    fn hex(text: &[&str]) -> Vec<u8> {
        hex::decode(text.concat()).unwrap()
    }

    /// The published IGE test vectors (AES-128; OpenSSL test/igetest.c, from Ben Laurie's IGE paper):
    /// they pin the reference's IV convention, which the AES-256 tests below then rely on.
    #[test]
    fn the_reference_ige_reproduces_the_published_aes_128_vectors() {
        let cases = [
            (
                "000102030405060708090a0b0c0d0e0f",
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
                "0000000000000000000000000000000000000000000000000000000000000000",
                "1a8519a6557be652e9da8e43da4ef4453cf456b4ca488aa383c79c98b34797cb",
            ),
            (
                "5468697320697320616e20696d706c65",
                "6d656e746174696f6e206f6620494745206d6f646520666f72204f70656e5353",
                "99706487a1cde613bc6de0b6f24b1c7aa448c8b9c3403e3467a8cad89340f53b",
                "4c2e204c6574277320686f70652042656e20676f74206974207269676874210a",
            ),
        ];
        for (key, iv, plain, cipher) in cases {
            let aes = Aes128::new(GenericArray::from_slice(&hex::decode(key).unwrap()));
            let iv: [u8; 32] = hex::decode(iv).unwrap().try_into().unwrap();
            let (plain, cipher) = (hex::decode(plain).unwrap(), hex::decode(cipher).unwrap());
            assert_eq!(reference_ige(&aes, &iv, &plain, true), cipher);
            assert_eq!(reference_ige(&aes, &iv, &cipher, false), plain);
        }
    }

    /// An AES-256-IGE known answer from MTProto itself: core.telegram.org/mtproto/samples-auth_key
    /// (fetched 2026-12-03), "Decrypt encrypted_answer": encrypted_answer with tmp_aes_key and
    /// tmp_aes_iv gives answer_with_hash (SHA-1 of the 564-byte server_DH_inner_data, the data, 8 bytes
    /// of padding). 37 blocks.
    const SAMPLE_KEY: &str = "16F548177058E8D39C41CBAD4D419446BEB12EB9B8F5AD28EA824B8015F17D81";
    const SAMPLE_IV: &str = "C4D14166C1378E35C698460047DBB6075441BE9984611C28837357EBBF8CB5BD";
    const SAMPLE_ENCRYPTED_ANSWER: [&str; 13] = [
        "C334D313064174F443CE90E13C835FAEA6AE9677089A0781CC8C17ADC8FF5B5072934C1DFB1F2B9222197DE806186E66",
        "12E0CFA2593809B4B91B49F006FFBBD9EAAADE1EEDCA046F500A77BB538E3C2F02A4A6814DF0BC77993E493B7F2C9834",
        "4F674455A90A541070740F4B811FFF4B80B161737E0E867FF20D03BE6B52BA66F7319D03B621732E1C880202EAF61DF3",
        "1DE831E7AC97B0FFDBFFFFA7019D399553F37B645913238443F4C560A59A5BA6AA6BFAEB159FD2291FCDA49A23E80091",
        "96B8062DD424F45D3B43538C68B2C070A845C260052DD3C266659FA6C0C6A8FF36FBFF8DAB36E06BEB5E18AFE38027FD",
        "A45E65884A503402840E21C1869101F4C613E9EDA61C2EB0AA987046F8069C2C002EE48A95844DD62E0E4B612257391B",
        "014D3B043D7C193F936352F9D799CC4017CA544896BB09B3B5B8B70C2C5E48295A82CF13BCF5FB0BA52991EC5C25188A",
        "B783CBCED3573BABB255E82741EAF4941609AEFF960A4F2B41F92E78595141EBC73677E09104B8690D3E3C30FCA78BB0",
        "F97B4336E925BCB0C85A805458EE7B8DAD7599388C338394FB317C0C6BD5EC2CD564177EC059E9705EFAF2048ED0B014",
        "EA89C60EE48CC547FE51CE4D0F13DEA2ABEA9F2425B3FA2987D960EDEF619B67921B2E92219C81F709C2924414932257",
        "D5F3EEB12D0AAF2B29511988DACC966792D7E26F04EF5F78CC18F8A9C620668FD76A668AC6E6D43474BFB5CFC927C15B",
        "5D1FD531F50B7EDFFCD50F6F04A0884566CC858D05A2B846D69A8799D36022112ACCCA567D6B5EFE799AC93DE439A7D1",
        "6CE61C16B02F89AD9ACBD045111BC5F1",
    ];
    const SAMPLE_ANSWER_WITH_HASH: [&str; 13] = [
        "8BB20017894315B136AE5F4BAAD0F0BA20334342BA0D89B551A1143FC7A3666BE4BE54D6890A02DC63248F6748214EAB",
        "8A2F4CC876E1197403000000FE000100C71CAEB9C6B1C9048E6C522F70F13F73980D40238E3E21C14934D037563D930F",
        "48198A0AA7C14058229493D22530F4DBFA336F6E0AC925139543AED44CCE7C3720FD51F69458705AC68CD4FE6B6B13AB",
        "DC9746512969328454F18FAF8C595F642477FE96BB2A941D5BCD1D4AC8CC49880708FA9B378E3C4F3A9060BEE67CF9A4",
        "A4A695811051907E162753B56B0F6B410DBA74D8A84B2A14B3144E0EF1284754FD17ED950D5965B4B9DD46582DB1178D",
        "169C6BC465B0D6FF9CA3928FEF5B9AE4E418FC15E83EBEA0F87FA9FF5EED70050DED2849F47BF959D956850CE929851F",
        "0D8115F635B105EE2E4E15D04B2454BF6F4FADF034B10403119CD8E3B92FCC5BFE0001008539DB1E497692EE8BD11246",
        "3F5F26699039792151BE8B575AA56D8914EDBAA242C2A8096FFAB06211B36291FC4994CB0FDFD37389DF8886F2C6B634",
        "C0D01B1C8EBD3E9BE1F49B4A8BD33C3952EF1CEC5E9425CD9C2136CA482A521F9ACC86BEA7D8E224F3D6D78A7F734961",
        "EED863EA52EC399C58AE94B733E4CB0AFC728926FB2F457D4AB89576D8067489E323DF8702DEC6EFA2EAF1D85548748D",
        "2DFA62925920563076F143D8AE852BCAE61553371BEDA580FEBD952AC7C7C1AFBB3F15934CE815716C6C362F9382BE91",
        "DC6F964E97C1A308D63FC1E4DFB2B8395A3E7B9A996C2DD3086488EB281301BEEC1ECEDD00296D76AC7EF7B786EA82F0",
        "FA7896DB6170466AA674223E982CE5E5",
    ];

    #[test]
    fn mtproto_sample_known_answer_with_every_backend_and_in_pieces() {
        let key: [u8; 32] = hex(&[SAMPLE_KEY]).try_into().unwrap();
        let iv: [u8; 32] = hex(&[SAMPLE_IV]).try_into().unwrap();
        let encrypted = hex(&SAMPLE_ENCRYPTED_ANSWER);
        let answer = hex(&SAMPLE_ANSWER_WITH_HASH);
        assert_eq!(encrypted.len(), 592);
        assert_eq!(crate::crypto::sha1(&answer[20..20 + 564]), answer[..20], "the sample is self-consistent");
        assert_eq!(reference_ige_decrypt(&key, &iv, &encrypted), answer, "reference");
        assert_eq!(reference_ige_encrypt(&key, &iv, &answer), encrypted, "reference");

        let mut data = encrypted.clone();
        aes_ige_decrypt(&key, &iv, &mut data).unwrap();
        assert_eq!(data, answer, "aes_ige_decrypt");
        aes_ige_encrypt(&key, &iv, &mut data).unwrap();
        assert_eq!(data, encrypted, "aes_ige_encrypt");
        let mut data = answer.clone();
        portable_encrypt(&key, &iv, &mut data);
        assert_eq!(data, encrypted, "portable encryption");

        for make in [AesIgeDecryptor::new, AesIgeDecryptor::portable] {
            for piece in [16, 32, 48, 256, 592] {
                let mut decryptor = make(&key, &iv);
                let mut out = vec![0u8; encrypted.len()];
                for (input, output) in encrypted.chunks(piece).zip(out.chunks_mut(piece)) {
                    decryptor.decrypt(input, output).unwrap();
                }
                assert_eq!(out, answer, "pieces of {piece}");
                // In place, in pieces: the chaining blocks are written back after every piece.
                let mut decryptor = make(&key, &iv);
                let mut data = encrypted.clone();
                for chunk in data.chunks_mut(piece) {
                    decryptor.decrypt_in_place(chunk);
                }
                assert_eq!(data, answer, "in place, pieces of {piece}");
            }
        }
    }

    /// The default backend (ARMv8 on a host with the AES instructions), the `aes` crate's and the
    /// reference agree for random keys, IVs and lengths: one-shot, in place and in pieces.
    #[test]
    fn every_backend_matches_the_reference_for_random_inputs() {
        let mut rng = XorShiftRandom::new(0x16e_d1ff);
        for round in 0..3_000 {
            let key: [u8; 32] = rng.array();
            let iv: [u8; 32] = rng.array();
            let blocks = if round % 100 == 0 { 2048 } else { (rng.next_u32() % 70) as usize };
            let mut plain = vec![0u8; blocks * 16];
            rng.fill(&mut plain);
            let cipher = reference_ige_encrypt(&key, &iv, &plain);

            let mut data = plain.clone();
            aes_ige_encrypt(&key, &iv, &mut data).unwrap();
            assert_eq!(data, cipher, "encrypt, {blocks} blocks");
            let mut data = plain.clone();
            portable_encrypt(&key, &iv, &mut data);
            assert_eq!(data, cipher, "portable encrypt, {blocks} blocks");

            let mut data = cipher.clone();
            aes_ige_decrypt(&key, &iv, &mut data).unwrap();
            assert_eq!(data, plain, "decrypt in place, {blocks} blocks");
            assert_eq!(reference_ige_decrypt(&key, &iv, &cipher), plain);

            let cut = (rng.next_u32() as usize % (blocks + 1)) * 16;
            for make in [AesIgeDecryptor::new, AesIgeDecryptor::portable] {
                let mut decryptor = make(&key, &iv);
                let mut out = vec![0u8; cipher.len()];
                decryptor.decrypt(&cipher[..cut], &mut out[..cut]).unwrap();
                decryptor.decrypt(&cipher[cut..], &mut out[cut..]).unwrap();
                assert_eq!(out, plain, "decrypt into another buffer, cut at {cut} of {blocks} blocks");
                let mut decryptor = make(&key, &iv);
                let mut data = cipher.clone();
                let (head, tail) = data.split_at_mut(cut);
                decryptor.decrypt_in_place(head);
                decryptor.decrypt_in_place(tail);
                assert_eq!(data, plain, "decrypt in place, cut at {cut} of {blocks} blocks");
            }
        }
    }

    #[test]
    fn rejects_unaligned_input() {
        let mut data = [0u8; 15];
        assert_eq!(aes_ige_encrypt(&[0; 32], &[0; 32], &mut data), Err(CryptoError::UnalignedLength(15)));
        assert_eq!(aes_ige_decrypt(&[0; 32], &[0; 32], &mut data), Err(CryptoError::UnalignedLength(15)));
    }

    #[test]
    fn empty_input_is_noop() {
        let mut data: [u8; 0] = [];
        aes_ige_encrypt(&[1; 32], &[2; 32], &mut data).unwrap();
        aes_ige_decrypt(&[1; 32], &[2; 32], &mut data).unwrap();
        AesIgeDecryptor::new(&[1; 32], &[2; 32]).decrypt(&[], &mut []).unwrap();
    }

    #[test]
    fn streaming_matches_one_shot() {
        let key = [7u8; 32];
        let iv: [u8; 32] = core::array::from_fn(|i| i as u8);
        let mut whole: Vec<u8> = (0..96u8).collect();
        let mut split = whole.clone();
        aes_ige_encrypt(&key, &iv, &mut whole).unwrap();
        let mut ige = AesIge::new(&key, &iv);
        ige.encrypt(&mut split[..32]).unwrap();
        ige.encrypt(&mut split[32..]).unwrap();
        assert_eq!(whole, split);
    }

    #[test]
    fn decryptor_rejects_unaligned_or_mismatched_buffers() {
        for make in [AesIgeDecryptor::new, AesIgeDecryptor::portable] {
            let mut decryptor = make(&[0; 32], &[0; 32]);
            assert_eq!(decryptor.decrypt(&[0; 15], &mut [0; 15]), Err(CryptoError::UnalignedLength(15)));
            assert_eq!(
                decryptor.decrypt(&[0; 16], &mut [0; 32]),
                Err(CryptoError::LengthMismatch { input: 16, output: 32 })
            );
        }
    }

    proptest! {
        /// Decrypting into another buffer, in pieces of any block-aligned size, gives exactly what
        /// the in-place one-shot decryption gives, and leaves the input untouched.
        #[test]
        fn decryptor_in_pieces_matches_one_shot(
            key in any::<[u8; 32]>(),
            iv in any::<[u8; 32]>(),
            blocks in 0usize..80,
            cuts in proptest::collection::vec(0usize..80, 0..6),
            seed in any::<u8>(),
        ) {
            let cipher: Vec<u8> = (0..blocks * 16).map(|i| (i as u8).wrapping_mul(29).wrapping_add(seed)).collect();
            let mut expected = cipher.clone();
            aes_ige_decrypt(&key, &iv, &mut expected).unwrap();
            prop_assert_eq!(&expected, &reference_ige_decrypt(&key, &iv, &cipher));
            let mut bounds: Vec<usize> = cuts.iter().map(|cut| cut.min(&blocks) * 16).collect();
            bounds.push(0);
            bounds.push(blocks * 16);
            bounds.sort_unstable();
            let mut out = vec![0u8; cipher.len()];
            let mut decryptor = AesIgeDecryptor::new(&key, &iv);
            for pair in bounds.windows(2) {
                decryptor.decrypt(&cipher[pair[0]..pair[1]], &mut out[pair[0]..pair[1]]).unwrap();
            }
            prop_assert_eq!(out, expected);
        }

        #[test]
        fn roundtrip(key in any::<[u8; 32]>(), iv in any::<[u8; 32]>(), blocks in 0usize..64, seed in any::<u8>()) {
            let plain: Vec<u8> = (0..blocks * 16).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect();
            let mut data = plain.clone();
            aes_ige_encrypt(&key, &iv, &mut data).unwrap();
            prop_assert_eq!(&data, &reference_ige_encrypt(&key, &iv, &plain));
            if blocks > 0 {
                prop_assert_ne!(&data, &plain);
            }
            aes_ige_decrypt(&key, &iv, &mut data).unwrap();
            prop_assert_eq!(data, plain);
        }
    }
}
