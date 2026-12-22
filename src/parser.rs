use crate::ast::*;
use crate::lexer::{lex, Kind, Token};
use Expression as E;
use Statement as S;

pub fn parse(program: &mut Program, file: &str, text: &str, tests: bool) -> Result<()> {
    let mut p = Parser {
        tokens: lex(file, text)?.into_iter().rev().collect(),
    };
    while p.peek().kind != Kind::End {
        let pos = p.pos();
        if p.eat("struct") {
            let name = p.name()?;
            p.expect("{")?;
            let fields = p.comma_list("}", Parser::binding)?;
            program.records.push(Record { pos, name, fields });
        } else {
            let test = p.eat("test");
            if test && !tests {
                return Err(pos.error("tests belong in the adjacent .test.sloppy file"));
            }
            if !test {
                p.expect("fn")?;
            }
            let name = p.name()?;
            let (params, result) = if test {
                (Vec::new(), Type::Void)
            } else {
                p.expect("(")?;
                let params = p.comma_list(")", Parser::binding)?;
                p.expect("->")?;
                (params, p.ty()?)
            };
            let effects = if p.eat("effects") {
                p.expect("(")?;
                p.comma_list(")", |p| Ok((p.pos(), p.name()?)))?
            } else {
                Vec::new()
            };
            let body = p.block()?;
            program.functions.push(Function {
                pos,
                name,
                params,
                result,
                effects,
                body,
                test,
            });
        }
    }
    Ok(())
}

struct Parser {
    tokens: Vec<Token>,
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
            Err(self.pos().error(format!("expected '{word}'")))
        }
    }
    fn name(&mut self) -> Result<String> {
        const KEYWORDS: &[&str] = &[
            "fn", "struct", "new", "if", "else", "for", "in", "while", "break", "continue", "true",
            "false", "let", "var", "return", "test", "effects", "int", "bool", "str", "void",
            "push",
        ];
        if let Kind::Word(w) = &self.peek().kind {
            let b = w.as_bytes()[0];
            if (b.is_ascii_alphabetic() || b == b'_') && !KEYWORDS.contains(&w.as_str()) {
                let name = w.clone();
                self.tokens.pop();
                return Ok(name);
            }
        }
        Err(self.pos().error("expected identifier"))
    }

    fn ty(&mut self) -> Result<Type> {
        Ok(if self.eat("int") {
            Type::Int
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
            Type::Record(self.name()?)
        })
    }

    fn binding(&mut self) -> Result<Binding> {
        let pos = self.pos();
        let name = self.name()?;
        self.expect(":")?;
        Ok(Binding {
            pos,
            name,
            ty: self.ty()?,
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
                return Err(self.pos().error("expected '}'"));
            }
            body.push(self.statement()?);
        }
        Ok(body)
    }

    fn statement(&mut self) -> Result<Stmt> {
        let pos = self.pos();
        let kind = if self.eat("if") {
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
            let name = self.name()?;
            self.expect("in")?;
            S::For(name, self.expr()?, self.block()?)
        } else {
            let simple = if self.at("var") || self.at("let") {
                let mutable = self.eat("var");
                if !mutable {
                    self.expect("let")?;
                }
                let binding = self.binding()?;
                self.expect("=")?;
                S::Bind(mutable, binding.name, binding.ty, self.expr()?)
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
                let name = self.name()?;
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
                "+" | "-" => 5,
                "*" | "/" | "%" => 6,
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

    fn prefix(&mut self) -> Result<Expr> {
        let pos = self.pos();
        if self.at("-") || self.at("!") {
            let op = if self.eat("-") {
                if let Kind::Int(n) = self.peek().kind {
                    let n = i64::try_from(-i128::from(n))
                        .map_err(|_| pos.error("integer out of range"))?;
                    self.tokens.pop();
                    return Ok(Expr {
                        pos,
                        kind: E::Int(n),
                    });
                }
                "-"
            } else {
                self.expect("!")?;
                "!"
            };
            return Ok(Expr {
                pos,
                kind: E::Unary(op.into(), Box::new(self.prefix()?)),
            });
        }
        let kind = if self.eat("(") {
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
            let name = self.name()?;
            self.expect("{")?;
            E::New(
                name,
                self.comma_list("}", |p| {
                    let key = p.name()?;
                    p.expect(":")?;
                    Ok((key, p.expr()?))
                })?,
            )
        } else if matches!(self.peek().kind, Kind::Int(_) | Kind::Str(_)) {
            match self.tokens.pop().unwrap().kind {
                Kind::Int(n) => {
                    E::Int(i64::try_from(n).map_err(|_| pos.error("integer out of range"))?)
                }
                Kind::Str(s) => E::Str(s),
                _ => unreachable!(),
            }
        } else {
            let name = self.name()?;
            if self.eat("(") {
                E::Call(name, self.comma_list(")", Parser::expr)?)
            } else {
                E::Var(name)
            }
        };
        let mut expr = Expr { pos, kind };
        loop {
            let pos = self.pos();
            let kind = if self.eat(".") {
                E::Field(Box::new(expr), self.name()?)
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
