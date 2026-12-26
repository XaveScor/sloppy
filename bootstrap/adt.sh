#!/bin/sh
# Recreate the transitional compiler from the last revision readable
# by the 0.18.0 release. Keep the input binary separate from the output.
set -eu
cd "$(dirname "$0")/.."
revision=c9df886652fc14e532779cf3b221e53118db9565e0522c3206d3b71d6000de3f
seed=${SLOPPY_STAGE0:?Set SLOPPY_STAGE0 to the Sloppy 0.18.0 executable}
case "$seed" in /*) ;; *) seed="$PWD/$seed" ;; esac
mkdir -p target
stage=$(mktemp -d "$PWD/target/adt-bootstrap.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
./astik export "$stage/source" --rev "$revision"
SLOPPY_STAGE0="$seed" SLOPPY_OUT="$stage/out" "$stage/source/bootstrap/llvm.sh"
mv "$stage/out/sloppy" bootstrap/sloppy
