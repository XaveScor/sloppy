use crate::integer::{IntKind, Interval};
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
    pub fn site(&self, msg: impl fmt::Display) -> String {
        format!("{self}: {msg}")
    }
}

pub type Result<T> = std::result::Result<T, Errors>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IndexKind {
    Index,
    LastIndex,
    Offset,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Type {
    Number(IntKind, Option<Interval>),
    Index(IndexKind, String),
    Bool,
    Str,
    Void,
    Buffer,
    // An exclusive loan, only valid in a parameter position.
    Borrow(Box<Type>),
    List(Box<Type>),
    Record(String),
    Applied(String, Vec<Type>),
    Param(String),
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(kind, bounds) => {
                f.write_str(kind.name())?;
                if let Some(Interval { lo, hi }) = bounds {
                    write!(f, "({lo}..={hi})")?;
                }
                Ok(())
            }
            Self::Index(IndexKind::Offset, name) => write!(f, "$Offset<{name}>"),
            Self::Index(IndexKind::Index, name) => write!(f, "$Index<{name}>"),
            Self::Index(IndexKind::LastIndex, name) => write!(f, "$LastIndex<{name}>"),
            Self::Bool => write!(f, "bool"),
            Self::Str => write!(f, "str"),
            Self::Void => write!(f, "void"),
            Self::Buffer => write!(f, "Buffer"),
            Self::Borrow(t) => write!(f, "borrow {t}"),
            Self::List(t) => write!(f, "[{t}]"),
            Self::Record(name) => write!(f, "{name}"),
            Self::Param(name) => f.write_str(name),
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
    // Compare exception sets once the specialized nominal types are available.
    pub callback_checks: Vec<(Pos, String, Prototype, Prototype)>,
    pub module: Option<(Pos, String)>,
    pub imports: Vec<(Pos, String)>,
    pub constants: Vec<Constant>,
    pub adapters: Vec<std::path::PathBuf>,
    pub nominal: Vec<Nominal>,
    pub records: Vec<Record>,
    pub functions: Vec<Function>,
}

pub struct Constant {
    pub pos: Pos,
    pub public: bool,
    pub name: String,
    pub kind: IntKind,
    pub value: i128,
}

#[derive(Clone)]
pub struct Nominal {
    pub generics: Vec<Generic>,
    pub pos: Pos,
    pub public: bool,
    pub name: String,
    pub variants: Vec<Type>,
}

#[derive(Clone)]
pub struct Generic {
    pub pos: Pos,
    pub name: String,
    pub callback: Option<Prototype>,
}

#[derive(Clone)]
pub struct Prototype {
    pub params: Vec<Binding>,
    pub result: Type,
    pub throws: Vec<(Pos, Type)>,
}

impl fmt::Display for Prototype {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("fn(")?;
        for (i, p) in self.params.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            if !p.name.is_empty() {
                write!(f, "{}: ", p.name)?;
            }
            write!(f, "{}", p.ty)?;
        }
        write!(f, ") -> {}", self.result)?;
        for (i, (_, ty)) in self.throws.iter().enumerate() {
            f.write_str(if i == 0 { " throws " } else { " | " })?;
            write!(f, "{ty}")?;
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct Record {
    pub generics: Vec<Generic>,
    pub resource: bool,
    pub cleanup: Option<String>,
    pub public: bool,
    pub pos: Pos,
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
    pub throws: Vec<(Pos, Type)>,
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
    Throw(Expr),
    Try(Block, Vec<Arm>),
    // Only if let has a fallback, including the implicit empty else.
    Match(Expr, Vec<Arm>, Option<Block>),
    Bind(bool, String, Type, Expr),
    Guard(String, Type, Expr, Block),
    Select(Expr, Vec<Case<Block>>),
    Assign(Expr, Assignment, Expr),
    Call(Expr),
    If(Expr, Block, Block),
    While(Expr, Block),
    For(Option<String>, String, Expr, Option<Expr>, bool, Block),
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
    pub pos: Pos,
    pub kind: Expression,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CallMode {
    pub propagate: bool,
    pub awaited: bool,
}

impl CallMode {
    pub const PLAIN: Self = Self {
        propagate: false,
        awaited: false,
    };
}

#[derive(Clone)]
pub enum Expression {
    Int(i128),
    Constant(IntKind, i128),
    Bool(bool),
    Str(Vec<u8>),
    Bytes(Vec<u8>),
    Byte(u8),
    List(Vec<Expr>),
    Var(String),
    Move(Box<Expr>),
    Borrow(Box<Expr>),
    New(Type, Vec<(String, Expr)>),
    Call(String, Vec<Type>, Vec<Arg>, CallMode),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>, bool),
    Choice(Box<Expr>, Vec<Case<Expr>>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
}
