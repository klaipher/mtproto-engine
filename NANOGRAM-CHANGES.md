# How this mtproto-engine differs from Telegram's

Upstream: https://github.com/TelegramMessenger/mtproto-engine. Base: 39ca2bc4 + Telegram-Android 13.4.4 0ba93d87
(39ca2bc4: the commit Telegram-iOS 13.5 and Nanogram iOS pinned before the fork; 0ba93d87, upstream branch
`android/init-flags`: the engine Telegram-Android 13.4.4 released, 39ca2bc4 plus ac0c5e9 and 0ba93d8, merged
2026-12-06), then upstream 21baadc (merged 2026-12-26). Ours: branch `nanogram` of klaipher/mtproto-engine, shared by Nanogram for iOS
(`third-party/mtproto-engine`) and Nanogram for macOS (through the iOS core). History of changes:
[CHANGELOG.md](CHANGELOG.md). Format: docs/fork-records.md in klaipher/nanogram. Last checked against
`git diff 0ba93d87..nanogram --stat`: 2026-12-06 (after the merge of 0ba93d87; the same changes as against 39ca2bc4
before it).

### Apple network worker scheduling
- What: Apple transfer threads and DNS resolution use utility QoS. The main reactor retains its inherited priority.
- Why: Keep DNS and bulk transfers from competing with interactive work. Failed QoS requests return to the owning reactor for logging.
- Where: `crates/mtproto-engine/src/{lib,worker}.rs` (`ca0d899a5`).
- Upstream: yes, the change is local to Apple platforms.
- Sync: Keep the index-zero exception, the Apple platform guard and the worker wake coalescing. Run transfer_qos_applies_to_the_current_thread and the wake-up tests.

### The C header states buffer lengths and lifetimes (2026-12-29)

Annotations for Clang and the Swift importer (`counted_by`, `noescape`), empty for other compilers; no code or ABI change. A host in Swift gets
bounds-checked `Span` calls instead of pointer and length pairs.

### Early renewal of the temporary key (2026-12-29)
- What: `Engine::renew_temporary_key`, `mt_session_renew_temporary_key`; C ABI 6.
- Why: the host knows when it next needs a session (a background message sync); the engine only knows the key's lifetime.
- Where: `crates/mtproto-engine/src/{session_pfs,session_runtime,worker,lib}.rs`, `crates/mtproto-ffi`.
- Upstream: could go upstream as is. Sync: a new ABI version of upstream's collides with our 6; renumber ours and move
  all three hosts.

### Path changes, NAT64 and what counts as cellular (2026-12-27)
- What: `mt_engine_path_changed`, `drop_stranded`, `ipv4_unroutable` with `resolver::synthesize`, `cellular: Option<bool>`
  (see CHANGELOG.md).
- Why: what Network.framework gives for free, without its cost (measured: three times the CPU for a small request).
- Where: `crates/mtproto-engine/src/{interface,pipe,resolver,route_hints,session_runtime,session_http,worker,lib}.rs`,
  `crates/mtproto-ffi`.
- Upstream: could go upstream as is. Sync: new code that connects to a literal calls `usable_literal` and
  `note_connect_error`; new pipes answer `is_stranded` and `is_cellular`.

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
  Rust archive (engine, wallet-engine, tlottie, tinyasr, tinylid). `scripts/verify-ios-link.sh` also fails when more
  than 10 distinct non-generic std functions are each defined more than once (separately LTO-ed archives: about 100
  such functions; one archive: 0; no LTO: 3; wording corrected 2026-12-03, RUST-BU-13). `bench/nanogram-pgo.sh` measures profile-guided optimisation with Cargo (it changes no build).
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
  touches `decrypt_message`, keep the check order. Codegen check (rewritten 2026-12-03, RUST-X-02, for the
  `aes_armv8` loop of the next entry): look at the MTProto 2.0 decrypt loop, `AesIgeDecryptor::decrypt`, which is
  inlined into `message::decrypt_message` without LTO and on through it into `Session::handle_packet` in the fat-LTO
  iOS archive (the bench binary keeps `decrypt_message` as a function), and at `aes_ige_decrypt` (MTProto 1.0 and the
  handshake), which has the same loop. Read linked or object code, never `rustc --emit asm` of a fat-LTO profile: that
  listing is the code before LTO, not what ships (with the earlier loop it showed a byte-scalarised XOR loop; with this
  one the AES loop matches, but the msg_key comparison there is a byte-by-byte loop that exits early, one CMEQ in the
  linked code). `--emit asm` without LTO agrees with the object. Fat LTO, as the App Store build: `RUSTFLAGS="--cfg aes_armv8 -Ctarget-cpu=apple-a12"
  cargo +1.99.1 rustc -p mtproto-ffi --profile nanogram-ios --target aarch64-apple-ios --crate-type staticlib`
  (`cargo build` also makes the rlib and then leaves the staticlib without LTO, one object per crate), then `otool
  -tV` the archive; without LTO: `cargo +1.99.1 rustc -p mtproto-core --profile nanogram-ios-nolto --target
  aarch64-apple-ios -- --emit obj` and `otool -tV` the object in `deps/`. Expect in that function 13 AESE and 7 TBL
  (the key expansion), 14 AESD and 26 AESIMC (13 for the decryption keys, 13 in the loop), and a loop body of `ldr q`,
  `eor`, 13 AESD+AESIMC pairs, AESD, `eor`, `str q` with no `fmov`, `mov.d` or `umov` in it. At each 256-byte piece
  (the msg_key hash runs between pieces) both builds store the two chaining blocks with two `str q`, no `umov.b`
  (RUST-HP-13: the earlier loop wrote them back byte by byte in no-LTO builds); the fat-LTO code also spills them
  across the hash call as one STP and reloads them with one LDP (2026-12-03, rustc 1.99.1: no-LTO `decrypt_message`
  462 instructions, fat-LTO iOS archive `Session::handle_packet`, bench binary `decrypt_message` 539).

### AES-256 per message with the ARMv8 AES instructions (key schedule in registers, IGE state in Vd)
- What: `crypto::aes_armv8` (aarch64, little-endian), the crate's only `unsafe` (`lib.rs`: `#![deny(unsafe_code)]`, was
  `forbid`): the AES-256 key expansion two round keys per step in vector registers (AESE with a zero round key is
  SubWord of a word copied into all four columns; TBL for RotWord, EXT/EOR for the running XOR), the decryption keys as
  AESIMC of the encryption keys in reverse order, and AES-256-IGE loops whose AES rounds are `asm!` pairs with the
  state in the destination register: the chaining block the previous block produced is the first instruction's state,
  the input block XORed with the first round key its key operand. `AesIgeDecryptor`, `aes_ige_encrypt` and
  `aes_ige_decrypt` use it when the CPU has the instructions (compile-time on every Apple target, runtime detection
  elsewhere) and the `aes` crate otherwise; `AesIge` stays on the `aes` crate. `AesCtr` builds only the encryption
  schedule (`Aes256Enc`).
- Why: every MTProto 2.0 message has its own key, and the `aes` crate's schedule (52 words through memory, copied,
  inverted, wiped) was 10.4% of the small-call reactor (RUST-HP-09; owner 2026-12-03: do it, unsafe NEON in the fork
  approved). Apple cores take a value later through AESE/AESD's second operand, and LLVM swaps the intrinsics'
  operands, hence `asm!`. Numbers: CHANGELOG.md.
- Where: `crates/mtproto-core/src/crypto/{aes_armv8,aes_ige,aes_ctr,mod}.rs`, `crates/mtproto-core/src/lib.rs`,
  `scripts/verify-ios-link.sh` (check 2 now also needs AES instructions in AES-CTR, the `aes` crate's), README.
- Upstream: candidate (no format or behaviour change; upstream may not want `unsafe` in `mtproto-core`).
- Sync: `cargo test -p mtproto-core --lib crypto::` (`fips_197_a3_key_expansion_in_vector_registers`,
  `every_round_key_matches_the_reference_for_many_keys`, `aes_256_known_answers`,
  `single_blocks_match_rustcrypto_for_random_keys`, `mtproto_sample_known_answer_with_every_backend_and_in_pieces`,
  `every_backend_matches_the_reference_for_random_inputs`), and once with `RUSTFLAGS=-Ctarget-feature=-aes` for the
  runtime-detected path. If upstream touches `aes_ige.rs`, keep the dispatch to `aes_armv8` and the `aes` crate as the
  fallback. Codegen check (how to get the code: the previous entry's Sync): the function holding the decrypt loop has
  13 AESE, 7 TBL and 26 AESIMC, no round key stored before the expansion ends, and in the decrypt loop the previous
  plaintext block is the destination of the first AESD;
  `IgeDecryptor` keeps `repr(C)` with the keys between `c_prev` and `p_prev` (side by side, LLVM saved them with one
  STP and the next 256-byte piece's LDP stalled the chain). That holds where the decryptor stays in memory (no LTO);
  in the fat-LTO code (2026-12-03, rustc 1.99.1) LLVM also spills the two blocks across the msg_key hash call as one
  STP/LDP pair whatever the field order, a cost the 2.13 against 2.05 cycles/byte measurement may not cover (not
  measured on its own).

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

### Idle wake-ups (2026-12-03)
- What: an idle engine's reactor threads wake only for work that is due (`docs/protocol-coverage.md` §18). W01: data
  usage rides on turns the thread is awake for anyway; a session wakes up just to report it only for its first report,
  16 KB or more, or another interface kind than the last report named, 60 s at most (was: 2 s after every ping and
  small answer). W02: a thread without an open connection sleeps until its nearest deadline, an hour at most
  (`MAX_IDLE_WAIT`), or a command (was: every 60 s); with one open it keeps the 60 s cap; a deadline that is not a
  finite number gets the cap of its kind, and a failed wake-up clears `wake_pending` (2026-12-03, RUST-WK-R4: a
  deadline absurdly far gave kevent a timeout it refuses, and the worker retried every 50 ms). W03: while a ping
  waits, the probe samples the kernel send queue until it has drained: every 0.25 s from the start for 16 KB or more;
  for less once when its TCP ACK is due (`rtt + max(2·rttvar, 0.25 s)`) or the pong is late by the measured round
  trips, whichever comes first, and if it has not drained by then every 0.25 s once the pong is late (was: every
  0.25 s from the ping until every pong); a change is dated when a sample sees it, so L08 still waits a probe timeout
  after the drain. (2026-12-03, RUST-WK-R3: sampling only from the late pong cut a silent far end up to 4·rttvar, or
  after a latency spike a second probe timeout, later; now its drain is seen `rtt + max(2·rttvar, 0.25 s)` after the
  ping when its ACK came by then, which is `max(2·rttvar, 0.25 s)` after an ACK one round trip after the ping, up to
  `rtt` more behind a TCP-terminating proxy that ACKs at once; an ACK later than that, coming with a late pong, is
  seen once the pong is late or at the probe's deadline, as before, so such a pong costs one wake-up, not one every
  0.25 s as 03697e0 had it.) W04: on a turn its thread is awake for, an idle session (no answer awaited, nothing read
  in that turn) sends its ping once one may go and it is due within the last quarter of its interval, and its acks
  once due within a quarter of `ACK_DELAY`. Bench suite `nanogram-idle-links` (the idle scenarios on the 3g and
  satellite links).
- Why: the owner (2026-12-02): measure everything, enable every optimisation; every wake-up takes the CPU out of
  idle, and idle time is most of an app's life. Numbers: CHANGELOG.md.
- Where: `crates/mtproto-engine/src/worker.rs` (`poll_wait`, `next_wait`, `shrink`), `session_runtime.rs`
  (`usage_deadline`, `holds_link`, the early-send block before `flush_output` in `drive`), `session_http.rs`
  (`pending_usage`), `crates/mtproto-core/src/session/mod.rs` (`next_backlog_sample_at`,
  `small_backlog_sample_after` and `pong_late_after` in `poll_timeout`, `BACKLOG_SAMPLE_MIN_BYTES`, `sends_early`, `send_early`, `EARLY_SEND_SHARE`), `crates/mtproto-bench/src/orchestrator.rs`, README "Threading",
  `docs/protocol-coverage.md` §18.
- Upstream: candidate, no protocol change (W04 only ever moves a ping earlier). Offer W01-W03 first.
- Sync: keep the tests named in §18. On conflicts keep `poll_wait`'s rule in `Worker::run` (60 s with an open link,
  `MAX_IDLE_WAIT` without, the non-finite case) and `wake_unless_pending` in `lib.rs`, `usage_deadline` in both
  `next_deadline`s, `next_backlog_sample_at` in `Session::poll_timeout` (and
  `note_outbound_backlog` dating a change at `now`: an earlier date cuts slow live links, see the 2026-12-03 review
  in CHANGELOG.md), and the early-send block in `drive`. A change to `probe_timeout` or the round-trip estimate
  moves when W03 samples a small backlog (once at `small_backlog_sample_after`: the expected ACK time, or
  `pong_late_after`, the probe timeout's round-trip part, if sooner; then from `pong_late_after` only); rerun
  `ping_on_a_link`'s tests, `a_late_pong_that_brings_its_ack_costs_one_wake_up_at_most` among them. A change to
  `may_ping`/`ping_due_at` changes what W04 sends early: rerun
  `what_is_due_soon_goes_out_early_on_a_turn_the_thread_is_awake_for` and `--suite nanogram-idle`. Upstream may add
  time-based steps to `drive`: a session without a link must announce each in `next_deadline`, or its thread sleeps
  through it; the explorer's `Violation::Unannounced` check catches a missing one (run `explorer_long`; the one open
  class, `auto-probe-retry-between-tcp-attempts`, is counted apart). Upstream's 0ba93d8 (merged 2026-12-06) added one
  for sessions with a link: a racer for a slow connect gives way after `RACE_STALL_AFTER`, announced in
  `race_deadline`. It does not touch W01-W04, but while every address swallows SYNs it wakes the thread every 2 s for
  as long as the session wants a connection (CHANGELOG.md, 2026-12-06).

### Ping cadence: round-trip pings only while an answer is awaited
- What: `Session::uses_fast_liveness` is `was_busy` alone (Telegram's: `online || was_busy`): tdlib's online timing (a
  ping every `max(2, 1.5·rtt + 1)` s) runs only while a query, state or re-send request is out. With nothing awaited the
  online main session pings every 15 s (`ONLINE_IDLE_PING_INTERVAL`) and cuts after 33 s without a packet
  (`ONLINE_IDLE_PING_DISCONNECT_DELAY`); every other session idles on the offline timing (60-65 s, 135-140 s), online or
  not. The online main session gives the server 35 s with every ping, also while busy (`server_disconnect_delay`). The
  first query after idling takes a ping along on the online main session (`refresh_busy` before the ping decision in
  `flush_packet`); on the others only when their last ping is older than half the server's ping interval (about 35 s
  for a worker), however long the idle, since `refresh_busy` counts the start of waiting as a read; otherwise the probe
  (L08) cuts a dead link at about 2 s instead of 1 s (review 2026-12-03, RUST-PC-09; docs corrected, behaviour kept).
- Why: battery: the owner's iPhone (build 202612021030) pinged on every connection about every 2 s while the app was in
  front, so the cellular radio never idled. Integrated numbers: CHANGELOG.md (online main thread 30 -> 4 pings a minute).
- Where: `crates/mtproto-core/src/session/mod.rs` (`ONLINE_IDLE_PING_INTERVAL`, `ONLINE_IDLE_PING_DISCONNECT_DELAY`,
  `uses_fast_liveness`, `idles_online`, `ping_disconnect_delay`, `server_disconnect_delay`, `ping_may_delay`,
  `ping_must_delay`, `server_ping_interval`, `flush_packet`), `crates/mtproto-core/src/session/ping_cadence_tests.rs`,
  `docs/protocol-coverage.md` L01/L02/L03/L05, README, `docs/swift-integration.md`; commit 8c05965.
- Upstream: partly (could be offered as is; it deliberately leaves tdlib's online timing, which upstream mirrors).
- Sync: `cargo test -p mtproto-core --lib session::tests::ping_cadence`; the idle wake-ups' W04 sends pings early through
  `may_ping`/`ping_due_at`, so a change to either side reruns `what_is_due_soon_goes_out_early_on_a_turn_the_thread_is_awake_for`
  and `mtproto-bench run --suite nanogram-idle`. The Swift side keeps transfer sessions offline (klaipher/nanogram
  `Download.swift`), so on iOS only the main session is ever told it is online.

### The request timeout runs from the first timed request
- What: `RpcClient::timeout_timer_armed_at` (set when the first request with `timeout_timer` goes into the session); the
  stalled-request check and its wake-up deadline use `max(last_progress_at, armed_at, transmit grace)`.
- Why: with only `last_progress_at`, the first timed request after more than `request_timeout` of idle on a media
  connection was timed out as it went out, which started a racer connection and could drop a healthy primary.
- Where: `crates/mtproto-core/src/rpc/mod.rs`, `crates/mtproto-engine/src/session_runtime.rs`.
- Upstream: yes (a bug fix; no format change).
- Sync: `cargo test -p mtproto-core --lib rpc::` and `cargo test -p mtproto-engine --test engine stalled_timed`.

### Routine per-call trace lines at Debug
- What: in `log_query_trace`, a first send and a successful answer are logged at `Debug` and not formatted unless the
  host keeps `Debug`; "connection race lost" is `Info`.
- Why: four lines per call were 42% of an app log and shortened the log window to 19 h.
- Where: `crates/mtproto-engine/src/session_runtime.rs`, `tests/query_trace_log.rs`.
- Upstream: no (a logging policy; the host decides which levels it keeps).
- Sync: keep the `routine` split when upstream changes the trace.

### HTTP proxy credentials are wiped everywhere (2026-12-26)
- What: `HttpCredentials::header_value` returns bytes and encodes with `encode_slice` into a buffer the caller wipes;
  `write_post_head` and `HttpConnectHandshake::new` build byte vectors.
- Why: `encode_string` left the encoded credentials in an unwiped stack buffer, from where they reached freed heap memory.
- Where: `crates/mtproto-core/src/transport/http.rs`.
- Upstream: yes.
- Sync: run `cargo test --release -p mtproto-engine --test sota2rev_http_zeroize`; the debug build does not show the leak.

### Unsafe code, overflow checks and lints in the shipped crates (2026-12-30)
- What: one operation per `unsafe` block with its reason, unsafe lints denied; the C interface reads pointers through
  one checked helper and `mt_engine_destroy` frees only after the workers stop; `overflow-checks` on for the three
  crates in release; HTTP checks chunk sizes more strictly on 32-bit targets.
- Why: memory safety and arithmetic of code that reads bytes from the network and from C callers.
- Where: `crates/mtproto-ffi/src/lib.rs`, `crates/mtproto-core/src/{crypto/aes_armv8.rs,transport/http.rs}`,
  `crates/mtproto-engine/src/{clock,connection,interface,resolver}.rs`, `Cargo.toml`, `BUILD`.
- Upstream: partly.
- Sync: keep the crate-root lint attributes; new upstream `unsafe` needs a SAFETY comment. Run `cargo clippy
  --all-targets` and the tests of the three crates.

### AES-CTR writes the keystream straight into the data (2026-12-30)
- What: whole 128-byte chunks are XORed 16 bytes at a time without being kept first.
- Why: every byte of an obfuscated connection passes here; 4% to 16% fewer instructions.
- Where: `crates/mtproto-core/src/crypto/aes_ctr.rs`.
- Upstream: yes (same output).
- Sync: run `cargo test -p mtproto-core --lib aes_ctr`.

### An engine destroyed from its own callback closes the host streams first (2026-12-30)
- What: `Engine::shutdown` ends with `HostStreams::shut_down`: no new stream, and the host's `close` for every one open.
- Why: no callback follows `mt_engine_destroy`.
- Where: `crates/mtproto-engine/src/{lib,host_stream}.rs`, the rules in `crates/mtproto-ffi/include/mtproto_engine.h`.
- Upstream: yes, the same code is there.
- Sync: run `cargo test -p mtproto-ffi --test ffi_streams`.

### `forbid(unsafe_code)` per module, newer compression crates (2026-12-30)
- What: every module without unsafe code forbids it; `flate2` 1.2.0, `crc32fast` 1.5.6.
- Where: module headers of `crates/{mtproto-core,mtproto-engine}/src/`, the lock files.
- Upstream: yes, as is. Sync: a new upstream module without unsafe code gets the attribute.
