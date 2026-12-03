use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};
use aes::{Aes256, Aes256Dec, Aes256Enc};
use zeroize::Zeroize;

use super::CryptoError;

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
/// the shadow of IGE's serial AES chain instead of after it.
pub struct AesIgeDecryptor {
    cipher: Aes256Dec,
    c_prev: [u8; 16],
    p_prev: [u8; 16],
}

impl AesIgeDecryptor {
    pub fn new(key: &[u8; 32], iv: &[u8; 32]) -> Self {
        Self {
            cipher: Aes256Dec::new(GenericArray::from_slice(key)),
            c_prev: block_from(&iv[..16]),
            p_prev: block_from(&iv[16..]),
        }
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
        Ok(())
    }
}

impl Drop for AesIgeDecryptor {
    fn drop(&mut self) {
        self.c_prev.zeroize();
        self.p_prev.zeroize();
    }
}

pub fn aes_ige_encrypt(key: &[u8; 32], iv: &[u8; 32], data: &mut [u8]) -> Result<(), CryptoError> {
    if !data.len().is_multiple_of(16) {
        return Err(CryptoError::UnalignedLength(data.len()));
    }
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
    Ok(())
}

pub fn aes_ige_decrypt(key: &[u8; 32], iv: &[u8; 32], data: &mut [u8]) -> Result<(), CryptoError> {
    if !data.len().is_multiple_of(16) {
        return Err(CryptoError::UnalignedLength(data.len()));
    }
    let cipher = Aes256Dec::new(GenericArray::from_slice(key));
    let mut c_prev = block_from(&iv[..16]);
    let mut p_prev = block_from(&iv[16..]);
    for chunk in data.chunks_exact_mut(16) {
        let cipher_block = block_from(chunk);
        let mut x = GenericArray::from(xor_block(&cipher_block, &p_prev));
        cipher.decrypt_block(&mut x);
        let plain = xor_block(&x.into(), &c_prev);
        chunk.copy_from_slice(&plain);
        c_prev = cipher_block;
        p_prev = plain;
    }
    Ok(())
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
    use proptest::prelude::*;

    fn reference_ige_encrypt(key: &[u8; 32], iv: &[u8; 32], data: &[u8]) -> Vec<u8> {
        let cipher = Aes256::new(GenericArray::from_slice(key));
        let mut out = Vec::with_capacity(data.len());
        let mut c_prev = iv[..16].to_vec();
        let mut p_prev = iv[16..].to_vec();
        for chunk in data.chunks(16) {
            let mut x: Vec<u8> = chunk.iter().zip(&c_prev).map(|(a, b)| a ^ b).collect();
            let block = GenericArray::from_mut_slice(&mut x);
            cipher.encrypt_block(block);
            let c: Vec<u8> = x.iter().zip(&p_prev).map(|(a, b)| a ^ b).collect();
            out.extend_from_slice(&c);
            c_prev = c;
            p_prev = chunk.to_vec();
        }
        out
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
        let mut decryptor = AesIgeDecryptor::new(&[0; 32], &[0; 32]);
        assert_eq!(decryptor.decrypt(&[0; 15], &mut [0; 15]), Err(CryptoError::UnalignedLength(15)));
        assert_eq!(
            decryptor.decrypt(&[0; 16], &mut [0; 32]),
            Err(CryptoError::LengthMismatch { input: 16, output: 32 })
        );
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
