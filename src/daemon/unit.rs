//! The server only translates. Output paths, native tools, test result slots,
//! process arguments and execution all belong to the requesting client.
use crate::ast::Result;
use crate::frontend::{
    cache::{Cache, TestPlan},
    query::Checked,
};
use crate::{check, Backend, Translation};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

// Only binary metadata needs escaping in the NUL-terminated text protocol.
// One line for the optional test graph, then adapters and test calls.
fn field(out: &mut String, data: &[u8]) {
    const HEX: &[u8] = b"0123456789abcdef";
    for &byte in data {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 15)] as char);
    }
    out.push('\n');
}

fn bytes(line: &str) -> Result<Vec<u8>> {
    if line.len() % 2 != 0 || !line.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return Err("invalid daemon metadata".into());
    }
    (0..line.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&line[i..i + 2], 16).map_err(|_| "invalid daemon metadata".into())
        })
        .collect()
}

pub(crate) fn encode(
    checked: &mut Checked,
    backend: Backend,
    tests: bool,
    entry: &Path,
    shown: &Path,
) -> Result<String> {
    let mut out = String::from(backend.tag());
    out.push('\n');
    if tests {
        field(&mut out, &checked.test_inputs());
    } else {
        out.push('\n');
    }
    for path in &checked.adapters {
        out.push_str("adapter ");
        field(&mut out, path.as_os_str().as_bytes());
    }
    let paths = entry.parent().zip(shown.parent());
    let unit = checked
        .module
        .as_mut()
        .ok_or("missing checked module")?
        .generate(backend, tests, paths)?;
    for (index, call) in &unit.entries {
        out.push_str(&format!("{index} "));
        field(&mut out, call.as_bytes());
    }
    out.push('\n');
    match backend {
        Backend::Llvm => out.push_str(&unit.code),
        Backend::Rust => out.push_str(&check::render(&unit.code, paths)),
    }
    Ok(out)
}

pub(crate) fn decode(
    data: &str,
    backend: Backend,
    tests: bool,
    cache: Option<Cache>,
) -> Result<(Translation, Option<TestPlan>)> {
    let data = data
        .strip_prefix(backend.tag())
        .and_then(|s| s.strip_prefix('\n'))
        .ok_or("wrong daemon translation backend")?;
    let (metadata, code) = data
        .split_once("\n\n")
        .ok_or("invalid daemon translation")?;
    let mut fields = metadata.split('\n');
    let graph = fields.next().unwrap();
    if graph.is_empty() == tests || code.is_empty() {
        return Err("invalid daemon translation".into());
    }
    let plan = cache
        .map(|c| c.remote_tests(bytes(graph)?, backend))
        .transpose()?;
    let mut adapters = vec![];
    let mut entries = vec![];
    let mut previous = None;
    for field in fields {
        let (tag, value) = field.split_once(' ').ok_or("invalid daemon metadata")?;
        let value = bytes(value)?;
        if tag == "adapter" {
            let path = PathBuf::from(OsStr::from_bytes(&value));
            if !path.is_absolute() {
                return Err("invalid daemon adapter".into());
            }
            adapters.push(path);
        } else {
            let index = tag.parse().map_err(|_| "invalid test index")?;
            let selector = (backend == Backend::Llvm).then_some(value.as_slice());
            if !tests
                || previous.is_some_and(|n| n >= index)
                || value.is_empty()
                || plan.as_ref().is_some_and(|p| !p.is_test(index, selector))
            {
                return Err("invalid test index".into());
            }
            previous = Some(index);
            let call = std::str::from_utf8(&value).map_err(|_| "invalid test call")?;
            entries.push((index, call.to_owned()));
        }
    }
    if tests == entries.is_empty()
        || plan
            .as_ref()
            .is_some_and(|p| entries.len() != p.pending + p.hits.len())
    {
        return Err("incomplete test suite".into());
    }
    let unit = check::Generated {
        code: code.to_owned(),
        entries,
    };
    Ok((
        Translation::new(unit, adapters, backend, plan.as_ref()),
        plan,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translation_metadata_preserves_binary_paths_and_framing() {
        let mut data = String::from("llvm\n\nadapter ");
        let path = b"/some path/\xff\nfile.c";
        field(&mut data, path);
        data.push_str("\ncode\n\nmore code\n");
        assert!(!data.contains('\0'));
        let (unit, plan) = decode(&data, Backend::Llvm, false, None).unwrap();
        assert!(plan.is_none());
        assert_eq!(unit.adapters[0].as_os_str().as_bytes(), path);
        assert_eq!(unit.code, "code\n\nmore code\n");
        assert!(decode(&data, Backend::Llvm, true, None).is_err());
        assert!(decode(&data, Backend::Rust, false, None).is_err());
    }

    #[test]
    fn malformed_metadata_cannot_select_a_different_test_or_adapter() {
        for data in [
            "truncated",
            "\n\n",
            "\nadapter 2\n\ncode",
            "\nadapter +1\n\ncode",
            "\nadapter 61\n\ncode",
            "\n0 61\n\ncode",
            "aa\n\ncode",
            "aa\n2 61\n2 61\n\ncode",
            "aa\n2 61\n1 61\n\ncode",
            "aa\n0 ff\n\ncode",
        ] {
            assert!(
                decode(
                    &format!("llvm\n{data}"),
                    Backend::Llvm,
                    data.starts_with("aa"),
                    None
                )
                .is_err(),
                "{data:?}"
            );
        }
    }
}
