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

### Idle wake-ups (2026-12-03)
- What: an idle engine's reactor threads wake only for work that is due (`docs/protocol-coverage.md` §18). W01: data
  usage rides on turns the thread is awake for anyway; a session wakes up just to report it only for its first report,
  16 KB or more, or another interface kind than the last report named, 60 s at most (was: 2 s after every ping and
  small answer). W02: a thread without an open connection sleeps until its nearest deadline or a command (was: every
  60 s); with one open it keeps the 60 s cap. W03: while a ping waits, the probe samples the kernel send queue every
  0.25 s until it has drained, from the start for 16 KB or more and for less only once the pong is late by the
  measured round trips (was: from the ping until every pong); a change is dated when a sample sees it, so L08 still
  waits a probe timeout after the drain. W04: on a turn its thread is awake for, an idle session (no answer awaited, nothing read in that
  turn) sends its ping once one may go and it is due within the last quarter of its interval, and its acks once due
  within a quarter of `ACK_DELAY`. Bench suite `nanogram-idle-links` (the idle scenarios on the 3g and satellite links).
- Why: the owner (2026-12-02): measure everything, enable every optimisation; every wake-up takes the CPU out of
  idle, and idle time is most of an app's life. Numbers: CHANGELOG.md.
- Where: `crates/mtproto-engine/src/worker.rs` (`poll_wait`, `next_wait`, `shrink`), `session_runtime.rs`
  (`usage_deadline`, `holds_link`, the early-send block before `flush_output` in `drive`), `session_http.rs`
  (`pending_usage`), `crates/mtproto-core/src/session/mod.rs` (`next_backlog_sample_at` and `pong_late_after`
  in `poll_timeout`, `BACKLOG_SAMPLE_MIN_BYTES`, `sends_early`, `send_early`, `EARLY_SEND_SHARE`), `crates/mtproto-bench/src/orchestrator.rs`, README "Threading",
  `docs/protocol-coverage.md` §18.
- Upstream: candidate, no protocol change (W04 only ever moves a ping earlier). Offer W01-W03 first.
- Sync: keep the tests named in §18. On conflicts keep `poll_wait`'s rule in `Worker::run` (the cap only with an open
  link), `usage_deadline` in both `next_deadline`s, `next_backlog_sample_at` in `Session::poll_timeout` (and
  `note_outbound_backlog` dating a change at `now`: an earlier date cuts slow live links, see the 2026-12-03 review
  in CHANGELOG.md), and the early-send block in `drive`. A change to `probe_timeout` moves when W03 starts sampling
  (`pong_late_after` is its round-trip part). A change to `may_ping`/`ping_due_at` changes what W04 sends early: rerun
  `what_is_due_soon_goes_out_early_on_a_turn_the_thread_is_awake_for` and `--suite nanogram-idle`.
