#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
out="$PWD/target/astik"
sloppy=${SLOPPY:-"$PWD/target/release/sloppy"}
mkdir -p "$out/std"
cp std/*.sloppy std/*.c std/*.h libs/astik/native/* "$out/std/"
export SLOPPY_STD="$out/std"
"$sloppy" build libs/ebnf-generator/main.sloppy -o "$out/ebnf"
"$out/ebnf" spec/lexical.ebnf spec/grammar.ebnf -o "$out" --runtime libs/ebnf-generator/runtime
for name in ast syntax actions token lexer parser fmt; do cp "compiler/$name.sloppy" "$out/"; done
cp libs/astik/*.sloppy "$out/"
"$sloppy" build "$out/schema.sloppy" -o "$out/schema"
"$out/schema" > "$out/tree.sloppy"
"$out/schema" fields > "$out/fields"
"$sloppy" build "$out/main.sloppy" -o "$out/astik-local"
mkdir -p "$out/project"
cp libs/astik/project/*.py "$out/project/"
cp libs/astik/astik.sh "$out/astik"
chmod +x "$out/astik"
