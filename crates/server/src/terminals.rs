//! The embedded browser terminal's sessions: a shell in a pseudo-terminal (a Linux PTY, Windows
//! ConPTY), started in a folder of the export and attached to over a WebSocket.
//!
//! Lifetime: a session lives on while no browser is attached to it, so a reload or a dropped
//! connection reattaches to the same shell and replays the output kept since ([`KEPT`] bytes).
//! A running session no browser has attached to for [`DETACHED_LIMIT`] is ended, as is every
//! session when the server stops. An ended shell's session stays listed, with its exit code,
//! until it is closed or [`EXITED_LIMIT`] passes. At most [`MAX_SESSIONS`] exist at a time.
//!
//! The shell runs as the server's own user, in the export folder asked for; like any shell it can
//! reach what that user can. Access to the service as a whole is the deployment's (Cloudflare
//! Access); `arke-server --no-terminal` turns terminals off.
use std::collections::{HashMap, VecDeque};
use std::io::{Read as _, Write as _};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use arke_protocol::{Failure, TERMINAL_MAX_COLUMNS, TERMINAL_MAX_ROWS, TerminalInfo};
use parking_lot::Mutex;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Output bytes kept for a browser that reattaches.
pub(crate) const KEPT: usize = 1024 * 1024;
/// Most sessions, running and ended.
pub(crate) const MAX_SESSIONS: usize = 16;
/// How long a running session may go without a browser attached.
pub(crate) const DETACHED_LIMIT: Duration = Duration::from_mins(30);
/// How long an ended session stays listed.
pub(crate) const EXITED_LIMIT: Duration = Duration::from_mins(10);
/// How often sessions past their limits are looked for.
const SWEEP: Duration = Duration::from_secs(30);

/// Output so far: the last [`KEPT`] bytes, numbered from the session's first.
#[derive(Default)]
pub(crate) struct Output {
    data: VecDeque<u8>,
    /// Number of the first byte in `data`.
    start: u64,
    /// The shell ended (once all its output is in `data`).
    exited: bool,
    /// Its exit code, when the system gave one.
    code: Option<i32>,
}

impl Output {
    fn push(&mut self, bytes: &[u8]) {
        self.data.extend(bytes);
        let over = self.data.len().saturating_sub(KEPT);
        if over > 0 {
            self.data.drain(..over);
            self.start += over as u64;
        }
    }

    /// Number of the byte after the last.
    pub(crate) fn end(&self) -> u64 {
        self.start + self.data.len() as u64
    }

    /// The bytes from `since` on, and where they start: later than `since` when those are gone.
    pub(crate) fn from(&self, since: u64) -> (u64, Vec<u8>) {
        let start = since.clamp(self.start, self.end());
        let skip = usize::try_from(start - self.start).unwrap_or(usize::MAX);
        (start, self.data.iter().skip(skip).copied().collect())
    }

    /// Whether the shell ended, and its exit code.
    pub(crate) fn exited(&self) -> (bool, Option<i32>) {
        (self.exited, self.code)
    }
}

/// One shell in its pseudo-terminal.
pub(crate) struct Session {
    pub(crate) id: u64,
    path: String,
    shell: String,
    /// The terminal; taken (and closed) on Windows once the shell has ended, see
    /// [`spawn_exit_watch`].
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    input: flume::Sender<Vec<u8>>,
    pub(crate) output: Mutex<Output>,
    /// The end of the output so far, for attached browsers to wait on.
    pub(crate) changed: tokio::sync::watch::Sender<u64>,
    /// Browsers attached now, and since when none has been (`None` while one is).
    attached: Mutex<(usize, Option<Instant>)>,
    /// When the shell ended.
    exited_at: Mutex<Option<Instant>>,
}

impl Session {
    fn info(&self) -> TerminalInfo {
        let (exited, exit_code) = self.output.lock().exited();
        TerminalInfo {
            id: self.id,
            path: self.path.clone(),
            shell: self.shell.clone(),
            exit_code,
            exited,
        }
    }

    /// Input typed in the browser. Waits only when the shell hasn't read what came before.
    pub(crate) async fn write(&self, bytes: Vec<u8>) {
        let _ = self.input.send_async(bytes).await;
    }

    /// The browser's terminal size changed.
    pub(crate) fn resize(&self, cols: u16, rows: u16) {
        if let Some(master) = self.master.lock().as_ref() {
            let _ = master.resize(size(cols, rows));
        }
    }

    /// A browser attached ([`Attachment`] detaches it when dropped).
    pub(crate) fn attach(self: &Arc<Self>) -> Attachment {
        let mut attached = self.attached.lock();
        attached.0 += 1;
        attached.1 = None;
        drop(attached);
        Attachment(Arc::clone(self))
    }

    /// Ends the shell and everything started in it: a hang-up first, then a kill. On Linux that
    /// is every process of the shell's session (background jobs too, which some shells leave
    /// running on a hang-up); on Windows, closing the pseudo console ends its console programs.
    fn kill(&self) {
        #[cfg(target_os = "linux")]
        let session = self
            .child
            .lock()
            .process_id()
            .and_then(|pid| i32::try_from(pid).ok());
        #[cfg(target_os = "linux")]
        if let Some(session) = session {
            signal_session(session, libc::SIGHUP);
        }
        let _ = self.child.lock().kill();
        #[cfg(target_os = "linux")]
        if let Some(session) = session {
            let _ = std::thread::Builder::new()
                .name("terminal-end".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_millis(500));
                    signal_session(session, libc::SIGKILL);
                });
        }
    }
}

/// A browser attached to a session.
pub(crate) struct Attachment(Arc<Session>);

impl Drop for Attachment {
    fn drop(&mut self) {
        let mut attached = self.0.attached.lock();
        attached.0 = attached.0.saturating_sub(1);
        if attached.0 == 0 {
            attached.1 = Some(Instant::now());
        }
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.clamp(1, TERMINAL_MAX_ROWS),
        cols: cols.clamp(1, TERMINAL_MAX_COLUMNS),
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn failure(error: impl std::fmt::Display) -> Failure {
    Failure::new("terminal", error.to_string())
}

/// The shell to start: `$SHELL`, else `/bin/sh` (Linux); PowerShell 7, else Windows PowerShell,
/// else `%COMSPEC%` (Windows).
fn shell() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let found = |name: &str| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join(name))
                    .find(|path| path.is_file())
            })
        };
        found("pwsh.exe")
            .or_else(|| found("powershell.exe"))
            .or_else(|| std::env::var_os("COMSPEC").map(Into::into))
            .unwrap_or_else(|| "cmd.exe".into())
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("SHELL")
            .filter(|shell| !shell.is_empty())
            .map_or_else(|| "/bin/sh".into(), Into::into)
    }
}

#[derive(Default)]
struct Inner {
    sessions: Mutex<HashMap<u64, Arc<Session>>>,
    next: Mutex<u64>,
}

/// The server's terminal sessions; `None` inside when terminals are turned off.
pub(crate) struct Terminals {
    inner: Option<Arc<Inner>>,
}

impl Terminals {
    /// Sessions, ended past their limits by a thread of their own.
    pub(crate) fn new(enabled: bool) -> Self {
        if !enabled {
            return Self { inner: None };
        }
        let inner = Arc::new(Inner::default());
        let weak = Arc::downgrade(&inner);
        let _ = std::thread::Builder::new()
            .name("terminal-sweep".into())
            .spawn(move || sweep(&weak));
        Self { inner: Some(inner) }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.inner.is_some()
    }

    fn inner(&self) -> Result<&Arc<Inner>, Failure> {
        self.inner
            .as_ref()
            .ok_or_else(|| Failure::new("terminal", "Terminals are turned off on this server"))
    }

    /// Starts a shell in `dir` (`path` in the export).
    pub(crate) fn open(
        &self,
        dir: &std::path::Path,
        path: String,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalInfo, Failure> {
        let inner = self.inner()?;
        if !dir.is_dir() {
            return Err(Failure::new("terminal", "Terminals open in folders only"));
        }
        if inner.sessions.lock().len() >= MAX_SESSIONS {
            return Err(Failure::new(
                "terminal",
                format!("At most {MAX_SESSIONS} terminals can be open; close one first"),
            ));
        }
        let pair = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(failure)?;
        let program = shell();
        let mut command = CommandBuilder::new(&program);
        command.cwd(dir);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("TERM_PROGRAM", "Arke");
        // The browser sends and shows UTF-8. A server started without a locale (a service, a
        // container) would leave the shell in "C", where readline reads Japanese as Meta keys.
        #[cfg(unix)]
        if ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .all(|name| std::env::var_os(name).is_none_or(|v| v.is_empty()))
        {
            command.env("LANG", "C.UTF-8");
        }
        let child = pair.slave.spawn_command(command).map_err(failure)?;
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().map_err(failure)?;
        let writer = pair.master.take_writer().map_err(failure)?;
        let id = {
            let mut next = inner.next.lock();
            *next += 1;
            *next
        };
        let (input, inputs) = flume::bounded::<Vec<u8>>(64);
        let session = Arc::new(Session {
            id,
            path,
            shell: program
                .file_stem()
                .map_or_else(|| "shell".into(), |s| s.to_string_lossy().into_owned()),
            master: Mutex::new(Some(pair.master)),
            child: Mutex::new(child),
            input,
            output: Mutex::default(),
            changed: tokio::sync::watch::channel(0).0,
            attached: Mutex::new((0, Some(Instant::now()))),
            exited_at: Mutex::new(None),
        });
        let info = session.info();
        spawn_writer(writer, inputs, id);
        spawn_reader(reader, Arc::downgrade(&session));
        #[cfg(windows)]
        spawn_exit_watch(Arc::downgrade(&session));
        inner.sessions.lock().insert(id, session);
        Ok(info)
    }

    pub(crate) fn list(&self) -> Result<Vec<TerminalInfo>, Failure> {
        let mut list: Vec<_> = self
            .inner()?
            .sessions
            .lock()
            .values()
            .map(|s| s.info())
            .collect();
        list.sort_by_key(|info| info.id);
        Ok(list)
    }

    pub(crate) fn get(&self, id: u64) -> Option<Arc<Session>> {
        self.inner.as_ref()?.sessions.lock().get(&id).cloned()
    }

    /// Ends the session's shell and forgets the session.
    pub(crate) fn close(&self, id: u64) -> Result<(), Failure> {
        let session = self
            .inner()?
            .sessions
            .lock()
            .remove(&id)
            .ok_or_else(|| Failure::new("terminal", "No such terminal"))?;
        session.kill();
        Ok(())
    }
}

impl Drop for Terminals {
    fn drop(&mut self) {
        if let Some(inner) = &self.inner {
            let sessions: Vec<_> = inner.sessions.lock().drain().map(|(_, s)| s).collect();
            for session in sessions {
                session.kill();
            }
        }
    }
}

/// Writes the browser's input to the shell, on a thread of its own: a shell that doesn't read
/// holds up only this thread.
fn spawn_writer(
    mut writer: Box<dyn std::io::Write + Send>,
    inputs: flume::Receiver<Vec<u8>>,
    id: u64,
) {
    let _ = std::thread::Builder::new()
        .name(format!("terminal-{id}-in"))
        .spawn(move || {
            for bytes in inputs {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
}

/// Windows: closes the pseudoconsole once the shell has ended. ConPTY keeps its output pipe open
/// after the shell exits, until the pseudoconsole is closed (microsoft/terminal#4564), so the
/// reader would never see the end, and an ended shell would look alive. Dropping the master
/// closes it (`ClosePseudoConsole`); the reader then reads what is left and stops.
#[cfg(windows)]
fn spawn_exit_watch(session: Weak<Session>) {
    let _ = std::thread::Builder::new()
        .name("terminal-exit".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(100));
                let Some(session) = session.upgrade() else {
                    return;
                };
                if session.output.lock().exited {
                    return;
                }
                // Polled, as the reader does, so `close` never waits behind this lock.
                let status = session.child.lock().try_wait();
                if !matches!(status, Ok(None)) {
                    let master = session.master.lock().take();
                    drop(master);
                    return;
                }
            }
        });
}

/// Reads the shell's output into the session until the terminal closes, then waits for the
/// shell's exit code.
fn spawn_reader(mut reader: Box<dyn std::io::Read + Send>, session: Weak<Session>) {
    let _ = std::thread::Builder::new()
        .name("terminal-out".into())
        .spawn(move || {
            let mut buf = vec![0_u8; 16 * 1024];
            // ConPTY starts by asking where the cursor is, and waits for the answer.
            let mut startup = cfg!(windows);
            let mut seen = 0;
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let Some(session) = session.upgrade() else {
                    return;
                };
                let stripped;
                let mut chunk = &buf[..n];
                if startup {
                    seen += n;
                    if let Some(rest) = take_cursor_query(chunk) {
                        let _ = session.input.try_send(b"\x1b[1;1R".to_vec());
                        stripped = rest;
                        chunk = &stripped;
                        startup = false;
                    } else if seen >= STARTUP_OUTPUT {
                        startup = false;
                    }
                }
                let end = {
                    let mut output = session.output.lock();
                    output.push(chunk);
                    output.end()
                };
                session.changed.send_replace(end);
            }
            let Some(session) = session.upgrade() else {
                return;
            };
            // The terminal closed when the shell (and all it started) let go of it: the shell
            // has ended or is about to. Polled, so `close` never waits behind this lock.
            let mut code = None;
            for _ in 0..200 {
                let status = session.child.lock().try_wait();
                match status {
                    Ok(Some(status)) => {
                        code = i32::try_from(status.exit_code()).ok();
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            let end = {
                let mut output = session.output.lock();
                output.exited = true;
                output.code = code;
                output.end()
            };
            *session.exited_at.lock() = Some(Instant::now());
            // Wake attached browsers even when the end hasn't moved.
            session.changed.send_modify(|v| *v = end);
        });
}

/// How much of a session's first output may hold ConPTY's question.
const STARTUP_OUTPUT: usize = 4096;

/// ConPTY's opening question, where the cursor is (`ESC [ 6 n`), taken out of `output`: the
/// server answers it, so the shell starts whether or not a browser is attached, and a browser
/// that attaches later doesn't answer it again from the replay.
fn take_cursor_query(output: &[u8]) -> Option<Vec<u8>> {
    const QUERY: &[u8] = b"\x1b[6n";
    let at = output.windows(QUERY.len()).position(|w| w == QUERY)?;
    let mut rest = output[..at].to_vec();
    rest.extend_from_slice(&output[at + QUERY.len()..]);
    Some(rest)
}

/// The processes of session `session` (the shell's process id: it leads a session of its own).
#[cfg(target_os = "linux")]
fn session_members(session: i32) -> Vec<i32> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&pid| {
            // `pid (name) state ppid pgrp session ...`: the name may hold spaces and parentheses.
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit_once(')')
                    .and_then(|(_, rest)| rest.split_whitespace().nth(3)?.parse::<i32>().ok())
                    == Some(session)
            })
        })
        .collect()
}

/// Sends `signal` to every process of session `session`.
#[cfg(target_os = "linux")]
fn signal_session(session: i32, signal: libc::c_int) {
    if session <= 1 {
        return;
    }
    for pid in session_members(session) {
        // SAFETY: a signal touches no memory of ours; `pid` is a process of the terminal's
        // session, listed just now (one that ended since gets ESRCH).
        unsafe { libc::kill(pid, signal) };
    }
}

/// Ends sessions past their limits, until the terminals are dropped.
fn sweep(inner: &Weak<Inner>) {
    loop {
        std::thread::sleep(SWEEP);
        let Some(inner) = inner.upgrade() else {
            return;
        };
        let now = Instant::now();
        let mut ended = Vec::new();
        inner.sessions.lock().retain(|_, session| {
            let exited = session
                .exited_at
                .lock()
                .is_some_and(|at| now.duration_since(at) > EXITED_LIMIT);
            let abandoned = session
                .attached
                .lock()
                .1
                .is_some_and(|since| now.duration_since(since) > DETACHED_LIMIT);
            if exited || abandoned {
                ended.push(Arc::clone(session));
            }
            !(exited || abandoned)
        });
        drop(inner);
        for session in ended {
            session.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conptys_cursor_question_is_taken_out_of_the_output() {
        assert_eq!(
            take_cursor_query(b"\x1b[?25l\x1b[6n\x1b[2J").as_deref(),
            Some(&b"\x1b[?25l\x1b[2J"[..])
        );
        assert_eq!(take_cursor_query(b"plain"), None);
    }

    #[test]
    fn output_keeps_the_last_bytes_and_says_where_they_start() {
        let mut output = Output::default();
        output.push(&vec![b'a'; KEPT]);
        output.push(b"xyz");
        assert_eq!(output.end(), KEPT as u64 + 3);
        let (start, bytes) = output.from(0);
        assert_eq!(start, 3);
        assert_eq!(bytes.len(), KEPT);
        let (start, bytes) = output.from(KEPT as u64 + 1);
        assert_eq!((start, bytes.as_slice()), (KEPT as u64 + 1, &b"yz"[..]));
        // Past the end: nothing, from the end.
        assert_eq!(output.from(u64::MAX), (output.end(), vec![]));
    }

    #[test]
    fn sizes_are_kept_within_bounds() {
        let s = size(0, u16::MAX);
        assert_eq!((s.cols, s.rows), (1, TERMINAL_MAX_ROWS));
    }

    #[test]
    fn turned_off_terminals_refuse_to_open() {
        let terminals = Terminals::new(false);
        assert!(!terminals.enabled());
        let dir = std::env::temp_dir();
        assert!(terminals.open(&dir, "/".into(), 80, 24).is_err());
        assert!(terminals.list().is_err());
    }
}
