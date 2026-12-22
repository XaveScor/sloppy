use crate::ast::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub fn rust_id(prefix: &str, name: &str) -> String {
    match name.split_once('.') {
        Some((module, member)) => format!("{prefix}M{}_{}_{}", module.len(), module, member),
        None => format!("{prefix}_{name}"),
    }
}

pub fn builtin(name: &str) -> bool {
    matches!(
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
            | "info"
            | "list_dir"
            | "stdin"
            | "piped"
            | "assert"
            | "panic"
            | "utf8"
            | "int"
            | "size"
            | "byte"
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
    pub fn numeric(&self) -> bool {
        matches!(self, Self::Int | Self::Size | Self::Byte)
    }
    pub fn string(&self) -> bool {
        matches!(self, Self::Str | Self::Bytes)
    }
    pub fn bounds(&self) -> (i64, i64) {
        match self {
            Self::Byte => (0, 255),
            Self::Size => (0, i64::MAX),
            _ => (i64::MIN, i64::MAX),
        }
    }

    pub fn rust(&self) -> String {
        match self {
            Self::Int | Self::Byte | Self::Size => "i64".into(),
            Self::Bool => "bool".into(),
            Self::Void => "()".into(),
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
    widths: BTreeMap<String, usize>,
}

impl Types {
    fn prelude() -> Self {
        use Type::*;
        let mut types = Self {
            nominal: BTreeMap::new(),
            results: BTreeMap::from([
                ("Read".into(), 1),
                ("Directory".into(), 1),
                ("Info".into(), 3),
                ("Decode".into(), 1),
            ]),
            records: BTreeMap::new(),
            signatures: BTreeMap::new(),
            widths: BTreeMap::new(),
        };
        let strings = List(Box::new(Bytes));
        for (name, fields) in [
            ("Read", vec![("ok", Bool), ("data", Bytes), ("error", Str)]),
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
            ("text", vec![Int], Str, vec!["allocate"]),
            ("args", vec![], strings, vec!["args", "allocate"]),
            (
                "read",
                vec![Bytes],
                Record("Read".into()),
                vec!["fs", "allocate"],
            ),
            (
                "info",
                vec![Bytes],
                Record("Info".into()),
                vec!["fs", "allocate"],
            ),
            (
                "list_dir",
                vec![Bytes],
                Record("Directory".into()),
                vec!["fs", "allocate"],
            ),
            (
                "stdin",
                vec![],
                Record("Read".into()),
                vec!["io", "allocate"],
            ),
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
            types.widths.insert(n.name.clone(), types.width(&n.base));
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
        // Compute finite layouts in dependency order, rejecting cycles, even through lists.
        for r in &program.records {
            for field in &r.fields {
                types.validate(&field.pos, &field.ty)?;
                if types.is_result(&field.ty) {
                    return Err(field
                        .pos
                        .issue("E0301", "check the result before storing it in a field"));
                }
            }
        }
        while types.widths.len() != types.records.len() + types.nominal.len() {
            let old = types.widths.len();
            for (name, fields) in &types.records {
                if types.widths.contains_key(name) {
                    continue;
                }
                if let Some(widths) = fields
                    .iter()
                    .map(|(_, t)| types.try_width(t))
                    .collect::<Option<Vec<_>>>()
                {
                    let n: usize = widths.iter().sum();
                    if n > 4096 {
                        return Err(format!("struct '{name}' is too large").into());
                    }
                    types.widths.insert(name.clone(), n);
                }
            }
            if types.widths.len() == old {
                let r = program
                    .records
                    .iter()
                    .find(|r| !types.widths.contains_key(&r.name))
                    .unwrap();
                return Err(r.pos.error(format!("recursive layout for '{}'", r.name)));
            }
        }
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
                if !matches!(
                    effect.as_str(),
                    "allocate" | "escape" | "panic" | "fs" | "io" | "args"
                ) {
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
            if f.name == "main" && (!f.params.is_empty() || f.result != Type::Int) {
                return Err(f.pos.error("expected fn main() -> int"));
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

    fn try_width(&self, ty: &Type) -> Option<usize> {
        match ty {
            Type::Str | Type::Bytes => Some(1),
            Type::List(inner) => Some(1 + self.try_width(inner)?),
            Type::Record(n) => self.widths.get(n).copied(),
            _ => Some(0),
        }
    }

    // One origin set for each string or list buffer, including nested fields and list elements.
    pub fn width(&self, ty: &Type) -> usize {
        self.try_width(ty).unwrap()
    }

    pub fn field(&self, pos: &Pos, ty: &Type, name: &str) -> Result<(Type, usize)> {
        if let Type::Record(n) = ty {
            let mut offset = 0;
            for (field, t) in self.records.get(n).into_iter().flatten() {
                if field == name {
                    return Ok((t.clone(), offset));
                }
                offset += self.width(t);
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
            let derives = if result { "Clone, Default" } else { "Clone" };
            writeln!(
                code,
                "#[derive({derives})] struct {} {{",
                rust_id("s", name)
            )
            .unwrap();
            for (field, t) in fields {
                // An inactive result branch must not allocate even an empty list.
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
