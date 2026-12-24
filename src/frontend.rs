//! Shared ABI for the Sloppy modules compiled into the host.
#![allow(
    dead_code,
    non_camel_case_types,
    non_snake_case,
    unused_parens,
    unused_braces,
    unused_labels,
    while_true,
    unused_mut,
    unused_variables,
    unreachable_code,
    unreachable_patterns
)]
include!(concat!(env!("OUT_DIR"), "/frontend.rs"));

pub mod cache;
pub mod cli;
pub mod compile;
pub mod contracts;
pub mod diagnostic;
pub mod parser;
pub mod query;

impl From<&str> for Str {
    fn from(value: &str) -> Self {
        Self::owned(value.as_bytes().to_vec())
    }
}

fn list<T>(items: impl Iterator<Item = T>) -> Rc<Vec<T>> {
    Rc::new(items.collect())
}

impl Str {
    fn path(value: &std::path::Path) -> Self {
        Self::owned(value.as_os_str().as_encoded_bytes().to_vec())
    }
    fn os(&self) -> &std::ffi::OsStr {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(self.bytes())
    }

    fn diagnostic_literal(self) -> &'static str {
        let Bytes::Static(bytes) = self.data else {
            unreachable!("expected a diagnostic literal")
        };
        std::str::from_utf8(bytes).unwrap()
    }

    fn text(&self) -> &str {
        std::str::from_utf8(self.bytes()).expect("frontend returned invalid text")
    }

    fn optional(&self) -> Option<String> {
        (!self.bytes().is_empty()).then(|| self.text().to_owned())
    }
}

pub fn symbolic(name: &str) -> bool {
    fM8_generics_symbolic(name.into())
}

#[cfg(test)]
pub fn rust_id(prefix: &str, name: &str) -> String {
    fM4_rust_id(prefix.into(), name.into()).text().to_owned()
}

#[cfg(test)]
pub fn integer_bounds(name: &str) -> (String, String) {
    let limits = fM2_ir_limits(fM2_ir_primitive(name.into()));
    (
        fM4_keys_decimal(limits.m_lo).text().to_owned(),
        fM4_keys_decimal(limits.m_hi).text().to_owned(),
    )
}
