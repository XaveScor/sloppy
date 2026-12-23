// Embedded into the translation unit. No separate runtime or Cargo build is needed.
use std::io::{self, Write};
use std::rc::Rc;

fn install_panic_reporter() {
    std::panic::set_hook(Box::new(|info| {
        let _ = writeln!(
            io::stderr().lock(),
            "panic: {}",
            info.payload_as_str().unwrap_or("unknown error")
        );
    }));
}

#[derive(Clone)]
enum Bytes {
    Static(&'static [u8]),
    Shared(Rc<Vec<u8>>),
}

#[derive(Clone)]
struct Str {
    data: Bytes,
    start: usize,
    end: usize,
}

fn f_utf8(bytes: Str) -> out_utf8 {
    if std::str::from_utf8(bytes.bytes()).is_ok() {
        out_utf8::Done(bytes)
    } else {
        out_utf8::err_Utf8Error(s_Utf8Error { m_message: Str::literal(b"invalid UTF-8") })
    }
}

fn bounded<T: Copy + Into<i128>>(value: T, min: i128, max: i128, site: &str) -> T {
    let n = value.into();
    assert!(
        (min..=max).contains(&n),
        "{site}: integer out of range {min}..={max}"
    );
    value
}

impl Str {
    fn literal(bytes: &'static [u8]) -> Self {
        Self {
            data: Bytes::Static(bytes),
            start: 0,
            end: bytes.len(),
        }
    }

    fn owned(bytes: Vec<u8>) -> Self {
        Self {
            start: 0,
            end: bytes.len(),
            data: Bytes::Shared(Rc::new(bytes)),
        }
    }

    fn bytes(&self) -> &[u8] {
        let bytes: &[u8] = match &self.data {
            Bytes::Static(data) => data,
            Bytes::Shared(data) => data,
        };
        &bytes[self.start..self.end]
    }

    fn to_vec(&self) -> Vec<u8> {
        self.bytes().to_vec()
    }

    // A byte list can share storage with a literal, a slice or a validated str.
    // Only a full, uniquely held allocation can be modified in place.
    fn make_mut(&mut self) -> &mut Vec<u8> {
        if !matches!(&self.data, Bytes::Shared(v) if self.start == 0 && self.end == v.len()) {
            *self = Self::owned(self.to_vec());
        }
        let Bytes::Shared(data) = &mut self.data else { unreachable!() };
        Rc::make_mut(data)
    }

    fn push(&mut self, value: u8) {
        self.make_mut().push(value);
        self.end += 1;
    }

    fn append(&mut self, suffix: Str) {
        if suffix.len() == 0 {
            return;
        }
        self.make_mut().extend_from_slice(suffix.bytes());
        self.end += suffix.len();
    }

    fn len(&self) -> usize {
        self.end - self.start
    }
}

impl PartialEq for Str {
    fn eq(&self, rhs: &Self) -> bool {
        self.bytes() == rhs.bytes()
    }
}

fn from_os(s: std::ffi::OsString) -> Str {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Str::owned(s.into_vec())
    }
    #[cfg(not(unix))]
    {
        Str::owned(s.to_string_lossy().into_owned().into_bytes())
    }
}

fn concat(a: Str, b: Str) -> Str {
    Str::owned([a.bytes(), b.bytes()].concat())
}

fn f_text(n: impl ToString) -> Str {
    Str::owned(n.to_string().into_bytes())
}

fn f_lower(s: Str) -> Str {
    Str::owned(s.bytes().to_ascii_lowercase())
}

fn f_slice(mut s: Str, start: usize, end: usize, site: &str) -> Str {
    assert!(
        start <= end && end <= s.len(),
        "{site}: slice out of bounds"
    );
    s.end = s.start + end;
    s.start += start;
    s
}

fn f_find_byte(s: Str, byte: u8, start: usize, site: &str) -> i64 {
    s.bytes()
        .get(start..)
        .unwrap_or_else(|| panic!("{site}: start out of bounds"))
        .iter()
        .position(|b| *b == byte)
        .map_or(-1, |i| (start + i) as i64)
}

fn f_args() -> Rc<Vec<Str>> {
    Rc::new(std::env::args_os().skip(1).map(from_os).collect())
}

struct Buffer(Vec<u8>);

fn f_buffer(length: u64) -> Buffer {
    Buffer(vec![0; usize::try_from(length).expect("buffer too large")])
}

fn f_buffer_len(buffer: &mut Buffer) -> u64 {
    buffer.0.len() as u64
}

fn f_buffer_prefix(buffer: &mut Buffer, length: u64) -> out_buffer_prefix {
    match usize::try_from(length).ok().and_then(|n| buffer.0.get(..n)) {
        Some(data) => out_buffer_prefix::Done(Str::owned(data.to_vec())),
        None => out_buffer_prefix::err_BufferError(s_BufferError {
            m_message: Str::literal(b"buffer length out of bounds"),
        }),
    }
}

fn f_buffer_append(buffer: &mut Buffer, data: Str) {
    buffer.0.extend_from_slice(data.bytes());
}

fn f_freeze(buffer: Buffer) -> Str {
    Str::owned(buffer.0)
}
