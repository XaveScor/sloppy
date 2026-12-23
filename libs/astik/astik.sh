#!/bin/sh
set -eu
dir=$(dirname "$0")
if [ "${1:-}" = project ]; then
    shift
    exec python3 -I -B "$dir/project/cli.py" "$@"
fi
exec "$dir/astik-local" "$@"
