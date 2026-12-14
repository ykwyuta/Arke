//! The embedded browser terminal: sessions run on the server in a pseudo-terminal (a Linux PTY
//! or Windows ConPTY) and are shown in the browser. Opening, listing and closing go through the
//! RPC; a session's input and output go through its WebSocket, `/api/terminal/{id}`.
//!
//! WebSocket messages: the client sends input as binary frames and [`TerminalInput`] as text
//! frames; the server sends output as binary frames and [`TerminalEvent`] as text frames.
//! Output is a byte stream numbered from 0: a client that reconnects asks for the bytes after
//! those it has (`?since=N`), and the server's first message says where what it sends starts,
//! later than `N` when the server no longer keeps those bytes.
use serde::{Deserialize, Serialize};

/// Columns and rows a session starts with, and the most it may be resized to.
pub const TERMINAL_MAX_COLUMNS: u16 = 1000;
/// Most rows a session may be resized to.
pub const TERMINAL_MAX_ROWS: u16 = 500;

/// A terminal session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalInfo {
    /// Session handle.
    pub id: u64,
    /// Export-relative folder the shell started in.
    pub path: String,
    /// The shell program, by name only (`bash`, `pwsh`...).
    pub shell: String,
    /// Exit code once the shell ended; `None` while it runs.
    pub exit_code: Option<i32>,
    /// Whether the shell has ended.
    pub exited: bool,
}

/// A text frame from the client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalInput {
    /// The terminal's size changed.
    Resize {
        /// Columns.
        cols: u16,
        /// Rows.
        rows: u16,
    },
}

/// A text frame from the server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalEvent {
    /// The first message: the binary frames that follow start at output byte `start`. When it
    /// is past the `since` asked for, the bytes between are gone and the client starts over.
    Attached {
        /// Output position of the next byte sent.
        start: u64,
        /// Where the output kept from before this attach ends. Bytes up to here are a replay:
        /// the terminal shows them but doesn't answer the questions in them (where the cursor
        /// is...), which were asked of an earlier screen.
        end: u64,
    },
    /// The shell ended; no more output follows.
    Exited {
        /// Its exit code, when the system gives one.
        code: Option<i32>,
    },
}
