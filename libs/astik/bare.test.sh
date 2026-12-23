#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
a="$PWD/target/astik/astik"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export GIT_AUTHOR_NAME=Astik GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=Astik GIT_COMMITTER_EMAIL=test@example.invalid
fail() {
    if "$a" "$@" >"$tmp/error" 2>&1; then echo "unexpected success: $*" >&2; exit 1; fi
}
g() { git --git-dir=.astik/local/git "$@"; }

git init -q -b main project
cd project
echo 'module math;fn f()->byte{return 1;}' >math.sloppy
git add math.sloppy
git commit -qm first
git branch topic
git tag -a original -m tag
git remote add origin https://example.invalid/project
git update-ref refs/remotes/origin/main HEAD
git show-ref >../refs
old=$(git rev-parse HEAD)
"$a" convert .
"$a" log >../log
echo pending >draft
git add draft
fail adopt
test -d .git
git restore --staged draft
"$a" adopt
test ! -e .git
test -d .astik/local/backup/pre-bare/original
test ! -e .astik/meta && test ! -e .astik/snapshot && test ! -e .astik/revision
test ! -e .astik/local/git/index
test "$(g rev-parse --is-bare-repository)" = true
test "$(g remote get-url origin)" = https://example.invalid/project
g show-ref | cmp - ../refs
"$a" log | cmp - ../log
test "$(cat draft)" = pending
fail adopt
mkdir .git
fail status
rmdir .git
"$a" commit 'bare commit'
test "$(g rev-parse HEAD^)" = "$old"
test "$(g log -1 --format=%s)" = 'bare commit'
g show HEAD:math.sloppy | cmp - math.sloppy
g show HEAD:.astik/meta | grep '^root '
test -z "$(g ls-tree -r HEAD -- .astik/local)"
test ! -e .astik/meta
"$a" verify --deep
"$a" branch feature
"$a" switch feature
test "$(g symbolic-ref HEAD)" = refs/heads/feature
"$a" rename math.f renamed
g show HEAD:math.sloppy | grep 'fn renamed'
"$a" switch main
echo other >other
"$a" commit other
"$a" merge feature
test "$(g rev-parse HEAD^2)" = "$(g rev-parse feature)"
"$a" verify --deep
"$a" log >../current
before=$(g rev-parse HEAD)
echo blocked >uncommitted
echo locked >.astik/local/git/refs/heads/main.lock
fail commit fail
rm .astik/local/git/refs/heads/main.lock
test "$(g rev-parse HEAD)" = "$before"
"$a" log | cmp - ../current
test "$(cat uncommitted)" = blocked
test ! -e .astik/local/pending
g fsck --full --no-dangling
g show-ref --head >../all
mv .astik/local/git ../hidden
mv .astik/local/index.sqlite ../cache
fail commit offline
"$a" rebuild-git
g show-ref --head | cmp - ../all
"$a" verify --deep
fail rebuild-git
git clone -q .astik/local/git ../copy
cd ../copy
"$a" convert .
"$a" verify --deep
cd ..
mkdir fresh
cd fresh
"$a" init
"$a" adopt
echo hello >readme
"$a" commit initial
g show HEAD:readme | cmp - readme
test ! -e .git
test ! -e .astik/local/git/index
before=$(g rev-parse HEAD)
mv .astik/local/git ../standalone
"$a" rebuild-git
test "$before" = "$(g rev-parse HEAD)"
echo 'bare Git tests passed'
