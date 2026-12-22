use std::{fmt, rc::Rc};

#[derive(Clone, Debug)]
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

impl Pos {
    pub fn error(&self, msg: impl fmt::Display) -> String {
        format!("{self}: {msg}")
    }
}

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Type {
    Int,
    Bool,
    Str,
    Void,
    List(Box<Type>),
    Record(String),
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int => write!(f, "int"),
            Self::Bool => write!(f, "bool"),
            Self::Str => write!(f, "str"),
            Self::Void => write!(f, "void"),
            Self::List(t) => write!(f, "[{t}]"),
            Self::Record(name) => write!(f, "{name}"),
        }
    }
}

#[derive(Default)]
pub struct Program {
    pub records: Vec<Record>,
    pub functions: Vec<Function>,
}

pub struct Record {
    pub pos: Pos,
    pub name: String,
    pub fields: Vec<Binding>,
}

pub struct Binding {
    pub pos: Pos,
    pub name: String,
    pub ty: Type,
}

pub struct Function {
    pub pos: Pos,
    pub name: String,
    pub params: Vec<Binding>,
    pub result: Type,
    pub effects: Vec<(Pos, String)>,
    pub body: Block,
    pub test: bool,
}

pub type Block = Vec<Stmt>;

pub struct Stmt {
    pub pos: Pos,
    pub kind: Statement,
}

pub enum Statement {
    Bind(bool, String, Type, Expr),
    Assign(Expr, Expr),
    Push(String, Expr),
    Call(Expr),
    If(Expr, Block, Block),
    While(Expr, Block),
    For(String, Expr, Block),
    Return(Option<Expr>),
    Break,
    Continue,
}

pub struct Expr {
    pub pos: Pos,
    pub kind: Expression,
}

pub enum Expression {
    Int(i64),
    Bool(bool),
    Str(Vec<u8>),
    List(Vec<Expr>),
    Var(String),
    New(String, Vec<(String, Expr)>),
    Call(String, Vec<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
}
