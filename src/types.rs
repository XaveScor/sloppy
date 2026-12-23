use crate::ast::*;
use crate::integer::{Int, IntKind, Interval};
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
        matches!(self.storage(), Self::Number(..) | Self::Index(..))
    }

    pub fn storage(&self) -> &Self {
        match self {
            Self::Refined(r) => r.base.storage(),
            _ => self,
        }
    }

    pub fn base(&self) -> Self {
        match self.storage() {
            Self::Number(kind, _) => kind.ty(),
            Self::Index(..) => Self::UINT64,
            other => other.clone(),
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
        match self.storage() {
            Self::Number(kind, bounds) => Some(bounds.unwrap_or_else(|| kind.bounds())),
            Self::Index(IndexKind::Offset, _) => Some(IntKind::U64.bounds()),
            Self::Index(..) => Some(Interval {
                lo: Int::ZERO,
                hi: IntKind::U64.bounds().hi.prev(),
            }),
            _ => None,
        }
    }

    pub fn rust(&self) -> String {
        match self {
            Self::Refined(r) => r.base.rust(),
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
            Self::Tuple(items) => format!(
                "({})",
                items.iter().map(Type::rust).collect::<Vec<_>>().join(",")
            ),
            Self::Applied(..) => unreachable!("unexpanded generic type"),
        }
    }
}

pub struct Signature {
    pub strict: bool,
    pub pure: bool,
    pub template: Option<Block>,
    pub outputs: Vec<String>,
    pub asynchronous: bool,
    pub labels: Vec<String>,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub params: Vec<Type>,
    pub result: Type,
    pub failures: Vec<String>,
}

type Fields = Vec<(String, Type)>;

pub struct Types {
    pub refinements: BTreeMap<String, Type>,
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
            refinements: BTreeMap::new(),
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
                    strict: false,
                    pure: false,
                    template: None,
                    outputs: vec![],
                    requires: vec![],
                    ensures: vec![],
                    params,
                    result,
                    failures: error.into_iter().map(String::from).collect(),
                },
            );
        }
        types
    }

    pub fn collect(program: &Program) -> Self {
        let mut types = Self::prelude();
        for n in &program.nominal {
            if let Some(ty) = &n.refinement {
                types.refinements.insert(n.name.clone(), ty.clone());
            } else {
                types.nominal.insert(n.name.clone(), n.variants.clone());
            }
        }
        for r in &program.records {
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
            let fields = r
                .fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect();
            types.records.insert(r.name.clone(), fields);
        }
        for (name, callback) in &program.callbacks {
            types.signatures.insert(
                name.clone(),
                Signature {
                    asynchronous: false,
                    labels: callback.params.iter().map(|p| p.name.clone()).collect(),
                    strict: false,
                    pure: false,
                    template: None,
                    outputs: vec![],
                    requires: vec![],
                    ensures: vec![],
                    params: callback.params.iter().map(|p| p.ty.clone()).collect(),
                    result: callback.result.clone(),
                    failures: callback
                        .failures
                        .iter()
                        .map(|(_, ty)| ty.to_string())
                        .collect(),
                },
            );
        }
        for f in &program.functions {
            if f.test {
                continue;
            }
            types.signatures.insert(
                f.name.clone(),
                Signature {
                    asynchronous: f.asynchronous,
                    labels: f.params.iter().map(|p| p.name.clone()).collect(),
                    template: f.pure.then(|| f.body.clone()),
                    strict: f.strict,
                    pure: f.pure,
                    outputs: f.outputs.clone(),
                    requires: f.requires.clone(),
                    ensures: f.ensures.clone(),
                    params: f.params.iter().map(|p| p.ty.clone()).collect(),
                    result: f.result.clone(),
                    failures: f.failures.iter().map(|(_, n)| n.to_string()).collect(),
                },
            );
        }
        types.records.insert("Success".into(), vec![]);
        for sig in types.signatures.values().filter(|s| !s.failures.is_empty()) {
            for group in [false, true] {
                let name = Self::status_name(&sig.failures, group);
                types.nominal.entry(name).or_insert_with(|| {
                    let mut alternatives = sig.failures.clone();
                    if group {
                        alternatives.insert(0, "Success".into());
                    }
                    alternatives
                        .into_iter()
                        .map(|n| Variant {
                            ty: Type::Record(n),
                            indirect: false,
                        })
                        .collect()
                });
            }
        }
        types
    }

    pub fn status_name(errors: &[String], group: bool) -> String {
        let success = if group { "Success | " } else { "" };
        format!("$status<{success}{}>", errors.join(" | "))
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
            Type::Refined(r) => self.validate(pos, &r.base),
            Type::Tuple(items) => {
                for t in items {
                    self.validate(pos, t)?;
                    if self.resource(t) || t.index_source().is_some() {
                        return Err(pos.issue(
                            "E0705",
                            "cannot store linear or dependent values in a tuple",
                        ));
                    }
                }
                Ok(())
            }
            Type::List(inner) if inner.index_source().is_some() => {
                Err(pos.error("collection-dependent indices cannot be list elements"))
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
            if crate::frontend::symbolic(name) {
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
            if crate::frontend::symbolic(name) {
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
