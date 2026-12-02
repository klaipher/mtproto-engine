# How this mtproto-engine differs from Telegram's

Upstream: https://github.com/TelegramMessenger/mtproto-engine. Base: 39ca2bc4 (the commit Telegram-iOS 13.5 and
Nanogram iOS pinned before the fork). Ours: branch `nanogram` of klaipher/mtproto-engine, shared by Nanogram for iOS
(`third-party/mtproto-engine`) and Nanogram for macOS (through the iOS core). History of changes:
[CHANGELOG.md](CHANGELOG.md). Format: docs/fork-records.md in klaipher/nanogram. Last checked against
`git diff 39ca2bc4..nanogram --stat`: 2026-12-02 (entries below the baseline one: branch `nanogram/hotpath`, not yet on `nanogram`).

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

### Crypto hot path: AES-IGE in vector registers, decryption and msg_key hash in one pass
- What: `crypto::aes_ige` XORs the chaining blocks byte-wise (one `eor.16b`) instead of as `u128` (two
  general-purpose registers and cross-domain moves on IGE's serial critical path). New `AesIgeDecryptor`
  (decrypts from one buffer into another in pieces, chaining kept) and `Sha256Hasher`. `message::decrypt_message`
  decrypts the packet straight into the plaintext buffer (no `to_vec` of the ciphertext) and updates the msg_key
  SHA-256 after every piece (32 bytes, then 256), so the hash overlaps the AES chain. Same plaintext, same checks
  (msg_key, then length, then padding).
- Why: media downloads spent ~76% of the reactor thread in IGE decryption plus the msg_key hash (owner,
  2026-12-02: measure everything, enable every optimisation). 512 KB message on an M4: 4.41 -> 2.40 cycles/byte;
  1 GiB download -26 to -40% cycles.
- Where: `crates/mtproto-core/src/crypto/{aes_ige,hash,mod}.rs`, `crates/mtproto-core/src/message.rs`
  (`decrypt_and_hash`, `DECRYPT_HASH_PIECE`); commit 0356924.
- Upstream: yes (pure speed-up, no format or behaviour change).
- Sync: `cargo test -p mtproto-core --lib crypto:: message::`
  (`piecewise_decrypt_and_hash_matches_one_pass_reference`, `decryptor_in_pieces_matches_one_shot`); if upstream
  touches `decrypt_message`, keep the check order. Codegen check: the decrypt loop of `aes_ige_decrypt` in an
  `aarch64` release build has no `fmov`/`mov.d` between the `aesd`/`aesimc` chains.

### Query-trace log lines only for a host that keeps them (`mt_engine_set_log_filter`)
- What: `EngineCallbacks::log_enabled(level)` (default true); `SessionRuntime::log_query_trace` asks it before
  formatting the per-call trace (`msg #N …`, `#N … -> result …`, launch gate, salt and time corrections) and
  formats each line once into one buffer. C ABI: `mt_engine_set_log_filter(engine, MTLogFilterCallback)`, set
  once after create, NULL ignored; ABI version stays 5. `Session::take_trace_into` keeps the trace buffer.
  The Swift wrapper (klaipher/nanogram `RustEngineRuntime.swift`) installs a filter that mirrors its log
  callback (levels 0-1, the rest while `MTLogEnabled()`).
- Why: two formatted lines per call were dropped by the host whenever network logging was off (the default):
  -31% instructions for small calls.
- Where: `crates/mtproto-engine/src/{types,session_runtime}.rs`, `crates/mtproto-core/src/session/mod.rs`,
  `crates/mtproto-ffi/{src/lib.rs,include/mtproto_engine.h,tests/ffi.rs}`, `crates/mtproto-engine/tests/query_trace_log.rs`,
  `crates/mtproto-bench/src/client.rs`, docs/swift-integration.md §8 and §15; commit 4124c79.
- Upstream: yes (additive; a host without a filter gets every line as before).
- Sync: `cargo test -p mtproto-engine --test query_trace_log` and `-p mtproto-ffi --test ffi`
  (`log_filter_decides_whether_the_query_trace_is_formatted`); a new Info line on a per-call path should check
  `log_enabled` too.

### Fewer allocations, copies and syscalls per call and per byte
- What: `id_hash::{IdHasher, IdMap, IdSet}` (folded multiply) for maps keyed by ids the client makes (Session
  queries, by_msg_id, sends, containers, service_requests, pending_pings, sent_now; RpcClient requests); maps keyed
  by server-announced ids keep SipHash. Receive path: `InputBuffer::extend_transformed` (CTR applied in the input
  buffer, no staging copy); send path: frames go straight to the transport output, which becomes the connection's
  write buffer by a swap (`TransportStream::swap_outgoing`, not while the buffer held proxy credentials).
  `Connection::send_progress` and `SendQueueProbe`: one `getsockopt(SO_NWRITE)` per I/O turn, none while the queue
  is known empty. `RpcClient::drain_events_into` and `SessionRuntime::event_scratch`; `RpcClient` has no `order`
  map (submission order from each request's `seq`, `submission_order`) and keeps `dispatch_scratch`. `gunzip`
  inflates a gzip member straight into its declared size (`inflate_declared`).
- Why: per-call bookkeeping dominated small calls (SipHash ~10%, allocations ~12%, getsockopt 1.5-3%); every
  received byte was copied five times in user space.
- Where: `crates/mtproto-core/src/{id_hash.rs,session/mod.rs,rpc/{mod,handover}.rs,transport/{buffer,stream}.rs,tl/mtproto.rs}`,
  `crates/mtproto-engine/src/{connection,session_runtime}.rs`; commits 7832bac, 4a60403, af93855, 9aacee9,
  b706679, 14594b4, a883403.
- Upstream: yes (no behaviour change).
- Sync: `cargo test --workspace`; the tests that pin them: `id_hash::tests`,
  `output_taken_per_packet_or_at_once_and_input_in_pieces_carry_the_same_frames`,
  `an_empty_send_queue_is_not_asked_again_until_the_next_write`, `drain_events_into_appends_what_drain_events_returns`,
  `submission_order_is_kept_whatever_the_ids_and_the_answers`,
  `gunzip_unpacks_into_the_declared_size_and_checks_the_trailer`. A new write path to the socket must go through
  `Connection::flush` (it moves `written_total`, which the send-queue probe relies on).
