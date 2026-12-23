#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
a="$PWD/target/astik/astik"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
project() { "$a" project "$@"; }
fail() {
    if "$@" >error 2>&1; then
        echo "unexpected success: $*" >&2
        exit 1
    fi
}

mkdir -p src/compiler src/native
printf 'fn main() {}\r\n' >src/native/main.rs
printf '\000\377\001' >src/image.bin
printf '#!/bin/sh\nexit 0\n' >src/build
chmod +x src/build
printf 'read me\n' >src/README.md
cat >src/compiler/math.sloppy <<'SRC'
// Module
module math;
// Return one
pub fn one() -> byte { return 1; }
pub struct Pair {
    // First
    a: byte,
    b: byte,
}
SRC
echo 'test ok { assert(one() == 1); }' >src/compiler/math.test.sloppy
first=$(project import src -m initial)
project export out
test -x out/build
cmp src/native/main.rs out/native/main.rs
cmp src/image.bin out/image.bin
grep -F '// First' out/compiler/math.sloppy
grep -F '// Return one' out/compiler/math.sloppy
project status out | grep clean
fail project export out
cat >src/compiler/math.sloppy <<'SRC'
// Module
module math;
pub struct Pair{
// First
a:byte,b:byte}
// Return one
pub fn one()->byte{return 1;}
SRC
project status src | grep clean
# File boundaries are not part of a named module.
mkdir -p fragments/compiler
cp -R src/. fragments/
cat >fragments/compiler/part.sloppy <<'SRC'
module math;
// Return one
pub fn one() -> byte { return 1; }
SRC
cat >fragments/compiler/math.sloppy <<'SRC'
// Module
module math;
pub struct Pair {
    // First
    a: byte,
    b: byte,
}
SRC
mv fragments/compiler/math.test.sloppy fragments/compiler/part.test.sloppy
project status fragments | grep clean
cp fragments/compiler/part.sloppy fragments/compiler/duplicate.sloppy
fail project import fragments -m duplicate
project branch edit
sed 's/return 1/return 2/' out/compiler/math.sloppy >src/compiler/math.sloppy
project -b edit import src -m body
sed 's/Return one/Return a number/' out/compiler/math.sloppy >src/compiler/math.sloppy
mv src/native/main.rs src/native/lib.rs
project import src -m docs
project merge edit
project pack
project verify
project export merged
grep -F '// Return a number' merged/compiler/math.sloppy
grep -F 'return 2;' merged/compiler/math.sloppy
project export old --rev "$first"
diff -r old out
printf 'fn broken(' >src/compiler/math.sloppy
fail project import src -m broken
project status merged | grep clean
ln -s / src/link
fail project import src -m unsafe
export GIT_AUTHOR_NAME=Astik GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=Astik GIT_COMMITTER_EMAIL=test@example.invalid
git init -q --bare repo
project git-export repo readable
git --git-dir=repo show readable:compiler/math.sloppy | cmp - merged/compiler/math.sloppy
git --git-dir=repo show readable:native/lib.rs | cmp - merged/native/lib.rs
git --git-dir=repo show readable:README.md | cmp - merged/README.md
git --git-dir=repo show readable:image.bin | cmp - merged/image.bin
test "$(git --git-dir=repo ls-tree -r --name-only readable | wc -l | tr -d ' ')" = 6
test "$(git --git-dir=repo rev-list --count readable)" = 4
project -C copy git-import repo readable
project -C copy export again
diff -r merged again
project -C copy git-export repo mirror
test "$(git --git-dir=repo rev-parse mirror)" = "$(git --git-dir=repo rev-parse readable)"
fail project -b edit git-export repo readable
# Renaming a function on one branch preserves a body edit on another.
project branch rename
project branch change
sed 's/fn one/fn another/' merged/compiler/math.sloppy >out/compiler/math.sloppy
project -b rename import out -m rename
sed 's/return 2/return 3/' merged/compiler/math.sloppy >merged/compiler/new
mv merged/compiler/new merged/compiler/math.sloppy
project -b change import merged -m edit
project -b rename merge change
project -b rename export renamed
grep -F 'fn another' renamed/compiler/math.sloppy
grep -F 'return 3;' renamed/compiler/math.sloppy
project -b rename status renamed | grep clean
printf 'bad' >.astik/objects.pack
fail project verify
echo 'mixed project tests passed'
