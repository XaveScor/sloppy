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
    if "$a" "$@" >"$tmp/error" 2>&1; then
        echo "unexpected success: $*" >&2
        exit 1
    fi
}
g() { git --git-dir=.astik/local/git "$@"; }

mkdir standalone
cd standalone
"$a" init
echo 'module math;fn f()->byte{return 1;}fn g()->byte{return 2;}' >math.sloppy
echo '/target/' >.astikignore
echo 'original' >note
chmod +x note
base=$("$a" commit base)
fail worktree add main
fail worktree add ../escape
fail worktree add /absolute
fail worktree add .
fail worktree add ..
fail worktree add "$base"
fail worktree add broken missing
fail worktree remove main --force
# Creating from a snapshot must succeed with unfinished edits on disk.
echo 'fn broken(' >math.sloppy
one=$("$a" worktree add parser)
two=$("$a" worktree add optim-2 "$base")
test -x "$one/note"
test ! -e "$one/.astik/local/index.sqlite"
test ! -e "$one/.astik/local/objects.pack"
grep 'return 1;' "$one/math.sloppy"
grep -Fx 'fn broken(' math.sloppy
"$a" restore
fail worktree add parser
fail branch parser
fail switch parser
test "$("$a" branch)" = '* main'
"$a" worktree list | grep '^  parser.*clean.*+0 -0'
(
    cd "$one"
    test "$("$a" status -sb)" = '## worktree parser'
    "$a" worktree list | grep '^\* parser'
    fail init
    fail branch wrong
    fail switch main
    fail adopt
    fail worktree remove parser --force
    fail project import . -m wrong
    "$a" rename math.f first
    grep 'fn first(' math.sloppy
    echo 'edited' >note
    "$a" restore note
    test "$(cat note)" = original
    "$a" verify --deep
)
first=$(cd "$one" && "$a" log | head -1 | cut -d' ' -f1)
test "$first" != "$base"
# Copying one checkout's marker cannot give another checkout its identity.
cp "$two/.astik/local/worktree" ../marker
cp "$one/.astik/local/worktree" "$two/.astik/local/worktree"
(cd "$two" && fail commit impersonate)
mv ../marker "$two/.astik/local/worktree"
"$a" bundle create ../shared
"$a" clone ../shared ../copy
(cd ../copy && fail export ../leak --rev "$first" && "$a" verify --deep)
test ! -e ../leak
test "$("$a" log | head -1 | cut -d' ' -f1)" = "$base"
test -z "$("$a" status --porcelain)"
"$a" diff main parser | grep -F '> f -> first'
"$a" export ../view --rev parser
cmp "$one/math.sloppy" ../view/math.sloppy
fail worktree remove parser
grep 'unmerged' "$tmp/error"
(
    cd "$two"
    sed 's/return 2;/return 3;/' math.sloppy >new
    mv new math.sloppy
    "$a" commit other
)
"$a" merge parser
"$a" merge optim-2
grep 'fn first(' math.sloppy
grep 'return 3;' math.sloppy
grep 'return 2;' "$one/math.sloppy"
grep 'fn f(' "$two/math.sloppy"
"$a" verify --deep
mv .astik/local/index.sqlite ../old
(cd "$one" && "$a" log | grep "^$first ")
"$a" worktree list | grep '^  parser.*clean.*+0 -2'
echo 'untracked' >"$one/extra"
fail worktree remove parser
test "$(cat "$one/extra")" = untracked
rm "$one/extra"
echo 'change' >>"$one/note"
fail worktree remove parser
(cd "$one" && "$a" restore)
mkdir "$one/target"
echo keep >"$one/target/ignored"
fail worktree remove parser
test -f "$one/target/ignored"
"$a" worktree remove parser --force
test ! -e "$one"
fail diff parser main
"$a" worktree remove optim-2
"$a" worktree add parser
cmp math.sloppy "$one/math.sloppy"
"$a" worktree remove parser
# Never follow a link or delete an unrelated directory, even with --force.
ln -s "$tmp" "$one"
fail worktree remove parser --force
rm "$one"
mkdir "$one"
echo keep >"$one/user-file"
fail worktree remove parser --force
test -f "$one/user-file"
cd ..

# Overlapping writes prepare snapshots independently and share packed objects.
mkdir parallel
cd parallel
"$a" init
echo base >file
"$a" commit start
for name in alpha beta gamma delta; do "$a" worktree add "$name"; done
pids=""
for name in alpha beta gamma delta; do
    (
        cd ".astik/local/worktrees/$name"
        for n in 1 2 3; do
            echo "$name$n" >file
            echo "fn f()->byte{return $n;}" >common.sloppy
            "$a" status --short | grep -q ' M file'
            "$a" commit "$name$n" >/dev/null
            test -z "$("$a" status --porcelain)"
        done
    ) &
    pids="$pids $!"
done
for pid in $pids; do wait "$pid"; done
mv .astik/local/index.sqlite ../parallel-db
"$a" verify --deep
test "$("$a" worktree list | grep -c 'clean.*+3 -0')" = 4
test "$(cat file)" = base
alpha=.astik/local/worktrees/alpha
beta=.astik/local/worktrees/beta
# A conflict cannot mutate either checkout or advance either tip.
(cd "$alpha" && "$a" log >"$tmp/alpha-log" && fail merge beta && "$a" log | cmp - "$tmp/alpha-log")
test "$(cat "$alpha/file")" = alpha3
test "$(cat "$beta/file")" = beta3
# A pending checkout in alpha cannot block or roll back beta.
pending="$alpha/.astik/local/pending"
mkdir -p "$pending/old" "$pending/new"
printf interrupted >"$pending/id"
printf '4:file7:replace' >"$pending/plan"
mv "$alpha/file" "$pending/old/file"
echo broken >"$alpha/file"
(cd "$alpha" && fail status)
fail worktree remove alpha --force
(cd "$beta" && "$a" rename common.f updated)
test "$(cat "$alpha/file")" = broken
(cd "$alpha" && "$a" commit recovered | grep -x clean)
test "$(cat "$alpha/file")" = alpha3
grep 'fn updated' "$beta/common.sloppy"
"$a" merge alpha
"$a" worktree remove alpha
"$a" worktree add child beta
cmp "$beta/file" .astik/local/worktrees/child/file
"$a" worktree remove child --force
cd ..

mkdir adopted
cd adopted
"$a" init
"$a" adopt
echo initial >file
"$a" commit initial
before=$(g rev-parse HEAD)
g show-ref >../refs
task=$("$a" worktree add topic)
(
    cd "$task"
    echo next >file
    PATH=/nonexistent "$a" commit step1
    echo last >file
    PATH=/nonexistent "$a" commit step2
    PATH=/nonexistent "$a" verify --deep
    fail push
    fail pull
)
g show-ref | cmp - ../refs
test "$(g rev-list --count --all)" = 2
test "$("$a" branch)" = '* main'
# A failed publication must leave the native tip, files and Git ref intact.
echo locked >.astik/local/git/refs/heads/main.lock
fail merge topic
rm .astik/local/git/refs/heads/main.lock
test "$(g rev-parse HEAD)" = "$before"
test "$(cat file)" = initial
test ! -e .astik/local/pending
"$a" worktree list | grep '^  topic.*clean.*+2 -0'
"$a" merge topic
test "$(g rev-parse HEAD~2)" = "$before"
test "$(g log -2 --format=%s)" = "$(printf 'step2\nstep1')"
test "$(g symbolic-ref HEAD)" = refs/heads/main
test "$(g for-each-ref --format='%(refname)')" = refs/heads/main
"$a" worktree remove topic
"$a" verify --deep

# Real merge with an unpublished second parent and an explicit promotion.
task=$("$a" worktree add edit)
(cd "$task" && echo task >file && "$a" commit task)
echo different >main
"$a" commit main
"$a" merge edit
test "$(g log -1 --format=%s HEAD^2)" = task
test "$(cat file)" = task
"$a" worktree remove edit
task=$("$a" worktree add publish)
(cd "$task" && echo feature >file && "$a" commit feature)
echo 'fn unfinished(' >draft.sloppy
"$a" branch feature publish
grep -Fx 'fn unfinished(' draft.sloppy
rm draft.sloppy
test "$(g show feature:file)" = feature
test "$(g show main:file)" = task
"$a" worktree remove publish
"$a" verify --deep
g show-ref --head >../refs
mv .astik/local/git ../backup
"$a" rebuild-git
g show-ref --head | cmp - ../refs
"$a" verify --deep
echo 'astik worktree tests passed'
