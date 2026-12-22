use crate::ast::*;
use crate::integer::{IntKind, Interval};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub fn rust_id(prefix: &str, name: &str) -> String {
    if name.contains('<') {
        // Separate namespace, including the complete qualified specialization.
        let mut out = format!("{prefix}G");
        for byte in name.bytes() {
            write!(out, "{byte:02x}").unwrap();
        }
        return out;
    }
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
                | "BufferError"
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
                | "Utf8Error"
        )
}

impl Type {
    pub const INT64: Self = IntKind::I64.ty();
    pub const BYTE: Self = IntKind::U8.ty();
    pub const UINT64: Self = IntKind::U64.ty();

    pub fn bytes() -> Self {
        Self::List(Box::new(Self::BYTE))
    }

    pub fn is_bytes(&self) -> bool {
        matches!(self, Self::List(t) if **t == Self::BYTE)
    }

    pub fn numeric(&self) -> bool {
        matches!(self, Self::Number(..) | Self::Index(..))
    }

    pub fn base(&self) -> Self {
        match self {
            Self::Number(kind, _) => kind.ty(),
            Self::Index(..) => Self::UINT64,
            _ => self.clone(),
        }
    }

    pub fn string(&self) -> bool {
        matches!(self, Self::Str) || self.is_bytes()
    }

    pub fn indexable(&self) -> bool {
        self.string()
            || matches!(self, Self::List(_))
            || matches!(self, Self::Borrow(t) if matches!(**t, Self::List(_)))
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
            Self::Index(IndexKind::Offset, _) => Some(IntKind::U64.bounds()),
            Self::Index(..) => Some(Interval {
                lo: 0,
                hi: IntKind::U64.bounds().hi - 1,
            }),
            _ => None,
        }
    }

    pub fn rust(&self) -> String {
        match self {
            Self::Number(kind, _) => kind.rust().into(),
            Self::Index(..) => IntKind::U64.rust().into(),
            Self::Bool => "bool".into(),
            Self::Void => "()".into(),
            Self::Buffer => "Buffer".into(),
            Self::Borrow(t) => format!("&mut {}", t.rust()),
            Self::Str => "Str".into(),
            Self::List(_) if self.is_bytes() => "Str".into(),
            Self::List(item) => format!("Rc<Vec<{}>>", item.rust()),
            Self::Record(n) => rust_id("s", n),
            Self::Param(_) => "_".into(), // Only used while checking a template.
            Self::Applied(..) => unreachable!("unexpanded generic type"),
        }
    }
}

pub struct Signature {
    pub asynchronous: bool,
    pub labels: Vec<String>,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub params: Vec<Type>,
    pub result: Type,
    pub throws: Vec<String>,
}

type Fields = Vec<(String, Type)>;

pub struct Variant {
    pub ty: Type,
    pub indirect: bool,
}

pub struct Types {
    pub resources: BTreeMap<String, Option<String>>,
    pub private: BTreeMap<String, BTreeSet<String>>,
    pub nominal: BTreeMap<String, Vec<Variant>>,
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
            records: BTreeMap::new(),
            signatures: BTreeMap::new(),
        };
        let strings = List(Box::new(Type::bytes()));
        for name in ["BufferError", "Utf8Error"] {
            types
                .records
                .insert(name.into(), vec![("message".into(), Str)]);
        }
        for (name, params, result, error) in [
            ("args", vec![], strings, None),
            ("buffer", vec![("length", Type::UINT64)], Buffer, None),
            (
                "buffer_len",
                vec![("buffer", Borrow(Box::new(Buffer)))],
                Type::UINT64,
                None,
            ),
            (
                "buffer_prefix",
                vec![
                    ("buffer", Borrow(Box::new(Buffer))),
                    ("length", Type::UINT64),
                ],
                Type::bytes(),
                Some("BufferError"),
            ),
            (
                "buffer_append",
                vec![
                    ("output", Borrow(Box::new(Buffer))),
                    ("data", Type::bytes()),
                ],
                Void,
                None,
            ),
            ("freeze", vec![("buffer", Buffer)], Type::bytes(), None),
            ("assert", vec![("condition", Bool)], Void, None),
            (
                "utf8",
                vec![("data", Type::bytes())],
                Str,
                Some("Utf8Error"),
            ),
        ] {
            let (labels, params) = params
                .into_iter()
                .map(|(label, ty)| (String::from(label), ty))
                .unzip();
            types.signatures.insert(
                name.into(),
                Signature {
                    asynchronous: false,
                    labels,
                    requires: vec![],
                    ensures: vec![],
                    params,
                    result,
                    throws: error.into_iter().map(String::from).collect(),
                },
            );
        }
        types
    }

    pub fn collect(program: &mut Program) -> Result<Self> {
        let mut types = Self::prelude();
        for n in &program.nominal {
            let variants = n
                .variants
                .iter()
                .cloned()
                .map(|ty| Variant {
                    ty,
                    indirect: false,
                })
                .collect();
            if types.records.contains_key(&n.name)
                || types.nominal.insert(n.name.clone(), variants).is_some()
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
            for field in &r.fields {
                if fields.iter().any(|(n, _)| n == &field.name) {
                    return Err(field.pos.error(format!("duplicate field '{}'", field.name)));
                }
                fields.push((field.name.clone(), field.ty.clone()));
            }
            types.records.insert(r.name.clone(), fields);
        }
        for r in &program.records {
            for field in &r.fields {
                field.ty.validate_index(&field.pos, std::iter::empty())?;
                types.validate(&field.pos, &field.ty)?;
                if types.resource(&field.ty) {
                    return Err(field
                        .pos
                        .issue("E0705", "a struct cannot contain a resource"));
                }
            }
        }
        for n in &program.nominal {
            for (i, ty) in n.variants.iter().enumerate() {
                ty.validate_index(&n.pos, std::iter::empty())?;
                types.validate(&n.pos, ty)?;
                if types.resource(ty) {
                    return Err(n
                        .pos
                        .issue("E0705", "a nominal type cannot contain a resource"));
                }
                if n.variants[..i].contains(ty) {
                    return Err(n
                        .pos
                        .error(format!("duplicate alternative '{ty}' in '{}'", n.name)));
                }
            }
        }
        types.validate_layouts(program)?;
        for (pos, name, expected, actual) in &program.callback_checks {
            // Named sets and reordered declarations describe the same effects.
            let effects = |proto: &Prototype| -> Result<BTreeSet<String>> {
                Ok(types
                    .expand_throws(&proto.throws)?
                    .into_iter()
                    .map(|(_, name)| name)
                    .collect())
            };
            if effects(expected)? != effects(actual)? {
                return Err(pos.issue(
                    "E0901",
                    format!("callback '{name}' does not match {expected}, got {actual}"),
                ));
            }
        }
        for (name, callback) in &program.callbacks {
            for param in &callback.params {
                types.validate(&param.pos, &param.ty)?;
            }
            let throws = types
                .expand_throws(&callback.throws)?
                .into_iter()
                .map(|(_, name)| name)
                .collect();
            types.signatures.insert(
                name.clone(),
                Signature {
                    asynchronous: false,
                    labels: callback.params.iter().map(|p| p.name.clone()).collect(),
                    requires: vec![],
                    ensures: vec![],
                    params: callback.params.iter().map(|p| p.ty.clone()).collect(),
                    result: callback.result.clone(),
                    throws,
                },
            );
        }
        let mut symbols = BTreeSet::new();
        let mut names = BTreeSet::new();
        for f in &mut program.functions {
            if builtin(&f.name)
                || types.nominal.contains_key(&f.name)
                || types.records.contains_key(&f.name)
                || types.signatures.contains_key(&f.name)
                || !names.insert(&f.name)
            {
                return Err(f.pos.error(format!("duplicate function '{}'", f.name)));
            }
            if f.name == "main" && !f.throws.is_empty() {
                return Err(f.pos.issue("E0202", "main must handle all exceptions"));
            }
            f.throws = types
                .expand_throws(&f.throws)?
                .into_iter()
                .map(|(pos, name)| (pos, Type::Record(name)))
                .collect();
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
                    asynchronous: f.asynchronous,
                    labels: f.params.iter().map(|p| p.name.clone()).collect(),
                    requires: f.requires.clone(),
                    ensures: f.ensures.clone(),
                    params: f.params.iter().map(|p| p.ty.clone()).collect(),
                    result: f.result.clone(),
                    throws: f.throws.iter().map(|(_, n)| n.to_string()).collect(),
                },
            );
        }
        for r in &program.records {
            if let Some(cleanup) = &r.cleanup {
                let borrowed = Type::Borrow(Box::new(Type::Record(r.name.clone())));
                if !program.functions.iter().any(|f| {
                    f.name == *cleanup
                        && !f.asynchronous
                        && !f.test
                        && !f.public
                        && !f.external
                        && f.params.len() == 1
                        && f.params[0].ty == borrowed
                        && f.result == Type::Void
                        && f.requires.is_empty()
                        && f.ensures.is_empty()
                        && f.throws.is_empty()
                }) {
                    return Err(r.pos.issue("E0705","cleanup requires a private non-throwing synchronous function with one borrowed resource and void result"));
                }
            }
        }
        Ok(types)
    }

    // Keep source names for inspect, but check each exception structure
    // independently for both ordinary functions and static callbacks.
    fn expand_throws(&self, declared: &[(Pos, Type)]) -> Result<Vec<(Pos, String)>> {
        let mut names = BTreeSet::new();
        let mut result = Vec::new();
        for (pos, ty) in declared {
            for case in self.exception_cases(pos, ty)? {
                let name = case.name;
                if !names.insert(name.clone()) {
                    return Err(pos.issue("E0202", format!("duplicate exception '{name}'")));
                }
                result.push((pos.clone(), name));
            }
        }
        Ok(result)
    }

    pub fn scalar_base(&self, name: &str) -> Option<&Type> {
        let [variant] = self.nominal.get(name)?.as_slice() else {
            return None;
        };
        let ty = &variant.ty;
        (ty.numeric() || ty.string() || *ty == Type::Bool).then_some(ty)
    }

    pub fn resource(&self, ty: &Type) -> bool {
        matches!(ty, Type::Buffer)
            || matches!(ty, Type::Record(n) if self.resources.contains_key(n))
    }

    pub fn aggregate(&self, ty: &Type) -> bool {
        match ty {
            // Revalidate every loan after substituting the concrete argument.
            Type::List(_) | Type::Param(_) => true,
            Type::Record(n) if self.nominal.contains_key(n) => {
                let variants = &self.nominal[n];
                variants.len() > 1 || self.aggregate(&variants[0].ty)
            }
            Type::Record(n) => self.records.contains_key(n) && !self.resources.contains_key(n),
            _ => false,
        }
    }

    pub fn validate(&self, pos: &Pos, ty: &Type) -> Result<()> {
        match ty {
            Type::List(inner) if inner.index_source().is_some() => {
                Err(pos.error("collection-dependent indices cannot be list elements"))
            }
            Type::Borrow(inner) => {
                self.validate(pos, inner)?;
                if self.resource(inner) || self.aggregate(inner) {
                    Ok(())
                } else {
                    Err(pos.issue(
                        "E0704",
                        "borrow requires a resource, struct, list or aggregate nominal type",
                    ))
                }
            }
            Type::List(inner) if self.resource(inner) => {
                Err(pos.issue("E0705", "a list cannot contain linear values"))
            }
            Type::List(inner) => self.validate(pos, inner),
            Type::Record(n) if !self.records.contains_key(n) && !self.nominal.contains_key(n) => {
                Err(pos.error(format!("unknown type '{n}'")))
            }
            Type::Void => Err(pos.error("void is only allowed as a function result")),
            _ => Ok(()),
        }
    }

    fn validate_layouts(&mut self, program: &Program) -> Result<()> {
        // Known types have both a finite representation and a finite value.
        // A list always has the empty value, regardless of its element type.
        fn width(ty: &Type, known: &BTreeMap<String, usize>) -> Option<usize> {
            match ty {
                Type::Record(n) => known.get(n).copied(),
                _ => Some(1),
            }
        }
        let mut known = BTreeMap::new();
        while known.len() < self.records.len() + self.nominal.len() {
            let old = known.len();
            for (name, fields) in &self.records {
                if known.contains_key(name) {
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
                    known.insert(name.clone(), n);
                }
            }
            for (name, variants) in &self.nominal {
                if known.contains_key(name) {
                    continue;
                }
                if let Some(widths) = variants
                    .iter()
                    .map(|v| width(&v.ty, &known))
                    .collect::<Option<Vec<_>>>()
                {
                    known.insert(
                        name.clone(),
                        widths.into_iter().max().unwrap() + usize::from(variants.len() > 1),
                    );
                }
            }
            if known.len() != old {
                continue;
            }
            // Inline expansion stalled. A sum with a finite alternative can
            // break a cycle. Only its unresolved payloads need indirection.
            if let Some((name, variants)) = self.nominal.iter_mut().find(|(name, variants)| {
                !known.contains_key(*name)
                    && variants.iter().any(|v| width(&v.ty, &known).is_some())
            }) {
                let mut largest = 1;
                for v in variants {
                    match width(&v.ty, &known) {
                        Some(n) => largest = largest.max(n),
                        None => v.indirect = true,
                    }
                }
                known.insert(name.clone(), largest + 1);
                continue;
            }
            let (name, pos) = program
                .records
                .iter()
                .map(|r| (&r.name, &r.pos))
                .chain(program.nominal.iter().map(|n| (&n.name, &n.pos)))
                .find(|(name, _)| !known.contains_key(*name))
                .unwrap();
            return Err(pos.error(format!("recursive layout for '{name}' has no finite value")));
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
        for (name, variants) in &self.nominal {
            if crate::generics::symbolic(name) {
                continue;
            }
            let eq = if self.scalar_base(name).is_some() {
                ", PartialEq"
            } else {
                ""
            };
            writeln!(code, "#[derive(Clone{eq})] enum {} {{", rust_id("s", name)).unwrap();
            for (i, v) in variants.iter().enumerate() {
                let ty = v.ty.rust();
                let payload = if v.indirect { format!("Rc<{ty}>") } else { ty };
                writeln!(code, "V{i}({payload}),").unwrap();
            }
            code.push_str("}\n");
        }
        for (name, fields) in &self.records {
            if crate::generics::symbolic(name) {
                continue;
            }
            if !self.resources.contains_key(name) {
                writeln!(code, "#[derive(Clone)]").unwrap();
            }
            writeln!(code, "struct {} {{", rust_id("s", name)).unwrap();
            for (field, t) in fields {
                writeln!(code, "m_{field}: {},", t.rust()).unwrap();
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
