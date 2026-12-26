#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
a="$PWD/target/astik/astik"
project_tests="$PWD/libs/astik/project.test.sh"
portable_tests="$PWD/libs/astik/portable.test.sh"
commit_tests="$PWD/libs/astik/commit.test.sh"
bare_tests="$PWD/libs/astik/bare.test.sh"
remote_tests="$PWD/libs/astik/remote.test.sh"
worktree_tests="$PWD/libs/astik/worktree.test.sh"
sloppy=${SLOPPY:-"$PWD/target/llvm/sloppy"}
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

(
    unset SLOPPY_CACHE_DIR
    export SLOPPY="$sloppy"
    mkdir cached
    cd cached
    "$a" init
    printf 'fn answer()->byte{return 1;}' >app.sloppy
    printf 'test first {assert(answer()==1);} test other {assert(true);}' >app.test.sloppy
    "$a" commit original
    before=$("$a" log)
    task=$("$a" worktree add test-cache)
    (
        cd "$task"
        "$a" test app.sloppy | grep -F '2 passed'
        test -d .astik/local/cache/sloppy
        test -z "$("$a" status --porcelain)"
    )
    test ! -d .astik/local/cache/sloppy
    "$a" worktree remove test-cache
    "$a" test app.sloppy | grep -F '2 passed'
    # A complete hit needs neither the Astik executable nor a native compiler.
    PATH=/nonexistent "$sloppy" test --cache-stats >"$tmp/run" 2>&1
    grep -Fx 'cache: running 0/2 tests, 2 cached' "$tmp/run"
    test -z "$("$a" status --porcelain)"
    test "$before" = "$("$a" log)"
    printf 'fn answer()->byte{return 2;}' >app.sloppy
    code=0
    "$a" test app.test.sloppy >"$tmp/run" 2>&1 || code=$?
    test "$code" = 1
    grep -Fx 'test other ... cached' "$tmp/run"
    grep -F '1 failed' "$tmp/run"
    printf 'fn answer()->byte{return 1;}' >app.sloppy
    "$a" test --no-cache | grep -F '2 passed'
    printf 'test first {assert(answer()>0);} test other {assert(true);}' >app.test.sloppy
    "$sloppy" test app.sloppy | grep -F '1 passed'
    PATH=/nonexistent "$a" test --cache-stats app.test.sloppy >"$tmp/run" 2>&1
    grep -Fx 'cache: running 0/2 tests, 2 cached' "$tmp/run"
    fail test --unknown
)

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
git update-ref refs/remotes/origin/trunk HEAD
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
"$a" status >"$tmp/long"
grep -Fx 'On branch trunk' "$tmp/long"
grep -Fx "Your branch is ahead of 'origin/trunk' by 1 commit." "$tmp/long"
grep -Fx 'Changes to be committed:' "$tmp/long"
grep -Fx "$(printf '\tmodified:   math.sloppy')" "$tmp/long"
grep -Fx 'Untracked files:' "$tmp/long"
grep -Fx "$(printf '\tnote')" "$tmp/long"
printf '## trunk...origin/trunk [ahead 1]\n M math.sloppy\n?? note\n' >"$tmp/short"
"$a" status -sb | cmp - "$tmp/short"
fail status --unknown
"$a" diff | grep -F '~ f'
fail switch old
"$a" commit -m first
"$a" status | grep -Fx "nothing to commit, working tree clean"
test -z "$("$a" status --porcelain)"
"$a" switch old
test ! -f bin && test ! -f note
grep 'return 1;' math.sloppy
"$a" switch trunk
printf 'binary\000\377' | cmp - bin
test "$(cat note)" = untracked
before=$("$a" log)
printf 'module math;fn z()->byte{return f();}fn f()->byte{return (002);}' >math.sloppy
cp math.sloppy "$tmp/dirty"
"$a" status | grep -Fx "nothing to commit, working tree clean"
cmp math.sloppy "$tmp/dirty"
"$a" commit cosmetic | grep -x clean
test "$before" = "$("$a" log)"
grep 'return 2;' math.sloppy
echo 'fn broken(' >main.sloppy
printf 'module math;fn f()->byte{return 9;}' >math.sloppy
"$a" status -s | grep -Fx ' M main.sloppy'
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
"$a" status | grep -Fx "nothing to commit, working tree clean"
echo 'local*' >.astikignore
echo 'broken' >local.sloppy
echo 'ignored/' >>.astikignore
"$a" commit ignore
"$a" status | grep -Fx "nothing to commit, working tree clean"
"$a" pack
"$a" verify
fail convert .
cd ..
mkdir ignore
cd ignore
"$a" init
mkdir -p cache sub/deep sibling
echo before >cache/tracked
"$a" commit base
echo after >cache/tracked
printf 'git-only\nshared\n' >.gitignore
cat >.astikignore <<'RULES'
# comment
!shared
cache/
!cache/new
/root
*.log
sub/**/item[0-9]
\#literal
\!literal
literal\*
RULES
printf 'space\\ \ntrimmed   \r\n' >>.astikignore
printf '\357\273\277/local\n!keep.log\n' >sub/.astikignore
touch git-only shared root sub/root sub/local sub/deep/local sibling/local
touch sub/item3 sub/deep/item4 sub/deep/itemX sub/keep.log sibling/keep.log
touch '#literal' '!literal' 'literal*' 'space ' trimmed
echo 'invalid(' >cache/new
echo 'invalid(' >cache/new.sloppy
cat >"$tmp/expected" <<'EOF2'
 M cache/tracked
?? .astikignore
?? .gitignore
?? shared
?? sibling/local
?? sub/.astikignore
?? sub/deep/itemX
?? sub/deep/local
?? sub/keep.log
?? sub/root
EOF2
"$a" status --short | diff -u "$tmp/expected" -
"$a" commit filtered
test -z "$("$a" status --short)"
test "$(cat cache/new.sloppy)" = 'invalid('
rm cache/tracked
test "$("$a" status --short)" = ' D cache/tracked'
cd ..
mkdir plain
cd plain
"$a" init
fail init
test "$("$a" status)" = "$(printf 'On branch main\nnothing to commit, working tree clean')"
printf before >tracked
printf before >gone
"$a" commit files
mv gone z
printf after >tracked
printf 'fn broken(' >a.sloppy
printf ' D gone\n M tracked\n?? a.sloppy\n?? z\n' >"$tmp/short"
"$a" status --short | cmp - "$tmp/short"
"$a" status --porcelain | cmp - "$tmp/short"
test "$(cat a.sloppy)" = 'fn broken('
mv a.sloppy "$tmp/broken"
mv z gone
"$a" restore tracked
echo 'module x;fn x()->void{}' >part.sloppy
"$a" commit original
test -f x.sloppy && test ! -e part.sloppy
echo 'module x;fn another()->void{}' >other.sloppy
echo 'module x;fn x()->void{}' >x.sloppy
"$a" commit split
test ! -e other.sloppy
grep 'fn another' x.sloppy
# Interrupted replacement rolls back before a new write.
mkdir -p .astik/local/pending/old .astik/local/pending/new
printf interrupted >.astik/local/pending/id
printf '8:x.sloppy7:replace' >.astik/local/pending/plan
mv x.sloppy .astik/local/pending/old/x.sloppy
printf 'incomplete' >x.sloppy
fail status
test "$(cat x.sloppy)" = incomplete
"$a" commit recovered | grep -x clean
test ! -e .astik/local/pending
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
sh "$portable_tests"
sh "$commit_tests"
sh "$bare_tests"
sh "$remote_tests"
sh "$worktree_tests"
