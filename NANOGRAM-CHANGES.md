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
  map (submission order from each request's `seq`, `submission_order`) and keeps `dispatch_scratch`. (a883403's
  `gunzip` into the declared size, `inflate_declared`, was replaced at integration by the system-zlib one-shot
  decoder of the gzip section above; its test stays and passes on that decoder.)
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
