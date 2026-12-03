#!/bin/sh
# Nanogram's performance baseline for the Rust MTProto engine. Every optimisation track reruns this
# script, unchanged, against its own checkout, so all numbers are comparable.
#
#   bench/nanogram-perf.sh [--rounds N] [--parts cpu,idle,gzip,profile] [--candidate DIR | --candidate-bin PATH | --aa]
#                          [--only NAME] [--duration SECONDS] [--jobs N] [--profile nanogram-ios|nanogram-ios-nolto]
#                          [--toolchain 1.99.1] [--out DIR]
#
# Builds:   this checkout ("a") and, with --candidate, another mtproto-engine checkout ("b", e.g. a worktree
#           with your change, branched from one that has this script), with the iOS App Store build's code
#           generation: rustc 1.99.1 (MODULE.bazel), opt-level 3, codegen-units 1, panic abort, fat LTO
#           (Make.py release: rules_rust lto=fat reaches every rust_static_library), -Ctarget-cpu=apple-a12
#           (.bazelrc) and --cfg aes_armv8 (MODULE.bazel annotation; sha2 asm comes from Cargo on aarch64).
#           Binaries are copied to OUT/bin so a rebuild during the run changes nothing. --aa runs a copy of
#           "a" as "b": the noise floor of every metric on this host today.
# Parts:    cpu      mtproto-bench run --suite nanogram (latency 2000 sequential calls, small 100k and 1M calls
#                    with 128 in flight, media 1 GB in 512 KB parts and 256 MB in 128 KB parts over 4 worker
#                    sessions x 3 in flight, uploads 256 MB in 512 KB parts and 64 MB in 128 KB parts the same
#                    way, mixed = media 512 MB + 50 calls/s on the main session); rounds run one at a time, the
#                    builds' order alternating (a b, b a, ...).
#           idle     mtproto-bench run --suite nanogram-idle: main session online/offline plus 4 worker sessions
#                    set up as the app sets them up (idle disconnect after 60 s) or kept connected, 300 s quiet
#                    after one call each; steady = one call every 5 s for 180 s, online and offline. Per-thread
#                    poll() wake-ups and packets come from the engine's `bench-stats` counters. Rounds run
#                    --jobs at a time (they sleep).
#           gzip     mtproto-bench gzip: gzip_packed decode of synthesized TL (messages, dialogs 50-500 KB,
#                    a 2 MB difference) through the engine's gunzip, a raw one-shot inflate and CRC-32 alone.
#           profile  `sample` (1 ms) of the client during 1M small calls and an 8 GB download; top-of-stack
#                    functions with their share of the busy samples in OUT/profile-*.top.txt.
# Numbers:  CPU s = user+sys of the client process (wait4). Instructions, cycles, P-core share, wake-ups
#           and the kernel's energy estimate come from proc_pid_rusage(RUSAGE_INFO_V6) of the client; on a
#           loaded host compare instructions first (they hardly move with load), then CPU s. Each cell is
#           median (best) over the rounds. Host caveats: an M-series Mac is not an A13-A18 phone (wider
#           cores, bigger caches, other frequencies), loopback has no radio, and other processes on the host
#           move CPU time and wake-ups; judge a change by A/B in one invocation, never against old numbers.
set -eu

ENGINE_DIR=$(cd "$(dirname "$0")/.." && pwd)
ROUNDS=5
PARTS=cpu,idle,gzip
CANDIDATE=""
CANDIDATE_BIN=""
AA=0
ONLY=""
DURATION=""
JOBS=10
PROFILE=nanogram-ios
TOOLCHAIN=1.99.1
OUT=""
while [ $# -gt 0 ]; do
    case "$1" in
        --rounds) ROUNDS=$2; shift 2 ;;
        --parts) PARTS=$2; shift 2 ;;
        --candidate) CANDIDATE=$(cd "$2" && pwd); shift 2 ;;
        --candidate-bin) CANDIDATE_BIN=$2; shift 2 ;;
        --aa) AA=1; shift ;;
        --only) ONLY=$2; shift 2 ;;
        --duration) DURATION=$2; shift 2 ;;
        --jobs) JOBS=$2; shift 2 ;;
        --profile) PROFILE=$2; shift 2 ;;
        --toolchain) TOOLCHAIN=$2; shift 2 ;;
        --out) OUT=$2; shift 2 ;;
        -h|--help) sed -n '2,40p' "$0"; exit 0 ;;
        *) echo "unknown argument $1" >&2; exit 2 ;;
    esac
done

for dir in /opt/homebrew/opt/rustup/bin "$HOME/.cargo/bin"; do
    [ -d "$dir" ] && PATH="$dir:$PATH"
done
export PATH

[ -n "$OUT" ] || OUT="$ENGINE_DIR/target/nanogram-perf/results/$(date +%Y%m%d-%H%M%S)"
mkdir -p "$OUT/bin"
OUT=$(cd "$OUT" && pwd)

# build DIR: builds DIR's mtproto-bench with the App Store code generation, prints the binary's path.
build() {
    (
        cd "$1"
        RUSTFLAGS="--cfg aes_armv8 -Ctarget-cpu=apple-a12" CARGO_TARGET_DIR="$1/target/nanogram-perf" \
            cargo "+$TOOLCHAIN" build --locked --profile "$PROFILE" -p mtproto-bench --target aarch64-apple-darwin >&2
    )
    echo "$1/target/nanogram-perf/aarch64-apple-darwin/$PROFILE/mtproto-bench"
}

cp "$(build "$ENGINE_DIR")" "$OUT/bin/a"
CLIENTS="--client a=$OUT/bin/a"
if [ -n "$CANDIDATE" ]; then
    cp "$(build "$CANDIDATE")" "$OUT/bin/b"
elif [ -n "$CANDIDATE_BIN" ]; then
    cp "$CANDIDATE_BIN" "$OUT/bin/b"
elif [ "$AA" = 1 ]; then
    cp "$OUT/bin/a" "$OUT/bin/b"
fi
[ -f "$OUT/bin/b" ] && CLIENTS="$CLIENTS --client b=$OUT/bin/b"
A="$OUT/bin/a"

{
    echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "a: $ENGINE_DIR $(git -C "$ENGINE_DIR" rev-parse HEAD 2>/dev/null || echo '?')$(git -C "$ENGINE_DIR" diff --quiet 2>/dev/null || echo ' (dirty)')"
    [ -n "$CANDIDATE" ] && echo "b: $CANDIDATE $(git -C "$CANDIDATE" rev-parse HEAD 2>/dev/null || echo '?')$(git -C "$CANDIDATE" diff --quiet 2>/dev/null || echo ' (dirty)')"
    [ -n "$CANDIDATE_BIN" ] && echo "b: $CANDIDATE_BIN"
    [ "$AA" = 1 ] && echo "b: copy of a (A/A)"
    echo "rustc: $(rustc "+$TOOLCHAIN" --version)  profile: $PROFILE  RUSTFLAGS: --cfg aes_armv8 -Ctarget-cpu=apple-a12"
    echo "host: $(sysctl -n machdep.cpu.brand_string) $(sysctl -n hw.ncpu) cores, macOS $(sw_vers -productVersion)"
    echo "load at start: $(sysctl -n vm.loadavg)"
    echo "rounds: $ROUNDS  parts: $PARTS"
} > "$OUT/env.txt"
cat "$OUT/env.txt"

ONLY_ARG=""
[ -n "$ONLY" ] && ONLY_ARG="--only $ONLY"
DURATION_ARG=""
[ -n "$DURATION" ] && DURATION_ARG="--duration $DURATION"

case ",$PARTS," in *,cpu,*)
    echo "== cpu: nanogram suite, $ROUNDS rounds" >&2
    # shellcheck disable=SC2086
    "$A" run --suite nanogram --repeat "$ROUNDS" $CLIENTS $ONLY_ARG --out "$OUT/cpu" > /dev/null 2> "$OUT/cpu.log"
    sed -n '/^Median/,$p' "$OUT/cpu.md"
;; esac

case ",$PARTS," in *,idle,*)
    echo "== idle: nanogram-idle suite, $ROUNDS rounds, $JOBS at a time" >&2
    # shellcheck disable=SC2086
    "$A" run --suite nanogram-idle --repeat "$ROUNDS" --jobs "$JOBS" $CLIENTS $ONLY_ARG $DURATION_ARG \
        --out "$OUT/idle" > /dev/null 2> "$OUT/idle.log"
    sed -n '/^Median/,$p' "$OUT/idle.md"
;; esac

case ",$PARTS," in *,gzip,*)
    echo "== gzip: $ROUNDS rounds" >&2
    # shellcheck disable=SC2086
    "$A" gzip --rounds "$ROUNDS" $CLIENTS --out "$OUT/gzip" > /dev/null 2> "$OUT/gzip.log"
    cat "$OUT/gzip.md"
;; esac

# top SAMPLE_FILE: the top-of-stack functions of a `sample` report and their share of the samples
# that were not waiting (kevent, condition variables, semaphores, sleeps, Mach messages).
top() {
    awk '
        /^Sort by top of stack/ { on = 1; next }
        on && /^Binary Images/ { on = 0 }
        on && NF >= 2 && $NF ~ /^[0-9]+$/ {
            count = $NF
            line = $0
            sub(/[ \t]+[0-9]+$/, "", line)
            sub(/^[ \t]+/, "", line)
            total += count
            if (line ~ /(kevent|__psynch_cvwait|__semwait_signal|semaphore_wait|mach_msg2_trap|__workq_kernreturn|__select|__ulock_wait|__psynch_mutexwait|nanosleep|__sigsuspend)/) {
                waiting += count
                next
            }
            busy += count
            names[++n] = line
            counts[n] = count
        }
        END {
            printf "samples: %d, waiting: %d, busy: %d\n", total, waiting, busy
            for (i = 1; i <= n && i <= 40; i++) printf "%6.2f%%  %7d  %s\n", 100 * counts[i] / busy, counts[i], names[i]
        }
    ' "$1"
}

case ",$PARTS," in *,profile,*)
    for scenario in small media; do
        echo "== profile: $scenario" >&2
        MTPROTO_BENCH_START_DELAY=3 "$A" run --suite nanogram-profile --only "nanogram-profile/$scenario" \
            --client "a=$A" --out "$OUT/profile-$scenario" > /dev/null 2> "$OUT/profile-$scenario.log" &
        orchestrator=$!
        pid=""
        while [ -z "$pid" ]; do
            sleep 0.2
            pid=$(pgrep -f "^$A client" | head -1 || true)
        done
        sleep 3
        sample "$pid" 10 1 -mayDie -file "$OUT/profile-$scenario.sample.txt" > /dev/null 2>&1 || true
        wait "$orchestrator"
        top "$OUT/profile-$scenario.sample.txt" > "$OUT/profile-$scenario.top.txt"
        echo "-- $scenario (sample of the client, 10 s at 1 ms)"
        head -26 "$OUT/profile-$scenario.top.txt"
    done
;; esac

echo "results: $OUT"
