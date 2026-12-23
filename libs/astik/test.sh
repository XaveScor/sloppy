#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
a="$PWD/target/astik/astik"
project_tests="$PWD/libs/astik/project.test.sh"
sloppy=${SLOPPY:-"$PWD/target/release/sloppy"}
SLOPPY_STD="$PWD/std" "$sloppy" test "$PWD/libs/sha256/sha256.test.sloppy"
for lib in sqlite zlib; do
    SLOPPY_STD="$PWD/target/astik/std" "$sloppy" test "$PWD/target/astik/std/$lib.test.sloppy"
done
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"

fail() {
    if "$a" "$@" > output 2>&1; then
        echo "unexpected success: $*" >&2
        exit 1
    fi
}

# Look up the declaration in the snapshot, independent of object ordering.
entry() {
    commit=$(cat ".astik/refs/$1")
    snapshot=$(sed -n '4p' ".astik/objects/$commit")
    awk -v scope="$2" -v name="$3" '$2 == scope && $3 == name {print}' ".astik/objects/$snapshot"
}

"$a" init
fail init
fail branch ../escape
mkdir work/main/main work/main/math work/main/independent
echo 'pub fn flag() -> bool { return true; }' > work/main/independent/flag.sloppy
echo 'import math;' > work/main/main/imports.sloppy
cat > work/main/main/main.sloppy <<'SRC'
// math.one() in a comment
fn main() -> uint8 {
    return math.one();
}
SRC
echo 'pub fn one() -> uint8 { return 1; }' > work/main/math/one.sloppy
echo 'pub struct Point { x: uint8, }' > work/main/math/Point.sloppy
echo 'const LIMIT: uint8 = 9;' > work/main/math/LIMIT.sloppy
echo 'test positive { assert(one() > 0); }' > work/main/math/positive.test.sloppy
"$a" signatures
grep -F '// pub fn one() -> uint8' work/main/math/signatures.sloppy
if grep -F 'return 1' work/main/math/signatures.sloppy; then exit 1; fi
"$a" status | grep 'add math.one'
base=$("$a" commit first)
original=$(entry main math one)
caller=$(entry main main main)
test -n "$caller" && test -n "$original"
"$a" status | grep clean
fail commit empty
# The lock spans the whole check, including child processes. Failure releases it.
cat >probe <<'SH'
#!/bin/sh
if "$ASTIK_PROBE" status >nested 2>&1; then exit 1; fi
grep -F 'repository busy or missing' nested || exit 1
exit 2
SH
chmod +x probe
export ASTIK_PROBE="$a"
fail check ./probe
grep -F 'repository busy or missing' nested
"$a" status | grep clean
"$a" check "$sloppy" > checks
grep 'checked main' checks
"$a" check "$sloppy" > checks
grep 'cached main' checks
grep 'cached math' checks
echo 'pub fn one() -> uint8 { return true; }' > work/main/math/one.sloppy
fail check "$sloppy"
grep 'check failed' output
echo 'pub fn one() -> uint8 { return 1; }' > work/main/math/one.sloppy
"$a" branch side
"$a" rename math.one number
test "$(entry main main main)" = "$caller"
test "$(entry main math number | cut -d' ' -f1)" = "$(echo "$original" | cut -d' ' -f1)"
grep -F 'return math.number();' work/main/main/main.sloppy
grep -F '// math.one() in a comment' work/main/main/main.sloppy
grep -F 'assert(number()' work/main/math/positive.test.sloppy
"$a" show "$base" math.one | cmp - work/side/math/one.sloppy
"$a" diff side main | grep 'rename math.one -> math.number'
"$a" switch side
echo 'pub fn one() -> uint8 { return 2; }' > work/side/math/one.sloppy
"$a" diff | grep 'body math.one'
"$a" check "$sloppy" > checks
grep 'checked main' checks
grep 'checked math' checks
grep 'cached independent' checks
"$a" commit changed
"$a" switch main
"$a" merge side
grep -F 'fn number() -> uint8 { return 2; }' work/main/math/number.sloppy
"$a" merge side | grep 'already merged'
"$a" log | grep 'merge side'
"$a" export units
"$sloppy" check units/main.sloppy
"$sloppy" test units/math.sloppy
fail export units

# Spelling is versioned independently of the Merkle tree.
before=$(entry main math number | cut -d' ' -f7)
echo 'pub fn number()->uint8{return 2;}' >work/main/math/number.sloppy
"$a" commit compact
test "$before" = "$(entry main math number | cut -d' ' -f7)"
"$a" branch conflict
echo 'pub fn number()->uint8{return 3;}' >work/main/math/number.sloppy
tip=$("$a" commit three)
"$a" switch conflict
echo 'pub fn number()->uint8{return 4;}' >work/conflict/math/number.sloppy
"$a" commit four
"$a" switch main
fail merge conflict
grep 'merge conflict: math.number body' output
test "$(cat .astik/refs/main)" = "$tip"
grep 'return 3' work/main/math/number.sloppy

mv work/main/math/number.sloppy backup
fail commit dropped
grep 'deleted function' output
echo 'fn number(' > work/main/math/number.sloppy
fail commit broken
fail merge side
"$a" switch side
"$a" switch main
grep 'fn number(' work/main/math/number.sloppy
echo 'fn wrong() -> void {}' > work/main/math/number.sloppy
fail commit mismatch
echo 'fn number() -> void {} fn other() -> void {}' > work/main/math/number.sloppy
fail commit multiple
mv backup work/main/math/number.sloppy
test "$(cat .astik/refs/main)" = "$tip"
"$a" branch recovered "$base"
cmp work/recovered/main/main.sloppy work/side/main/main.sloppy
# Simulate termination after backing up the workspace and before promotion.
token=$base
mv work/recovered ".astik/stage_$token"
mv work/main ".astik/previous_$token"
printf 'main %s %s' "$base" "$token" > .astik/pending
"$a" status | grep clean
test "$(cat .astik/refs/main)" = "$base"
test ! -s .astik/pending
test -f ".astik/previous_$token/math/number.sloppy"
echo corrupt > ".astik/objects/$base"
fail log
grep 'corrupt commit' output
echo 'astik tests passed'
sh "$project_tests"
