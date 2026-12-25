#!/bin/sh
# Build the LLVM compiler from a previous stable Sloppy.
set -eu
cd "$(dirname "$0")/.."
seed=${SLOPPY_STAGE0:-"$PWD/bootstrap/sloppy"}
out=${SLOPPY_OUT:-"$PWD/target/llvm"}
mkdir -p "$PWD/target"
stage=$(mktemp -d "$PWD/target/llvm-build.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$out" "$stage/src" "$stage/std" "$stage/replay"
export SLOPPY_STD="$stage/std"
cp std/*.sloppy std/*.c std/*.h bootstrap/compiler_host.* "$SLOPPY_STD/"
cp compiler/*.sloppy bootstrap/*.sloppy tools/cache_schema.sloppy tools/daemon.sloppy "$stage/src/"
# Preserve runtime bytes exactly. No dependency on a checkout at execution.
{
    echo 'module embedded;'
    # Namespace disk entries and live daemons by all compiler inputs.
    fingerprint=$(cksum compiler/*.sloppy bootstrap/*.sloppy bootstrap/*.c tools/*.sloppy \
        std/*.sloppy std/*.c std/*.h src/*.ll spec/*.ebnf libs/ebnf-generator/*.sloppy \
        libs/ebnf-generator/runtime/*.in Cargo.toml bootstrap/llvm.sh | cksum)
    printf 'pub fn identity()->bytes{return b"%s";}\n' "$fingerprint"
    for name in runtime async_runtime; do
        printf 'pub fn %s()->bytes{return b"' "$name"
        LC_ALL=C sed 's/\\/\\\\/g;s/"/\\"/g' "src/$name.ll" | awk '{printf "%s\\n",$0}'
        echo '";}'
    done
    sed -n 's/^version = "\([^"]*\)"/pub fn version()->bytes{return b"\1";}/p' Cargo.toml
    case $(uname -s) in Darwin) os=macos ;; Linux) os=linux ;; *) echo 'Unsupported bootstrap host' >&2; exit 1 ;; esac
    printf 'pub fn platform()->bytes{return b"%s";}\n' "$os"
} >"$stage/src/embedded.sloppy"

# This build also works in a clean tree with no Cargo output.
# The generators run once. Avoid spending time optimizing them.
generator() {
    "$1" build "$2" --no-cache --emit-llvm -o "$3.ll"
    clang -Wno-override-module -O0 "$3.ll" "$SLOPPY_STD"/errno.unix.c \
        "$SLOPPY_STD"/fs.unix.c "$SLOPPY_STD"/io.unix.c "$SLOPPY_STD"/process.unix.c -o "$3"
}
generate() {
    generator "$1" libs/ebnf-generator/main.sloppy "$2/ebnf"
    "$2/ebnf" spec/lexical.ebnf spec/grammar.ebnf -o "$2" --runtime libs/ebnf-generator/runtime
    generator "$1" "$stage/src/cache_schema.sloppy" "$2/schema"
    "$2/schema" >"$2/codec.sloppy"
}
compile() {
    "$1" build "$stage/src/main.sloppy" --no-cache --emit-llvm -o "$stage/$2.ll"
    if [ "$2" = third ]; then cmp "$stage/second.ll" "$stage/third.ll"; fi
    clang -Wno-override-module "$3" -fno-inline-functions "$stage/$2.ll" \
        "$SLOPPY_STD"/compiler_host.unix.c "$SLOPPY_STD"/errno.unix.c \
        "$SLOPPY_STD"/fs.unix.c "$SLOPPY_STD"/io.unix.c "$SLOPPY_STD"/process.unix.c \
        "$SLOPPY_STD"/time.unix.c "$SLOPPY_STD"/net.unix.c -o "$stage/$2"
}
generate "$seed" "$stage/src"
compile "$seed" first -O0
compile "$stage/first" second -O0
generate "$stage/second" "$stage/replay"
for file in dfa peg generated codec; do
    cmp "$stage/src/$file.sloppy" "$stage/replay/$file.sloppy"
    cp "$stage/replay/$file.sloppy" "$stage/src/"
done
compile "$stage/second" third -O1
if [ ! -e "$out/std" ]; then ln -s "$PWD/std" "$out/std"; fi
if [ -n "${SLOPPY_OUT:-}" ]; then
    cp "$stage/replay/"*.sloppy "$stage/replay/ebnf" "$out/"
fi
mv "$stage/third" "$out/sloppy"
"$out/sloppy" --version
