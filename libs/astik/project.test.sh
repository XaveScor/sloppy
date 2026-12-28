#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
a="$PWD/target/astik/astik"
sloppy=${SLOPPY:-"$PWD/target/llvm/sloppy"}
export SLOPPY_STD="$PWD/target/astik/std"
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

# Exercise the binary without the build tree, a Python interpreter or Git.
mkdir isolated
cp "$a" isolated/astik
mkdir plain
printf 'hello' > plain/file
PATH=/nonexistent isolated/astik project -C nested/state import plain -m first
PATH=/nonexistent isolated/astik project -C nested/state export standalone
diff -r plain standalone
before=$(project -C nested/state verify)
printf 'changed' > plain/file
project -C nested/state status plain | grep -x file
test "$before" = "$(project -C nested/state verify)"
project -C nested/state status plain --exclude file | grep -x file
project -C nested/state pack
cp nested/state/.astik/local/objects.pack committed.pack
printf 'uncommitted bytes' >>nested/state/.astik/local/objects.pack
project -C nested/state pack
cmp nested/state/.astik/local/objects.pack committed.pack
project -C nested/state verify
if command -v sqlite3 >/dev/null 2>&1; then
    mkdir -p legacy/.astik
    sqlite3 legacy/.astik/index.sqlite 'CREATE TABLE refs(name TEXT PRIMARY KEY, tip TEXT);'
    cp legacy/.astik/index.sqlite original.sqlite
    fail project -C legacy import plain -m rejected
    grep 'unsupported project database' error
    cmp original.sqlite legacy/.astik/index.sqlite
fi

mkdir -p src/compiler src/native
printf 'int main() {}\r\n' >src/native/main.cc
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
cmp src/native/main.cc out/native/main.cc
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
mv src/native/main.cc src/native/lib.cc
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
git --git-dir=repo show readable:native/lib.cc | cmp - merged/native/lib.cc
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
# A legacy ancestor can be archived. It can never be the tip, even if cached.
git init -q legacy_repo
printf 'fn broken(' >legacy_repo/lib.sloppy
git -C legacy_repo add lib.sloppy
git -C legacy_repo commit -qm broken
printf 'fn fixed() -> void {}' >legacy_repo/lib.sloppy
git -C legacy_repo add lib.sloppy
git -C legacy_repo commit -qm fixed
fail project -C archive git-import legacy_repo HEAD
project -C archive git-import legacy_repo HEAD --archive-legacy
fail project -C archive -b bad git-import legacy_repo HEAD~1 --archive-legacy
project -C archive export fixed
grep -F 'fn fixed' fixed/lib.sloppy
fail project -C archive git-export legacy_repo "$(git -C legacy_repo branch --show-current)"
# Manual renames are delete/add, so a concurrent body edit conflicts.
project branch rename
project branch change
sed 's/fn one/fn another/' merged/compiler/math.sloppy >out/compiler/math.sloppy
project -b rename import out -m rename
sed 's/return 2/return 3/' merged/compiler/math.sloppy >merged/compiler/new
mv merged/compiler/new merged/compiler/math.sloppy
project -b change import merged -m edit
fail project -b rename merge change
grep -F 'merge conflict' error
# A one-letter name is distinct from a keyword prefix.
mkdir short
echo 'pub fn f() -> byte { return 1; }' >short/m.sloppy
project -C small import short -m initial
project -C small branch edit
echo 'pub fn renamed() -> byte { return 1; }' >short/m.sloppy
project -C small import short -m rename
echo 'pub fn f() -> byte { return 2; }' >short/m.sloppy
project -C small -b edit import short -m edit
fail project -C small merge edit
grep -F 'merge conflict' error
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

# Build an isolated executable with a switchable printer and schema.
# No test overrides or external codec files are used in the shipped binary.
mkdir next
cp "$(dirname "$a")"/*.sloppy next/
sed 's/pub fn schema()/fn original()/' next/version.sloppy >next/version.tmp
mv next/version.tmp next/version.sloppy
sed 's/^module version;/module version; import std.process;/' next/version.sloppy >next/version.tmp
mv next/version.tmp next/version.sloppy
cat >>next/version.sloppy <<'EOF'

pub fn schema() -> bytes {
    let value = try process.env("ASTIK_TEST_SCHEMA") match {
        (_: process.ProcessError) => return original(),
    };
    return move value;
}
EOF
sed -e 's/^module fmt;/module fmt; import std.process;/' -e 's/^pub fn format(/fn baseline_format(/' -e 's/^pub fn print_tree(/fn baseline_print_tree(/' next/fmt.sloppy >next/fmt.tmp
mv next/fmt.tmp next/fmt.sloppy
cat >>next/fmt.sloppy <<'EOF'

pub fn print_tree(file: ast.File, notes: array.InternalArray<Comment>, tests: bool) -> Result<bytes, parser.ParseError | ChangedTokens> {
    let mode = try process.env("ASTIK_TEST_TREE") match {
        (_: process.ProcessError) => { return try baseline_print_tree(.file, .notes, .tests); },
    };
    if mode == "fail" { return err(new ChangedTokens {}); }
    return b"\n" + try baseline_print_tree(.file, .notes, .tests);
}

pub fn format(source: bytes, tests: bool) -> Result<bytes, parser.ParseError | ChangedTokens> {
    let value = try process.env("ASTIK_TEST_PRINTER") match {
        (_: process.ProcessError) => { return try baseline_format(.source, .tests); },
    };
    return move value;
}
EOF
"$sloppy" build "$tmp/next/main.sloppy" -o "$tmp/next/astik"
# The schema still matches. Both a projection error and a byte mismatch
# must return the exact saved text, including the original comments.
for mode in fail whitespace; do
    ASTIK_TEST_TREE=$mode next/astik project -C records export "fallback-$mode" --rev "$initial"
    diff -r saved "fallback-$mode"
done
export ASTIK_TEST_PRINTER='fn wrong() -> void {}'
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
export ASTIK_TEST_SCHEMA=future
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
unset ASTIK_TEST_PRINTER
next/astik project -C records status updated | grep -x clean
next/astik project -C records import notes -m upgrade
test "$(notes_project log)" != "$tip"
next/astik project -C records import notes -m unchanged | grep -x clean
# Old snapshots must export from the pack even with a broken formatter.
export ASTIK_TEST_PRINTER='broken'
next/astik project -C records export recovered --rev "$initial"
diff -r saved recovered
next/astik project -C records git-export repo recovered
git --git-dir=repo show recovered:notes.sloppy | cmp - updated/notes.sloppy
printf 'bad' >.astik/local/objects.pack
fail project verify
echo 'mixed project tests passed'
