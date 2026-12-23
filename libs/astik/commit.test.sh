#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
a="$PWD/target/astik/astik"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export GIT_AUTHOR_NAME=Astik GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=Astik GIT_COMMITTER_EMAIL=test@example.invalid
git init -q -b main repo
cd repo
"$a" init
echo '/.astik/' >.gitignore
echo 'module math;fn a()->byte{return 1;}' >part.sloppy
printf 'data\000' >'file [1]'
printf 'ignore-me\n' >.astikignore
echo private >ignore-me
echo private >.astik/local/private
"$a" commit 'First snapshot'
test "$(git log -1 --format=%s)" = 'First snapshot'
git show HEAD:math.sloppy | cmp - math.sloppy
git show 'HEAD:file [1]' | cmp - 'file [1]'
git show HEAD:.astik/meta | cmp - .astik/meta
test -z "$(git ls-tree -r HEAD -- .astik/local ignore-me part.sloppy)"
test -z "$(git diff --cached --name-only)"
"$a" verify --deep
echo 'module math;fn a()->byte{return 001;}' >math.sloppy
"$a" commit 'format only' | grep -x clean
test "$(git rev-list --count HEAD)" = 1
rm 'file [1]'
echo staged >note
git add note
echo working >note
before=$(git rev-parse HEAD)
index=$(git write-tree)
log=$("$a" log)
cp .astik/meta ../meta
fail_commit() {
    if "$a" commit refused >../error 2>&1; then exit 1; fi
    test "$(git rev-parse HEAD)" = "$before"
    test "$(git write-tree)" = "$index"
    test "$("$a" log)" = "$log"
    cmp .astik/meta ../meta
    test ! -e .astik/local/pending
}
fail_commit
grep 'staged Git changes' ../error
test "$(cat note)" = working
git add note
index=$(git write-tree)
printf '#!/bin/sh\necho rejected >&2\nexit 1\n' >.git/hooks/pre-commit
chmod +x .git/hooks/pre-commit
echo 'module math;fn a()->byte{return 2;}' >math.sloppy
cp math.sloppy ../dirty
fail_commit
grep rejected ../error
cmp math.sloppy ../dirty
rm .git/hooks/pre-commit
echo 'local-secret' >>.git/info/exclude
echo secret >local-secret
fail_commit
grep 'source ignored by Git' ../error
rm local-secret
# Simulate a crash after Git updated HEAD and before the Astik state
# pointer and original Git index were advanced.
cp .astik/local/state ../prior
printf '#!/bin/sh\ncp -R .astik/local/pending ../journal\n' >.git/hooks/post-commit
chmod +x .git/hooks/post-commit
"$a" commit -m 'Second snapshot'
test "$(git rev-list --count HEAD)" = 2
cp .astik/local/state ../committed
cp ../prior .astik/local/state
git read-tree "$index"
mv ../journal .astik/local/pending
"$a" commit retry | grep -x clean
cmp ../committed .astik/local/state
test "$(git rev-list --count HEAD)" = 2
test "$(git log -1 --format=%s)" = 'Second snapshot'
test -z "$(git ls-tree -r HEAD -- 'file [1]')"
test -z "$(git diff --cached --name-only)"
test -z "$(git diff --name-only)"
git show HEAD:.astik/revision | cmp - .astik/revision
"$a" log >../history
cd ..
git clone -q repo copy
"$a" convert copy
cd copy
"$a" log | cmp - ../history
"$a" verify --deep
echo 'automatic Git commit tests passed'
