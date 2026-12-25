#!/bin/sh
# Run after bootstrap/llvm.sh, from any working directory.
set -eu
cd "$(dirname "$0")/.."
compiler="$PWD/target/llvm/sloppy"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/sloppy-native.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
unset SLOPPY_STD
mkdir "$tmp/bin"
for tool in cargo rustc; do
    printf '%s\n' '#!/bin/sh' 'echo "$0" >>"$FORBIDDEN_LOG"' 'exit 99' >"$tmp/bin/$tool"
    chmod +x "$tmp/bin/$tool"
done
export FORBIDDEN_LOG="$tmp/invoked" PATH="$tmp/bin:$PATH"
test "$("$compiler" run examples/bytes.sloppy -- Ada)" = 'Hello, Ada!'
"$compiler" test examples/contracts.sloppy
"$compiler" test tests/check/ffi.sloppy
"$compiler" test tests/check/cli.sloppy
"$compiler" test tests/check/constraints.sloppy
"$compiler" test tests/check/generics.sloppy
"$compiler" fmt --check examples/bytes.sloppy
cd "$tmp"
mkdir pkg std
# An acyclic expansion can legitimately consume the full predicate budget.
awk 'BEGIN {
    for (i=0; i<254; i++) printf "pure fn p%d()->bool{return p%d();}\n", i, i+1
    print "pure fn p254()->bool{return true;}"
    print "type T=x:int64 satisfies p0();"
}' >deep.sloppy
"$compiler" check deep.sloppy
cat >pkg/value.sloppy <<'SLOPPY'
module value;
pub fn answer() -> uint8 {
    return 42;
}
SLOPPY
cat >app.sloppy <<'SLOPPY'
import pkg.value;
import std.io;
fn main() -> uint8 {
    try io.println("from Sloppy") match { (_: io.WriteError) => return 1, };
    return value.answer();
}
SLOPPY
# This working directory cannot supply a trusted std.io.
echo 'broken' >std/io.sloppy
test "$("$compiler" check app.sloppy --json)" = '[]'
"$compiler" daemon status | grep -q '^running pid '
test "$(printf 'check\r\ncheck' | "$compiler" session app.sloppy --cache-stats 2>stats)" = '[]
[]'
grep -q 'analyses 1, hits 1' stats
export SLOPPY_CACHE_DIR="$tmp/disk"
"$compiler" check app.sloppy --no-daemon
"$compiler" check app.sloppy --no-daemon --cache-stats 2>stats
grep -q 'cache: parsed 0/' stats
"$compiler" inspect app.sloppy | grep -q '"name":"pkg.value.answer"'
"$compiler" type app.sloppy main --json | grep -q '"return":"uint8"'
"$compiler" build app.sloppy --emit-llvm -o - >stdout.ll
"$compiler" build app.sloppy --emit-llvm -o app.ll
cmp stdout.ll app.ll
"$compiler" build app.sloppy -o 'a program'
code=0
'./a program' >message || code=$?
test "$code" = 42 && test "$(cat message)" = 'from Sloppy' || exit 1
echo 'fn main()->uint8 {return false;}' >bad.sloppy
code=0
"$compiler" check bad.sloppy --json >bad.json || code=$?
test "$code" = 2 && grep -q '"code":"E0100"' bad.json || exit 1
printf 'module value; // \377\npub fn answer()->uint8{return 42;}\n' >pkg/value.sloppy
cp pkg/value.sloppy before
code=0
"$compiler" check app.sloppy --json >bad.json || code=$?
test "$code" = 2 && grep -q 'pkg/value.sloppy.*UTF-8' bad.json || exit 1
code=0
"$compiler" fmt pkg/value.sloppy 2>bad.error || code=$?
test "$code" = 2 && grep -q 'UTF-8' bad.error || exit 1
cmp pkg/value.sloppy before
echo 'module escape; pub fn value()->uint8{return 0;}' >escape.sloppy
ln -s ../escape.sloppy std/escape.sloppy
echo 'import std.escape; fn main()->uint8{return escape.value();}' >link.sloppy
code=0
SLOPPY_STD="$tmp/std" "$compiler" check link.sloppy 2>link.error || code=$?
test "$code" = 2 && grep -q E0601 link.error || exit 1
"$compiler" daemon stop
test "$("$compiler" daemon status)" = stopped
test ! -e "$FORBIDDEN_LOG"
echo 'Standalone LLVM compiler checks passed'
