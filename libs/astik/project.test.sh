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
# Comments participate in status and survive sorting, combining and packing.
mkdir notes
cat >notes/first.sloppy <<'SRC'
// Detached license

// Module docs
module notes;
fn zebra() -> bytes {
    // Выбор ветки
    if true {
        return b"// literal }"; // inline
    }
    return b"";
} // after zebra
SRC
cat >notes/second.sloppy <<'SRC'
module notes;
// Separate

// Alpha docs
fn alpha(
    // argument
    x: byte
) -> byte {
    return x;
}
struct Pair {
    // Field docs
    a: byte, // after field
    b: byte,
}
// End
SRC
printf '// Only comments\r\n' >notes/empty.sloppy
printf 'test check { // test body\n assert(true); }\n' >notes/first.test.sloppy
notes_project() { project -C records "$@"; }
initial=$(notes_project import notes -m notes)
notes_project export saved
notes_project status saved | grep -x clean
for line in 'Detached license' 'Module docs' 'Выбор ветки' inline 'after zebra' Separate 'Alpha docs' argument 'Field docs' 'after field' End; do
    test "$(grep -Fc "// $line" saved/notes.sloppy)" = 1
done
grep -F 'b"// literal }"' saved/notes.sloppy
grep -F '// Only comments' saved/empty.sloppy
grep -F '// test body' saved/notes.test.sloppy
sed 's/inline/changed/' notes/first.sloppy >notes/new
mv notes/new notes/first.sloppy
notes_project status notes | grep -x notes.sloppy
notes_project import notes -m comment
notes_project pack
notes_project verify
notes_project export updated
grep -F '// changed' updated/notes.sloppy
notes_project status updated | grep -x clean

# Simulate a new AST and a printer that accepts input but changes the tree.
# It must not reuse either cache or publish a broken revision.
mkdir next
cp "$a" "$(dirname "$a")/fields" "$(dirname "$a")/tree.sloppy" next/
cp -R "$(dirname "$a")/project" next/
export PREVIOUS_CODEC="$(dirname "$a")/astik-local"
cat >next/astik-local <<'SH'
#!/bin/sh
if [ "$1" = format ]; then
    echo 'fn wrong() -> void {}'
else
    exec "$PREVIOUS_CODEC" "$@"
fi
SH
chmod +x next/astik-local
# A merge may synthesize a module neither parent has seen before.
project branch left
project branch right
cp -R merged left
cp -R merged right
echo 'fn first() -> void {}' >>left/compiler/math.sloppy
echo 'fn second() -> void {}' >>right/compiler/math.sloppy
project -b left import left -m left
project -b right import right -m right
before=$(project -b left log)
fail next/astik project -b left merge right
grep -F 'cannot export module' error
test "$(project -b left log)" = "$before"
echo 'FutureNode extra' >>next/fields
fail next/astik project -b left merge right
grep -F 'incompatible AST schema' error
test "$(project -b left log)" = "$before"
project -b left merge right
project -b left export combined
grep -F 'fn first' combined/compiler/math.sloppy
grep -F 'fn second' combined/compiler/math.sloppy
tip=$(notes_project log)
fail next/astik project -C records import notes -m rejected
test "$(notes_project log)" = "$tip"
fail next/astik project -C rejected git-import repo readable
fail project -C rejected log
# A schema-only upgrade must create a snapshot even when the AST is identical.
cp "$PREVIOUS_CODEC" next/astik-local
next/astik project -C records import notes -m upgrade
test "$(notes_project log)" != "$tip"
next/astik project -C records import notes -m unchanged | grep -x clean
# Old snapshots export from the pack without the parser executable.
mv next/astik-local next/disabled
next/astik project -C records export recovered --rev "$initial"
diff -r saved recovered
next/astik project -C records git-export repo recovered
git --git-dir=repo show recovered:notes.sloppy | cmp - updated/notes.sloppy
printf 'bad' >.astik/objects.pack
fail project verify
echo 'mixed project tests passed'
