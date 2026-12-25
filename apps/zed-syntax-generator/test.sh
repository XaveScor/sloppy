#!/bin/sh
set -eu
. "$(dirname "$0")/build.sh"
"$compiler" test "$out/src/main.sloppy" --no-cache

suite=$(mktemp -d "$out/test.XXXXXXXX")
trap 'rm -rf "$suite"' EXIT
export TREE_SITTER_LIBDIR="$suite/cache"
export XDG_CACHE_HOME="$suite/cache"
mkdir -p "$suite/queries" "$suite/test/highlight" "$suite/test/corpus" "$suite/cache"
cp -R "$grammar/src" "$suite/"
cp "$grammar/tree-sitter.json" "$suite/"
cp "$app/tests/trees.corpus" "$suite/test/corpus/trees.txt"
cp "$out/extension/languages/sloppy/"*.scm "$suite/queries/"
for input in "$app/tests/"*.txt "$app/tests/"*.partial; do
    file=$(basename "$input")
    cp "$input" "$suite/test/highlight/${file%.*}.sloppy"
done
(
    cd "$suite"
    "$ts" test
    "$ts" build -o "$suite/sloppy.so"
)
# Also require an error-free tree. Highlight tests intentionally allow recovery.
find . \( -name .astik -o -name target -o -name .git \) -prune -o -name '*.sloppy' -type f -print > "$suite/files"
printf '%s\n' "$app/tests/"*.txt >> "$suite/files"
"$ts" parse -l "$suite/sloppy.so" --lang-name sloppy --stat --quiet --paths "$suite/files"
for query in "$suite/queries/"*.scm; do
    "$ts" query -l "$suite/sloppy.so" --lang-name sloppy "$query" --quiet --paths "$suite/files" > /dev/null
done

# Change both grammars without touching the generator or any queries.
mkdir -p "$suite/changed/src"
sed "s|'//'|'#'|g" spec/lexical.ebnf > "$suite/changed/lexical.ebnf"
sed "s/'pure'/'total'/g" spec/grammar.ebnf > "$suite/changed/grammar.ebnf"
"$out/zed-syntax-generator" "$suite/changed/lexical.ebnf" "$suite/changed/grammar.ebnf" \
    editors/zed/languages/sloppy/roles.scm "$suite/changed/src"
(
    cd "$suite/changed"
    "$ts" generate src/grammar.json
    "$ts" build -o "$suite/changed.so"
    printf 'total fn sum() -> byte { return 0; } # example\n' > sample.sloppy
    "$ts" parse -l "$suite/changed.so" --lang-name sloppy --quiet sample.sloppy
    "$ts" query -l "$suite/changed.so" --lang-name sloppy src/highlights.scm sample.sloppy > actual
    grep -q 'keyword, .*text: `total`' actual
    grep -q 'comment, .*text: `# example`' actual
)
echo 'Sloppy grammar and Zed queries passed'
