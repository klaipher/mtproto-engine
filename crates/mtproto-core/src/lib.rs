// `deny`, not `forbid`: crypto::aes_armv8 alone allows `unsafe` (ARMv8 AES intrinsics and `asm!`; owner decision
// 2026-12-03, RUST-HP-09). Everything else stays safe.
#![deny(unsafe_code)]

pub mod auth_key;
pub mod crypto;
pub mod handshake;
pub mod id_hash;
pub mod message;
pub mod msg_id;
pub mod rpc;
pub mod session;
pub mod tl;
pub mod transport;

pub use zeroize::Zeroize;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
