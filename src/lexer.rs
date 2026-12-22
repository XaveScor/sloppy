use crate::ast::{Pos, Result};

#[derive(Debug, PartialEq)]
pub enum Kind {
    Word(String),
    Int(u64),
    Str(Vec<u8>),
    Bytes(Vec<u8>),
    Byte(u8),
    End,
}

pub struct Token {
    pub pos: Pos,
    pub kind: Kind,
}

struct Lexer<'a> {
    rest: &'a [u8],
    pos: Pos,
    index_type: bool,
}

impl Lexer<'_> {
    fn take(&mut self) -> Option<u8> {
        let (&b, rest) = self.rest.split_first()?;
        self.rest = rest;
        if b == b'\n' {
            self.pos.line += 1;
            self.pos.column = 1;
        } else {
            self.pos.column += 1;
        }
        Some(b)
    }

    fn literal(&mut self, quote: u8, pos: &Pos) -> Result<Kind> {
        let mut bytes = Vec::new();
        loop {
            let b = match self.take() {
                Some(b) if b == quote => break,
                Some(b'\\') => match self.take() {
                    Some(b'n') => b'\n',
                    Some(b'r') => b'\r',
                    Some(b't') => b'\t',
                    Some(b'0') => 0,
                    Some(c @ (b'"' | b'\'' | b'\\')) => c,
                    Some(b'x') => {
                        let mut byte = 0;
                        for _ in 0..2 {
                            let digit = self
                                .take()
                                .and_then(|b| (b as char).to_digit(16))
                                .ok_or_else(|| pos.issue("E0001", "expected two hex digits"))?;
                            byte = byte * 16 + digit as u8;
                        }
                        byte
                    }
                    _ => return Err(self.pos.issue("E0001", "invalid backslash sequence")),
                },
                Some(b'\n' | b'\r') | None => {
                    return Err(pos.issue("E0001", "unterminated literal"))
                }
                Some(b) => b,
            };
            bytes.push(b);
        }
        if quote == b'\'' {
            if bytes.len() != 1 {
                return Err(pos.issue("E0001", "expected exactly one byte in single quotes"));
            }
            Ok(Kind::Byte(bytes[0]))
        } else {
            Ok(Kind::Str(bytes))
        }
    }

    fn next(&mut self) -> Result<Token> {
        loop {
            let pos = self.pos.clone();
            let start = self.rest;
            let Some(b) = self.take() else {
                return Ok(Token {
                    pos,
                    kind: Kind::End,
                });
            };
            if b.is_ascii_whitespace() {
                continue;
            }
            if b == b'/' && self.rest.first() == Some(&b'/') {
                while !matches!(self.take(), Some(b'\n') | None) {}
                continue;
            }
            let kind = if b == b'b' && self.rest.first() == Some(&b'"') {
                self.take();
                let Kind::Str(bytes) = self.literal(b'"', &pos)? else {
                    unreachable!()
                };
                Kind::Bytes(bytes)
            } else if b == b'"' || b == b'\'' {
                self.literal(b, &pos)?
            } else {
                if b.is_ascii_alphabetic() || matches!(b, b'_' | b'$') {
                    while self
                        .rest
                        .first()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                    {
                        self.take();
                    }
                    if b == b'$' {
                        self.index_type = true;
                    }
                } else if b == b'>' && self.index_type {
                    // In `i: $Index<xs>=0`, the closing angle and assignment
                    // are separate tokens, not a comparison.
                    self.index_type = false;
                } else if b.is_ascii_digit() {
                    while self.rest.first().is_some_and(u8::is_ascii_digit) {
                        self.take();
                    }
                } else if matches!(
                    start.get(..2),
                    Some(
                        b".."
                            | b"->"
                            | b"=="
                            | b"!="
                            | b"<="
                            | b">="
                            | b"&&"
                            | b"||"
                            | b"<<"
                            | b">>"
                    )
                ) {
                    self.take();
                } else if !b"+-*/%&|^~=!<>{}()[];,:.".contains(&b) {
                    return Err(pos.issue("E0001", "unexpected character"));
                }
                let word = std::str::from_utf8(&start[..start.len() - self.rest.len()]).unwrap();
                if b.is_ascii_digit() {
                    Kind::Int(
                        word.parse()
                            .map_err(|_| pos.issue("E0101", "integer out of range"))?,
                    )
                } else {
                    Kind::Word(word.into())
                }
            };
            return Ok(Token { pos, kind });
        }
    }
}

pub fn lex(file: &str, source: &str) -> Result<Vec<Token>> {
    let mut lexer = Lexer {
        rest: source.as_bytes(),
        index_type: false,
        pos: Pos {
            file: file.into(),
            line: 1,
            column: 1,
        },
    };
    let mut tokens = vec![];
    loop {
        let token = lexer.next()?;
        let done = token.kind == Kind::End;
        tokens.push(token);
        if done {
            return Ok(tokens);
        }
    }
}

// Keep literal spellings and line comments for the formatter.
pub fn spellings<'a>(file: &str, source: &'a str) -> Result<Vec<&'a str>> {
    let mut lexer = Lexer {
        rest: source.as_bytes(),
        index_type: false,
        pos: Pos {
            file: file.into(),
            line: 1,
            column: 1,
        },
    };
    let mut parts = vec![];
    while let Some(b) = lexer.rest.first() {
        if b.is_ascii_whitespace() {
            lexer.take();
            continue;
        }
        let start = source.len() - lexer.rest.len();
        if lexer.rest.starts_with(b"//") {
            while !matches!(lexer.rest.first(), None | Some(b'\n')) {
                lexer.take();
            }
        } else {
            lexer.next()?;
        }
        parts.push(source[start..source.len() - lexer.rest.len()].trim_end());
    }
    Ok(parts)
}
