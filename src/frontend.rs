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
pub mod diagnostic;
pub mod effects;
pub mod flow;
pub mod inspect;
pub mod parser;

impl From<&str> for Str {
    fn from(value: &str) -> Self {
        Self::owned(value.as_bytes().to_vec())
    }
}

fn list<T>(items: impl Iterator<Item = T>) -> Rc<Vec<T>> {
    Rc::new(items.collect())
}

impl Str {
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
