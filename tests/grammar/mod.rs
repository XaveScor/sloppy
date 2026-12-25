use super::{compiler_project, Command};

#[test]
fn repository_sources() {
    let scratch = super::Project::new();
    for root in [
        "compiler",
        "bootstrap",
        "tools",
        "std",
        "examples",
        "tests/check",
        "tests/results",
        "libs/ebnf-generator",
    ] {
        for file in std::fs::read_dir(root).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "sloppy") {
                // Exercise the full parser without type-checking incomplete
                // bootstrap modules or changing the working tree.
                let target = scratch.0.join(path.file_name().unwrap());
                std::fs::copy(&path, &target).unwrap();
                let out = Command::new(env!("CARGO_BIN_EXE_sloppy"))
                    .arg("fmt")
                    .arg(target)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{path:?} {out:?}");
            }
        }
    }
}

#[test]
fn syntax_terminals_have_lexical_witnesses() {
    let mut terminals = Vec::new();
    let mut comment = false;
    let mut action = false;
    for word in include_str!("../../spec/grammar.ebnf").split_whitespace() {
        if action {
            action = word != "}}";
        } else if word == "{{" {
            action = true;
        } else if comment {
            comment = word != "*)";
        } else if word == "(*" {
            comment = true;
        } else if word.starts_with(['\'', '"']) {
            let spelling = &word[1..word.len() - 1];
            terminals.push(format!("b{spelling:?}"));
        }
    }
    let project = compiler_project();
    let suite = std::fs::read_to_string("compiler/lexer.test.sloppy").unwrap();
    project.put(
        "lexer.test.sloppy",
        &format!(
            r#"{suite}

test terminals {{
    for spelling in [{}] {{
        var cursor=start();
        let item=scan(source:spelling,borrow .cursor);
        assert(is_kind(.item,expected:"word") && cursor.offset==len(spelling));
    }}
}}
"#,
            terminals.join(",")
        ),
    );
    let out = project.cmd(&["test", "lexer.sloppy", "--no-cache"]);
    assert!(out.status.success(), "{out:?}");
}
