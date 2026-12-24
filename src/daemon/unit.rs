//! The server only translates. Output paths, native tools, test result slots,
//! process arguments and execution all belong to the requesting client.
use crate::ast::Result;
use crate::frontend::{
    cache::{Cache, TestPlan},
    query::Checked,
};
use crate::{check, Translation};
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
    tests: bool,
    entry: &Path,
    shown: &Path,
) -> Result<String> {
    if !tests && !checked.main {
        return Err("expected fn main() with an integer result".into());
    }
    let mut out = String::new();
    if tests {
        field(&mut out, &checked.test_inputs());
    } else {
        out.push('\n');
    }
    for path in &checked.adapters {
        out.push_str("adapter ");
        field(&mut out, path.as_os_str().as_bytes());
    }
    for (index, call) in &checked.entries {
        out.push_str(&format!("{index} "));
        field(&mut out, call.as_bytes());
    }
    out.push('\n');
    out.push_str(&check::render(
        &checked.code,
        entry.parent().zip(shown.parent()),
    ));
    Ok(out)
}

pub(crate) fn decode(
    data: &str,
    tests: bool,
    cache: Option<Cache>,
) -> Result<(Translation, Option<TestPlan>)> {
    let (metadata, code) = data
        .split_once("\n\n")
        .ok_or("invalid daemon translation")?;
    let mut fields = metadata.split('\n');
    let graph = fields.next().unwrap();
    if graph.is_empty() == tests || code.is_empty() {
        return Err("invalid daemon translation".into());
    }
    let plan = cache.map(|c| c.remote_tests(bytes(graph)?)).transpose()?;
    let mut adapters = vec![];
    let mut code = code.to_owned();
    let mut entries = 0;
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
            if !tests
                || previous.is_some_and(|n| n >= index)
                || value.is_empty()
                || plan.as_ref().is_some_and(|p| !p.is_test(index))
            {
                return Err("invalid test index".into());
            }
            previous = Some(index);
            let call = std::str::from_utf8(&value).map_err(|_| "invalid test call")?;
            check::test_entry(&mut code, index, call, plan.as_ref());
            entries += 1;
        }
    }
    if tests != (entries > 0)
        || plan
            .as_ref()
            .is_some_and(|p| entries != p.pending + p.hits.len())
    {
        return Err("incomplete test suite".into());
    }
    Ok((Translation { code, adapters }, plan))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translation_metadata_preserves_binary_paths_and_framing() {
        let mut data = String::from("\nadapter ");
        let path = b"/some path/\xff\nfile.c";
        field(&mut data, path);
        data.push_str("\ncode\n\nmore code\n");
        assert!(!data.contains('\0'));
        let (unit, plan) = decode(&data, false, None).unwrap();
        assert!(plan.is_none());
        assert_eq!(unit.adapters[0].as_os_str().as_bytes(), path);
        assert_eq!(unit.code, "code\n\nmore code\n");
        assert!(decode(&data, true, None).is_err());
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
                decode(data, data.starts_with("aa"), None).is_err(),
                "{data:?}"
            );
        }
    }
}
