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

// Keep v0.1.0's generated types and runtime private to the adapter.
#[allow(warnings)]
mod compiled {
    include!(concat!(env!("OUT_DIR"), "/lexer.rs"));

    use super::{Kind, Pos, Result, Token};

    pub fn lex<'a>(
        file: &str,
        source: &'a str,
        mut spelling: impl FnMut(&Pos, &'a str),
    ) -> Result<Vec<Token>> {
        let file: Rc<str> = file.into();
        let position = |at: &s_Cursor| Pos {
            file: file.clone(),
            line: at.m_line as usize,
            column: at.m_column as usize,
        };
        let input = Str::owned(source.as_bytes().to_vec());
        let mut cursor = f_start();
        let mut tokens = Vec::new();
        loop {
            let token = match f_next(input.clone(), &mut cursor) {
                out_next::Done(token) => token,
                out_next::err_LexError(e) => {
                    let message = std::str::from_utf8(e.m_message.bytes()).unwrap();
                    return Err(position(&e.m_at).issue("E0001", message));
                }
                out_next::err_IntegerOverflow(e) => {
                    return Err(position(&e.m_at).issue("E0101", "integer out of range"));
                }
            };
            let pos = position(&token.m_start);
            let raw = &source[token.m_start.m_offset as usize..cursor.m_offset as usize];
            if !raw.is_empty() {
                spelling(&pos, raw);
            }
            // Token.kind in compiler/lexer.sloppy. Only fmt needs line comments.
            let kind = match token.m_kind {
                0 => Kind::Word(raw.into()),
                1 => Kind::Int(token.m_number),
                2 => Kind::Str(Rc::unwrap_or_clone(token.m_decoded)),
                3 => Kind::Bytes(Rc::unwrap_or_clone(token.m_decoded)),
                4 => Kind::Byte(token.m_decoded[0]),
                5 => continue,
                6 => Kind::End,
                _ => unreachable!("invalid Sloppy token kind"),
            };
            let done = kind == Kind::End;
            tokens.push(Token { pos, kind });
            if done {
                return Ok(tokens);
            }
        }
    }
}

pub use compiled::lex;
