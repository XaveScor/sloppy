#!/bin/sh
# Rebuild with the previous stable compiler and run the full integration suite.
set -eu
cd "$(dirname "$0")/.."
unset SLOPPY_STD SLOPPY_CACHE_DIR
export SLOPPY_OUT="$PWD/target/llvm"
./bootstrap/llvm.sh --verify
exec "$SLOPPY_OUT/sloppy" test tests/cli --no-cache
