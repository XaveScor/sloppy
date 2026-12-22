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

// Keep the generated types and runtime private to the adapter.
#[allow(warnings)]
mod compiled {
    include!(concat!(env!("OUT_DIR"), "/lexer.rs"));

    use super::{Kind, Pos, Result, Token};

    // Only fmt consumes comments, via the spelling callback.
    #[cfg(not(sloppy_seed))]
    fn convert(raw: &str, kind: sM5_token_Kind) -> Option<Kind> {
        use sM5_token_Kind::*;
        Some(match kind {
            V0(sM5_token_Word {}) => Kind::Word(raw.into()),
            V1(sM5_token_Integer { m_value }) => Kind::Int(m_value),
            V2(sM5_token_StringLiteral { m_decoded }) => Kind::Str(Rc::unwrap_or_clone(m_decoded)),
            V3(sM5_token_BytesLiteral { m_decoded }) => Kind::Bytes(Rc::unwrap_or_clone(m_decoded)),
            V4(sM5_token_ByteLiteral { m_value }) => Kind::Byte(m_value),
            V5(sM5_token_Comment {}) => return None,
            V6(sM5_token_End {}) => Kind::End,
        })
    }

    #[cfg(sloppy_seed)]
    fn convert(raw: &str, kind: sM5_token_Kind) -> Option<Kind> {
        Some(match kind.m_tag {
            0 => Kind::Word(raw.into()),
            1 => Kind::Int(kind.m_number),
            2 => Kind::Str(Rc::unwrap_or_clone(kind.m_decoded)),
            3 => Kind::Bytes(Rc::unwrap_or_clone(kind.m_decoded)),
            4 => Kind::Byte(kind.m_decoded[0]),
            5 => return None,
            6 => Kind::End,
            _ => unreachable!(),
        })
    }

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
            let Some(kind) = convert(raw, token.m_kind) else {
                continue;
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
