# mtproto-engine (Nanogram fork) changelog

Branch `nanogram` of klaipher/mtproto-engine, shared by Nanogram for iOS and Nanogram for macOS. Base: Telegram's
39ca2bc4. Newest first. Fork-only commits; entries for new work go on top under `## Unreleased`, then are moved under
their date when the app repositories pin them. What differs from upstream: [NANOGRAM-CHANGES.md](NANOGRAM-CHANGES.md).

## Unreleased

- Hot path of the Rust core: less CPU for the same work, no protocol change (branch `nanogram/hotpath`).
  `bench/nanogram-perf.sh --candidate` against the baseline a54fb84, 5 rounds, median, Apple M4 at load
  22-48 (instructions are the stable column; CPU and cycles are mostly E-core runs here):
  1M small calls 33762 -> 20213 M instructions (-40%), 15819 -> 11717 M cycles, 5.11 -> 3.90 s CPU, 7.70 ->
  5.87 J; 100k small calls 3337 -> 1909 M (-43%), 0.51 -> 0.37 s; 1 GiB in 512 KB parts 6791 -> 5046 M cycles
  (-26%; -40% in an earlier run with more P-core time), 2.14 -> 1.64 s, 2.74 -> 1.90 J; 256 MiB in 128 KB parts
  1794 -> 1320 M cycles, 0.88 -> 0.59 J; mixed 3360 -> 2341 M cycles; 2000 sequential calls 390 -> 308 M
  instructions; gunzip -1.6 to -2.0% instructions per byte. Idle wake-ups, polls and packets unchanged
  (nanogram-idle, 40 s windows).
  - 0356924: AES-IGE keeps its chaining values in vector registers (byte-wise XOR, one `eor.16b`, instead of a
    u128 XOR through two general-purpose registers on the serial critical path; decryption 2.94 -> 2.11
    cycles/byte, encryption 3.09 -> 2.22); `decrypt_message` decrypts straight from the packet into the
    plaintext buffer (no copy) and feeds the msg_key SHA-256 every 256 bytes as they come out (first piece 32
    bytes, block-aligned), so the hash runs in the shadow of the AES chain: 4.41 -> 2.40 cycles/byte for a
    512 KB message. Same checks in the same order.
  - 7832bac, 9aacee9: maps keyed by ids the client makes (queries, msg_ids it sent, containers, service
    requests, pings, RPC requests, the per-flush `sent_now`) hash with a folded multiply (`id_hash::IdMap`)
    instead of SipHash (about a tenth of the reactor thread with many calls in flight). Maps keyed by what the
    server announces keep SipHash.
  - 4a60403: one copy fewer per received byte (AES-CTR applied in the input buffer, no staging copy) and two
    fewer per sent byte (frames go straight to the output, the output becomes the connection's write buffer
    by a swap).
  - af93855: the send queue (`SO_NWRITE`) is asked once per I/O turn instead of twice, and not at all while it
    is known to be empty (only writes refill it): getsockopt went from 3% of a download's reactor time to 0.2%.
  - 4124c79: `EngineCallbacks::log_enabled` and C `mt_engine_set_log_filter`: the per-call query trace (two
    Info lines per call) is formatted only when the host keeps Info lines, each line in one pass into one
    buffer; -31% instructions for small calls with logging off. Additive ABI, version stays 5.
  - b706679, 14594b4: RPC events and the dispatch snapshot go through kept buffers; the per-call
    `order: BTreeMap` is gone (the submission order is rebuilt from each request's `seq` when needed).
  - a883403: gunzip inflates a gzip member straight into its declared size (no 16 KB staging chunk). Replaced at
    integration (nanogram/perf) by the system-zlib one-shot decoder below; its trailer test stays.
  - Tests added for each (piecewise decrypt-and-hash against a one-pass reference at every piece boundary,
    decryptor in arbitrary pieces, IdHasher distribution, transport output taken per packet or at once,
    send-queue probe, query trace with and without the filter through the engine and the C ABI,
    drain_events_into, submission order, gunzip trailer checks).

- gzip_packed decoding: the system zlib, one call, straight into the answer's buffer. `flate2` is built with its
  `zlib` feature instead of `rust_backend` (miniz_oxide): Apple's libz (1.2.12 in both SDKs) inflates with about
  half the instructions. `tl::mtproto::gunzip` no longer reads a `read::GzDecoder` (a 32 KB `BufReader` copy of the
  input, a 16 KB stack chunk copied into the output, zlib keeping a 32 KB window): it parses the gzip header itself
  as flate2's `GzDecoder` does (deflate only, reserved flags refused, FEXTRA, FNAME/FCOMMENT up to 65535 bytes,
  FHCRC checked), inflates the first member with one `Decompress::decompress_vec(.., Finish)` into one allocation
  of the declared size plus 258 bytes (zlib's `inflate_fast` needs room for a whole match; without it a 1 KB answer
  cost 45% more), and checks CRC-32 and size. The bounds are unchanged (declared size refused above the limit,
  capacity cut to the deflate bound, a longer stream cut at its declared size, failures charged to the packet
  budget). The zlib fallback (no gzip magic) grows its buffer up to one byte past the limit and treats a call that
  moves nothing as truncation. `mtproto-bench gzip`, `bench/nanogram-perf.sh --parts gzip --rounds 5`, baseline
  (fc25d081, miniz streaming) against this, instructions per unpacked byte (median of 5) and thread CPU µs per
  call (median): 3 KB messages 40.4 -> 22.7 (10.1 -> 6.1 µs), 18 KB 24.1 -> 11.6 (31.0 -> 17.9), 39 KB dialogs
  22.2 -> 10.7 (64.6 -> 41.7), 152 KB 21.0 -> 9.95 (264 -> 154), 381 KB 20.7 -> 9.7 (918 -> 367), 1.5 MB difference
  20.7 -> 9.5 (3739 -> 1697); 1.2 KB answer 68.4 -> 18.2 and a 300 KB language pack 21.8 -> 8.6 (side-by-side
  builds). Heap per call: 3 allocations, peak 67 KB lower at every size (75.5 -> 8.5 KB for 1.2 KB; no 32 KB
  BufReader, no window). Request compression (`gzip`, default level) changes little: libz takes 0-16% fewer
  instructions but 5-15% more thread time than miniz_oxide for 1-18 KB requests (16 -> 18 µs at 1.2 KB). Also
  measured and not taken: zlib-rs (pure Rust; 15.9-18.6 instr/byte with `runtime_detection`, 19-21 without it,
  where its CRC-32 is software at 3.6 instr/byte; compression twice as fast as libz above 18 KB). Tests:
  `tests/gunzip_edges.rs` (every block type and header shape at 0-300 KB and levels 0-9; every truncation; every
  bit flip; corrupt blocks; lying trailers; multi-member input; random input; zlib streams, truncated and with a
  wrong Adler-32; the previous streaming decoder kept as the reference on every gzip input), green with libz,
  miniz_oxide and zlib-rs. Bench: `gzip` gains the `small-1k` and `langpack-300k` cases, a `gzip` (compression)
  method and per-call heap use (`heap::HeapProbe`). Build: `BUILD` links `libz` (`sdk_dylibs`),
  `scripts/verify-ios-link.sh` checks that flate2 calls the system libz's `_inflate`; `Cargo.lock`,
  `Cargo.Bazel.lock`, `fuzz/Cargo.lock`: libz-sys 1.1.33 (+ its build-dependencies pkg-config, vcpkg) in place of
  miniz_oxide, adler2, simd-adler32.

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
