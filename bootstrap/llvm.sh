#!/bin/sh
# One cold build by default. --verify also checks the bootstrap fixed point.
set -eu
cd "$(dirname "$0")/.."
if [ "$#" -gt 1 ] || { [ "$#" -eq 1 ] && [ "$1" != --verify ]; }; then
    echo 'usage: bootstrap/llvm.sh [--verify]' >&2
    exit 2
fi
seed=${SLOPPY_STAGE0:-"$PWD/bootstrap/sloppy"}
out=${SLOPPY_OUT:-"$PWD/target/llvm"}
mkdir -p "$PWD/target"
stage=$(mktemp -d "$PWD/target/llvm-build.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$out/generated" "$stage/src" "$stage/std" "$stage/replay"
export SLOPPY_STD="$stage/std"
cp std/*.sloppy std/*.c std/*.h bootstrap/compiler_host.* "$SLOPPY_STD/"
cp -R std/map std/collections "$SLOPPY_STD/"
cp compiler/*.sloppy bootstrap/*.sloppy tools/cache_schema.sloppy tools/daemon.sloppy "$stage/src/"
# Preserve runtime bytes exactly. No dependency on a checkout at execution.
{
    echo 'module embedded;'
    # Namespace disk entries and live daemons by all compiler inputs.
    # Tests and benchmarks are separate programs, never compiler inputs.
    compiler_checksums() {
        for input in "$@"; do
            shift
            case "$input" in
                *.bench.sloppy|*.test.sloppy|*.bench.*.c|*.test.*.c) continue ;;
            esac
            set -- "$@" "$input"
        done
        cksum "$@"
    }
    fingerprint=$(compiler_checksums compiler/*.sloppy bootstrap/*.sloppy bootstrap/*.c tools/*.sloppy \
        std/*.sloppy std/map/*.sloppy std/collections/*.sloppy std/*.c std/*.h src/*.ll spec/*.ebnf spec/guide.md libs/ebnf-generator/*.sloppy \
        libs/ebnf-generator/runtime/*.in VERSION bootstrap/llvm.sh | cksum)
    printf 'pub fn identity()->bytes{return b"%s";}\n' "$fingerprint"
    for name in runtime async_runtime; do
        printf 'pub fn %s()->bytes{return b"' "$name"
        LC_ALL=C sed 's/\\/\\\\/g;s/"/\\"/g' "src/$name.ll" | awk '{printf "%s\\n",$0}'
        echo '";}'
    done
    printf 'pub fn version()->bytes{return b"%s";}\n' "$(cat VERSION)"
    case $(uname -s) in Darwin) os=macos ;; Linux) os=linux ;; *) echo 'Unsupported bootstrap host' >&2; exit 1 ;; esac
    printf 'pub fn platform()->bytes{return b"%s";}\n' "$os"
} >"$stage/src/embedded.sloppy"

# The generators run once. Avoid spending time optimizing them.
generator() {
    "$1" build "$2" --no-cache --emit-llvm -o "$3.ll"
    clang -Wno-override-module -O0 "$3.ll" "$SLOPPY_STD"/errno.unix.c \
        "$SLOPPY_STD"/fs.unix.c "$SLOPPY_STD"/io.unix.c "$SLOPPY_STD"/process.unix.c -o "$3"
}
generate() {
    generator "$1" libs/ebnf-generator/main.sloppy "$2/ebnf"
    "$2/ebnf" spec/lexical.ebnf spec/grammar.ebnf -o "$2" --runtime libs/ebnf-generator/runtime
    cp tools/guide.sloppy libs/ebnf-generator/grammar.sloppy "$2/"
    generator "$1" "$2/guide.sloppy" "$2/guide"
    "$2/guide" >"$2/syntax_guide.sloppy"
    generator "$1" "$stage/src/cache_schema.sloppy" "$2/schema"
    "$2/schema" >"$2/codec.sloppy"
}
emit() {
    "$1" build "$stage/src/main.sloppy" --no-cache --emit-llvm -o "$stage/$2.ll"
}
native() {
    clang -Wno-override-module "$@" \
        "$SLOPPY_STD"/compiler_host.unix.c "$SLOPPY_STD"/errno.unix.c \
        "$SLOPPY_STD"/fs.unix.c "$SLOPPY_STD"/io.unix.c "$SLOPPY_STD"/process.unix.c \
        "$SLOPPY_STD"/time.unix.c "$SLOPPY_STD"/net.unix.c
}
# Reap every worker before cleanup, even if an earlier job failed.
wait_all() {
    failed=0
    for pid do wait "$pid" || failed=1; done
    [ "$failed" = 0 ]
}
parallel_build() {
    input=$1
    level=$2
    # Optimize the small, frequently called runtime while the other jobs
    # lower independent groups of functions without expensive optimizations.
    # Bound the number of Clang processes and copies of the shared IR.
    jobs=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)
    set -- "$stage/runtime.ll" "$stage/part1.ll"
    while [ "$#" -lt "$jobs" ] && [ "$#" -lt 9 ]; do
        set -- "$@" "$stage/part$#.ll"
    done
    "$stage/partition" "$stage/$input.ll" "$@"
    pids=
    opt=-O1
    for file do
        clang -Wno-override-module "$opt" -c "$file" -o "${file%.ll}.o" &
        pids="$pids $!"
        opt=$level
    done
    wait_all $pids
    native -O0 "$stage"/*.o -o "$stage/$input"
}
generator "$seed" tools/partition.sloppy "$stage/partition" &
partition_pid=$!
generate "$seed" "$stage/src" &
wait_all "$partition_pid" "$!"
emit "$seed" first
parallel_build first -O0
result=first
generated="$stage/src"
if [ "${1:-}" = --verify ]; then
    emit "$stage/first" second
    native -O0 -fno-inline-functions "$stage/second.ll" -o "$stage/second"
    generate "$stage/second" "$stage/replay"
    for file in dfa peg generated syntax_guide codec; do
        cmp "$stage/src/$file.sloppy" "$stage/replay/$file.sloppy"
        cp "$stage/replay/$file.sloppy" "$stage/src/"
    done
    emit "$stage/second" third
    cmp "$stage/second.ll" "$stage/third.ll"
    parallel_build third -O1
    result=third
    generated="$stage/replay"
fi
"$stage/$result" --version
if [ ! -e "$out/std" ]; then ln -s "$PWD/std" "$out/std"; fi
# The Sloppy integration suites replay the grammar and schema generators.
for file in dfa.sloppy peg.sloppy generated.sloppy codec.sloppy ebnf; do
    cp "$generated/$file" "$out/generated/"
done
mv "$stage/$result" "$out/sloppy"
