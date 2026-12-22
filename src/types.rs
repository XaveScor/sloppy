use crate::ast::*;
use crate::integer::{IntKind, Interval};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub fn rust_id(prefix: &str, name: &str) -> String {
    match name.split_once('.') {
        Some((module, member)) => format!("{prefix}M{}_{}_{}", module.len(), module, member),
        None => format!("{prefix}_{name}"),
    }
}

pub fn builtin(name: &str) -> bool {
    IntKind::parse(name).is_some()
        || matches!(
            name,
            "len"
                | "text"
                | "lower"
                | "slice"
                | "find_byte"
                | "contains_byte"
                | "args"
                | "print"
                | "eprint"
                | "read"
                | "open_read"
                | "read_all"
                | "read_chunk"
                | "close"
                | "File"
                | "OpenFile"
                | "ReadChunk"
                | "info"
                | "list_dir"
                | "stdin"
                | "piped"
                | "assert"
                | "panic"
                | "utf8"
                | "str"
                | "bytes"
                | "bool"
                | "Read"
                | "Directory"
                | "Info"
                | "Decode"
        )
}

impl Type {
    pub const INT64: Self = IntKind::I64.ty();
    pub const BYTE: Self = IntKind::Byte.ty();
    pub const SIZE: Self = IntKind::Size.ty();

    pub fn numeric(&self) -> bool {
        matches!(self, Self::Number(..))
    }

    pub fn base(&self) -> Self {
        match self {
            Self::Number(kind, _) => kind.ty(),
            _ => self.clone(),
        }
    }

    pub fn string(&self) -> bool {
        matches!(self, Self::Str | Self::Bytes)
    }
    pub fn bounds(&self) -> Option<Interval> {
        match self {
            Self::Number(kind, bounds) => Some(bounds.unwrap_or_else(|| kind.bounds())),
            _ => None,
        }
    }

    pub fn rust(&self) -> String {
        match self {
            Self::Number(kind, _) => kind.rust().into(),
            Self::Bool => "bool".into(),
            Self::Void => "()".into(),
            Self::File => "fs::File".into(),
            Self::Borrow(t) => format!("&mut {}", t.rust()),
            Self::Str | Self::Bytes => "Str".into(),
            Self::List(item) => format!("Rc<Vec<{}>>", item.rust()),
            Self::Record(n) => rust_id("s", n),
        }
    }
}

pub struct Signature {
    pub labels: Vec<String>,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub params: Vec<Type>,
    pub result: Type,
    pub effects: Vec<&'static str>,
}

type Fields = Vec<(String, Type)>;

pub struct Types {
    pub nominal: BTreeMap<String, Type>,
    pub results: BTreeMap<String, usize>,
    pub records: BTreeMap<String, Fields>,
    pub signatures: BTreeMap<String, Signature>,
}

impl Types {
    fn prelude() -> Self {
        use Type::*;
        let mut types = Self {
            nominal: BTreeMap::new(),
            results: BTreeMap::from([
                ("Read".into(), 1),
                ("OpenFile".into(), 1),
                ("ReadChunk".into(), 2),
                ("Directory".into(), 1),
                ("Info".into(), 3),
                ("Decode".into(), 1),
            ]),
            records: BTreeMap::new(),
            signatures: BTreeMap::new(),
        };
        let strings = List(Box::new(Bytes));
        for (name, fields) in [
            ("Read", vec![("ok", Bool), ("data", Bytes), ("error", Str)]),
            (
                "OpenFile",
                vec![("ok", Bool), ("file", File), ("error", Str)],
            ),
            (
                "ReadChunk",
                vec![("ok", Bool), ("data", Bytes), ("eof", Bool), ("error", Str)],
            ),
            ("Decode", vec![("ok", Bool), ("data", Str), ("error", Str)]),
            (
                "Directory",
                vec![("ok", Bool), ("names", strings.clone()), ("error", Str)],
            ),
            (
                "Info",
                vec![
                    ("ok", Bool),
                    ("file", Bool),
                    ("dir", Bool),
                    ("link", Bool),
                    ("missing", Bool),
                    ("error", Str),
                ],
            ),
        ] {
            types.records.insert(
                name.into(),
                fields.into_iter().map(|(n, t)| (n.into(), t)).collect(),
            );
        }
        for (name, params, result, effects) in [
            ("args", vec![], strings, vec!["args"]),
            ("read", vec![Bytes], Record("Read".into()), vec!["fs"]),
            (
                "open_read",
                vec![Bytes],
                Record("OpenFile".into()),
                vec!["fs"],
            ),
            (
                "read_all",
                vec![Borrow(Box::new(File))],
                Record("Read".into()),
                vec!["fs"],
            ),
            (
                "read_chunk",
                vec![Borrow(Box::new(File)), Type::SIZE],
                Record("ReadChunk".into()),
                vec!["fs"],
            ),
            ("close", vec![File], Void, vec!["fs"]),
            ("info", vec![Bytes], Record("Info".into()), vec!["fs"]),
            (
                "list_dir",
                vec![Bytes],
                Record("Directory".into()),
                vec!["fs"],
            ),
            ("stdin", vec![], Record("Read".into()), vec!["io"]),
            ("piped", vec![], Bool, vec!["io"]),
            ("assert", vec![Bool], Void, vec!["panic"]),
            ("utf8", vec![Bytes], Record("Decode".into()), vec![]),
        ] {
            types.signatures.insert(
                name.into(),
                Signature {
                    labels: vec![],
                    requires: vec![],
                    ensures: vec![],
                    params,
                    result,
                    effects,
                },
            );
        }
        types
    }

    pub fn collect(program: &Program) -> Result<Self> {
        let mut types = Self::prelude();
        for n in &program.nominal {
            if !n.base.numeric() && !n.base.string() && n.base != Type::Bool {
                return Err(n.pos.error("nominal types require a primitive base"));
            }
            if types.records.contains_key(&n.name)
                || types
                    .nominal
                    .insert(n.name.clone(), n.base.clone())
                    .is_some()
            {
                return Err(n.pos.error(format!("duplicate type '{}'", n.name)));
            }
        }
        for r in &program.records {
            if types.records.contains_key(&r.name) || types.nominal.contains_key(&r.name) {
                return Err(r.pos.error(format!("duplicate struct '{}'", r.name)));
            }
            let mut fields = Vec::new();
            if let Some(split) = r.split {
                types.results.insert(r.name.clone(), split);
                fields.push(("ok".to_string(), Type::Bool));
            }
            for field in &r.fields {
                if fields.iter().any(|(n, _)| n == &field.name) {
                    return Err(field.pos.error(format!("duplicate field '{}'", field.name)));
                }
                fields.push((field.name.clone(), field.ty.clone()));
            }
            types.records.insert(r.name.clone(), fields);
        }
        for r in &program.records {
            let mut has_file = false;
            for (index, field) in r.fields.iter().enumerate() {
                types.validate(&field.pos, &field.ty)?;
                if field.ty == Type::File {
                    if has_file || !r.split.is_some_and(|split| index < split) {
                        return Err(field.pos.issue(
                            "E0705",
                            "only one File field in the success branch of a result is allowed",
                        ));
                    }
                    has_file = true;
                }
                if types.is_result(&field.ty) {
                    return Err(field
                        .pos
                        .issue("E0301", "check the result before storing it in a field"));
                }
            }
        }
        types.validate_layouts(&program.records)?;
        let mut names = BTreeSet::new();
        for f in &program.functions {
            if builtin(&f.name)
                || types.nominal.contains_key(&f.name)
                || types.records.contains_key(&f.name)
                || types.signatures.contains_key(&f.name)
                || !names.insert(&f.name)
            {
                return Err(f.pos.error(format!("duplicate function '{}'", f.name)));
            }
            let mut declared = BTreeSet::new();
            for (pos, effect) in &f.effects {
                if !matches!(effect.as_str(), "panic" | "fs" | "io" | "args") {
                    return Err(pos.issue("E0202", format!("unknown effect '{effect}'")));
                }
                if !declared.insert(effect) {
                    return Err(pos.issue("E0202", format!("duplicate effect '{effect}'")));
                }
            }
            if f.test {
                continue;
            }
            for p in &f.params {
                if !f.ensures.is_empty() && p.name == "result" {
                    return Err(p.pos.issue("E0501", "result is reserved in postconditions"));
                }
                types.validate(&p.pos, &p.ty)?;
            }
            if f.result != Type::Void {
                types.validate(&f.pos, &f.result)?;
            }
            if f.name == "main" && (!f.params.is_empty() || !f.result.numeric()) {
                return Err(f.pos.error("expected fn main() with an integer result"));
            }
            types.signatures.insert(
                f.name.clone(),
                Signature {
                    labels: f.params.iter().map(|p| p.name.clone()).collect(),
                    requires: f.requires.clone(),
                    ensures: f.ensures.clone(),
                    params: f.params.iter().map(|p| p.ty.clone()).collect(),
                    result: f.result.clone(),
                    effects: vec![],
                },
            );
        }
        Ok(types)
    }

    pub fn is_result(&self, ty: &Type) -> bool {
        matches!(ty, Type::Record(name) if self.results.contains_key(name))
    }

    pub fn is_linear(&self, ty: &Type) -> bool {
        match ty {
            Type::File => true,
            Type::Record(name) => self
                .records
                .get(name)
                .is_some_and(|fields| fields.iter().any(|(_, ty)| *ty == Type::File)),
            _ => false,
        }
    }

    pub fn branch(&self, ty: &Type, key: &str) -> Option<bool> {
        let Type::Record(name) = ty else { return None };
        let split = self.results.get(name)?;
        let index = self.records[name]
            .iter()
            .position(|(field, _)| field == key)?;
        (index != 0).then_some(index <= *split)
    }

    pub fn validate(&self, pos: &Pos, ty: &Type) -> Result<()> {
        match ty {
            Type::Borrow(inner) if **inner != Type::File => {
                Err(pos.issue("E0704", "only File parameters can be borrowed"))
            }
            Type::List(inner) if self.is_linear(inner) => {
                Err(pos.issue("E0705", "a list cannot contain linear values"))
            }
            Type::List(inner) if self.is_result(inner) => {
                Err(pos.issue("E0301", "check the result before storing it in a list"))
            }
            Type::List(inner) => self.validate(pos, inner),
            Type::Record(n) if !self.records.contains_key(n) && !self.nominal.contains_key(n) => {
                Err(pos.error(format!("unknown type '{n}'")))
            }
            Type::Void => Err(pos.error("void is only allowed as a function result")),
            _ => Ok(()),
        }
    }

    fn validate_layouts(&self, records: &[Record]) -> Result<()> {
        fn width(ty: &Type, known: &BTreeMap<&str, usize>) -> Option<usize> {
            match ty {
                Type::Str | Type::Bytes => Some(1),
                Type::List(inner) => Some(1 + width(inner, known)?),
                Type::Record(n) => known.get(n.as_str()).copied(),
                _ => Some(0),
            }
        }

        // Resolve layouts in dependency order, rejecting cycles even through lists.
        let mut known: BTreeMap<_, _> = self
            .nominal
            .iter()
            .map(|(name, ty)| (name.as_str(), usize::from(ty.string())))
            .collect();
        while known.len() < self.records.len() + self.nominal.len() {
            let old = known.len();
            for (name, fields) in &self.records {
                if known.contains_key(name.as_str()) {
                    continue;
                }
                if let Some(n) = fields
                    .iter()
                    .map(|(_, ty)| width(ty, &known))
                    .sum::<Option<usize>>()
                {
                    if n > 4096 {
                        return Err(format!("struct '{name}' is too large").into());
                    }
                    known.insert(name.as_str(), n);
                }
            }
            if known.len() == old {
                let r = records
                    .iter()
                    .find(|r| !known.contains_key(r.name.as_str()))
                    .unwrap();
                return Err(r.pos.error(format!("recursive layout for '{}'", r.name)));
            }
        }
        Ok(())
    }

    pub fn field(&self, pos: &Pos, ty: &Type, name: &str) -> Result<Type> {
        if let Type::Record(n) = ty {
            for (field, t) in self.records.get(n).into_iter().flatten() {
                if field == name {
                    return Ok(t.clone());
                }
            }
        }
        Err(pos.error(format!("no field '{name}' on {ty}")))
    }

    pub fn emit_records(&self, code: &mut String) {
        for (name, base) in &self.nominal {
            writeln!(code, "type {} = {};", rust_id("s", name), base.rust()).unwrap();
        }
        for (name, fields) in &self.records {
            let result = self.results.contains_key(name);
            let derives = if self.is_linear(&Type::Record(name.clone())) {
                "Default"
            } else if result {
                "Clone, Default"
            } else {
                "Clone"
            };
            writeln!(
                code,
                "#[derive({derives})] struct {} {{",
                rust_id("s", name)
            )
            .unwrap();
            for (field, t) in fields {
                // Only the active branch carries values.
                let ty = if result && field != "ok" {
                    format!("Option<{}>", t.rust())
                } else {
                    t.rust()
                };
                writeln!(code, "m_{field}: {ty},").unwrap();
            }
            code.push_str("}\n");
        }
    }
}
