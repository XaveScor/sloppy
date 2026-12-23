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


git init -q --bare -b main server
mkdir first
cd first
"$a" init
fail push
"$a" adopt
fail push
"$a" remote add origin ../server
test "$("$a" remote)" = origin
fail push --force
fail pull ../server
echo 'module math;fn f()->byte{return 1;}' >math.sloppy
echo old >obsolete
initial=$("$a" commit initial)
"$a" push
test "$(g rev-parse HEAD)" = "$(git --git-dir=../server rev-parse main)"
test "$("$a" status -sb)" = '## main...origin/main'
cd ..
git clone -q server second
cd second
"$a" convert .
"$a" adopt
"$a" pull
echo 'module math;fn f()->byte{return 2;}' >math.sloppy
rm obsolete
"$a" commit update
"$a" push origin
cd ../first
old=$(g rev-parse HEAD)
echo pending >draft
fail pull
test "$(g rev-parse HEAD)" = "$old"
test "$(cat draft)" = pending
rm draft
"$a" pull
cmp math.sloppy ../second/math.sloppy
test ! -e obsolete
test "$(g rev-parse HEAD)" = "$(g rev-parse origin/main)"
"$a" verify --deep
echo local >one
"$a" commit local
"$a" pull
test -f one
cd ../second
echo remote >two
"$a" commit remote
"$a" push
cd ../first
fail push
fail pull
grep 'astik merge origin/main' ../error
test -f one && test ! -e two
"$a" merge origin/main
test -f one && test -f two
"$a" push
cd ../second
"$a" pull
test -f one && test -f two
"$a" verify --deep
before=$(g rev-parse HEAD)
mv .astik/local/git ../saved
"$a" rebuild-git
test "$(g rev-parse HEAD)" = "$before"
test "$(g rev-parse origin/main)" = "$before"
"$a" verify --deep
cd ..
git clone -q server lagging
cd lagging
git switch -q -C main HEAD~1
"$a" convert .
"$a" adopt
"$a" pull
test "$(g rev-parse HEAD)" = "$before"
"$a" verify --deep
cd ..
# A plain Git prefix changes local IDs during convert. The next snapshot
# must still name the portable parent, including after a Git rebuild.
git clone -q server mixed
cd mixed
plain=$(git commit-tree "$(git mktree </dev/null)" -m legacy)
tree=$(git rev-parse 'main~3^{tree}')
boundary=$(git commit-tree "$tree" -p "$plain" -m boundary)
git switch -q -C main "$boundary"
git remote remove origin
"$a" convert .
"$a" adopt
echo mixed >mixed
"$a" commit mixed
g show HEAD:.astik/revision | grep -q "parents64:$initial"
mixed=$(g rev-parse HEAD)
mv .astik/local/git ../mixed-backup
"$a" rebuild-git
test "$(g rev-parse HEAD)" = "$mixed"
"$a" verify --deep
cd ..
git clone -q server broken
cd broken
echo broken >one
git commit -qam broken
git push -q
cd ../first
fail pull
test "$(g rev-parse HEAD)" = "$before"
test "$(g rev-parse origin/main)" = "$before"
test "$(cat one)" = local
"$a" verify --deep
git init -q --bare -b topic ../backup
"$a" remote add backup "$tmp/backup"
"$a" branch topic
"$a" switch topic
"$a" push backup
test "$(git --git-dir=../backup rev-parse topic)" = "$before"
test "$(git --git-dir=../backup for-each-ref --format='%(refname)')" = refs/heads/topic
"$a" pull backup
echo 'astik remote tests passed'
