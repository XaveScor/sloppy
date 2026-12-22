use crate::ast::*;
use crate::integer::{IntKind, Interval};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub fn rust_id(prefix: &str, name: &str) -> String {
    match name.rsplit_once('.') {
        Some((module, member)) => {
            let mut out = prefix.to_string();
            for segment in module.split('.') {
                write!(out, "M{}_{}", segment.len(), segment).unwrap();
            }
            format!("{out}_{member}")
        }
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
                | "Buffer"
                | "BufferPart"
                | "buffer"
                | "buffer_len"
                | "buffer_prefix"
                | "buffer_append"
                | "freeze"
                | "release"
                | "assert"
                | "panic"
                | "utf8"
                | "str"
                | "bytes"
                | "bool"
                | "Decode"
        )
}

impl Type {
    pub const INT64: Self = IntKind::I64.ty();
    pub const BYTE: Self = IntKind::Byte.ty();
    pub const SIZE: Self = IntKind::Size.ty();

    pub fn numeric(&self) -> bool {
        matches!(self, Self::Number(..) | Self::Index(..))
    }

    pub fn base(&self) -> Self {
        match self {
            Self::Number(kind, _) => kind.ty(),
            Self::Index(..) => Self::SIZE,
            _ => self.clone(),
        }
    }

    pub fn string(&self) -> bool {
        matches!(self, Self::Str | Self::Bytes)
    }

    pub fn indexable(&self) -> bool {
        self.string() || matches!(self, Self::List(_))
    }

    pub fn index_source(&self) -> Option<&str> {
        match self {
            Self::Index(_, collection) => Some(collection),
            _ => None,
        }
    }

    pub fn validate_index<'a>(
        &self,
        pos: &Pos,
        mut bindings: impl Iterator<Item = (&'a str, &'a Type)>,
    ) -> Result<()> {
        if let Some(name) = self.index_source() {
            match bindings.find(|(n, _)| *n == name) {
                None => return Err(pos.error(format!("unknown collection '{name}' in {self}"))),
                Some((_, ty)) if !ty.indexable() => {
                    return Err(pos.error(format!("{self} requires a list, bytes or str, got {ty}")))
                }
                _ => {}
            }
        }
        Ok(())
    }

    // Only the numeric envelope is invariant. Relations with a particular
    // collection belong in Facts and can expire when that collection changes.
    pub fn bounds(&self) -> Option<Interval> {
        match self {
            Self::Number(kind, bounds) => Some(bounds.unwrap_or_else(|| kind.bounds())),
            Self::Index(..) => Some(Interval {
                lo: 0,
                hi: IntKind::Size.bounds().hi - 1,
            }),
            _ => None,
        }
    }

    pub fn rust(&self) -> String {
        match self {
            Self::Number(kind, _) => kind.rust().into(),
            Self::Index(..) => IntKind::Size.rust().into(),
            Self::Bool => "bool".into(),
            Self::Void => "()".into(),
            Self::Buffer => "Buffer".into(),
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
    pub effects: Vec<String>,
}

type Fields = Vec<(String, Type)>;

pub struct Types {
    pub resources: BTreeMap<String, Option<String>>,
    pub private: BTreeMap<String, BTreeSet<String>>,
    pub nominal: BTreeMap<String, Type>,
    pub results: BTreeMap<String, usize>,
    pub records: BTreeMap<String, Fields>,
    pub signatures: BTreeMap<String, Signature>,
}

impl Types {
    fn prelude() -> Self {
        use Type::*;
        let mut types = Self {
            resources: BTreeMap::new(),
            private: BTreeMap::new(),
            nominal: BTreeMap::new(),
            results: BTreeMap::from([("BufferPart".into(), 1), ("Decode".into(), 1)]),
            records: BTreeMap::new(),
            signatures: BTreeMap::new(),
        };
        let strings = List(Box::new(Bytes));
        for (name, fields) in [
            (
                "BufferPart",
                vec![("ok", Bool), ("data", Bytes), ("error", Str)],
            ),
            ("Decode", vec![("ok", Bool), ("data", Str), ("error", Str)]),
        ] {
            types.records.insert(
                name.into(),
                fields.into_iter().map(|(n, t)| (n.into(), t)).collect(),
            );
        }
        for (name, params, result, effects) in [
            ("args", vec![], strings, vec!["args"]),
            ("buffer", vec![Type::SIZE], Buffer, vec![]),
            (
                "buffer_len",
                vec![Borrow(Box::new(Buffer))],
                Type::SIZE,
                vec![],
            ),
            (
                "buffer_prefix",
                vec![Borrow(Box::new(Buffer)), Type::SIZE],
                Record("BufferPart".into()),
                vec![],
            ),
            (
                "buffer_append",
                vec![Borrow(Box::new(Buffer)), Bytes],
                Void,
                vec![],
            ),
            ("freeze", vec![Buffer], Bytes, vec![]),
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
                    effects: effects.into_iter().map(String::from).collect(),
                },
            );
        }
        types
    }

    pub fn collect(program: &Program) -> Result<Self> {
        let mut types = Self::prelude();
        for n in &program.nominal {
            n.base.validate_index(&n.pos, std::iter::empty())?;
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
            if r.resource {
                types.resources.insert(r.name.clone(), r.cleanup.clone());
            }
            let hidden: BTreeSet<_> = r
                .fields
                .iter()
                .filter(|f| f.private)
                .map(|f| f.name.clone())
                .collect();
            if !hidden.is_empty() {
                types.private.insert(r.name.clone(), hidden);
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
            let mut has_resource = false;
            for (index, field) in r.fields.iter().enumerate() {
                field.ty.validate_index(&field.pos, std::iter::empty())?;
                types.validate(&field.pos, &field.ty)?;
                if types.resource(&field.ty) {
                    if has_resource || !r.split.is_some_and(|split| index < split) {
                        return Err(field.pos.issue(
                            "E0705",
                            "only one resource field in the success branch of a result is allowed",
                        ));
                    }
                    has_resource = true;
                }
                if types.is_result(&field.ty) {
                    return Err(field
                        .pos
                        .issue("E0301", "check the result before storing it in a field"));
                }
            }
        }
        types.validate_layouts(&program.records)?;
        let mut effects = BTreeSet::from(["panic", "args", "io"]);
        for (pos, effect, _) in &program.effects {
            if !effects.insert(effect.as_str()) {
                return Err(pos.issue("E0202", format!("duplicate effect '{effect}'")));
            }
        }
        let mut symbols = BTreeSet::new();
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
                if !effects.contains(effect.as_str()) {
                    return Err(pos.issue("E0202", format!("unknown effect '{effect}'")));
                }
                if !declared.insert(effect) {
                    return Err(pos.issue("E0202", format!("duplicate effect '{effect}'")));
                }
            }
            if f.test {
                continue;
            }
            if f.external {
                crate::ffi::validate(f)?;
                if !symbols.insert(crate::ffi::symbol(f)) {
                    return Err(f.pos.issue("E0801", "duplicate C symbol"));
                }
            }
            let mut params = BTreeSet::new();
            let bindings = || f.params.iter().map(|p| (p.name.as_str(), &p.ty));
            for p in &f.params {
                if !params.insert(&p.name) {
                    return Err(p.pos.error(format!("duplicate binding '{}'", p.name)));
                }
                if !f.ensures.is_empty() && p.name == "result" {
                    return Err(p.pos.issue("E0501", "result is reserved in postconditions"));
                }
                types.validate(&p.pos, &p.ty)?;
                p.ty.validate_index(&p.pos, bindings())?;
            }
            if f.result != Type::Void {
                types.validate(&f.pos, &f.result)?;
                f.result.validate_index(&f.pos, bindings())?;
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
                    effects: if f.external {
                        f.effects.iter().map(|(_, e)| e.clone()).collect()
                    } else {
                        vec![]
                    },
                },
            );
        }
        for r in &program.records {
            if let Some(cleanup) = &r.cleanup {
                let borrowed = Type::Borrow(Box::new(Type::Record(r.name.clone())));
                if !program.functions.iter().any(|f| {
                    f.name == *cleanup
                        && !f.test
                        && !f.public
                        && !f.external
                        && f.params.len() == 1
                        && f.params[0].ty == borrowed
                        && f.result == Type::Void
                        && f.requires.is_empty()
                        && f.ensures.is_empty()
                        && !f.effects.iter().any(|(_, e)| e == "panic")
                }) {
                    return Err(r.pos.issue("E0705","cleanup requires a private non-panicking function with one borrowed resource and void result"));
                }
            }
        }
        Ok(types)
    }

    pub fn is_result(&self, ty: &Type) -> bool {
        matches!(ty, Type::Record(name) if self.results.contains_key(name))
    }

    pub fn resource(&self, ty: &Type) -> bool {
        matches!(ty, Type::Buffer)
            || matches!(ty, Type::Record(n) if self.resources.contains_key(n))
    }

    pub fn is_linear(&self, ty: &Type) -> bool {
        self.resource(ty)
            || matches!(ty, Type::Record(n) if self.results.contains_key(n)
            && self.records[n].iter().any(|(_,t)|self.resource(t)))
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
            Type::List(inner) if inner.index_source().is_some() => {
                Err(pos.error("collection-dependent indices cannot be list elements"))
            }
            Type::Borrow(inner) if !self.resource(inner) => {
                Err(pos.issue("E0704", "only resources can be borrowed"))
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
            let derives = if self.resources.contains_key(name) {
                ""
            } else if self.is_linear(&Type::Record(name.clone())) {
                "Default"
            } else if result {
                "Clone, Default"
            } else {
                "Clone"
            };
            if !derives.is_empty() {
                writeln!(code, "#[derive({derives})]").unwrap();
            }
            writeln!(code, "struct {} {{", rust_id("s", name)).unwrap();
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
            if let Some(Some(cleanup)) = self.resources.get(name) {
                writeln!(
                    code,
                    "impl Drop for {} {{ fn drop(&mut self) {{ {}(self); }} }}",
                    rust_id("s", name),
                    rust_id("f", cleanup)
                )
                .unwrap();
            }
        }
    }
}
