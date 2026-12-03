# mtproto-engine (Nanogram fork) changelog

Branch `nanogram` of klaipher/mtproto-engine, shared by Nanogram for iOS and Nanogram for macOS. Base: Telegram's
39ca2bc4. Newest first. Fork-only commits; entries for new work go on top under `## Unreleased`, then are moved under
their date when the app repositories pin them. What differs from upstream: [NANOGRAM-CHANGES.md](NANOGRAM-CHANGES.md).

## Unreleased

- Idle wake-ups (`docs/protocol-coverage.md` §18, W01-W04; 98e2521, 3d17648, 53c73c6, 3c6f736, f1b5e2d, 3193330,
  9e060e4). An idle engine's reactor threads wake only for work that is due: usage reports ride on turns the thread
  is awake for (W01; was a wake-up 2 s after every pong and small answer); a thread without an open connection
  sleeps until its nearest deadline or a command (W02; was every 60 s); the probe samples the kernel send queue on a
  timer only while 16 KB or more may drain a little at a time, a later sample's change dated where the timer would
  have seen it (W03; was every 0.25 s until each pong); an idle session sends a ping or acks due within the last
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
  (9e060e4); W03 first dated a late-seen drain when it was seen, so a server whose kernel takes the bytes and never
  answers was cut a probe timeout late (`engine::a_waiting_racer_takes_over_when_the_silent_primary_is_given_up`,
  3193330). netsim terminates TCP on loopback, so the send queue drains at once there; on a real link a ping's bytes
  stay queued until the TCP ACK, which W03 handles the same way (by size, not by drain).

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
