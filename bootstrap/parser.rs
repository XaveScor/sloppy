//! Frozen seed parser for building compiler/parser.sloppy with the v0.1.0 bootstrap.
use crate::ast::*;
use crate::integer::{IntKind, Interval};
use crate::lexer::{lex, Kind, Token};
use std::collections::BTreeSet;
use Expression as E;
use Statement as S;

pub fn parse(program: &mut Program, file: &str, text: &str, tests: bool) -> Result<()> {
    parse_tokens(program, lex(file, text, |_, _| {})?, tests).map(drop)
}

pub fn spellings<'a>(
    file: &str,
    text: &'a str,
    tests: bool,
) -> Result<(Vec<(Pos, &'a str)>, BTreeSet<Pos>)> {
    let mut raw = vec![];
    let tokens = lex(file, text, |pos, part| raw.push((pos.clone(), part)))?;
    let angles = parse_tokens(&mut Program::default(), tokens, tests)?;
    Ok((raw, angles))
}

fn parse_tokens(program: &mut Program, tokens: Vec<Token>, tests: bool) -> Result<BTreeSet<Pos>> {
    let mut p = Parser {
        tokens: tokens.into_iter().rev().collect(),
        angles: BTreeSet::new(),
    };
    let pos = p.pos();
    if p.eat("module") {
        if tests || program.module.is_some() {
            return Err(pos.issue("E0001", "unexpected module header"));
        }
        program.module = Some((pos, p.name()?));
        p.expect(";")?;
    }
    while p.at("import") {
        let pos = p.pos();
        p.expect("import")?;
        let mut path = p.name()?;
        while p.eat(".") {
            path.push('.');
            path.push_str(&p.name()?);
        }
        program.imports.push((pos, path));
        p.expect(";")?;
    }
    while p.peek().kind != Kind::End {
        let pos = p.pos();
        let public = p.eat("pub");
        if p.eat("const") {
            let name = p.name()?;
            p.expect(":")?;
            let Type::Number(kind, None) = p.ty()? else {
                return Err(pos.error("constants require an integer base type"));
            };
            p.expect("=")?;
            let value = p.endpoint()?;
            if !kind.bounds().includes(Interval::point(value)) {
                return Err(pos.issue("E0101", "constant out of range"));
            }
            p.expect(";")?;
            program.constants.push(Constant {
                pos,
                public,
                name,
                kind,
                value,
            });
        } else if p.eat("type") {
            let name = p.name()?;
            let generics = p.generics(false)?;
            p.expect("=")?;
            let mut variants = vec![p.ty()?];
            while p.eat("|") {
                variants.push(p.ty()?);
            }
            p.expect(";")?;
            program.nominal.push(Nominal {
                pos,
                public,
                name,
                generics,
                variants,
            });
        } else if p.at("struct") || p.at("resource") {
            let resource = p.eat("resource");
            if !resource {
                p.expect("struct")?;
            }
            let name = p.name()?;
            let generics = p.generics(false)?;
            if resource && !generics.is_empty() {
                return Err(pos.issue("E0901", "resources cannot be generic"));
            }
            let cleanup = if resource && p.eat("cleanup") {
                Some(p.name()?)
            } else {
                None
            };
            p.expect("{")?;
            let mut fields = p.comma_list("}", Parser::field)?;
            if resource {
                for field in &mut fields {
                    field.private = true;
                }
            }
            program.records.push(Record {
                generics,
                resource,
                cleanup,
                pos,
                name,
                public,
                fields,
            });
        } else {
            let external = p.eat("extern");
            if external {
                if public || tests || !matches!(&p.peek().kind, Kind::Str(abi) if abi == b"C") {
                    return Err(pos.issue(
                        "E0801",
                        "expected a private extern \"C\" declaration in a system module",
                    ));
                }
                p.tokens.pop();
            }
            let asynchronous = p.eat("async");
            let test = !external && p.eat("test");
            if test && (!tests || public) {
                return Err(pos.issue(
                    "E0001",
                    "private tests belong in the adjacent .test.sloppy file",
                ));
            }
            if !test {
                p.expect("fn")?;
            }
            let name = p.name()?;
            let generics = p.generics(true)?;
            if !generics.is_empty() && (test || external || name == "main") {
                return Err(pos.issue(
                    "E0901",
                    "main, tests and external functions cannot be generic",
                ));
            }
            let (params, result) = if test {
                (Vec::new(), Type::Void)
            } else {
                p.expect("(")?;
                let params = p.comma_list(")", Parser::parameter)?;
                p.expect("->")?;
                (params, p.ty()?)
            };
            let mut throws = vec![];
            if p.eat("throws") {
                loop {
                    throws.push((p.pos(), p.record_type()?));
                    if !p.eat("|") {
                        break;
                    }
                }
            }
            let mut requires = vec![];
            let mut ensures = vec![];
            while !test && (p.at("requires") || p.at("ensures")) {
                let pre = p.eat("requires");
                if !pre {
                    p.expect("ensures")?;
                }
                p.expect("(")?;
                let e = p.expr()?;
                p.expect(")")?;
                if pre {
                    requires.push(e);
                } else {
                    ensures.push(e);
                }
            }
            let body = if external {
                p.expect(";")?;
                vec![]
            } else {
                p.block()?
            };
            program.functions.push(Function {
                generics,
                asynchronous,
                external,
                pos,
                public,
                name,
                params,
                result,
                throws,
                requires,
                ensures,
                body,
                test,
            });
        }
    }
    Ok(p.angles)
}

struct Parser {
    tokens: Vec<Token>,
    angles: BTreeSet<Pos>,
}

impl Parser {
    fn peek(&self) -> &Token {
        self.tokens.last().unwrap()
    }
    fn pos(&self) -> Pos {
        self.peek().pos.clone()
    }
    fn at(&self, word: &str) -> bool {
        matches!(&self.peek().kind, Kind::Word(w) if w == word)
    }
    fn eat(&mut self, word: &str) -> bool {
        if !self.at(word) {
            return false;
        }
        self.tokens.pop();
        true
    }
    fn expect(&mut self, word: &str) -> Result<()> {
        if self.eat(word) {
            Ok(())
        } else {
            Err(self.pos().issue("E0001", format!("expected '{word}'")))
        }
    }
    fn name(&mut self) -> Result<String> {
        const KEYWORDS: &[&str] = &[
            "fn", "struct", "new", "if", "else", "for", "in", "while", "break", "continue", "true",
            "false", "let", "var", "return", "test", "try", "catch", "throw", "throws", "bool",
            "str", "void", "push", "bytes", "type", "module", "import", "pub", "requires",
            "ensures", "move", "borrow", "Buffer", "resource", "private", "extern", "const",
            "async", "await", "match",
        ];
        if let Kind::Word(w) = &self.peek().kind {
            let b = w.as_bytes()[0];
            if (b.is_ascii_alphabetic() || b == b'_')
                && !KEYWORDS.contains(&w.as_str())
                && IntKind::parse(w).is_none()
            {
                let name = w.clone();
                self.tokens.pop();
                return Ok(name);
            }
        }
        Err(self.pos().issue("E0001", "expected identifier"))
    }

    fn next_is(&self, word: &str) -> bool {
        matches!(self.tokens.iter().rev().nth(1).map(|t| &t.kind), Some(Kind::Word(w)) if w == word)
    }

    fn qualified(&mut self) -> Result<String> {
        let mut name = self.name()?;
        if self.eat(".") {
            name.push('.');
            name.push_str(&self.name()?);
        }
        Ok(name)
    }

    fn arg(&mut self) -> Result<Arg> {
        let label = if self.next_is(":") {
            let name = self.name()?;
            self.expect(":")?;
            Some(name)
        } else {
            None
        };
        Ok(Arg {
            label,
            value: self.expr()?,
        })
    }

    fn integer_kind(&self) -> Option<IntKind> {
        let Kind::Word(name) = &self.peek().kind else {
            return None;
        };
        IntKind::parse(name)
    }

    fn endpoint(&mut self) -> Result<i128> {
        let negative = self.eat("-");
        let Kind::Int(n) = self.peek().kind else {
            return Err(self
                .pos()
                .issue("E0001", "expected integer literal as range bound"));
        };
        self.tokens.pop();
        Ok(if negative {
            -i128::from(n)
        } else {
            i128::from(n)
        })
    }

    fn open_angle(&mut self) -> Result<()> {
        self.angles.insert(self.pos());
        self.expect("<")
    }

    // A closing angle can share a token with another close or an assignment.
    fn close_angle(&mut self) -> Result<()> {
        self.angles.insert(self.pos());
        if self.at(">>") || self.at(">=") {
            let token = self.tokens.last_mut().unwrap();
            let Kind::Word(word) = &mut token.kind else {
                unreachable!()
            };
            word.remove(0);
            token.pos.column += 1;
            Ok(())
        } else {
            self.expect(">")
        }
    }

    fn angle_list<T>(&mut self, mut parse: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        if !self.at("<") {
            return Ok(vec![]);
        }
        self.open_angle()?;
        let mut items = vec![parse(self)?];
        while self.eat(",") && !self.at(">") && !self.at(">>") && !self.at(">=") {
            items.push(parse(self)?);
        }
        self.close_angle()?;
        Ok(items)
    }

    fn generics(&mut self, functions: bool) -> Result<Vec<Generic>> {
        self.angle_list(|p| {
            let pos = p.pos();
            let name = p.name()?;
            let callback = if p.eat(":") {
                if !functions {
                    return Err(pos.issue("E0901", "structs accept only type parameters"));
                }
                p.expect("fn")?;
                p.expect("(")?;
                let params = p.comma_list(")", |p| {
                    if p.next_is(":") {
                        return p.binding();
                    }
                    Ok(Binding {
                        pos: p.pos(),
                        name: String::new(),
                        ty: p.ty()?,
                        private: false,
                    })
                })?;
                if params.len() > 1 && params.iter().any(|b| b.name.is_empty()) {
                    return Err(
                        pos.issue("E0901", "callbacks with multiple parameters require labels")
                    );
                }
                p.expect("->")?;
                Some(Prototype {
                    params,
                    result: p.ty()?,
                    throws: vec![],
                })
            } else {
                None
            };
            Ok(Generic {
                pos,
                name,
                callback,
            })
        })
    }

    fn index_source(&mut self) -> Result<String> {
        self.open_angle()?;
        let name = self.name()?;
        self.close_angle()?;
        Ok(name)
    }

    fn record_type(&mut self) -> Result<Type> {
        let name = self.qualified()?;
        let args = self.angle_list(Parser::ty)?;
        Ok(if args.is_empty() {
            Type::Record(name)
        } else {
            Type::Applied(name, args)
        })
    }

    fn ty(&mut self) -> Result<Type> {
        Ok(if self.eat("$Index") {
            Type::Index(IndexKind::Index, self.index_source()?)
        } else if self.eat("$LastIndex") {
            Type::Index(IndexKind::LastIndex, self.index_source()?)
        } else if let Some(kind) = self.integer_kind() {
            let pos = self.tokens.pop().unwrap().pos;
            if self.eat("(") {
                let lo = self.endpoint()?;
                self.expect("..")?;
                let hi = self.endpoint()?;
                self.expect(")")?;
                if lo > hi {
                    return Err(pos.issue("E0101", "range lower bound exceeds upper bound"));
                }
                let bounds = Interval { lo, hi };
                if !kind.bounds().includes(bounds) {
                    return Err(pos.issue(
                        "E0101",
                        format!("bounds {lo}..{hi} out of range for {}", kind.name()),
                    ));
                }
                Type::Number(kind, Some(bounds))
            } else {
                kind.ty()
            }
        } else if self.eat("Buffer") {
            Type::Buffer
        } else if self.at("borrow") {
            return Err(self
                .pos()
                .issue("E0704", "borrow types are only allowed on parameters"));
        } else if self.eat("bytes") {
            Type::bytes()
        } else if self.eat("str") {
            Type::Str
        } else if self.eat("bool") {
            Type::Bool
        } else if self.eat("void") {
            Type::Void
        } else if self.eat("[") {
            let item = self.ty()?;
            self.expect("]")?;
            Type::List(Box::new(item))
        } else {
            self.record_type()?
        })
    }

    fn field(&mut self) -> Result<Binding> {
        let private = self.eat("private");
        let mut field = self.binding()?;
        field.private = private;
        Ok(field)
    }

    fn binding(&mut self) -> Result<Binding> {
        self.typed_name(false)
    }

    fn parameter(&mut self) -> Result<Binding> {
        self.typed_name(true)
    }

    fn typed_name(&mut self, parameter: bool) -> Result<Binding> {
        let pos = self.pos();
        let name = self.name()?;
        self.expect(":")?;
        let borrowed = parameter && self.eat("borrow");
        let ty = self.ty()?;
        Ok(Binding {
            private: false,
            pos,
            name,
            ty: if borrowed {
                Type::Borrow(Box::new(ty))
            } else {
                ty
            },
        })
    }

    fn comma_list<T>(&mut self, end: &str, parse: fn(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let mut items = Vec::new();
        while !self.eat(end) {
            items.push(parse(self)?);
            if self.eat(end) {
                break;
            }
            self.expect(",")?;
        }
        Ok(items)
    }

    fn block(&mut self) -> Result<Block> {
        self.expect("{")?;
        let mut body = Vec::new();
        while !self.eat("}") {
            if self.peek().kind == Kind::End {
                return Err(self.pos().issue("E0001", "expected '}'"));
            }
            body.push(self.statement()?);
        }
        Ok(body)
    }

    fn arms(&mut self, catch: bool) -> Result<Vec<Arm>> {
        let start = self.pos();
        self.expect("{")?;
        let mut arms = vec![];
        while !self.eat("}") {
            let pos = self.pos();
            self.expect("(")?;
            let Binding { name, ty, .. } = self.binding()?;
            self.expect(")")?;
            let body = self.block()?;
            if catch && body.is_empty() {
                return Err(pos.issue("E0202", "empty catch block"));
            }
            arms.push(Arm {
                pos,
                name,
                ty,
                body,
            });
        }
        if arms.is_empty() {
            return Err(start.issue("E0001", "expected at least one typed arm"));
        }
        Ok(arms)
    }

    fn statement(&mut self) -> Result<Stmt> {
        let pos = self.pos();
        let kind = if self.at("try") && self.next_is("{") {
            self.expect("try")?;
            let body = self.block()?;
            if !self.eat("catch") {
                return Err(pos.issue("E0202", "try block requires a catch"));
            }
            S::Try(body, self.arms(true)?)
        } else if self.eat("match") {
            S::Match(self.expr()?, self.arms(false)?, None)
        } else if self.eat("if") {
            let cond = self.expr()?;
            let yes = self.block()?;
            let no = if !self.eat("else") {
                vec![]
            } else if self.at("if") {
                vec![self.statement()?]
            } else {
                self.block()?
            };
            S::If(cond, yes, no)
        } else if self.eat("while") {
            S::While(self.expr()?, self.block()?)
        } else if self.eat("for") {
            let first = self.name()?;
            let (index, name) = if self.eat(",") {
                (Some(first), self.name()?)
            } else {
                (None, first)
            };
            self.expect("in")?;
            let value = self.expr()?;
            let end = if self.eat("..") {
                Some(self.expr()?)
            } else {
                None
            };
            S::For(index, name, value, end, self.block()?)
        } else {
            let simple = if self.at("var") || self.at("let") {
                let mutable = self.eat("var");
                if !mutable {
                    self.expect("let")?;
                }
                let binding = self.binding()?;
                self.expect("=")?;
                S::Bind(mutable, binding.name, binding.ty, self.expr()?)
            } else if self.eat("throw") {
                S::Throw(self.expr()?)
            } else if self.eat("return") {
                S::Return(if self.at(";") {
                    None
                } else {
                    Some(self.expr()?)
                })
            } else if self.eat("break") {
                S::Break
            } else if self.eat("continue") {
                S::Continue
            } else if self.eat("push") {
                self.expect("(")?;
                let name = self.expr()?;
                self.expect(",")?;
                let item = self.expr()?;
                self.expect(")")?;
                S::Push(name, item)
            } else {
                let expr = self.expr()?;
                if self.eat("=") {
                    S::Assign(expr, self.expr()?)
                } else {
                    S::Call(expr)
                }
            };
            self.expect(";")?;
            simple
        };
        Ok(Stmt { pos, kind })
    }

    fn expr(&mut self) -> Result<Expr> {
        self.binary(1)
    }

    fn binary(&mut self, min: u8) -> Result<Expr> {
        let mut left = self.prefix()?;
        while let Kind::Word(op) = &self.peek().kind {
            let prec = match op.as_str() {
                "||" => 1,
                "&&" => 2,
                "==" | "!=" => 3,
                "<" | ">" | "<=" | ">=" => 4,
                "|" => 5,
                "^" => 6,
                "&" => 7,
                "<<" | ">>" => 8,
                "+" | "-" => 9,
                "*" | "/" | "%" => 10,
                _ => break,
            };
            if prec < min {
                break;
            }
            let op = op.clone();
            let pos = self.tokens.pop().unwrap().pos;
            let right = self.binary(prec + 1)?;
            left = Expr {
                pos,
                kind: E::Binary(op, Box::new(left), Box::new(right)),
            };
        }
        Ok(left)
    }

    // In expressions only a balanced <...> immediately followed by '('
    // introduces a specialization. Comparisons and shifts stay operators.
    fn starts_call(&self) -> bool {
        if !self.at("<") {
            return self.at("(");
        }
        let mut depth = 0;
        let mut tokens = self.tokens.iter().rev();
        while let Some(token) = tokens.next() {
            match &token.kind {
                Kind::Word(w) => match w.as_str() {
                    "<" => depth += 1,
                    ">" => depth -= 1,
                    ">>" => depth -= 2,
                    "[" | "]" | "." | "," | "(" | ")" | "-" | ".." => (),
                    _ if w
                        .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '$') => {
                    }
                    _ => return false,
                },
                Kind::Int(_) => (),
                _ => return false,
            }
            if depth <= 0 {
                return depth == 0
                    && matches!(tokens.next().map(|t| &t.kind), Some(Kind::Word(w)) if w=="(");
            }
        }
        false
    }

    fn call(&mut self, name: String, mode: CallMode) -> Result<Expression> {
        let types = self.angle_list(Parser::ty)?;
        self.expect("(")?;
        Ok(E::Call(
            name,
            types,
            self.comma_list(")", Parser::arg)?,
            mode,
        ))
    }

    fn prefix(&mut self) -> Result<Expr> {
        let pos = self.pos();
        if self.eat("move") {
            return Ok(Expr {
                pos,
                kind: E::Move(Box::new(self.prefix()?)),
            });
        }
        if self.eat("borrow") {
            return Ok(Expr {
                pos,
                kind: E::Borrow(Box::new(self.prefix()?)),
            });
        }
        if self.at("-") || self.at("!") || self.at("~") {
            let op = if self.eat("-") {
                if let Kind::Int(n) = self.peek().kind {
                    let n = -i128::from(n);
                    self.tokens.pop();
                    return Ok(Expr {
                        pos,
                        kind: E::Int(n),
                    });
                }
                "-"
            } else if self.eat("~") {
                "~"
            } else {
                self.expect("!")?;
                "!"
            };
            return Ok(Expr {
                pos,
                kind: E::Unary(op.into(), Box::new(self.prefix()?)),
            });
        }
        let kind = if self.at("try") || self.at("await") {
            let mode = CallMode {
                propagate: self.eat("try"),
                awaited: self.eat("await"),
            };
            let name = self.qualified()?;
            self.call(name, mode)?
        } else if self.eat("(") {
            let expr = self.expr()?;
            self.expect(")")?;
            expr.kind
        } else if self.eat("true") {
            E::Bool(true)
        } else if self.eat("false") {
            E::Bool(false)
        } else if self.eat("[") {
            E::List(self.comma_list("]", Parser::expr)?)
        } else if self.eat("new") {
            let name = self.record_type()?;
            self.expect("{")?;
            E::New(
                name,
                self.comma_list("}", |p| {
                    let key = p.name()?;
                    p.expect(":")?;
                    Ok((key, p.expr()?))
                })?,
            )
        } else if matches!(
            self.peek().kind,
            Kind::Int(_) | Kind::Str(_) | Kind::Bytes(_) | Kind::Byte(_)
        ) {
            match self.tokens.pop().unwrap().kind {
                Kind::Int(n) => E::Int(i128::from(n)),
                Kind::Str(s) => {
                    std::str::from_utf8(&s).map_err(|_| {
                        pos.issue("E0001", "invalid UTF-8 in str, use a byte string")
                    })?;
                    E::Str(s)
                }
                Kind::Bytes(s) => E::Bytes(s),
                Kind::Byte(n) => E::Byte(n),
                _ => unreachable!(),
            }
        } else {
            let name = if self.next_is("(")
                && (self.integer_kind().is_some()
                    || self.at("bytes")
                    || self.at("str")
                    || self.at("bool"))
            {
                let Kind::Word(w) = self.tokens.pop().unwrap().kind else {
                    unreachable!()
                };
                w
            } else {
                self.name()?
            };
            if self.starts_call() {
                self.call(name, CallMode::PLAIN)?
            } else {
                E::Var(name)
            }
        };
        let mut expr = Expr { pos, kind };
        loop {
            let pos = self.pos();
            let kind = if self.eat(".") {
                let field = self.name()?;
                if self.starts_call() {
                    let E::Var(module) = expr.kind else {
                        return Err(pos.issue("E0001", "expected a module name"));
                    };
                    self.call(format!("{module}.{field}"), CallMode::PLAIN)?
                } else {
                    E::Field(Box::new(expr), field)
                }
            } else if self.eat("[") {
                let index = self.expr()?;
                self.expect("]")?;
                E::Index(Box::new(expr), Box::new(index))
            } else {
                break;
            };
            expr = Expr { pos, kind };
        }
        Ok(expr)
    }
}
