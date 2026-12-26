#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
a="$PWD/target/astik/astik"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
fail() {
    if "$a" "$@" >"$tmp/error" 2>&1; then
        echo "unexpected success: $*" >&2
        exit 1
    fi
}
export GIT_AUTHOR_NAME=Astik GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=Astik GIT_COMMITTER_EMAIL=test@example.invalid
mkdir work
cd work
"$a" init
mkdir src
printf 'module math;fn sum()->byte{return 1;}fn other()->byte{return 2;}' >src/math.sloppy
printf 'module owner;interface Read{fn read(self:Self)->byte;}#[derive(Copy)]pub struct Value{private n:byte, impl Read{fn read(self:Self)->byte{return self.n;}}}' >src/owner.sloppy
printf 'binary\000\377' >image
printf 'fixture.sloppy text\n' >.astikattributes
echo broken >fixture.sloppy
echo '/.astik/local/' >.gitignore
awk 'BEGIN {for(i=0;i<5000;i++) print "line",i,i*i}' >large
"$a" commit first
"$a" bundle create ../base
"$a" verify --deep
for key in 2Read 2Value; do
    name=$(awk -v key="$key" '$2==key{print $1}' .astik/snapshot/src/owner.sloppy/manifest)
    test -n "$name" && test -s ".astik/snapshot/src/owner.sloppy/ast/$name"
done
dir=.astik/snapshot/src/math.sloppy
grep -q '^array\.InternalArray<Function> ' "$dir/manifest"
test ! -e .astik/snapshot/image
test ! -e .astik/snapshot/fixture.sloppy
sum=$(awk '$2=="2sum"{print $1}' "$dir/manifest")
other=$(awk '$2=="2other"{print $1}' "$dir/manifest")
test -s "$dir/ast/$sum"
cp "$dir/ast/$other" ../other
cp .astik/meta ../meta
echo 'dirty' >>large
"$a" verify | grep dirty
"$a" commit second
test "$(grep semantic .astik/meta)" = "$(grep semantic ../meta)"
test "$(grep sources .astik/meta)" != "$(grep sources ../meta)"
"$a" rename math.sum add
test "$sum" = "$(awk '$2=="2add"{print $1}' "$dir/manifest")"
cmp ../other "$dir/ast/$other"
"$a" log >../log
cp .astik/meta ../meta
echo garbage >>"$dir/ast/$sum"
fail verify
fail commit broken
"$a" repair
cmp .astik/meta ../meta
echo garbage >>.astik/meta
fail verify
"$a" repair
"$a" pack
mv .astik/local/index.sqlite ../index
PATH=/nonexistent "$a" verify --deep
"$a" log | cmp - ../log
cmp .astik/meta ../meta
"$a" bundle create ../delta --since ../base
fail bundle verify ../delta
"$a" bundle verify ../base ../delta
PATH=/nonexistent "$a" clone ../base ../delta ../restored
(cd ../restored && "$a" log | cmp - ../log && "$a" verify --deep)
printf x >>../base
fail bundle verify ../base
git init -q --bare ../remote
"$a" git-export ../remote main --native
git --git-dir=../remote show main:src/math.sloppy | cmp - src/math.sloppy
git --git-dir=../remote show main:.astik/meta | cmp - .astik/meta
test -z "$(git --git-dir=../remote ls-tree -r main -- .astik/local)"
cd ..
git clone -q -b main remote copy
"$a" convert copy
cd copy
"$a" log | cmp - ../log
"$a" verify --deep
echo changed >>large
git add large
git commit -qm stale
fail verify
grep stale ../error
fail project -C ../reject git-import . main
cd ../work
echo bad >>".astik/local/segments/$(cat .astik/local/state)"
fail verify
echo 'portable snapshot tests passed'
