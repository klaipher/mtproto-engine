# mtproto-engine (Nanogram fork) changelog

Branch `nanogram` of klaipher/mtproto-engine, shared by Nanogram for iOS and Nanogram for macOS. Base: Telegram's
39ca2bc4. Newest first. Fork-only commits; entries for new work go on top under `## Unreleased`, then are moved under
their date when the app repositories pin them. What differs from upstream: [NANOGRAM-CHANGES.md](NANOGRAM-CHANGES.md).

## Unreleased

- Bazel: the C ABI crate is a `rust_library` (`mtproto_engine_ffi`) that the iOS app links through its single Rust
  archive, `//third-party/nanogram-rust:nanogram_rust_archive` (klaipher/nanogram); `mtproto_engine_ffi_archive` is
  gone. The App Store build's rules_rust `lto=fat` had LTO-ed each of the app's five Rust archives on its own, each
  with its own copy of std (+750 KB of `__text`, ld's "duplicate symbol `_rust_eh_personality`"). The engine's code is
  the same in one archive (hot paths byte-for-byte the same size). `scripts/verify-ios-link.sh` now also fails on
  duplicated std functions. `bench/nanogram-pgo.sh`: profile-guided optimisation measured with Cargo, trained on the
  bench's own workloads -7 to -8% instructions and cycles on small calls, nothing on media; not applicable to Bazel,
  whose crates carry other symbol hashes (the script's header has the evidence).
- Measurement baseline for the Rust core (tooling; no app code path changes). `bench/nanogram-perf.sh` builds
  `mtproto-bench` with the App Store build's code generation (rustc 1.99.1, profile `nanogram-ios`: fat LTO,
  opt-level 3, codegen-units 1, panic abort; `-Ctarget-cpu=apple-a12 --cfg aes_armv8`) for this checkout and an
  optional candidate checkout, then runs, alternating the builds round by round: `run --suite nanogram` (latency, 100k
  and 1M small calls, media in 512 KB and 128 KB parts over 4 worker sessions, mixed), `run --suite nanogram-idle`
  (main session online or offline plus 4 worker sessions set up as the iOS app sets them up, 300 s quiet; one call
  every 5 s for 180 s), `gzip` (gzip_packed decode of synthesized TL, 3 KB to 1.5 MB) and a `sample` profile
  summarised per thread by `bench/sample-top.py`. The client reports its kernel counters (`proc_pid_rusage` v6:
  instructions, cycles, P-core share, wake-ups, energy) and each reactor thread's poll() wake-ups and packets
  (`mtproto-engine` feature `bench-stats`, `Engine::worker_stats`, off in app builds). The bench client no longer
  counts its allocations and reads `MTPROTO_BENCH_LOG` once. Baseline numbers: klaipher/nanogram CHANGELOG.md.
