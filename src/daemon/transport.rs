//! Boundary to the separately compiled Sloppy socket transport.
#![allow(
    dead_code,
    non_camel_case_types,
    non_snake_case,
    unused,
    unreachable_code,
    while_true
)]
include!(concat!(env!("OUT_DIR"), "/transport.rs"));

use crate::ast::Result;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

extern "C" {
    fn sl_daemon_poll(fds: *mut i32, count: usize, timeout_ms: i32) -> i32;
}

const MAX_CLIENTS: usize = 63;
const FRAME_TIMEOUT: Duration = Duration::from_secs(2);

fn path(p: &Path) -> Str {
    Str::owned(p.as_os_str().as_bytes().to_vec())
}

pub(super) struct Lock(sM3_stdM2_fs_Lock);

pub(super) fn lock(directory: &Path) -> Result<Lock> {
    match f_daemon_lock(path(directory)) {
        out_daemon_lock::Done(lock) => Ok(Lock(lock)),
        out_daemon_lock::errM3_stdM2_fs_FileError(e) => {
            Err(String::from_utf8_lossy(e.m_message.bytes())
                .into_owned()
                .into())
        }
    }
}

fn error(e: sM3_stdM3_net_Error) -> crate::ast::Errors {
    String::from_utf8_lossy(e.m_message.bytes())
        .into_owned()
        .into()
}

pub(super) fn exchange(socket: &Path, request: Vec<u8>) -> Result<String> {
    match drive(async |events| f_exchange(events, path(socket), Str::owned(request)).await) {
        out_exchange::Done(data) => Ok(std::str::from_utf8(data.bytes())
            .map_err(|_| "invalid daemon reply")?
            .to_owned()),
        out_exchange::errM3_stdM3_net_Error(e) => Err(error(e)),
    }
}

pub(super) struct Listener(sM3_stdM3_net_UnixListener);
pub(super) struct Client {
    stream: sM3_stdM3_net_UnixStream,
    pending: Str,
    deadline: Instant,
    ready: bool,
}

pub(super) fn listen(socket: &Path) -> Result<Listener> {
    match fM3_stdM3_net_unix_listen(path(socket)) {
        outM3_stdM3_net_unix_listen::Done(s) => Ok(Listener(s)),
        outM3_stdM3_net_unix_listen::errM3_stdM3_net_Error(e) => Err(error(e)),
    }
}

impl Listener {
    pub fn poll(&self, clients: &mut [Client]) -> Result<bool> {
        let mut fds = [-1; MAX_CLIENTS + 1];
        let mut wait = 200;
        if clients.len() < MAX_CLIENTS {
            fds[0] = self.0.m_fd;
        }
        for (i, client) in clients.iter_mut().enumerate() {
            fds[i + 1] = client.stream.m_fd;
            client.ready = client.pending.bytes().contains(&b'\n');
            if client.ready {
                wait = 0;
            }
        }
        // All resources stay alive until poll returns. Only our local copy of
        // the descriptors is writable by the adapter.
        if unsafe { sl_daemon_poll(fds.as_mut_ptr(), clients.len() + 1, wait) } < 0 {
            return Err(std::io::Error::last_os_error().to_string().into());
        }
        for (i, client) in clients.iter_mut().enumerate() {
            client.ready |= fds[i + 1] >= 0;
        }
        Ok(fds[0] >= 0)
    }

    pub fn accept(&mut self) -> Result<Option<Client>> {
        use outM3_stdM3_net_unix_accept_timeout::*;
        match drive(async |events| fM3_stdM3_net_unix_accept_timeout(events, &mut self.0, 0).await)
        {
            Done(stream) => Ok(Some(Client {
                stream,
                pending: Str::literal(b""),
                deadline: Instant::now() + FRAME_TIMEOUT,
                ready: false,
            })),
            errM3_stdM3_net_Error(e) if e.m_timed_out => Ok(None),
            errM3_stdM3_net_Error(e) => Err(error(e)),
        }
    }
}

pub(super) enum Read {
    Closed,
    Waiting,
    Line(Vec<u8>),
}

impl Client {
    // EOF, framing errors and timeouts only close this connection.
    pub fn read(&mut self) -> Read {
        if Instant::now() >= self.deadline {
            return Read::Closed;
        }
        if !self.ready {
            return Read::Waiting;
        }
        let frame =
            drive(async |events| f_read_line(events, &mut self.stream, self.pending.clone()).await);
        let out_read_line::Done(frame) = frame else {
            return Read::Closed;
        };
        self.pending = frame.m_rest;
        if !frame.m_complete {
            return Read::Waiting;
        }
        Read::Line(frame.m_data.bytes().to_vec())
    }

    pub fn send(&mut self, data: Vec<u8>) -> bool {
        let sent = matches!(
            drive(async |events| f_write_reply(events, &mut self.stream, Str::owned(data)).await),
            out_write_reply::Done(())
        );
        self.deadline = Instant::now() + FRAME_TIMEOUT;
        sent
    }
}
