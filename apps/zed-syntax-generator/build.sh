#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
app=apps/zed-syntax-generator
out="$PWD/target/zed"
grammar="$out/tree-sitter-sloppy"
extension="$out/extension"
lang=languages/sloppy
compiler=${SLOPPY_STAGE0:-"$PWD/bootstrap/sloppy"}
if ts=$(command -v "${TREE_SITTER:-tree-sitter}"); then
    case "$ts" in /*) ;; *) ts="$PWD/$ts" ;; esac
elif [ -z "${TREE_SITTER:-}" ] && [ -x target/zed-tools/tree-sitter ]; then
    ts="$PWD/target/zed-tools/tree-sitter"
else
    echo 'Set TREE_SITTER to the Tree-sitter CLI (tested with 0.27.3)' >&2
    exit 1
fi
export SLOPPY_STD="$PWD/std"

mkdir -p "$out/src" "$grammar/src" "$grammar/queries" "$extension/$lang"
# Sloppy resolves local imports below the entry file's directory.
cp "$app"/*.sloppy libs/ebnf-generator/automata.sloppy libs/ebnf-generator/emitter.sloppy \
    libs/ebnf-generator/generator.sloppy libs/ebnf-generator/grammar.sloppy "$out/src/"
"$compiler" build "$out/src/main.sloppy" --no-cache -o "$out/zed-syntax-generator"
"$out/zed-syntax-generator" spec/lexical.ebnf spec/grammar.ebnf "editors/zed/$lang/roles.scm" "$out"
cp "$out/grammar.json" "$grammar/src/"
cp "$app/tree-sitter.json" "$grammar/"
cp "$out/highlights.scm" "$grammar/queries/"
"$ts" generate "$grammar/src/grammar.json" --output "$grammar/src"
cp "editors/zed/$lang/config.toml" "editors/zed/$lang/brackets.scm" \
    "editors/zed/$lang/indents.scm" "editors/zed/$lang/outline.scm" "$out/highlights.scm" "$extension/$lang/"

# Zed checks out grammars at a Git revision even for file:// URLs.
# This disposable repo contains only generated files under target/.
(
    cd "$grammar"
    export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
    if [ ! -d .git ]; then git init -q -b main; fi
    git add tree-sitter.json queries/highlights.scm src/grammar.json src/node-types.json src/parser.c src/tree_sitter/*.h
    if ! git diff --cached --quiet; then
        git -c user.name=Sloppy -c user.email=generator@localhost commit -qm "Generate Sloppy parser"
    fi
    cat "$OLDPWD/editors/zed/extension.toml.in"
    printf 'repository = "file://%s"\nrev = "%s"\n' "$grammar" "$(git rev-parse HEAD)"
) > "$extension/extension.toml"
printf 'Zed dev extension: %s\n' "$extension"
