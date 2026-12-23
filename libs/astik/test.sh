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
    if "$a" "$@" > "$tmp/output" 2>&1; then
        echo "unexpected success: $*" >&2
        exit 1
    fi
}

export GIT_AUTHOR_NAME=Astik GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=Astik GIT_COMMITTER_EMAIL=test@example.invalid
git init -q -b trunk repo
cd repo
mkdir fixtures ignored
printf 'ignored/\n' >.gitignore
printf 'fixtures/** text\n' >.astikattributes
printf 'bad syntax\r\n' > fixtures/bad.sloppy
printf 'not valid' >ignored/skip.sloppy
printf 'module math;fn f()->byte{return ((0001));}' >part.sloppy
printf 'module math;fn z()->byte{return f();}' >extra.sloppy
printf 'test smoke {assert(f()==1);}' >part.test.sloppy
printf 'import math;fn main()->byte{return math.f();}' >main.sloppy
git add .
git commit -qm original
git branch old
git update-ref refs/remotes/origin/archive HEAD
printf 'binary\000\377' >bin
git add bin
git commit -qm binary
old=$(git rev-parse HEAD)
printf 'module math;fn f()->byte{return 2;}' >part.sloppy
printf 'untracked' >note
cd ..
"$a" convert repo
cd repo
test "$old" = "$(git rev-parse HEAD)"
"$a" branch | grep -Fx '* trunk'
"$a" branch | grep -Fx '  origin/archive'
git diff --cached --quiet
test ! -e part.sloppy && test ! -e extra.sloppy
grep 'return 2;' math.sloppy
grep 'test smoke' math.test.sloppy
printf 'bad syntax\r\n' | cmp - fixtures/bad.sloppy
test "$(cat ignored/skip.sloppy)" = "not valid"
"$a" status | grep -x math.sloppy
"$a" status | grep -x note
"$a" diff | grep -F '~ f'
fail switch old
"$a" commit -m first
"$a" status | grep -x clean
"$a" switch old
test ! -f bin && test ! -f note
grep 'return 1;' math.sloppy
"$a" switch trunk
printf 'binary\000\377' | cmp - bin
test "$(cat note)" = untracked
before=$("$a" log)
printf 'module math;fn z()->byte{return f();}fn f()->byte{return (002);}' >math.sloppy
cp math.sloppy "$tmp/dirty"
"$a" status | grep -x clean
cmp math.sloppy "$tmp/dirty"
"$a" commit cosmetic | grep -x clean
test "$before" = "$("$a" log)"
grep 'return 2;' math.sloppy
echo 'fn broken(' >main.sloppy
printf 'module math;fn f()->byte{return 9;}' >math.sloppy
fail commit broken
test "$before" = "$("$a" log)"
test "$(cat math.sloppy)" = 'module math;fn f()->byte{return 9;}'
"$a" restore main.sloppy
test "$(cat math.sloppy)" = 'module math;fn f()->byte{return 9;}'
"$a" restore
"$a" branch edit
"$a" rename math.f renamed
grep 'return renamed();' math.sloppy
grep 'math.renamed()' main.sloppy
grep 'renamed()' math.test.sloppy
"$a" diff edit trunk | grep -F '> f -> renamed'
"$a" switch edit
sed 's/return 2;/return 3;/' math.sloppy >new
mv new math.sloppy
"$a" commit edit
"$a" switch trunk
"$a" merge edit
grep 'fn renamed(' math.sloppy
grep 'return 3;' math.sloppy
printf 'fn impossible()->byte{return true;}' >invalid.sloppy
"$a" commit syntax
"$a" status | grep -x clean
echo 'local*' >.astikignore
echo 'broken' >local.sloppy
echo 'ignored/' >>.astikignore
"$a" commit ignore
"$a" status | grep -x clean
"$a" pack
"$a" verify
fail convert .
cd ..
mkdir plain
cd plain
"$a" init
fail init
echo 'module x;fn x()->void{}' >part.sloppy
"$a" commit original
test -f x.sloppy && test ! -e part.sloppy
echo 'module x;fn another()->void{}' >other.sloppy
echo 'module x;fn x()->void{}' >x.sloppy
"$a" commit split
test ! -e other.sloppy
grep 'fn another' x.sloppy
# Interrupted replacement rolls back before a new write.
mkdir -p .astik/pending/old .astik/pending/new
printf interrupted >.astik/pending/id
printf '8:x.sloppy7:replace' >.astik/pending/plan
mv x.sloppy .astik/pending/old/x.sloppy
printf 'incomplete' >x.sloppy
fail status
test "$(cat x.sloppy)" = incomplete
"$a" commit recovered | grep -x clean
test ! -e .astik/pending
grep 'fn another' x.sloppy
# File boundaries are cosmetic even after normalization.
before=$("$a" log)
echo 'module x;fn x()->void{}' >x.sloppy
echo 'module x;fn another()->void{}' >other.sloppy
"$a" commit cosmetic | grep -x clean
test "$before" = "$("$a" log)"
test ! -f other.sloppy
echo 'module blocked;fn a()->void{}' >tmp.sloppy
echo 'blocked.sloppy' >.astikignore
echo 'untouched' >blocked.sloppy
fail commit collision
test "$(cat blocked.sloppy)" = untouched
test -f tmp.sloppy
echo 'astik working tree tests passed'
sh "$project_tests"
