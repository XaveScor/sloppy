//! Private declarations in the configured std tree are the trust boundary.
//! The compiler never exposes a pointer as a Sloppy value. Each memory
//! parameter expands to a pointer and its actual length, for this call only.
use crate::ast::{Function, Pos, Result, Type};
use crate::integer::IntKind;
use crate::types::rust_id;
use std::fmt::Write;
use std::path::{Path, PathBuf};

pub fn adapter(pos: &Pos, source: &Path, root: Option<&Path>) -> Result<Option<PathBuf>> {
    let Some(base) = root.filter(|base| source.starts_with(base)) else {
        return Err(pos.issue(
            "E0801",
            "extern declarations require a trusted standard library module",
        ));
    };
    for suffix in [std::env::consts::OS, std::env::consts::FAMILY, ""] {
        let ext = if suffix.is_empty() {
            "c".into()
        } else {
            format!("{suffix}.c")
        };
        let candidate = source.with_extension(ext);
        if candidate.is_file() {
            let adapter = candidate.canonicalize().map_err(|e| pos.error(e))?;
            if !adapter.starts_with(base) {
                return Err(pos.issue("E0801", "native adapter outside the standard library"));
            }
            return Ok(Some(adapter));
        }
    }
    Ok(None)
}

pub fn symbol(f: &Function) -> &str {
    f.name.rsplit('.').next().unwrap()
}

pub fn validate(f: &Function) -> Result<()> {
    let scalar = |ty: &Type| matches!(ty, Type::Number(k, None) if *k != IntKind::Size);
    if f.public
        || !f.throws.is_empty()
        || !f.requires.is_empty()
        || !f.ensures.is_empty()
        || symbol(f) == "main"
    {
        return Err(f.pos.issue(
            "E0801",
            "extern functions must be private and cannot declare throws or contracts",
        ));
    }
    if !scalar(&f.result) && f.result != Type::Void {
        return Err(f
            .pos
            .issue("E0801", "C result must be a fixed-width integer or void"));
    }
    for p in &f.params {
        if f.asynchronous && matches!(p.ty, Type::Borrow(_)) {
            return Err(p
                .pos
                .issue("E0801", "async C waits cannot take borrowed memory"));
        }
        if !scalar(&p.ty)
            && p.ty != Type::Bytes
            && !matches!(&p.ty,Type::Borrow(t) if **t==Type::Buffer)
        {
            return Err(p.pos.issue(
                "E0801",
                "C parameters require fixed-width integers, bytes or borrow Buffer",
            ));
        }
    }
    Ok(())
}

pub fn emit(f: &Function, code: &mut String) {
    let mut params = vec![];
    let mut abi = vec![];
    let mut setup = String::new();
    let mut args = vec![];
    for (i, p) in f.params.iter().enumerate() {
        params.push(format!("a{i}: {}", p.ty.rust()));
        match p.ty {
            Type::Bytes => {
                // The guard byte is outside the advertised slice. A caller
                // using a C string API must also reject embedded zeroes.
                writeln!(setup, "let b{i}=[a{i}.bytes(), &[0]].concat();").unwrap();
                abi.push(format!("p{i}: *const u8, n{i}: usize"));
                args.push(format!("b{i}.as_ptr(), a{i}.len()"));
            }
            Type::Borrow(_) => {
                abi.push(format!("p{i}: *mut u8, n{i}: usize"));
                args.push(format!("a{i}.0.as_mut_ptr(), a{i}.0.len()"));
            }
            _ => {
                abi.push(format!("p{i}: {}", p.ty.rust()));
                args.push(format!("a{i}"));
            }
        }
    }
    let result = f.result.rust();
    let mut call = format!("{setup} unsafe {{ foreign({}) }}", args.join(","));
    let mut prefix = "";
    if f.asynchronous {
        prefix = "async ";
        params.insert(0, "events: &Events".into());
        call = format!("wait_native(events, move || {{ {call} }}).await");
    }
    writeln!(
        code,
        "{prefix}fn {}({}) -> {result} {{
        extern \"C\" {{ #[link_name = {:?}] fn foreign({}) -> {result}; }}
        {call}
    }}",
        rust_id("f", &f.name),
        params.join(","),
        symbol(f),
        abi.join(","),
    )
    .unwrap();
}
