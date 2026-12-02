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
  - a883403: gunzip inflates a gzip member straight into its declared size (no 16 KB staging chunk).
  - Tests added for each (piecewise decrypt-and-hash against a one-pass reference at every piece boundary,
    decryptor in arbitrary pieces, IdHasher distribution, transport output taken per packet or at once,
    send-queue probe, query trace with and without the filter through the engine and the C ABI,
    drain_events_into, submission order, gunzip trailer checks).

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
