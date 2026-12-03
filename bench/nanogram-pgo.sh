#!/bin/sh
# Profile-guided optimisation of the engine, measured with the Nanogram baseline. Cargo only: the result is NOT
# applicable to the app's Bazel build (see "Bazel" below), so this script measures what PGO would buy; it changes no
# build.
#
#   bench/nanogram-pgo.sh [--train-suite quick|nanogram|nanogram-profile] [--rounds N] [--parts cpu,gzip]
#                         [--toolchain 1.99.1] [--out DIR]
#
# Steps: 1. builds mtproto-bench with the App Store code generation (as nanogram-perf.sh) plus -Cprofile-generate;
#        2. runs `run --suite TRAIN` with a plain build as the orchestrator and the instrumented one as the only
#           client, so only the client's engine is profiled (the fake server is in the orchestrator);
#        3. merges the raw profile with the toolchain's own llvm-profdata (rustup component llvm-tools; Xcode's
#           cannot read rustc's format) and replaces counters above 2^40 with the function's largest plausible one
#           (every quick-suite run gave one corrupt counter, 1.07e15 in num_bigint's div_rem_core; one such counter
#           makes every other function look cold);
#        4. builds again with -Cprofile-use (the profile's file name carries its hash: Cargo does not track the
#           file, so a new profile under an old name would silently keep the old binary);
#        5. bench/nanogram-perf.sh --candidate-bin <that build> --parts PARTS.
# C code: cc-rs forwards -Cprofile-generate/-use to clang, and ring's C objects then carry Apple clang's profile
# format next to rustc's ("LLVM Profile Error: Runtime and instrumentation version mismatch", no profile written).
# CFLAGS turn that off; only Rust is profiled.
#
# Measured 2026-12-02 (M4, rustc 1.99.1, 5 rounds, median): trained on `nanogram` itself (upper bound) small calls
# -7 to -8% instructions and cycles, media and latency within noise; trained on `quick` (other workloads) -2%
# instructions, cycles within noise.
#
# Bazel: a profile is keyed by symbol names, and Rust symbol names carry each crate's hash, which comes from
# -Cmetadata. Cargo and rules_rust pass different -Cmetadata (rules_rust: a hash of the target label and crate root),
# so a Cargo-collected profile matches nothing in the Bazel-built crates: the same profile applied to crates built
# with one extra -Cmetadata gave 2327 "no profile data available" warnings (807 in mtproto_core) and the baseline's
# instruction count. A usable profile has to come from a Bazel-built instrumented binary of the same targets, and it
# goes stale with every change of the profiled code (functions whose control flow changed lose their profile) and
# with every toolchain (the format follows rustc's LLVM).
set -eu

ENGINE_DIR=$(cd "$(dirname "$0")/.." && pwd)
TRAIN=quick
ROUNDS=5
PARTS=cpu,gzip
TOOLCHAIN=1.99.1
OUT=""
while [ $# -gt 0 ]; do
    case "$1" in
        --train-suite) TRAIN=$2; shift 2 ;;
        --rounds) ROUNDS=$2; shift 2 ;;
        --parts) PARTS=$2; shift 2 ;;
        --toolchain) TOOLCHAIN=$2; shift 2 ;;
        --out) OUT=$2; shift 2 ;;
        -h|--help) sed -n '2,35p' "$0"; exit 0 ;;
        *) echo "unknown argument $1" >&2; exit 2 ;;
    esac
done

for dir in /opt/homebrew/opt/rustup/bin "$HOME/.cargo/bin"; do
    [ -d "$dir" ] && PATH="$dir:$PATH"
done
export PATH

[ -n "$OUT" ] || OUT="$ENGINE_DIR/target/nanogram-perf/results/pgo-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$OUT/raw"
OUT=$(cd "$OUT" && pwd)
PROFDATA="$(rustc "+$TOOLCHAIN" --print sysroot)/lib/rustlib/aarch64-apple-darwin/bin/llvm-profdata"
[ -x "$PROFDATA" ] || { echo "no $PROFDATA: rustup component add llvm-tools --toolchain $TOOLCHAIN" >&2; exit 1; }
FLAGS="--cfg aes_armv8 -Ctarget-cpu=apple-a12"

# build NAME EXTRA_RUSTFLAGS: the bench with the App Store code generation plus EXTRA, copied to OUT/NAME.
build() {
    (
        cd "$ENGINE_DIR"
        CFLAGS="-fno-profile-generate -fno-profile-instr-generate -fno-profile-instr-use" \
            RUSTFLAGS="$FLAGS $2" CARGO_TARGET_DIR="$ENGINE_DIR/target/nanogram-pgo/$1" \
            cargo "+$TOOLCHAIN" build --locked --profile nanogram-ios -p mtproto-bench --target aarch64-apple-darwin >&2
    )
    cp "$ENGINE_DIR/target/nanogram-pgo/$1/aarch64-apple-darwin/nanogram-ios/mtproto-bench" "$OUT/$1"
}

build plain ""
build instrumented "-Cprofile-generate=$OUT/raw"
echo "== training: run --suite $TRAIN" >&2
(cd "$OUT" && "$OUT/plain" run --suite "$TRAIN" --client "pgo=$OUT/instrumented" --out "$OUT/train" > /dev/null 2> "$OUT/train.log")
"$PROFDATA" merge --text -o "$OUT/merged.proftext" "$OUT"/raw/*.profraw
# A counter above 2^40 cannot be real in a run of minutes: replace it with the largest plausible counter of the same
# function (a function's lines run from its name to the next blank line; the line after "# Func Hash:" is a hash).
python3 -I - "$OUT/merged.proftext" "$OUT/capped.proftext" <<'PY'
import sys
lines = open(sys.argv[1]).read().split('\n')
out, capped = [], 0
def flush(block):
    global capped
    nums = [i for i, l in enumerate(block) if l.isdigit() and i > 0 and block[i - 1] != '# Func Hash:']
    sane = [int(block[i]) for i in nums if int(block[i]) <= 1 << 40]
    for i in nums:
        if int(block[i]) > 1 << 40:
            block[i] = str(max(sane, default=0))
            capped += 1
    out.extend(block)
block = []
for l in lines:
    block.append(l)
    if l == '':
        flush(block)
        block = []
flush(block)
open(sys.argv[2], 'w').write('\n'.join(out))
print(f'implausible counters replaced: {capped}', file=sys.stderr)
PY
"$PROFDATA" merge -o "$OUT/merged.profdata" "$OUT/capped.proftext"
HASH=$(shasum -a 256 "$OUT/merged.profdata" | cut -c1-12)
cp "$OUT/merged.profdata" "$OUT/pgo-$HASH.profdata"
"$PROFDATA" show --topn=8 "$OUT/pgo-$HASH.profdata" | tail -9 >&2
build pgo "-Cprofile-use=$OUT/pgo-$HASH.profdata"
"$ENGINE_DIR/bench/nanogram-perf.sh" --candidate-bin "$OUT/pgo" --rounds "$ROUNDS" --parts "$PARTS" \
    --toolchain "$TOOLCHAIN" --out "$OUT/ab"
