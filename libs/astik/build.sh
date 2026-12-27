#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
out="$PWD/target/astik"
sloppy=${SLOPPY:-"$PWD/target/llvm/sloppy"}
mkdir -p "$out/std"
cp std/*.sloppy std/*.c std/*.h libs/sqlite/* libs/zlib/* "$out/std/"
cp -R std/map std/collections "$out/std/"
export SLOPPY_STD="$out/std"
"$sloppy" build libs/ebnf-generator/main.sloppy -o "$out/ebnf"
"$out/ebnf" spec/lexical.ebnf spec/grammar.ebnf -o "$out" --runtime libs/ebnf-generator/runtime
for name in ast syntax actions token lexer parser printer fmt; do cp "compiler/$name.sloppy" "$out/"; done
cp libs/astik/*.sloppy libs/sha256/sha256.sloppy "$out/"
"$sloppy" build "$out/schema.sloppy" -o "$out/schema"
"$out/schema" > "$out/tree.sloppy"
"$out/schema" version > "$out/version.sloppy"
"$sloppy" build "$out/main.sloppy" -o "$out/astik.bin"
mv "$out/astik.bin" "$out/astik"
