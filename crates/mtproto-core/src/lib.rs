// `deny`, not `forbid`: crypto::aes_armv8 alone allows `unsafe` (ARMv8 AES intrinsics and `asm!`; owner decision
// 2026-12-03, RUST-HP-09). Everything else stays safe.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks, clippy::multiple_unsafe_ops_per_block)]
// No `unwrap` or `panic!` outside tests; `expect` is left for lengths the lines before have checked.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::panic))]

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
#[allow(clippy::unwrap_used, clippy::panic)]
pub mod test_support;
