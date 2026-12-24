use crate::integer::{Int, IntKind};
use std::{fmt, rc::Rc};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub file: Rc<str>,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for Pos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

pub use crate::diagnostic::Errors;
impl Pos {
    pub fn error(&self, msg: impl fmt::Display) -> Errors {
        self.issue("E0100", msg)
    }
    pub fn issue(&self, code: &'static str, msg: impl fmt::Display) -> Errors {
        Errors::new(code, Some(self.clone()), msg.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Errors>;

#[derive(Clone)]
pub struct Refinement {
    pub name: String,
    pub binder: String,
    pub conditions: Vec<Expr>,
    pub base: Type,
    pub local: bool,
}

impl PartialEq for Refinement {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.conditions[0].pos == other.conditions[0].pos
            && self.base == other.base
    }
}
impl Eq for Refinement {}
impl fmt::Debug for Refinement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Type {
    Refined(Rc<Refinement>),
    Number(IntKind),
    Bool,
    Str,
    Void,
    Buffer,
    // An exclusive loan, only valid in a parameter position.
    Borrow(Box<Type>),
    List(Box<Type>),
    Record(String),
    Tuple(Vec<Type>),
    Applied(String, Vec<Type>),
    Param(String),
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refined(r) => f.write_str(&r.name),
            Self::Number(kind) => f.write_str(kind.name()),
            Self::Bool => write!(f, "bool"),
            Self::Str => write!(f, "str"),
            Self::Void => write!(f, "void"),
            Self::Buffer => write!(f, "Buffer"),
            Self::Borrow(t) => write!(f, "borrow {t}"),
            Self::List(t) => write!(f, "[{t}]"),
            Self::Record(name) => f.write_str(
                name.strip_prefix("$status<")
                    .and_then(|n| n.strip_suffix('>'))
                    .unwrap_or(name),
            ),
            Self::Param(name) => f.write_str(name),
            Self::Tuple(parts) => write!(
                f,
                "({})",
                parts
                    .iter()
                    .map(Type::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Applied(name, args) => {
                write!(f, "{name}<")?;
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{arg}")?;
                }
                f.write_str(">")
            }
        }
    }
}

#[derive(Default)]
pub struct Program {
    // Signatures of static callbacks while checking unspecialized bodies.
    pub callbacks: std::collections::BTreeMap<String, Prototype>,
    pub module: Option<(Pos, String)>,
    pub imports: Vec<(Pos, String)>,
    pub constants: Vec<Constant>,
    pub nominal: Vec<Nominal>,
    pub records: Vec<Record>,
    pub functions: Vec<Function>,
}

pub struct Constant {
    pub public: bool,
    pub name: String,
    pub kind: IntKind,
    pub value: Int,
}

#[derive(Clone)]
pub struct Variant {
    pub ty: Type,
    pub indirect: bool,
}

#[derive(Clone)]
pub struct Nominal {
    pub refinement: Option<Type>,
    pub generics: Vec<Generic>,
    pub public: bool,
    pub name: String,
    pub variants: Vec<Variant>,
}

#[derive(Clone)]
pub struct Generic {
    pub name: String,
    pub callback: Option<Prototype>,
}

#[derive(Clone)]
pub struct Prototype {
    pub params: Vec<Binding>,
    pub result: Type,
    pub failures: Vec<(Pos, Type)>,
}

#[derive(Clone)]
pub struct Record {
    pub generics: Vec<Generic>,
    pub resource: bool,
    pub cleanup: Option<String>,
    pub public: bool,
    pub name: String,
    pub fields: Vec<Binding>,
}

#[derive(Clone)]
pub struct Binding {
    pub private: bool,
    pub pos: Pos,
    pub name: String,
    pub ty: Type,
}

#[derive(Clone)]
pub struct Function {
    pub pure: bool,
    pub outputs: Vec<String>,
    pub generics: Vec<Generic>,
    pub asynchronous: bool,
    pub external: bool,
    pub public: bool,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub pos: Pos,
    pub name: String,
    pub params: Vec<Binding>,
    pub result: Type,
    pub failures: Vec<(Pos, Type)>,
    pub body: Block,
    pub test: bool,
}

pub type Block = Vec<Stmt>;

#[derive(Clone)]
pub struct Stmt {
    pub pos: Pos,
    pub kind: Statement,
}

#[derive(Clone)]
pub struct Arm {
    pub pos: Pos,
    pub name: String,
    pub ty: Type,
    pub body: Block,
}

#[derive(Clone)]
pub struct Pattern {
    pub start: Expr,
    pub end: Option<Expr>,
    pub inclusive: bool,
}

#[derive(Clone)]
pub enum Selector {
    Product(Vec<Selector>),
    Capture(String),
    Variant(String, Type),
    Values(Vec<Pattern>),
    Else,
}

#[derive(Clone)]
pub struct Case<T> {
    pub pos: Pos,
    pub selector: Selector,
    pub action: T,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Assignment {
    Set,
    Add,
    Subtract,
    Push,
}

#[derive(Clone)]
pub enum Statement {
    ReturnError(Expr),
    IfLet(Expr, Arm, Block),
    Unpack(Vec<String>, Expr),
    Bind(bool, String, Option<Type>, Expr),
    Guard(String, Type, Expr, Block),
    Select(Expr, Vec<Case<Block>>),
    Assign(Expr, Assignment, Expr),
    Call(Expr),
    If(Expr, Block, Block),
    While(Expr, Block, crate::frontend::facts::Statements),
    For(
        Option<String>,
        String,
        Expr,
        Option<Expr>,
        bool,
        Block,
        crate::frontend::facts::Statements,
    ),
    Return(Option<Expr>),
    Break,
    Continue,
}

#[derive(Clone)]
pub struct Arg {
    pub label: Option<String>,
    pub value: Expr,
}

#[derive(Clone)]
pub struct Expr {
    // The host adds synthetic block nodes for match arms. All actual
    // expressions keep their expanded Sloppy tree for the proof passes.
    pub tree: Option<Rc<crate::frontend::facts::Tree>>,
    pub pos: Pos,
    pub kind: Expression,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CallMode {
    pub propagate: bool,
    pub awaited: bool,
}

#[derive(Clone)]
pub enum Expression {
    Block(Block),
    Int(Int),
    Constant(IntKind, Int),
    Bool(bool),
    Str(Vec<u8>),
    Bytes(Vec<u8>),
    Byte(u8),
    List(Vec<Expr>),
    Var(String),
    Move(Box<Expr>),
    Borrow(Box<Expr>),
    New(Type, Vec<(String, Expr)>),
    Call(String, Vec<Arg>, CallMode),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>, bool),
    Choice(Box<Expr>, Vec<Case<Expr>>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
}
