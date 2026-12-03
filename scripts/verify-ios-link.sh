#!/bin/sh
# Checks a linked, unstripped Mach-O (e.g. TelegramUIFramework of a debug_sim_arm64 build) for the
# four properties the Bazel build of the Rust MTProto engine must keep. None of them is a build
# error when lost: the crates silently fall back to software crypto (~15x slower), std is
# duplicated, or a bundled zlib replaces the system's.
#   1. one copy of the Rust standard library (core, alloc, std), shared by every Rust library:
#      one crate hash each, and no non-generic std function defined twice (separately LTO-ed
#      archives each carry an internalized std under the same hashes, so only the second test sees
#      them; Nanogram links one archive, //third-party/nanogram-rust:nanogram_rust_archive);
#   2. ARMv8 AES instructions in the engine's AES code: AES-256-IGE has its own (crypto::aes_armv8,
#      always on aarch64), so the check that counts is AES-CTR's, which still runs the `aes` crate and
#      needs `--cfg aes_armv8` on it;
#   3. ARMv8 SHA-256 instructions in the `sha2` crate's compression (feature `asm`);
#   4. gzip_packed inflates with the system zlib: flate2 (or mtproto_core, where it is inlined) calls
#      `_inflate` through a stub, and the binary imports `_inflate` from libz instead of defining one
#      (libz-sys's build script, off in MODULE.bazel, would compile its bundled zlib when its probe fails).
# 2 and 3 look at instructions, not symbol names: at -Copt-level=3 the backends' `target_feature`
# functions are inlined into their callers (aes::armv8 into mtproto_core's AES-CTR,
# sha2::sha256::aarch64 into sha2::sha256::compress256), so their own symbols disappear.
# Check 3 cannot tell the engine's sha2 from wallet-engine's (both crates are named sha2); wallet-engine
# builds sha2 without `asm` today, so its compression has no SHA-256 instructions.
# Disassembling the whole binary takes a minute or two.
set -eu
BIN="${1:?usage: verify-ios-link.sh <Mach-O binary>}"
SYMS="$(mktemp)"
COUNTS="$(mktemp)"
trap 'rm -f "$SYMS" "$COUNTS"' EXIT
nm "$BIN" | awk '{print $NF}' | grep '^__R' > "$SYMS" || true
if [ ! -s "$SYMS" ]; then
    echo "FAIL: no Rust symbols in $BIN (stripped binary?)"
    exit 1
fi
status=0
for crate in 4core 5alloc 3std; do
    copies=$(grep -oE "Cs[0-9A-Za-z]{1,13}_${crate}[0-9]" "$SYMS" | sed -E 's/[0-9]$//' | sort -u | wc -l | tr -d ' ')
    if [ "$copies" = "1" ]; then
        echo "ok: one ${crate#?}"
    else
        echo "FAIL: $copies copies of ${crate#?}"
        status=1
    fi
done
# Non-generic std functions (v0 `_RNv` paths, not trait-method shims) defined more than once. Without
# LTO a few #[inline] ones are code-generated in each crate that calls them (3 measured with five
# archives, 2026-12-02); every separately LTO-ed archive adds its own copy of the rest (100 measured
# with five fat-LTO archives, 99 with three). One fat-LTO archive: 0.
dups=$(nm "$BIN" | awk '($2 == "t" || $2 == "T") && $3 ~ /^__RNv/ && $3 !~ /^__RNvY/ && $3 ~ /_3std/ { print $3 }' \
    | sort | uniq -d | wc -l | tr -d ' ')
if [ "$dups" -le 10 ]; then
    echo "ok: $dups std functions defined more than once"
else
    echo "FAIL: $dups std functions defined more than once (separately LTO-ed Rust archives?)"
    status=1
fi
# "<count> <instruction> <function>" for every AES / SHA-256 instruction, attributed to the function
# label that precedes it in the disassembly.
otool -arch arm64 -tV "$BIN" | awk '
    /^[^ \t0-9].*:$/ { current = $0; next }
    /\t(aese|aesd|sha256h|sha256h2)\./ { split($2, parts, "."); counts[parts[1] " " current]++ }
    /symbol stub for: _inflate$/ { counts["inflate " current]++ }
    END { for (key in counts) print counts[key], key }
' > "$COUNTS"
aes=$(grep -E ' (aese|aesd) .*12mtproto_core' "$COUNTS" | awk '{ sum += $1 } END { print sum + 0 }')
# AES-CTR (the obfuscated transports) is the `aes` crate's code inlined into mtproto_core's
# crypto::aes_ctr and transport functions; without `--cfg aes_armv8` it is the software fixslice there.
# The count goes by symbol names. With fat LTO, AesCtr::apply may also be inlined into a function of
# mtproto_engine (the connection's read and write paths), and then this counts 0 in AES-CTR with the cfg
# in place: a false FAIL, never a false ok. Before blaming the cfg, look for aese in symbols with
# 13mtproto_engine (`grep -E ' aese .*13mtproto_engine' "$COUNTS"` with the trap removed).
ctr=$(grep -E ' aese .*12mtproto_core.*(7aes_ctr|9transport)' "$COUNTS" | awk '{ sum += $1 } END { print sum + 0 }')
if [ "$aes" -gt 0 ] && [ "$ctr" -gt 0 ]; then
    echo "ok: $aes ARMv8 AES instructions in mtproto_core, $ctr of them in AES-CTR (the aes crate)"
else
    echo "FAIL: $aes aese/aesd in mtproto_core, $ctr in AES-CTR (is --cfg aes_armv8 applied to the aes crate?)"
    status=1
fi
sha=$(grep -E ' sha256h2? .*_4sha26sha256' "$COUNTS" | awk '{ sum += $1 } END { print sum + 0 }')
if [ "$sha" -gt 0 ]; then
    echo "ok: $sha ARMv8 SHA-256 instructions in sha2::sha256"
else
    echo "FAIL: no sha256h in sha2::sha256 (is the sha2 asm feature enabled?)"
    status=1
fi
inflate_calls=$(grep -E ' inflate .*(6flate2|12mtproto_core)' "$COUNTS" | awk '{ sum += $1 } END { print sum + 0 }')
inflate_symbol=$(nm -m "$BIN" | grep -E ' _inflate( \(from [^)]*\))?$' || true)
case "$inflate_symbol" in
    *"(__TEXT,"*)
        echo "FAIL: _inflate is defined in the binary, not imported from libz: $inflate_symbol"
        status=1
        ;;
    *"(from libz)"*)
        if [ "$inflate_calls" -gt 0 ]; then
            echo "ok: $inflate_calls calls from flate2 to the system libz's inflate"
        else
            echo "FAIL: flate2 does not call _inflate (is flate2 built with its zlib feature?)"
            status=1
        fi
        ;;
    "")
        echo "FAIL: no _inflate in the binary (is flate2 built with its zlib feature?)"
        status=1
        ;;
    *)
        echo "FAIL: _inflate does not come from libz: $inflate_symbol"
        status=1
        ;;
esac
exit $status
