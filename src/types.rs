use crate::ast::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

impl Type {
    pub fn rust(&self) -> String {
        match self {
            Self::Int => "i64".into(),
            Self::Bool => "bool".into(),
            Self::Void => "()".into(),
            Self::Str => "Str".into(),
            Self::List(item) => format!("Rc<Vec<{}>>", item.rust()),
            Self::Record(n) => format!("s_{n}"),
        }
    }
}

pub struct Signature {
    pub params: Vec<Type>,
    pub result: Type,
    pub effects: Vec<&'static str>,
}

type Fields = Vec<(String, Type)>;

pub struct Types {
    pub records: BTreeMap<String, Fields>,
    pub signatures: BTreeMap<String, Signature>,
    widths: BTreeMap<String, usize>,
}

impl Types {
    fn prelude() -> Self {
        use Type::*;
        let mut types = Self {
            records: BTreeMap::new(),
            signatures: BTreeMap::new(),
            widths: BTreeMap::new(),
        };
        let strings = List(Box::new(Str));
        for (name, fields) in [
            ("Read", vec![("ok", Bool), ("data", Str), ("error", Str)]),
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
            ("text", vec![Int], Str, vec![]),
            ("lower", vec![Str], Str, vec![]),
            ("slice", vec![Str, Int, Int], Str, vec!["panic"]),
            ("find_byte", vec![Str, Int, Int], Int, vec!["panic"]),
            ("args", vec![], strings, vec!["args"]),
            ("print", vec![Str], Void, vec!["io", "panic"]),
            ("eprint", vec![Str], Void, vec!["io", "panic"]),
            ("read", vec![Str], Record("Read".into()), vec!["fs"]),
            ("info", vec![Str], Record("Info".into()), vec!["fs"]),
            (
                "list_dir",
                vec![Str],
                Record("Directory".into()),
                vec!["fs"],
            ),
            ("stdin", vec![], Record("Read".into()), vec!["io"]),
            ("piped", vec![], Bool, vec!["io"]),
            ("assert", vec![Bool], Void, vec!["panic"]),
            ("panic", vec![Str], Void, vec!["panic"]),
        ] {
            types.signatures.insert(
                name.into(),
                Signature {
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
        for r in &program.records {
            if types.records.contains_key(&r.name) {
                return Err(r.pos.error(format!("duplicate struct '{}'", r.name)));
            }
            let mut fields = Vec::new();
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
            }
        }
        while types.widths.len() != types.records.len() {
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
                        return Err(format!("struct '{name}' is too large"));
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
            if f.name == "len" || types.signatures.contains_key(&f.name) || !names.insert(&f.name) {
                return Err(f.pos.error(format!("duplicate function '{}'", f.name)));
            }
            let mut declared = BTreeSet::new();
            for (pos, effect) in &f.effects {
                if !matches!(effect.as_str(), "allocate" | "panic" | "fs" | "io" | "args") {
                    return Err(pos.error(format!("unknown effect '{effect}'")));
                }
                if !declared.insert(effect) {
                    return Err(pos.error(format!("duplicate effect '{effect}'")));
                }
            }
            if f.test {
                continue;
            }
            for p in &f.params {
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
                    params: f.params.iter().map(|p| p.ty.clone()).collect(),
                    result: f.result.clone(),
                    effects: vec![],
                },
            );
        }
        Ok(types)
    }

    pub fn validate(&self, pos: &Pos, ty: &Type) -> Result<()> {
        match ty {
            Type::List(inner) => self.validate(pos, inner),
            Type::Record(n) if !self.records.contains_key(n) => {
                Err(pos.error(format!("unknown type '{n}'")))
            }
            Type::Void => Err(pos.error("void is only allowed as a function result")),
            _ => Ok(()),
        }
    }

    fn try_width(&self, ty: &Type) -> Option<usize> {
        match ty {
            Type::Str => Some(1),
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
            for (field, t) in &self.records[n] {
                if field == name {
                    return Ok((t.clone(), offset));
                }
                offset += self.width(t);
            }
        }
        Err(pos.error(format!("no field '{name}' on {ty}")))
    }

    pub fn emit_records(&self, code: &mut String) {
        for (name, fields) in &self.records {
            writeln!(code, "#[derive(Clone)] struct s_{name} {{").unwrap();
            for (field, t) in fields {
                writeln!(code, "m_{field}: {},", t.rust()).unwrap();
            }
            code.push_str("}\n");
        }
    }
}
