// Embedded into the translation unit. No separate runtime or Cargo build is needed.
use std::io::{self, Read, Write};
use std::rc::Rc;
use std::{fs, path::Path};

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

fn f_utf8(bytes: Str) -> s_Decode {
    if std::str::from_utf8(bytes.bytes()).is_ok() {
        s_Decode {
            m_ok: true,
            m_data: Some(bytes),
            ..Default::default()
        }
    } else {
        s_Decode {
            m_error: Some(Str::literal(b"invalid UTF-8")),
            ..Default::default()
        }
    }
}

fn bounded<T: Copy + Into<i128>>(value: T, min: i128, max: i128, site: &str) -> T {
    let n = value.into();
    assert!(
        (min..=max).contains(&n),
        "{site}: integer out of range {min}..{max}"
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

    fn len(&self) -> usize {
        self.end - self.start
    }

    #[cfg(unix)]
    fn path(&self) -> std::borrow::Cow<'_, Path> {
        use std::os::unix::ffi::OsStrExt;
        Path::new(std::ffi::OsStr::from_bytes(self.bytes())).into()
    }

    #[cfg(not(unix))]
    fn path(&self) -> std::borrow::Cow<'_, Path> {
        std::path::PathBuf::from(String::from_utf8_lossy(self.bytes()).as_ref()).into()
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

fn f_print(s: Str, site: &str) {
    io::stdout()
        .lock()
        .write_all(s.bytes())
        .unwrap_or_else(|e| panic!("{site}: stdout: {e}"));
}
fn f_eprint(s: Str, site: &str) {
    io::stderr()
        .lock()
        .write_all(s.bytes())
        .unwrap_or_else(|e| panic!("{site}: stderr: {e}"));
}

fn read_result(result: io::Result<Vec<u8>>) -> s_Read {
    match result {
        Ok(bytes) => s_Read {
            m_ok: true,
            m_data: Some(Str::owned(bytes)),
            m_error: None,
        },
        Err(e) => s_Read {
            m_ok: false,
            m_data: None,
            m_error: Some(Str::owned(e.to_string().into_bytes())),
        },
    }
}

fn f_read(path: Str) -> s_Read {
    read_result(fs::read(path.path()))
}

fn f_open_read(path: Str) -> s_OpenFile {
    match fs::File::open(path.path()) {
        Ok(file) => s_OpenFile {
            m_ok: true,
            m_file: Some(file),
            ..Default::default()
        },
        Err(e) => s_OpenFile {
            m_error: Some(Str::owned(e.to_string().into_bytes())),
            ..Default::default()
        },
    }
}

fn f_read_all(file: &mut fs::File) -> s_Read {
    let mut data = Vec::new();
    read_result(file.read_to_end(&mut data).map(|_| data))
}

fn f_read_chunk(file: &mut fs::File, limit: i64) -> s_ReadChunk {
    if limit == 0 {
        return s_ReadChunk {
            m_error: Some(Str::literal(b"chunk size must be positive")),
            ..Default::default()
        };
    }
    // Grow with actual input, even when the caller passes the largest size.
    let mut data = Vec::new();
    match file.take(limit as u64).read_to_end(&mut data) {
        Ok(n) => s_ReadChunk {
            m_ok: true,
            m_data: Some(Str::owned(data)),
            m_eof: Some(n == 0),
            ..Default::default()
        },
        Err(e) => s_ReadChunk {
            m_error: Some(Str::owned(e.to_string().into_bytes())),
            ..Default::default()
        },
    }
}

fn f_close(file: fs::File) {
    drop(file);
}

fn f_stdin() -> s_Read {
    let mut data = Vec::new();
    read_result(io::stdin().lock().read_to_end(&mut data).map(|_| data))
}

fn f_piped() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        fs::metadata("/dev/stdin")
            .is_ok_and(|m| m.is_file() || m.file_type().is_fifo() || m.file_type().is_socket())
    }
    #[cfg(not(unix))]
    {
        use std::io::IsTerminal;
        !io::stdin().is_terminal()
    }
}

fn f_info(path: Str) -> s_Info {
    match fs::symlink_metadata(path.path()) {
        Ok(m) => s_Info {
            m_ok: true,
            m_file: Some(m.is_file()),
            m_dir: Some(m.is_dir()),
            m_link: Some(m.is_symlink()),
            m_missing: None,
            m_error: None,
        },
        Err(e) => s_Info {
            m_ok: false,
            m_file: None,
            m_dir: None,
            m_link: None,
            m_missing: Some(e.kind() == io::ErrorKind::NotFound),
            m_error: Some(Str::owned(e.to_string().into_bytes())),
        },
    }
}

fn f_list_dir(path: Str) -> s_Directory {
    let result = fs::read_dir(path.path()).and_then(|iter| {
        iter.map(|e| e.map(|e| from_os(e.file_name())))
            .collect::<io::Result<Vec<_>>>()
    });
    match result {
        Ok(mut names) => {
            names.sort_unstable_by(|a, b| a.bytes().cmp(b.bytes()));
            s_Directory {
                m_ok: true,
                m_names: Some(Rc::new(names)),
                m_error: None,
            }
        }
        Err(e) => s_Directory {
            m_ok: false,
            m_names: None,
            m_error: Some(Str::owned(e.to_string().into_bytes())),
        },
    }
}
