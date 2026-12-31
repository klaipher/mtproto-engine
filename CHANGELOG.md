# mtproto-engine (Nanogram fork) changelog

Branch `nanogram` of klaipher/mtproto-engine, shared by Nanogram for iOS and Nanogram for macOS. Base: Telegram's
39ca2bc4 + Telegram-Android 13.4.4 0ba93d87. Newest first. Fork-only commits; entries for new work go on top under
`## Unreleased`, then are moved under their date when the app repositories pin them. What differs from upstream:
[NANOGRAM-CHANGES.md](NANOGRAM-CHANGES.md).

## Unreleased

- 2026-12-31 (ca0d899a5) Apple transfer threads and DNS resolution use utility QoS. The main reactor retains its inherited priority.

- 2026-12-30: unsafe code is linted in every target, tests included: one operation per block, each with a SAFETY note
  (aabddfc). The `noescape` marks of the C header take effect for Swift (ac14103). No code or ABI change.
- 2026-12-30: `unsafe_code` is forbidden in every module that has none. `flate2` 1.2.0 and `crc32fast` 1.5.6
  (`Cargo.lock`, `Cargo.Bazel.lock`, `fuzz/Cargo.lock`).
- 2026-12-30, r1230: Rust safety pass over the three shipped crates. No C ABI change.
  - C interface: every `unsafe` block holds one operation and says why it is sound; all pointer and length reads go
    through one helper that refuses null, empty, misaligned and over-long input; `mt_engine_destroy` frees the engine
    only after its workers have stopped. The header states the thread, lifetime and pointer rules.
  - An engine destroyed from one of its own callbacks lets the host close every open host stream before
    `mt_engine_destroy` returns (`HostStreams::shut_down`). Test: `ffi_streams.rs`
    `a_destroy_from_a_callback_lets_go_of_the_host_streams_before_it_returns`.
  - `unsafe_op_in_unsafe_fn`, `clippy::undocumented_unsafe_blocks` and `clippy::multiple_unsafe_ops_per_block` are
    denied; `unwrap` and `panic!` are denied outside tests; the test server forbids `unsafe`.
  - HTTP: stricter check of chunk sizes on 32-bit targets (test).
  - Release builds of the three crates check integer overflow (`Cargo.toml`, `BUILD`; an app that builds them in its
    own workspace must set it there too). On M4 with Apple A12 tuning: between -1% and +0.7% instructions.
  - AES-CTR XORs whole keystream chunks straight into the data: 4% to 16% fewer instructions, same output.
  - AES ARMv8 loads and stores vectors without pointer intrinsics; same instruction counts.
  - Tests of the C struct converters (run under Miri); the fuzz targets build again, with a new one for proxy links and
    RSA keys. Test-only TLS dependencies updated for RustSec advisories.

- 2026-12-29, r1230: the C header says how long each buffer is, and which pointers are not kept after the
  call (`counted_by`, `noescape`, for Clang only; nothing for other compilers). Swift 6.4 then offers bounds-checked
  `Span` calls. No code or ABI change.
- 2026-12-29, r1230: the C header's `noescape` marks take effect (`MT_NOESCAPE`): `__noescape` comes from <lifetimebound.h>, which the
  header did not include, so it was empty and Swift offered only unsafe buffer pointers. `mt_session_set_auth_key` now has a
  `Span` form that is clean under strict memory safety. No code or ABI change.

- 2026-12-29, r1230: the host can renew the temporary key early. `Engine::renew_temporary_key` /
  `mt_session_renew_temporary_key(min_remaining_seconds)`: a bound temporary key with less than that left is replaced now,
  so a message sync in the background or in the morning does not start with a handshake. Nothing without PFS or while
  binding, destroying or switching. Requests the server may have fail as `TEMP_KEY_ROTATED`, as at any rotation. **C ABI 5
  -> 6: the hosts (Swift bridge, Android `EngineHost.cpp`) check the version and must move together with the pin.**
  - Tests: `pfs_rotation.rs` (two new), `session_pfs.rs::renew_tests`; the whole workspace passed on the host.

- 2026-12-27, r1227: three gaps against a platform networking stack, closed in the engine.
  - `Engine::path_changed(cellular)` / `mt_engine_path_changed` (additive, ABI version stays 5): the host reports every
    path change; each session whose connection is bound to an address the device no longer has reconnects at once
    (`SessionRuntime::drop_stranded`), with nothing counted against the server. Before, after Wi-Fi to another Wi-Fi
    network the socket gave neither an answer nor an error until its liveness check. `getifaddrs` failing changes nothing.
    The worker reads the addresses itself (never older than its own connections). Not noticed: a new network that gives
    the device the same address (the same private address, CLAT46's 192.0.0.x); the liveness check ends that one.
  - An IPv4 literal that cannot be routed (`connect` fails at once) goes through the resolver thread from then on:
    `getaddrinfo` with `AI_DEFAULT` gives the NAT64 address on Apple systems (the standard library parses a literal itself
    and never asks). Cleared on a new network. Elsewhere the literal comes back.
  - Usage: a VPN tunnel, a proxy on the device and a host stream do not say what carries them (`Pipe::is_cellular` is
    None); they count as the path the host reported. They were counted as Wi-Fi.
  - An answered name lookup ends the wait for it (`RESOLVE_WAIT`, 30 s) after failed connections too, for an HTTP
    connection and for a probe (`lookup_wait`, `probe_lookup_wait`): only a session without failures went on at once.
    The TCP recheck of a session on HTTP learns of a missing IPv4 route as well, and goes again through the resolver.
  - Tests: `a_connection_whose_address_is_gone_is_replaced_at_once`,
    `an_ipv4_address_without_a_route_goes_through_the_resolver`,
    `traffic_that_does_not_name_its_interface_counts_as_the_devices_path`, `interface.rs`, `resolver.rs`, `ffi_coverage.rs`,
    `session_http.rs` (stranded HTTP link, probe and racer; the two lookup waits), `pipe.rs` (IPv4-mapped address),
    `coverage_gaps::a_path_change_keeps_a_connection_whose_address_stayed`.

- 2026-12-26, r1226: the user name and password of an HTTP proxy no longer stay in freed memory. `HttpCredentials::header_value`
  encoded through base64's `encode_string`, whose 1 KB stack buffer nobody wipes; the next `HttpConn` moved over that
  stack took the bytes along in its padding and freed them on the heap. It encodes straight into the wiped result
  (`encode_slice`), and the CONNECT request is built as bytes. Upstream has the same leak. Found by
  `sota2rev_http_zeroize`, which failed in every release build (30 of 30 runs, 0 of 30 after); debug builds hid it.

- Upstream 21baadc merged (2026-12-26, r1226; two commits, no conflicts). 1554322: the engine no longer stops when a
  send reports more bytes than it was given. 21baadc: a 401 SIM_BIND_REQUIRED (a session frozen until the SIM is
  confirmed) is an ordinary error: no authorization event, no token transfer, no key reset.

- 2026-12-20, platform floor 26 (Nanogram owner decision): every Package.swift here declares 26 (macOS, and iOS where listed), the
  apps' own minimum, so SwiftPM test builds compile like the app.

- Upstream f2807beb merged (2026-12-15, branch `r1215/ios-net`): "a server heard while marked offline corrects the flag for
  every session" (`network_reports.rs`, `worker.rs`, `session_runtime.rs`; test `tests/network_proven.rs`). Upstream main is
  39ca2bc4 plus this one commit; no conflicts.
- A-F2: the request timeout runs from when the first request with a timeout timer went into the session, not from the
  last packet received alone. `RpcClient` keeps `timeout_timer_armed_at` (set when the count of timed requests in the
  session goes 0 -> 1, `timeout_timer_armed_at()`); `session_runtime.rs` takes `max(last_progress_at, armed_at,
  transmit grace)` for both the check and the wake-up deadline. Before, the first timed request after more than 5 s idle
  on a media connection fired `request_timeout` at once and started a racer (218 times in a 19 h app log; 12 healthy
  primaries dropped, `upload.getFile` sent again). Test: `rpc/coverage_tests.rs`
  `the_request_timeout_runs_from_the_first_timed_request_not_from_the_last_packet_received`.
- A-F10: the routine per-call trace lines (a first send under its own msg_id, a successful answer) are `Debug`, formatted
  only when the host keeps `Debug`; resends, errors, launch gate, salt and time lines stay `Info`. "connection race lost"
  is `Info` now (it was `Debug`). Test: `query_trace_log.rs`.

- Telegram-Android 13.4.4's engine merged (2026-12-06; merge e21ef94 of upstream 0ba93d87, branch
  `android/init-flags`: 39ca2bc4 plus ac0c5e9 and 0ba93d8). No conflicts; the base is now 39ca2bc4 + Telegram-Android
  13.4.4 0ba93d87, and our changes against it are the same as they were against 39ca2bc4 (`git diff` of both, hunk
  offsets aside).
  - ac0c5e9: new C function `mt_set_init_connection_flags(flags)`, bits the host adds to every initConnection of every
    engine in the process (Telegram Android sets 1024 on an emulator); bits 0 and 1 (proxy, params) stay the
    engine's. Additive, no layout change, ABI version stays 5. The Nanogram apps do not call it, so the flags they
    send are unchanged.
  - 0ba93d8: a racer started for a slow connect that has not connected after `RACE_STALL_AFTER` (2 s), while the
    primary has not connected either, is dropped (its address counts as failed for this session, with no
    `AddressResult`) and the next best address is raced at once; a racer whose connect fails at once now marks its
    address failed too. Before, the racer held the only racer slot until the 12 s connect timeout, so an address that
    swallows SYNs behind a dead primary cost the whole timeout. Test:
    `engine::a_stalled_racer_gives_way_to_the_next_address`.
  - Against the idle wake-ups (W01-W04): no conflict, and none of the wake-ups they removed comes back. The rotation
    runs only while a session is connecting (primary and racer open, neither TCP-connected, no racer check), so the
    session holds a link (the worker's 60 s cap applies, not W02's hour) and `race_deadline` announces the step
    (`started_at + RACE_STALL_AFTER` in place of the connect timeout); the explorer's `Unannounced` check covers
    sessions without a link and is not involved. A session with an established connection, or with none, never meets
    the condition, so idle cost is unchanged. W01: a racer that never connected sent and received nothing, so dropping
    it adds no usage to report. W03 and W04 act on established connections only. New cost, upstream's as merged:
    while every address swallows SYNs and the session wants a connection, the racer rotates every 2 s with no
    back-off, and it does not stop by itself (at the primary's connect timeout the racer is swapped in and a new one
    starts). Reactor counters (feature `bench-stats`; one online main session with a call queued, three addresses that
    swallow SYNs, 40 s window, one run each): 10 timer wake-ups before the merge, 24 after. Whether a stalled racer
    should back off is left open.
  - Run: `cargo test -p mtproto-engine --offline --locked` on the merged tree: the library tests (68 passed, 1 ignored;
    the session explorers among them) and 27 of the 53 integration test binaries pass (`engine` with the new test,
    `coverage_gaps`, `drain`, `host_stream_stranding`, the `http*` binaries up to `http_route_check_hedged`,
    `idle_cost`, `paused_cost`, `pfs_idle_cost`, `key_destroy`, `pfs_host_keys`, `pfs_review`, `route_memory`,
    `web_routes`, `web_route_resilience`); the others were not run (the whole suite runs in real time and takes over
    15 minutes). `coverage_gaps::a_clock_set_far_off_is_corrected_by_the_server` failed once in 12 runs at host load
    14 (two `bad_msg_notification`s where it expects one; one local address, so no racer) and passed the other 11.
    `mtproto-core` built as a dependency; the `mtproto-core` and `mtproto-ffi` tests were not run.

- Follow-ups of the 2026-12-03 review of lost work (findings RUST-WK-R3, RUST-WK-R4, RUST-X-01, RUST-X-02, RUST-HP-13
  and the review of 5768cb6; 03697e0, f12f6d2, 3bf9e75, 1ed5567, 404384e (records); 6c0e3a9 and the records commit
  after it from the review of these follow-ups):
  - W02 (f12f6d2, RUST-WK-R4): a reactor thread without a link sleeps until its nearest deadline but an hour at most
    (`MAX_IDLE_WAIT`), and a deadline that is not a finite number gets the cap of its kind. A deadline absurdly far
    (e.g. a huge host time difference feeding a temporary key's rotation) reached kevent as `tv_sec = i64::MAX`
    through mio; kevent refuses 2^32 - 1 s or more with EINVAL at once (host probe), and `Worker::run` logged an
    error and retried every 50 ms until the deadline changed, which the 60 s cap before W02 made impossible. A
    wake-up that failed now clears `wake_pending`, so the next command wakes the worker; kept set, it stopped every
    later wake-up. The session explorer checks W02's contract: a session without a link that is driven a millisecond
    or more before the deadline it announced, with no command, packet or lookup in between, must not change its
    state or tell the host anything but usage (`Violation::Unannounced`; a mutant dropping the reconnect attempt from
    `next_deadline` fails `explorer_quick` in 4 of 6 seeds). It found one open class, counted apart as
    `auto-probe-retry-between-tcp-attempts`: an Auto session between TCP attempts, its TCP failed twice or more,
    starts its next HTTP probe round on the first drive after `probe_retry_at`, but `auto_deadline` announces
    `probe_retry_at` only while a silent connection is open, so the round waits for the next TCP attempt (up to
    29.5 s in `explorer_long` seed 3; in 13 to 19 of 128 seeds). Not changed here: announcing it costs a wake-up per
    probe round on a network that blocks TCP, an owner decision (battery against fallback latency); mostly older than
    W02, since the reconnect backoffs (30 s at most) stayed under its 60 s cap, but a failed key handshake's backoff
    reaches 72 s. Tests: `a_huge_or_non_finite_deadline_still_gives_a_wait_kevent_takes`
    and `a_failed_wake_up_does_not_stop_the_next_one` (new), `a_thread_without_connections_sleeps_until_its_deadline_or_a_command`
    (7200 s is an hour now); all three failed on the old code.
  - W03 (03697e0, RUST-WK-R3): a ping's small backlog (< 16 KB) is first sampled when its TCP ACK is due,
    `rtt + max(2·rttvar, 0.25 s)` after the ping, or once the pong is late if that is sooner
    (`small_backlog_sample_after`); a drain is still dated when a sample sees it. 23fce2e sampled only once the pong
    was late (`max(rtt + 4·rttvar, 1.5·rtt_peak)`), so a far end that took the bytes and never answered was cut up to
    4·rttvar after the ACK later on a jittery link and, after a latency spike (rtt_peak decays only ×0.9 a round
    trip), a second probe timeout later: the records' "about half a round trip" held only for a steady link. Session
    link model (the ACK one round trip after the ping), cut after the ping, 23fce2e -> 03697e0: an idle ping at rtt
    0.5 s with rtt_peak 6 s 16.0 -> 8.75 s; a query's ping at rtt 2 s, rtt_peak 6 s 12.0 -> 10.25 s (the busy
    cadence's pings woke it sooner); rtt = rttvar = 0.4 s 4.25 -> 3.45 s (ACK plus probe timeout 2.65 s); rtt 0.3 s,
    rttvar 0.3 s, rtt_peak 0.9 s 3.25 -> 2.65 s; steady 0.3 / 0.6 / 1.0 / 2.0 s 1.45 / 2.05 / 3.25 / 6.25 -> 1.45 /
    2.00 / 3.00 / 5.50 s (fc25d08 1.50 / 1.90 / 2.75 / 5.25). Cost, a pong on time none; a pong later than
    `rtt + max(2·rttvar, 0.25 s)` but not yet late took one wake-up only when its TCP ACK came one round trip after
    the ping and only the pong was late (a slow server). When the delay is on the path (a latency spike, bufferbloat
    either way) the ACK comes with the pong, and 03697e0 took a wake-up every 0.25 s from the first sample until it
    came, up to 28 for one pong (corrected by the review of these follow-ups; 6c0e3a9 bounds it to one, next
    bullet). Benchmark, `bench/nanogram-perf.sh --parts idle` from the 08366b6 tree with 03697e0 as the candidate
    (App Store code generation, 5 rounds, 10 at a time; M4 shared with other agents, load 4-27), and `run --suite
    nanogram-idle-links` with the same two binaries in parallel; process wake-ups per minute of the 300 s quiet
    window, median (range), a -> b: nanogram-idle online 5.4 (5.2-5.4) -> 5.4 (5.2-5.8), offline 3.2 (3.0-3.2) -> 3.0
    (3.0-3.2), connected workers 8.4 (8.0-8.6) -> 8.2 (8.2-8.8); whole runs: packets and pings equal in every scenario
    but one round (connected workers 61/41 -> 63/43 once), steady online wake-ups 78 -> 76, offline 81 -> 77;
    nanogram-idle-links online on 3g 5.6 (5.4-6.2) -> 5.4 (5.4-5.8), offline on 3g 3.4 (3.2-3.8) -> 3.6 (3.2-3.8),
    online on satellite 6.4 (6.4-6.8) -> 6.0 (5.8-6.6), connected workers on satellite 7.8 (7.4-8.0) -> 8.2
    (7.8-8.6), run packets 61 (61-65) -> 64 (61-64), pings 41 (41-45) -> 43 (41-43). The satellite scenarios again with
    8 rounds, all 32 runs at once: online 5.4 (4.8-5.6) -> 5.4 (5.2-6.0), connected workers 7.4 (7.4-7.6) -> 7.6
    (7.4-7.8), pings the same in every round (41 or 43). Within run-to-run noise, but this A/B cannot show W03's
    cost either way: netsim is a user-space proxy on 127.0.0.1, so the client's kernel send queue drains at loopback
    speed, `probe_drained` is set before any timer sample, and a small backlog is never sampled on a timer in the
    bench (review of these follow-ups); only the session link model measures it. Tests:
    `a_silent_far_end_is_cut_a_probe_timeout_after_the_ack_on_jittery_links_and_after_spikes` (five links, idle and
    busy pings; failed on the old code: the idle spike cut at 16.0 s against a bound of 8.76 s); `ping_on_a_link` can
    start from any round-trip state and from an idle ping.
  - W03 bounded (6c0e3a9, the review of these follow-ups): a small backlog that has not drained at its first sample
    (`small_backlog_sample_after`) is sampled again only once the pong is late, as at 23fce2e (`next_backlog_sample_at`;
    the reviewer's proposal). So a late pong whose ACK comes with it costs at most the one wake-up of an ACK on time.
    Session link model, an idle ping, the ACK coming with the pong, wake-ups before it, 23fce2e / 03697e0 / 6c0e3a9:
    rtt 0.5 s, rttvar 0.1 s, rtt_peak 6 s, pong at 1.05 s 0 / 2 / 1, at 2.05 s 0 / 6 / 1, at 4.05 s 0 / 14 / 1, at
    7.55 s 0 / 28 / 1 (rtt_peak decays only ×0.9 a sample, so after a spike this held for many pings: up to
    `(1.5·rtt_peak - rtt - 0.25) / 0.25` wake-ups each); rtt 0.5 s, rttvar 0.25 s, rtt_peak 3 s, pong at 4.05 s
    0 / 13 / 1; rtt = rttvar = 0.4 s, pong at 1.85 s 0 / 3 / 1; a query's ping at rtt 2 s, rtt_peak 6 s, pong at
    7.55 s 2 / 23 / 3 (the busy cadence's own wake-ups included; with the ACK on time 2 / 3 / 3). The cut of a far end
    that took the bytes and never answers: as at 03697e0 when its ACK came by the first sample (16.0 -> 8.75 s, 4.25 ->
    3.45 s, 12.0 -> 10.25 s, the steady links unchanged); as at 23fce2e when it came later, the drain then seen once
    the pong is late or at the probe's deadline (rtt 0.5 s, rtt_peak 6 s, the ACK at 1 or 2 s: 16.0 s, 03697e0 9.25 or
    10.25 s; rtt = rttvar = 0.4 s, the ACK at 2 s: 4.50 s, 03697e0 4.45 s). The bound is now stated after the expected
    ACK time: the drain is seen `rtt + max(2·rttvar, 0.25 s)` after the ping, `max(2·rttvar, 0.25 s)` after the ACK
    when it comes one round trip after the ping, up to `rtt` more behind a TCP-terminating proxy that ACKs at once.
    Not benchmarked: the netsim A/B above cannot exercise small-backlog samples, and 6c0e3a9 never samples more often
    than 03697e0. Test first: `a_late_pong_that_brings_its_ack_costs_one_wake_up_at_most` (five links, idle and busy
    pings: with its ACK no more wake-ups than with the ACK on time, at most one when idle; a silent far end with a
    late ACK cut within two probe timeouts); it failed on 03697e0 (the idle spike, pong at 1.15 s: 2 wake-ups
    against 1).
  - Bench (1ed5567, RUST-X-01): `nanogram/upload-512k` (256 MiB in 512 KB parts) and `nanogram/upload-128k` (64 MiB in
    128 KB parts), 4 worker sessions x 3 parts, in `--suite nanogram` before `mixed`, as the hot-path review measured
    them in a scratch copy; its numbers are now in the hot-path entry below. Checked with `--parts cpu --rounds 2
    --only nanogram/upload` (2/2 runs each, about 0.97 s and 0.29 s client CPU per run, 10 s wall for eight runs).
  - Tests and comments from the review of 5768cb6 (3bf9e75): `AesIgeDecryptor::decrypt_in_place` in pieces on both
    backends (the ARMv8 in-place write-back's removal, mutant M7, survived every test; it and the portable one now
    fail two), `fuzz/README.md` (the crates no longer forbid unsafe code), `verify-ios-link.sh` check 2's comment
    (with fat LTO, `AesCtr::apply` inlined into `mtproto_engine` would count 0 in AES-CTR: a false FAIL only).
  - Records: RUST-X-02, NANOGRAM-CHANGES' codegen check rewritten for the `aes_armv8` loop: read linked or object
    code (`otool -tV`), never `rustc --emit asm` of a fat-LTO profile (pre-LTO code: with the earlier loop a
    byte-scalarised XOR, now a byte-by-byte msg_key comparison that the linked code does with one CMEQ); how to build
    the fat-LTO iOS archive with Cargo (`cargo rustc --crate-type staticlib`: `cargo build` also makes the rlib and
    then leaves the staticlib without LTO); where the loop lives (`decrypt_message` without LTO, inlined into
    `Session::handle_packet` in the fat-LTO iOS archive, its own function in the bench binary) and what it must look
    like (checked 2026-12-03, rustc 1.99.1: 13 AESE, 7 TBL, 14 AESD, 26 AESIMC, no fmov, mov.d or umov in the loop).
    RUST-HP-13 closed, decided not to do: the earlier loop's byte-lane (`umov.b`) write-back of the chaining blocks
    at each 256-byte piece affected no-LTO builds only, no release build, and the no-LTO gain held (media 512 KB 6782
    -> 4955 M cycles; that A/B is the correctness reviewer's, the benchmark reviewer's failed for lack of disk); the
    `aes_armv8` loop replaced it, with two `str q` at each piece in both builds (no `umov.b`, now part of the codegen
    check). Seen in the same check, not measured: the fat-LTO code also spills the two chaining blocks across the hash
    call as one STP/LDP pair whatever `IgeDecryptor`'s field order (the pattern `repr(C)` was meant to avoid,
    2.13 against 2.05 cycles/byte in 5768cb6's measurement); NANOGRAM-CHANGES says so. Also: the W03 bound (above,
    protocol-coverage §18), README "Threading" and "Nanogram baseline".
  Run: `cargo test --workspace --no-fail-fast` 1120 passed, 0 failed, 2 ignored (`http_named_addresses`, the loopback
  flake recorded below, passed this time); `explorer_long` (debug test profile, 128 seeds x 40 steps) 0 failing, the
  known class in 13 seeds; clippy clean for the changed code. After 6c0e3a9: `cargo test -p mtproto-core --lib` 551
  passed; `cargo test --workspace --no-fail-fast` 1119 passed, 2 failed, 2 ignored, at host load 20-30, both failures
  in loopback setup with no engine code involved: `http_named_addresses` ("the accept queue never filled", failed again
  in 3 reruns) and netsim's `tunnels_hold_the_whole_link_and_then_let_it_resume` (connect reset by peer; passed 3 of 3
  reruns); `explorer_quick` and `explorer_drain_quick` pass; clippy shows nothing new.

- AES-256 per message with the ARMv8 AES instructions (5768cb6; RUST-HP-09; owner 2026-12-03: do it, unsafe NEON in
  the fork approved). Every MTProto 2.0 message has its own AES-256 key and IV (`message_key_v2`: two SHA-256 over the
  msg_key and two 36-byte slices of the auth key), so every message needs its own key schedule. What ran per message
  on iOS before: the `aes` crate 0.8.4, armv8 backend (`--cfg aes_armv8` from the MODULE.bazel annotation; the
  `-Ctarget-cpu=apple-a12` of .bazelrc makes the `aes` target feature static, so `cpufeatures` decides at compile
  time). An incoming message ran `Aes256Dec::new` = `Aes256Enc::new` (`expand_key`: 52 words through a stack array,
  each loaded back from the store of the word before it, each of the 14 SubWords moved into a vector register for
  AESE and back), then a copy, 13 AESIMC, a reversed copy and a wipe of the encryption schedule; an outgoing one
  `Aes256Enc::new`. No
  schedule was built twice, but the inverse needed the whole encryption schedule first and every step went through
  memory: 10.4% of the small-call reactor in the integrated profile, the largest hotspot after `recvfrom`.
  Now `crypto::aes_armv8` (aarch64, little-endian; the crate's only `unsafe`, `lib.rs` `#![deny(unsafe_code)]`, was
  `forbid`): the expansion makes two round keys per step in vector registers (AESE with a zero round key is SubWord of
  a word copied into all four columns, since ShiftRows then moves nothing; one TBL for RotWord and the copy, two
  EXT/EOR for the running XOR); the decryption keys are AESIMC of the encryption keys in reverse order, each as soon as
  it exists; the IGE loops pass the chaining block the previous block produced as the first AESE/AESD's state, with the
  input block XORed with the first round key as its key operand, and XOR the last round key into the other chaining
  block, both off the serial path. The rounds are `asm!` pairs (AESE+AESMC, AESD+AESIMC) so the state stays the
  destination register: through the second operand a value arrives later on Apple cores, and LLVM swapped the
  intrinsics' operands (M4, 512 KB: decryption 2.04 cycles/byte with the chaining block as the key operand, 1.88 as
  the state). `AesIgeDecryptor` is `repr(C)` with its keys between the two chaining blocks (side by side LLVM saved
  them with one STP and the next 256-byte piece's LDP stalled the chain: 2.13 against 2.05 cycles/byte) and reads its
  keys with volatile loads per piece, so its wiped field stays their only copy in memory. `AesCtr` builds only the
  encryption schedule (`Aes256Enc`; `Aes256` built both). Without the instructions (runtime detection; compile-time on
  every Apple target) and on other architectures the `aes` crate runs as before; `AesIge` stays on it.
  Measured per call with a host probe (`proc_pid_rusage` instructions and cycles; the engine at ee9ada6c and this
  change, App Store code generation, alternated, 5 rounds, median; Apple M4 at load 3-6): a new decryption schedule
  and one block 528 -> 71 cycles (1060 -> 271 instructions), a new encryption schedule and one block 324 -> 42;
  `decrypt_message` 16-byte body 1107 -> 746 cycles (-33%), 128 B 1447 -> 997 (-31%), 256 B -22%, 1 KB -15%, 4 KB
  -5%, 16 KB -3%, 512 KB -3% (the msg_key SHA-256 sets the pace there); `encrypt_message` 16 B 1196 -> 773 (-35%),
  128 B -27%, 1 KB -12%, 4 KB -7%, 512 KB -4%; AES-256-IGE alone 2.12 -> 1.88 cycles/byte decrypting, 2.13 -> 1.97
  encrypting, 512 KB in 256-byte pieces 2.10 -> 1.89. The cycle ranges of the rounds do not overlap at any size.
  `bench/nanogram-perf.sh --parts cpu` from the ee9ada6c checkout with this change as the candidate (rustc 1.99.1,
  `nanogram-ios`, apple-a12, aes_armv8; alternated round by round; M4 host shared with other agents, load 3-31; small
  calls ran mostly on E-cores, 31-33% P-core, at about twice the instructions per call of the integration run above),
  medians a -> b, instructions M / cycles M / CPU s. First invocation (5 rounds, load 3-4): latency 2000 sequential
  465.6 -> 462.8 / 223.6 -> 215.3 / 0.066 -> 0.064; small 100k 3704 -> 3648 / 2422 -> 2452 / 0.81 -> 0.83; small 1M
  37453 -> 37089 / 24741 -> 24135 / 7.95 -> 8.00; media 512 KB parts 9509 -> 9489 / 3916 -> 3735 / 1.10 -> 1.03; media
  128 KB 2560 -> 2546 / 956 -> 944 / 0.249 -> 0.253; mixed 4775 -> 4749 / 1962 -> 1830 / 0.554 -> 0.511. Second (5
  rounds, load 27-29): latency 478 -> 464 / 311 -> 281 / 0.092 -> 0.082; small 100k 3886 -> 3836 / 2963 -> 2863 /
  0.98 -> 0.94; small 1M 37822 -> 35674 / 28819 -> 26835 / 9.25 -> 8.57; media 512 KB 9604 -> 9510 / 4363 -> 4100 /
  1.30 -> 1.19; media 128 KB 2583 -> 2581 / 1180 -> 1144 / 0.343 -> 0.335; mixed 4783 -> 4753 / 1952 -> 1842 / 0.531
  -> 0.495. Third (10 rounds, small 1M and media 512 KB only, during a load spike to 31): small 1M 39709 -> 39442 /
  24472 -> 24900; media 512 KB 9508 -> 9574 / 4074 -> 4175 (cycle ranges 3519-5025 and 3371-4970). Noise, A/A of
  the baseline binary (3 rounds, load 14-27): latency +9.3% instructions and +70% cycles, small 100k -1.5% / +2.5%,
  small 1M -6.3% / -5.5%, media 512 KB 0.0% / -0.3%, media 128 KB 0.0% / -0.7%, mixed +0.1% / +1.2%. So on this host
  today only media and mixed resolve: -0.2 to -1.0% instructions (A/A 0.1%) and -1.3 to -6.7% cycles in the two
  ordinary invocations; small and sequential calls move by less than their A/A noise, and the probe above and this
  profile carry them: `--parts profile` (`sample`, 10 s, 1M small calls), samples in the engine's AES code (the
  schedule, `decrypt_message`, `aes_ige_encrypt`, `AesCtr`) 309 -> 158 of 3475 and 3589 busy (8.8% -> 4.4%;
  `Aes256Dec::new` alone was 185, 5.3%; the busy count leaves out `semaphore_timedwait_trap`, which the script's
  filter misses). Results: `target/nanogram-perf/results/{ab-cpu,ab-cpu-2,ab-small-1m,ab-media-512k,aa-cpu,profile-a,
  profile-b}` in the measuring checkout (not committed).
  Tests: `crypto::aes_armv8::tests` (FIPS-197 A.3 key expansion; FIPS-197 C.3 and SP 800-38A F.1.5 ECB-AES256 both
  ways; every encryption and decryption round key against a FIPS-197 reference written in the test, its S-box computed
  from the GF(2^8) definition, for 28,194 keys; 20,000 random blocks against RustCrypto both ways) and
  `crypto::aes_ige::tests` (the IGE paper's AES-128 vectors pin the reference IGE; the AES-256-IGE known answer of
  core.telegram.org/mtproto/samples-auth_key, 592 bytes, through every backend and in pieces; 3,000 random cases up to
  32 KB against the reference and the `aes` crate's backend; the earlier proptests). Run: `cargo test --workspace
  --no-fail-fast` 1116 passed, 2 ignored, 1 failed (`http_named_addresses`, "the accept queue never filled": the
  loopback flake recorded below, 2 of 3 reruns pass); the crypto tests again with `RUSTFLAGS=-Ctarget-feature=-aes`
  (runtime detection), 53 pass; clippy clean for the new code; `cargo check` for aarch64-apple-ios (1.96.1,
  1.99.1), x86_64-apple-darwin (1.96.1) and aarch64-apple-darwin with the Mac's rustc 1.100.0.
  `scripts/verify-ios-link.sh` check 2 now also needs AES instructions in AES-CTR (the `aes` crate's), since the IGE
  code has its own whatever the cfg (a build without `aes_armv8` now fails it: 81 in mtproto_core, 0 in AES-CTR).

- Records corrected (2026-12-03 review ledger, batched for this bump; a07b2ef for the bench and comments): RUST-ZL-09
  (request gzip numbers in the zlib entry below; the owner accepted request compression through libz), RUST-ZL-10
  (`mtproto-bench gzip` packs each case once in the orchestrating build and every build decodes those bytes, through
  `MTPROTO_BENCH_GZIP_INPUTS`; the 1.2 KB figure below is corrected), RUST-ZL-11 (stale comments: Cargo.toml, the
  gzipbench header, `INFLATE_TAIL_ROOM`; 45% -> 75%), RUST-HP-12 (4124c79's CPU and cycle claims, in the hot-path entry
  below), RUST-PC-09 (the ride-along ping after idling is certain on the online main session only: protocol-coverage
  L01, NANOGRAM-CHANGES, the ping-cadence entry below and `flush_packet`'s comment), RUST-PC-12 (swift-integration.md:
  only the main session follows `Network.isUserOnline`), RUST-BU-13 (NANOGRAM-CHANGES: the duplicate-std check counts
  distinct functions defined more than once), RUST-HP-14 (README: one `CARGO_TARGET_DIR` per checkout).

- Integration on `nanogram` (2026-12-03, owner: "Роби по раст ядру все ... міряй все і вмикай всі оптимізації ...
  Зроби форки якщо треба"). The Rust-core tracks are merged, not rebased, on the baseline harness fc25d081, so every
  commit named in the entries below is on `nanogram`: build files (2feb26f), gzip_packed through the system zlib
  (c6bd5ed), hot path (e368d69), idle wake-ups (51c51fd), ping cadence (8c05965). Conflicts: records kept whole; the
  engine `BUILD`'s `MTProtoEngineFFI` keeps both the app-wide archive dependency and `sdk_dylibs = ["libz"]`;
  `verify-ios-link.sh` has both new checks (duplicated std, system zlib); `gunzip` is the zlib track's one-shot decoder
  (it replaces the hot-path commit a883403's `inflate_declared`, whose trailer test stays and passes); the two new
  `session` constants of W04 and the ping cadence sit side by side (W04 sends early through `may_ping`/`ping_due_at`,
  so it follows the new cadence unchanged). Tests on the merged tree: `cargo test --workspace` 1108 passed, 2 ignored,
  1 failed: `http_named_addresses` panics in its own setup ("the accept queue never filled", loopback `listen(fd, 1)`
  on this host; passed 2 of 3 reruns, failed the same way at the baseline in other worktrees); `explorer_long` and the
  `mtproto-fuzz` pass: see the superproject CHANGELOG. Measured against fc25d081 with `bench/nanogram-perf.sh`
  (App Store code generation: rustc 1.99.1, fat LTO, opt 3, cgu 1, panic abort, apple-a12, aes_armv8; run from the
  fc25d081 checkout with `--candidate` this tree, builds alternated round by round, 5 rounds, median (best); Apple M4
  host at load 1.4-3.6, loopback through netsim "perfect", not a phone):
  - CPU suite, baseline -> integrated: instructions M / cycles M / CPU s / energy mJ: latency 2000 sequential 361 ->
    280 / 248 -> 218 / 0.215 -> 0.191 / 23 -> 16; small 100k 3594 -> 2042 (-43%) / 1233 -> 898 / 0.361 -> 0.272 /
    1279 -> 797; small 1M 35456 -> 20037 (-43%) / 12110 -> 8922 (-26%) / 3.39 -> 2.57 (-24%) / 12676 -> 7724 (-39%);
    media 1 GiB in 512 KB parts 9833 -> 9348 / 5969 -> 3452 (-42%) / 1.51 -> 0.87 (-43%) / 4896 -> 3834; media
    256 MiB in 128 KB parts 2594 -> 2451 / 1504 -> 893 (-41%) / 0.388 -> 0.237 (-39%) / 1353 -> 987; mixed 4930 ->
    4696 / 2982 -> 1734 (-42%) / 0.747 -> 0.435 (-42%) / 2538 -> 1911. Peak footprint MB: 3.8 -> 3.7, 19.5 -> 17.8,
    54.6 -> 53.1, 17.0 -> 12.4, 8.7 -> 5.8, 14.8 -> 11.4. Throughput unchanged (815 -> 816 and 771 -> 782 MB/s: the
    fake server sets the pace, so the saving shows as CPU). Client packets: latency 2000 = 2000, small 1M 8223 -> 8514
    (+3.5%), media 512 KB 1569 -> 1310, 128 KB 684 -> 686, mixed 783 -> 693.
  - Latency: p50 latency 1.501 -> 1.496 ms, small 1M 0.451 -> 0.412 ms, media parts 7.05 -> 7.01 ms. Two got worse:
    small-call p99 0.743 -> 1.498 ms (small 100k 1.443 -> 1.515), and the mixed scenario's main-session probes p50
    3.57 -> 4.07 ms (p99 10.49 -> 9.46). The p99 is `QUERY_DELAY` (1 ms) batching, not slower work: the faster
    reactor now drains its socket and sleeps between the bench driver's bursts (reactor timer wake-ups 26-45 -> 195-258
    per 1M calls, poll() returns 75 k -> 98 k), so a call issued then waits the 1 ms batching timer that a busy reactor
    never armed; the share of calls under 0.5 ms grows (small 100k: 72-84% -> 77-91%) while 2-3.6% (was 0.4-1.4%) sit at
    1.25-1.75 ms. It appears with the hot-path track's speed-up and comes and goes with load for its intermediate
    commits (af93855: 1.43 ms in one invocation, 0.77 in the next); the baseline shows the same 1.4-1.5 ms p99 in some
    small 100k rounds. An app far below 128 calls in flight is unaffected (an isolated call always waited
    `QUERY_DELAY`). Left as is: `QUERY_DELAY` is tdlib's batching and fewer packets is the point of it. The mixed
    probes' p50 also moves with the hot-path track alone (one invocation, 5 rounds: baseline 3.23, hot path e368d69
    3.81, idle wake-ups alone 3.19, everything but the ping cadence 3.90, integrated 3.73 ms; p99 7.6-12.4 ms in
    every build): those calls go to the one fake-server process that is streaming 512 MB to the workers at the same
    MB/s, and the workers now need 42% fewer cycles for it; not isolated further, open for a phone measurement.
  - Idle (`--parts idle`, 300 s quiet, per minute): process wake-ups online 35.6 (34.2) -> 5.6 (5.4), offline 6.0
    (5.6) -> 3.4 (3.2), online with workers connected 43.2 (41.8) -> 8.6 (8.4); main thread online 60 -> 8.2 polls and
    30 -> 4.0 packets; idle worker threads 1.2 -> 0.4 polls; CPU ms/min online 4.33 -> 0.75, energy 0.45 -> 0.08 mJ/min.
    Whole runs: online 159 -> 29 client packets and 155 -> 25 pings; steady online (a call every 5 s for 180 s) 259 ->
    84 wake-ups, 108 -> 36 packets, 91 -> 36 pings; steady offline 128 -> 84 wake-ups, packets and pings unchanged.
  - Idle over real round trips (`run --suite nanogram-idle-links`, the integrated binary as orchestrator): process
    wake-ups/min online on 3g 66.6 -> 5.8, offline on 3g 8.2 -> 3.6, online on satellite 96.4 -> 5.6, connected workers
    on satellite 109.2 -> 8.0; whole-run pings online on 3g 159 -> 28.
  - gzip_packed (`--parts gzip`, gunzip, MB/s of unpacked output and instructions per byte): 3 KB 404 -> 640 (40.3 ->
    22.6), 18 KB 753 -> 1214 (24.1 -> 11.6), 39 KB 789 -> 1208 (22.2 -> 10.7), 152 KB 758 -> 1276 (21.0 -> 9.9), 381 KB
    628 -> 1269 (20.6 -> 9.7), 1.5 MB 552 -> 1194 (20.6 -> 9.5).
  - Size, aarch64-apple-ios archives with the same code generation and IPHONEOS_DEPLOYMENT_TARGET 26.0, linked
    dead-stripped with every exported C function referenced: the engine alone `__text` 973,932 -> 932,776 B (miniz_oxide
    gone, the new decrypt loop added; 50 -> 64 aese/aesd; `_inflate` imported from libz); all of the app's Rust, five
    separately fat-LTO-ed archives (today's release) -> one archive: `__text` 4,298,328 -> 3,506,668 B (-792 KB),
    `__TEXT` 4.85 -> 3.92 MB, duplicated std functions 100 -> 0.
  - Profile of the integrated build (`sample`, 1 ms, reactor threads): small calls `recvfrom` 22.6%, the AES
    decryption key schedule (`Aes256Dec::new`, per message) 10.4%, memmove 5.7%, SHA-256 4.6%, the event hand-off
    (`semaphore_signal`) 4.5%; no SipHash, query-trace formatting or `getsockopt` left in the top. Media: SHA-256
    (msg_key over the plaintext, hardware instructions) 51%, AES-IGE decryption (inlined into `decrypt_message`) 14%,
    AES-CTR 10%, `recvfrom` 6.6%, `sendto` 5.9%, memmove 5.7%.

- Ping cadence (8c05965): round-trip-grade liveness (tdlib's online timing: a ping every `max(2, 1.5·rtt + 1)` s, a
  cut after 2.5 of those without a packet) only while an answer is awaited (a query, state or re-send request out), on
  every session (`uses_fast_liveness` = `was_busy`; was `online || was_busy`). With nothing awaited the online main
  session pings every 15 s (`ONLINE_IDLE_PING_INTERVAL`), cuts a connection silent for 33 s
  (`ONLINE_IDLE_PING_DISCONNECT_DELAY`) and gives the server 35 s with every ping, also while busy
  (`server_disconnect_delay`; Android's tgnet pings every 19 s with 35 s), so going idle needs no ping just to lengthen
  the server's delay; every other session idles on the offline timing (60-65 s, 135-140 s) whether or not it is told
  it is online, as tdlib's non-primary sessions do. The first query after idling takes a ping along (`refresh_busy`
  before the ping decision in `flush_packet`), so a waiting request on a dead connection is still cut in about 5 s on
  the main session and 7 s on the others. (Corrected by review 2026-12-03, RUST-PC-09: the ride-along ping is certain on
  the online main session only. On the others `refresh_busy` counts the start of waiting as a read, so `may_ping` lets
  one ride along only when the last ping is older than half the server's ping interval, about 35 s for a worker,
  however long the idle; otherwise the probe (L08) cuts a dead link at about 2 s instead of 1 s. The 5 s and 7 s read
  timeouts stand.) Why: on the owner's iPhone (build 202612021030) every connection pinged about
  every 2 s while the app was in front, so the cellular radio never idled. Tests: `session::tests::ping_cadence`
  (9 tests on a fake clock); `online_mode_pings_faster` and
  `a_session_receiving_answers_pings_no_more_than_the_server_needs` follow the new contract. Docs:
  `docs/protocol-coverage.md` L01, L02, L03, L05, README, `docs/swift-integration.md`. Measured at integration (above):
  the online main session 30 -> 4 pings a minute, on 3g and satellite as well.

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
  trip later than at fc25d08 (corrected 2026-12-03, RUST-WK-R3: that holds only for a steady link; the cut came up to
  4·rttvar after the TCP ACK later on a jittery link and, after a latency spike, a second probe timeout later, since
  only the turn at the probe's deadline saw the drain; 03697e0 samples once at the expected ACK time, and 6c0e3a9 again
  only once the pong is late, see the first entry above). `nanogram-idle-links`, 23fce2e / 6e75f66 / fc25d08 in one
  invocation, App Store code generation, 5 rounds, process wake-ups per minute, median (best), M4 host at load 2-6:
  online on 3g 32.2 (31.8) / 31.8 (30.6) / 66.2 (65.8), offline on 3g 3.4 (3.2) / 3.2 (3.0) / 7.8 (7.6), online on
  satellite 32.2 (31.4) / 32.2 (31.2) / 96.0 (95.0), connected workers on satellite 34.2 (33.6) / 34.4 (33.6) / 110.0
  (107.0); main-thread timer wake-ups on 3g 30.2 / 29.8 / 61.2 (3g's stalls make a few pongs late); packets and pings
  equal. `nanogram-idle` (23fce2e / 6e75f66): reactor polls, timer wake-ups, packets and pings identical in every steady
  round, the idle windows within the noise. Busy paths (`--suite nanogram`, 5 rounds): instructions within 0.3 % (A/A
  noise up to 1.1 %: latency 362.2 / 362.2 M, small 1M 35216 / 35306 M, media 512 KB 9882 / 9883 M, mixed 4960 / 4951
  M), packets equal. netsim terminates TCP on loopback, so its send queue drains at once and only the link model shows
  the real-link part.

- Hot path of the Rust core: less CPU for the same work, no protocol change (branch `nanogram/hotpath`).
  `bench/nanogram-perf.sh --candidate` against the baseline a54fb84, 5 rounds, median, Apple M4 at load
  22-48 (instructions are the stable column; CPU and cycles are mostly E-core runs here):
  1M small calls 33762 -> 20213 M instructions (-40%), 15819 -> 11717 M cycles, 5.11 -> 3.90 s CPU, 7.70 ->
  5.87 J; 100k small calls 3337 -> 1909 M (-43%), 0.51 -> 0.37 s; 1 GiB in 512 KB parts 6791 -> 5046 M cycles
  (-26%; -40% in an earlier run with more P-core time), 2.14 -> 1.64 s, 2.74 -> 1.90 J; 256 MiB in 128 KB parts
  1794 -> 1320 M cycles, 0.88 -> 0.59 J; mixed 3360 -> 2341 M cycles; 2000 sequential calls 390 -> 308 M
  instructions; gunzip -1.6 to -2.0% instructions per byte. Idle wake-ups, polls and packets unchanged
  (nanogram-idle, 40 s windows). Uploads (added 2026-12-03, RUST-X-01: the review of 2026-12-03 measured them in a
  scratch copy of the suite, now `nanogram/upload-512k` and `nanogram/upload-128k` in it, 1ed5567; 6 alternated
  rounds, paired, M4): 256 MiB in 512 KB parts, baseline -> this track, instructions -6.4%, cycles -9.0%, CPU -11.3%,
  peak footprint 24.1 -> 20.7 MB; 4a60403 alone -3.3% instructions, -3.0% cycles, -4.5% CPU; 0356924's encryption
  -6.7% cycles. 64 MiB in 128 KB parts, baseline -> this track: CPU -2.1% (better in only 3 of 6 rounds, so within
  the noise), energy -14.6%, wake-ups +31%.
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
    buffer; -31% instructions for small calls with logging off. Additive ABI, version stays 5. (The commit
    message's CPU 0.393 -> 0.311 s and cycles 1276 -> 1000 M, about -21%, overstate it: the review of
    2026-12-03 measured about -11% CPU and -13 to -14% cycles on small calls and no change on sequential
    calls; the instructions, -32% there, stand. RUST-HP-12; the pushed commit is not rewritten.)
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
  cost 75% more instructions than with it, 45% more than the streaming decoder; corrected 2026-12-03, RUST-ZL-11),
  and checks CRC-32 and size. The bounds are unchanged (declared size refused above the limit,
  capacity cut to the deflate bound, a longer stream cut at its declared size, failures charged to the packet
  budget). The zlib fallback (no gzip magic) grows its buffer up to one byte past the limit and treats a call that
  moves nothing as truncation. `mtproto-bench gzip`, `bench/nanogram-perf.sh --parts gzip --rounds 5`, baseline
  (fc25d081, miniz streaming) against this, instructions per unpacked byte (median of 5) and thread CPU µs per
  call (median): 3 KB messages 40.4 -> 22.7 (10.1 -> 6.1 µs), 18 KB 24.1 -> 11.6 (31.0 -> 17.9), 39 KB dialogs
  22.2 -> 10.7 (64.6 -> 41.7), 152 KB 21.0 -> 9.95 (264 -> 154), 381 KB 20.7 -> 9.7 (918 -> 367), 1.5 MB difference
  20.7 -> 9.5 (3739 -> 1697); 1.2 KB answer 68.4 -> 18.2 and a 300 KB language pack 21.8 -> 8.6 (side-by-side
  builds; each build decoded its own encoder's stream, and for 1.2 KB one was fixed-Huffman, the other dynamic: on the
  same dynamic stream the gain is 38%, review 2026-12-03, RUST-ZL-10; `gzip` now shares one packed input). Heap per call: 3 allocations, peak 67 KB lower at every size (75.5 -> 8.5 KB for 1.2 KB; no 32 KB
  BufReader, no window). Request compression (`gzip`, default level) comes out mixed (corrected by review
  2026-12-03, RUST-ZL-09; the earlier "0-16% fewer instructions, 5-15% more thread time" was wrong): libz against
  miniz_oxide +9.5% instructions at 1.2 KB, +1.4% at 3 KB, -16% at 18 KB, -8% at 256 B, thread time up to +19%
  (16 -> 18 µs at 1.2 KB). The owner accepted request compression through libz on these numbers (2026-12-03). Also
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
