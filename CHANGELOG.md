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
