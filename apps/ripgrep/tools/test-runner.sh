#!/bin/sh
set -eu

# Cargo versions differ in where they place the test executable. Find the
# profile directory from either the traditional deps or the build layout.
dir=$(dirname "$1")
while [ "$dir" != / ] && [ "$(basename "$dir")" != build ] && [ "$(basename "$dir")" != deps ]; do
    dir=$(dirname "$dir")
done
case "$(basename "$dir")" in
    build|deps) rg="$(cd "$(dirname "$dir")" && pwd)/rg" ;;
    *) echo "cannot locate Cargo profile directory for $1" >&2; exit 1 ;;
esac
test -x "$rg" || { echo "missing Sloppy binary: $rg" >&2; exit 1; }
export CARGO_BIN_EXE_rg="$rg"
exec "$@"
