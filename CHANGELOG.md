# mtproto-engine (Nanogram fork) changelog

Branch `nanogram` of klaipher/mtproto-engine, shared by Nanogram for iOS and Nanogram for macOS. Base: Telegram's
39ca2bc4. Newest first. Fork-only commits; entries for new work go on top under `## Unreleased`, then are moved under
their date when the app repositories pin them. What differs from upstream: [NANOGRAM-CHANGES.md](NANOGRAM-CHANGES.md).

## Unreleased

- Idle wake-ups (`docs/protocol-coverage.md` §18, W01-W04; 98e2521, 3d17648, 53c73c6, 3c6f736, f1b5e2d, 3193330,
  9e060e4, 23fce2e). An idle engine's reactor threads wake only for work that is due: usage reports ride on turns the thread
  is awake for (W01; was a wake-up 2 s after every pong and small answer); a thread without an open connection
  sleeps until its nearest deadline or a command (W02; was every 60 s); the probe samples the kernel send queue on a
  timer from the ping only while 16 KB or more may drain a little at a time, a smaller backlog only once the pong is
  late by the measured round trips, and dates a drain when a sample sees it (W03; was every 0.25 s from each ping
  until its pong); an idle session sends a ping or acks due within the last
  quarter of their wait on a turn the thread is awake for, never anything due only after its idle disconnect (W04).
  New suite `nanogram-idle-links` (3g, satellite). Numbers, 9e060e4 against fc25d08 in one invocation, App Store
  code generation, 5 rounds, per minute of the 300 s quiet window, median (best), M4 host under load 9-60:
  - process wake-ups: main session offline 5.6 (5.6) -> 3.2 (3.2), online 33.2 (32.6) -> 31.4 (31.0) (the rest is
    the 2 s ping, the ping-cadence track's), connected workers 40.4 (40.2) -> 33.8 (33.8); on 3g online 65.6 (64.2)
    -> 31.0 (30.8) and offline 8.0 (7.2) -> 3.2 (2.8); on satellite online 93.0 (92.6) -> 31.2 (31.2) and connected
    workers 106.4 (105.6) -> 33.4 (33.4). Whole steady runs (a call every 5 s for 180 s): 235 -> 143 online, 113 -> 72
    offline.
  - per thread: idle worker threads 1.2-1.4 -> 0.4-0.6 polls; the main thread offline 3.6 -> 2.8, online on
    satellite 119.8 -> 59.8; connected worker threads 6.6 -> 3.0 (timer wake-ups 5.0 -> 1.8).
  - CPU and energy per minute: online on 3g 3.42 -> 2.74 ms and 3.38 -> 2.72 mJ, on satellite 3.82 -> 2.67 ms and
    3.87 -> 2.62 mJ. Packets and pings unchanged in every scenario (3g varies by 1-2 with its stalls).
  - busy paths (`--parts cpu`, f1b5e2d against fc25d08; later commits touch no busy path): instructions within the
    A/A noise (latency 390 -> 388 M, small 1M 32204 -> 32131 M, media 512 KB 9932 -> 10007 M, mixed 4989 -> 5006 M),
    client packets of downloads unchanged (1722 -> 1724, 698 -> 703); mixed 862 -> 916 median with the rounds
    overlapping (820-901 against 843-937).
  Per change, each A/B against its predecessor in one invocation: W01+W02 offline 5.6 -> 3.2, connected 40.4 -> 37.2,
  steady online 235 -> 143; W03 (nanogram-idle-links) online on 3g 63.0 -> 31.6, on satellite 91.6 -> 31.4; W04
  connected workers 37.4 -> 34.0 with worker timer wake-ups 3.4 -> 1.8.
  Caught by the benchmark and fixed before this entry: W04 first sent a large answer's held acknowledgement and a busy
  session's ping alone (download packets +59 %, f1b5e2d), and pinged workers just before their idle disconnect
  (9e060e4); W03 first dated a late-seen drain when it was seen with no sampling timer below 16 KB, so a server whose
  kernel takes the bytes and never answers was cut a probe timeout late
  (`engine::a_waiting_racer_takes_over_when_the_silent_primary_is_given_up`); 3193330 backdated such a drain instead,
  which the review below replaced.
  Review (2026-12-03, 23fce2e): 3193330 dated a drain or decrease seen by a late sample at the previous sample +
  0.25 s, earlier than it happened whenever the TCP ACK came later than that, so L08 cut live slow links before their
  queue had been empty for a probe timeout. Session link model (`ping_on_a_link` in session/tests.rs: the ping's bytes
  stay queued until the ACK one round trip later, nothing else wakes the thread), cut time after the ping = the latest
  pong kept, fc25d08 / 6e75f66 / 23fce2e: round trip 0.3 s 1.50 / 1.25 / 1.45 s; 0.6 s 1.90 / 1.40 / 2.05 s; 1.0 s
  2.75 / 2.00 / 3.25 s; 2.0 s 5.25 / 3.50 / 6.25 s. 12 KB leaving in ACK steps 0.5 s apart until 2.1 s: cut at 3.25 /
  1.25 (6 KB still queued) / 3.25 s. Wake-ups before a pong on time: 1, 2, 3 and 7 at 0.3, 0.6, 1.0 and 2.0 s at
  fc25d08, none at 6e75f66 or 23fce2e. 23fce2e dates every change when a sample sees it (as fc25d08) and samples a
  small backlog every 0.25 s once the pong is late (`pong_late_after`, the probe timeout less 0.25 s; from the start
  before the first round trip), so a far end that takes the bytes and never answers is cut at most about half a round
  trip later than at fc25d08. `nanogram-idle-links`, 23fce2e / 6e75f66 / fc25d08 in one invocation, App Store code
  generation, 5 rounds, process wake-ups per minute, median (best), M4 host at load 2-6: online on 3g 32.2 (31.8) /
  31.8 (30.6) / 66.2 (65.8), offline on 3g 3.4 (3.2) / 3.2 (3.0) / 7.8 (7.6), online on satellite 32.2 (31.4) / 32.2
  (31.2) / 96.0 (95.0), connected workers on satellite 34.2 (33.6) / 34.4 (33.6) / 110.0 (107.0); main-thread timer
  wake-ups on 3g 30.2 / 29.8 / 61.2 (3g's stalls make a few pongs late); packets and pings equal. `nanogram-idle`
  (23fce2e / 6e75f66): reactor polls, timer wake-ups, packets and pings identical in every steady round, the idle
  windows within the noise. Busy paths (`--suite nanogram`, 5 rounds): instructions within 0.3 % (A/A noise up to
  1.1 %: latency 362.2 / 362.2 M, small 1M 35216 / 35306 M, media 512 KB 9882 / 9883 M, mixed 4960 / 4951 M), packets
  equal. netsim terminates TCP on loopback, so its send queue drains at once and only the link model shows the
  real-link part.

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
