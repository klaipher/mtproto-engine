# How this mtproto-engine differs from Telegram's

Upstream: https://github.com/TelegramMessenger/mtproto-engine. Base: 39ca2bc4 (the commit Telegram-iOS 13.5 and
Nanogram iOS pinned before the fork). Ours: branch `nanogram` of klaipher/mtproto-engine, shared by Nanogram for iOS
(`third-party/mtproto-engine`) and Nanogram for macOS (through the iOS core). History of changes:
[CHANGELOG.md](CHANGELOG.md). Format: docs/fork-records.md in klaipher/nanogram. Last checked against
`git diff 39ca2bc4..nanogram --stat`: 2026-12-02.

### Benchmark instrumentation and the Nanogram baseline
- What: `mtproto-bench` measures what the app pays: each client process reports the kernel's own counters
  (`proc_pid_rusage` v6: instructions, cycles, P-core share, wake-ups, energy estimate) and, through the new
  `mtproto-engine` feature `bench-stats` (`Engine::worker_stats`), every reactor thread's poll() returns, timer and
  waker wake-ups, I/O events and packets sent. New workload `idle` (main session online or offline plus worker
  sessions set up as the iOS app sets them up, quiet for minutes), client flags `--worker-threads`,
  `--worker-idle-disconnect`, `--request-log`, run flags `--client LABEL=PATH` (A/B builds, order alternating per
  round), `--jobs`, `--duration`, suites `nanogram`, `nanogram-idle`, `nanogram-profile`, a median (best) summary,
  `gzip` (gzip_packed decode micro-benchmark), `bench/nanogram-perf.sh` (builds with the App Store code generation
  and runs all of it) and `bench/sample-top.py` (per-thread self time from a `sample` report). Cargo profiles
  `nanogram-ios` (fat LTO, as the release build) and `nanogram-ios-nolto`. The bench client no longer counts its
  allocations (the app does not) and reads `MTPROTO_BENCH_LOG` once instead of per log line.
- Why: one reproducible baseline for every performance track (owner, 2026-12-02: measure everything, enable every
  optimisation), with numbers that survive a loaded build host.
- Where: `crates/mtproto-engine/src/bench_stats.rs` (feature-gated; `worker.rs`, `session_runtime.rs::flush_output`,
  `lib.rs`), `crates/mtproto-engine/tests/bench_stats.rs`, `crates/mtproto-bench/src/{usage,gzipbench}.rs` and the
  changed bench modules, `bench/nanogram-perf.sh`, `bench/sample-top.py`, `Cargo.toml` profiles,
  `docs/bench/client-spec.md`, README "Nanogram baseline".
- Upstream: yes (tooling only; the feature is off in every app build: Bazel's BUILD and `mtproto-ffi` leave it off).
- Sync: `cargo test --workspace` (feature unification turns `bench-stats` on through `mtproto-bench`, so
  `tests/bench_stats.rs` runs); keep the two `packet_sent()` calls in `flush_output` and the `record_poll` block in
  `Worker::run` when upstream changes them; `bench/nanogram-perf.sh --aa --parts cpu --rounds 1` still runs.

### Bazel: the FFI crate is a rust_library in the app's single Rust archive
- What: `BUILD` no longer has `mtproto_engine_ffi_archive` (`rust_static_library`); `mtproto_engine_ffi` is a
  `rust_library`, and `MTProtoEngineFFI` links `//third-party/nanogram-rust:nanogram_rust_archive`, the iOS app's one
  Rust archive (engine, wallet-engine, tlottie, tinyasr, tinylid). `scripts/verify-ios-link.sh` also fails when
  non-generic std functions are defined more than 10 times over (separately LTO-ed archives: about 100; one archive: 0;
  no LTO: 3). `bench/nanogram-pgo.sh` measures profile-guided optimisation with Cargo (it changes no build).
- Why: the App Store build passes rules_rust `lto=fat`, which LTO-s every `rust_static_library`, so five archives
  carried five internalized std copies and ld warned about a duplicate `_rust_eh_personality` (measured +750 KB of
  `__text` against one archive; the engine's own code is the same either way).
- Where: `BUILD`, `scripts/verify-ios-link.sh`, `docs/swift-integration.md` (iOS bullet), `bench/nanogram-pgo.sh`.
- Upstream: no (the BUILD refers to a Nanogram package; Telegram-iOS links the engine its own way).
- Sync: when upstream changes `BUILD`, keep `mtproto_engine_ffi` a `rust_library` with the
  `//third-party/nanogram-rust:__pkg__` visibility and `MTProtoEngineFFI`'s dependency on that archive.

### gzip_packed through the system zlib, unpacked in one call
- What: `flate2` uses its `zlib` feature (the system libz; Apple's on iOS and macOS) instead of `rust_backend`
  (miniz_oxide). `tl::mtproto::gunzip` parses the gzip header itself (as flate2's `GzDecoder` does), inflates the
  first member with one `Decompress::decompress_vec(.., Finish)` into one allocation of the declared size plus 258
  bytes, then checks CRC-32 and size; the zlib fallback is a `Decompress` loop that grows to one byte past the
  limit. Same limits and budget charging as upstream.
- Why: battery and latency: server answers (history, dialogs, differences, language packs) unpack with about half
  the instructions and CPU time, and with about 67 KB less transient heap per answer (owner, 2026-12-02: enable every
  Rust-core optimisation; numbers in CHANGELOG.md).
- Where: `Cargo.toml` (workspace `flate2` features), `crates/mtproto-core/src/tl/mtproto.rs`
  (`gzip_body_start`, `inflate_gzip`, `inflate_zlib`, `INFLATE_TAIL_ROOM`), `crates/mtproto-core/tests/gunzip_edges.rs`,
  `BUILD` (`sdk_dylibs = ["libz"]`), `scripts/verify-ios-link.sh` (check 4), `Cargo.lock`, `Cargo.Bazel.lock`,
  `fuzz/Cargo.lock`, `crates/mtproto-bench/src/{gzipbench,heap}.rs`, README "Building",
  `docs/protocol-coverage.md` C06/C10. In the iOS repository: `MODULE.bazel` (flate2 spec, libz-sys
  `gen_build_script = "off"`, miniz_oxide/adler2/simd-adler32 annotations gone), `third-party/nanogram-rust/Cargo.lock`.
- Upstream: partly. The one-shot unpacker is backend-neutral and could go upstream as is; the system zlib is a
  platform choice (it needs `-lz` wherever the static library is linked, and C code parses the decrypted answer, as
  MtProtoKit's `MTGzip` already does).
- Sync: if upstream changes `gunzip`/`gunzip_within`, keep the gzip path in one call and rerun
  `cargo test -p mtproto-core --test gunzip_edges` (its `reference` is the streaming decoder); if flate2's header
  rules change, update `gzip_body_start` with them. Repin Bazel only for the engine's crates
  (`CARGO_BAZEL_REPIN=1 CARGO_BAZEL_REPIN_ONLY=mtproto_engine_crates`) and keep the libz-sys annotation;
  `scripts/verify-ios-link.sh <unstripped binary>` must report "calls from flate2 to the system libz's inflate".
