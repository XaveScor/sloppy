use super::*;
use crate::ast::Pos;
use std::fmt;

pub fn explain(code: &str) -> Option<String> {
    f_explain(code.into()).optional()
}

fn site(pos: &Pos) -> sM10_diagnostic_Site {
    sM10_diagnostic_Site {
        m_file: Str::from(pos.file.as_ref()),
        m_line: pos.line as u64,
        m_column: pos.column as u64,
    }
}

#[derive(Debug)]
struct Diagnostic {
    code: &'static str,
    pos: Option<Pos>,
    function: Option<String>,
    message: String,
    chain: Vec<String>,
    related: Vec<(&'static str, Pos)>,
}

#[derive(Debug)]
pub struct Errors(Vec<Diagnostic>);

impl Errors {
    pub fn new(code: &'static str, pos: Option<Pos>, message: String) -> Self {
        Self(vec![Diagnostic {
            code,
            pos,
            message,
            function: None,
            chain: vec![],
            related: vec![],
        }])
    }
    pub fn in_function(mut self, name: &str) -> Self {
        for d in &mut self.0 {
            d.function = Some(name.into());
        }
        self
    }
    pub fn via(mut self, chain: Vec<String>) -> Self {
        self.0[0].chain = chain;
        self
    }
    pub fn related(mut self, label: &'static str, pos: &Pos) -> Self {
        self.0[0].related.push((label, pos.clone()));
        self
    }
    pub fn collect(errors: Vec<Self>) -> Self {
        // A broken template can be reached through many specializations.
        // Report its own diagnostic once at the declaration site.
        let mut all: Vec<_> = errors.into_iter().flat_map(|e| e.0).collect();
        let template =
            |d: &Diagnostic| d.function.as_deref().is_some_and(crate::frontend::symbolic);
        all.sort_by_key(|d| !template(d));
        let mut seen = std::collections::BTreeSet::new();
        all.retain(|d| {
            let site = (d.pos.clone(), d.code);
            if template(d) {
                seen.insert(site)
            } else {
                !seen.contains(&site)
            }
        });
        Self(all)
    }
    pub fn source_names(mut self) -> Self {
        for d in &mut self.0 {
            for text in d
                .function
                .iter_mut()
                .chain(&mut d.chain)
                .chain(std::iter::once(&mut d.message))
            {
                *text = super::fM8_generics_source_names(text.as_str().into())
                    .text()
                    .to_owned();
            }
        }
        self
    }
    fn render(&self, machine: bool) -> Str {
        let errors = list(self.0.iter().map(|d| {
            sM10_diagnostic_Error {
                m_code: d.code.into(),
                m_site: match &d.pos {
                    Some(p) => sM10_diagnostic_Location::V1(site(p)),
                    None => sM10_diagnostic_Location::V0(sM10_diagnostic_Unlocated {}),
                },
                m_function: d.function.as_deref().unwrap_or_default().into(),
                m_message: d.message.as_str().into(),
                m_chain: list(d.chain.iter().map(|s| s.as_str().into())),
                m_related: list(
                    d.related
                        .iter()
                        .map(|(label, pos)| sM10_diagnostic_Related {
                            m_label: (*label).into(),
                            m_site: site(pos),
                        }),
                ),
            }
        }));
        f_report(errors, machine)
    }

    pub fn json(&self) -> String {
        self.render(true).text().to_owned()
    }
}

impl From<String> for Errors {
    fn from(s: String) -> Self {
        Self::new("E0000", None, s)
    }
}
impl From<&str> for Errors {
    fn from(s: &str) -> Self {
        s.to_owned().into()
    }
}

impl fmt::Display for Errors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.render(false).text())
    }
}
