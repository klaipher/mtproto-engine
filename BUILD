load("@rules_cc//cc:objc_library.bzl", "objc_library")
load("@rules_rust//rust:defs.bzl", "rust_library")

# Pinned, not inherited: rules_rust follows the compilation mode, so under
# --configuration=debug_* the engine would otherwise build at -Copt-level=0. The third-party crates
# with hot non-generic code (sha2, sha1, crc32fast, num-bigint, ...) get the same pin through
# crate annotations in MODULE.bazel.
#
# No archive of its own (Nanogram): the C ABI crate is a rust_library linked into ONE app-wide
# Rust archive, //third-party/nanogram-rust:nanogram_rust_archive, with the app's other Rust
# libraries. Release builds pass rules_rust `lto=fat`, which LTO-s every rust_static_library and
# would give each archive its own internalized std (and a duplicate `_rust_eh_personality`); one
# archive gets fat LTO across the engine, its crates and a single std. That BUILD file has the
# measurements. No -Clto here: rules_rust adds it to the archive in release.
#
# -Cpanic=abort: a panic cannot unwind across `extern "C"` anyway.
#
# -Coverflow-checks: the engine reads bytes of servers, proxies and the open network; an integer that
# would wrap stops the app instead of becoming a wrong length. Cost on an Apple M4 with this code
# generation: at most 0.7% more instructions (decrypt_message, 512 KB), 0.1% on a 1 GB download.
_ENGINE_RUSTC_FLAGS = [
    "-Coverflow-checks=on",
    "-Copt-level=3",
    "-Ccodegen-units=1",
    "-Cpanic=abort",
]

rust_library(
    name = "mtproto_core",
    crate_name = "mtproto_core",
    crate_root = "crates/mtproto-core/src/lib.rs",
    srcs = glob(["crates/mtproto-core/src/**/*.rs"]),
    edition = "2024",
    rustc_flags = _ENGINE_RUSTC_FLAGS,
    version = "0.1.0",
    deps = [
        "@mtproto_engine_crates//:aes",
        "@mtproto_engine_crates//:base64",
        "@mtproto_engine_crates//:flate2",
        "@mtproto_engine_crates//:getrandom",
        "@mtproto_engine_crates//:hmac",
        "@mtproto_engine_crates//:num-bigint",
        "@mtproto_engine_crates//:num-integer",
        "@mtproto_engine_crates//:num-traits",
        "@mtproto_engine_crates//:sha1",
        "@mtproto_engine_crates//:sha2",
        "@mtproto_engine_crates//:thiserror",
        "@mtproto_engine_crates//:zeroize",
    ],
)

rust_library(
    name = "mtproto_engine",
    crate_name = "mtproto_engine",
    crate_root = "crates/mtproto-engine/src/lib.rs",
    srcs = glob(["crates/mtproto-engine/src/**/*.rs"]),
    edition = "2024",
    rustc_flags = _ENGINE_RUSTC_FLAGS,
    version = "0.1.0",
    deps = [
        ":mtproto_core",
        "@mtproto_engine_crates//:libc",
        "@mtproto_engine_crates//:mio",
    ],
)

# The C ABI (crates/mtproto-ffi/include/mtproto_engine.h). Its #[no_mangle] exports reach the app
# through //third-party/nanogram-rust:nanogram_rust_archive, which links this crate.
rust_library(
    name = "mtproto_engine_ffi",
    crate_name = "mtproto_engine_ffi",
    crate_root = "crates/mtproto-ffi/src/lib.rs",
    srcs = glob(["crates/mtproto-ffi/src/**/*.rs"]),
    edition = "2024",
    rustc_flags = _ENGINE_RUSTC_FLAGS,
    version = "0.1.0",
    deps = [
        ":mtproto_engine",
        "@mtproto_engine_crates//:zeroize",
    ],
    visibility = ["//third-party/nanogram-rust:__pkg__"],
)

# Same module name as the macOS MTProtoEngineFFI.xcframework, so the Swift wrapper's
# `import MTProtoEngineFFI` compiles unchanged on both platforms.
#
# libz: gzip_packed goes through the system zlib (flate2's `zlib` feature). libz-sys has no build
# script under Bazel (MODULE.bazel annotation), so the app's Rust archive only references
# inflate/deflate and this is what links them, against the SDK's libz.tbd. In release the archive
# is one LTO object, so a binary that links it through another wrapper only (tlottie, wallet,
# speech) relies on -dead_strip dropping the engine's gzip code with its undefined inflate/deflate;
# MtProtoKit links libz into the app and its extensions anyway.
objc_library(
    name = "MTProtoEngineFFI",
    module_name = "MTProtoEngineFFI",
    enable_modules = True,
    hdrs = ["crates/mtproto-ffi/include/mtproto_engine.h"],
    sdk_dylibs = ["libz"],
    deps = ["//third-party/nanogram-rust:nanogram_rust_archive"],
    visibility = ["//visibility:public"],
)
