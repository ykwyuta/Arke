//! The browser and native server share these requests and responses.
//!
//! No paths from the server's operating system, handles, credentials, or UI framework
//! cross this boundary. All exported paths are slash-separated relative to a configured root.

use arke_types::FileKind;
use serde::{Deserialize, Serialize};

/// Protocol version. Incompatible clients fail before an operation can execute.
pub const VERSION: u32 = 1;

mod conflicts;
pub use conflicts::*;
mod connections;
mod preview;
mod terminal;
mod tools;
mod workspace;
pub use connections::*;
pub use preview::*;
pub use terminal::*;
pub use tools::*;
pub use workspace::*;

/// A request with a caller-owned correlation id.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    /// Wire format version.
    pub version: u32,
    /// Correlation id, echoed in the reply.
    pub id: u64,
    /// Requested service operation.
    pub command: Command,
}

/// Commands executed by the native service.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Command {
    /// Start a shell in a pseudo-terminal, in a local folder of the export.
    TerminalOpen {
        /// Export-relative folder to start in.
        path: String,
        /// Initial columns.
        cols: u16,
        /// Initial rows.
        rows: u16,
    },
    /// List the terminal sessions, running and ended.
    TerminalList,
    /// End a session's shell (and what it started) and forget the session.
    TerminalClose {
        /// Session handle.
        terminal: u64,
    },
    /// Record a user opening a local file or visiting a local folder.
    Visit {
        /// Export-relative location.
        path: String,
    },
    /// Clear stored file/folder visit weights.
    ForgetVisits,
    /// The most recent remembered visits that still exist, newest first.
    RecentVisits {
        /// Most visits returned.
        limit: u32,
    },
    /// Forget completed operation history and its undo metadata; active jobs prevent clearing.
    ClearJobs,
    /// Compute a checksum with the shared native pipeline.
    Checksum {
        /// File location.
        path: String,
    },
    /// Pause or resume jobs which have not started yet.
    PauseQueue {
        /// Queue pause state.
        paused: bool,
    },
    /// The items of the server's recycle bin (Windows) or trash (Linux) that were deleted from
    /// inside the export, newest first.
    RecycleBin,
    /// Inspect native metadata and recursive folder totals.
    Properties {
        /// Location.
        path: String,
    },
    /// Start a native directory watch.
    Watch {
        /// Location.
        path: String,
    },
    /// Read watch versions without relisting.
    WatchStatus {
        /// At most 128 active watch handles.
        watches: Vec<u64>,
    },
    /// Release a directory watch.
    Unwatch {
        /// Handle.
        watch: u64,
    },
    /// Negotiate supported operations for this host.
    Capabilities,
    /// Read or update saved preferences.
    Preferences(Option<Preferences>),
    /// Native directory listing with configurable ordering.
    Browse {
        /// Location.
        path: String,
        /// Arke filter query.
        query: String,
        /// Ordering and visibility.
        options: ViewOptions,
    },
    /// Read native index status.
    IndexStatus,
    /// Rebuild the exported-root index.
    RebuildIndex,
    /// Search the exported-root index.
    IndexedSearch {
        /// Native index query.
        query: String,
        /// Include hidden items.
        hidden: bool,
    },
    /// Read and optionally filter a directory with the native engine.
    List {
        /// Export-relative path.
        path: String,
        /// Native Arke filter syntax.
        query: String,
        /// Include hidden entries.
        hidden: bool,
    },
    /// Read metadata without reading file contents.
    Stat {
        /// Export-relative path.
        path: String,
    },
    /// Start the native recursive search service.
    Search {
        /// Export-relative root.
        path: String,
        /// Native Arke search syntax, including content filters.
        query: String,
        /// Include hidden entries.
        hidden: bool,
    },
    /// Read the latest search snapshot.
    SearchStatus {
        /// Search handle.
        search: u64,
    },
    /// Cancel and release a search.
    CancelSearch {
        /// Search handle.
        search: u64,
    },
    /// Decode a bounded photo thumbnail.
    Thumbnail {
        /// File location.
        path: String,
    },
    /// Read a bounded text preview through the existing format decoders.
    Preview {
        /// Export-relative file path.
        path: String,
    },
    /// Select a workbook sheet in the native preview parser.
    PreviewSheet {
        /// File path.
        path: String,
        /// Zero-based visible sheet index.
        index: usize,
    },
    /// Render a PDF page with the native host renderer.
    PreviewPage {
        /// File location.
        path: String,
        /// Zero-based page.
        page: u32,
    },
    /// Manage a saved SFTP or WebDAV connection.
    Remote(RemoteCommand),
    /// Scan copy/move name conflicts with the native planner.
    PlanCopy {
        /// Source locations.
        paths: Vec<String>,
        /// Destination folder.
        destination: String,
        /// Move instead of copying.
        moving: bool,
    },
    /// Submit decisions for a server-held native plan.
    ApplyCopy {
        /// Plan handle.
        plan: u64,
        /// One choice per conflict.
        choices: Vec<ConflictChoice>,
    },
    /// Dismiss a conflict dialog without mutating files.
    DiscardCopy {
        /// Plan handle.
        plan: u64,
    },
    /// Queue an OS operation. Conflicts are never silently overwritten.
    Operate(Operation),
    /// Read the current job state and progress.
    Jobs,
    /// Request cancellation of a queued or running job.
    CancelJob {
        /// Job handle.
        job: u64,
    },
}

/// Mutations supported by the service. OS paths are resolved only on the server.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Operation {
    /// Create an empty file.
    NewFile {
        /// Destination.
        path: String,
    },
    /// Rename a selection as one native operation.
    RenameMany {
        /// Existing path and new leaf name.
        items: Vec<(String, String)>,
    },
    /// Permanently delete selected items after client confirmation.
    Delete {
        /// Existing paths.
        paths: Vec<String>,
    },
    /// Compress local files and folders with the native ZIP engine.
    Compress {
        /// Sources.
        paths: Vec<String>,
        /// New archive location.
        destination: String,
    },
    /// Extract to a new folder with the native archive engine.
    Extract {
        /// Archive location.
        path: String,
        /// New extraction folder.
        destination: String,
        /// Optional archive password.
        password: Option<Secret>,
    },
    /// Compare a source and copy byte for byte.
    Verify {
        /// Original file or tree.
        source: String,
        /// Copied file or tree.
        copy: String,
    },
    /// Repeat a successfully undone job.
    Redo {
        /// Original job.
        job: u64,
    },
    /// Create a folder.
    Mkdir {
        /// Destination path.
        path: String,
    },
    /// Rename one item within its folder.
    Rename {
        /// Existing path.
        path: String,
        /// A single new name.
        name: String,
    },
    /// Copy selected items.
    Copy {
        /// Existing paths.
        paths: Vec<String>,
        /// Destination folder.
        destination: String,
    },
    /// Move selected items.
    Move {
        /// Existing paths.
        paths: Vec<String>,
        /// Destination folder.
        destination: String,
    },
    /// Move items to the host OS recycle bin.
    Recycle {
        /// Existing paths.
        paths: Vec<String>,
    },
    /// Put recycle bin items back where they were deleted from.
    Restore {
        /// Item handles from [`Command::RecycleBin`].
        items: Vec<String>,
    },
    /// Delete recycle bin items for good (emptying the bin is all of them).
    Purge {
        /// Item handles from [`Command::RecycleBin`].
        items: Vec<String>,
    },
    /// Undo a completed operation with the native undo engine.
    Undo {
        /// Completed job handle.
        job: u64,
    },
}

/// Server reply, including structured failures.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Response {
    /// Wire version understood by this server.
    pub version: u32,
    /// Correlation id from the request.
    pub id: u64,
    /// Operation result or structured error.
    pub result: Result<Reply, Failure>,
}

/// A service result.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Reply {
    /// A terminal session that was opened.
    Terminal(TerminalInfo),
    /// Terminal sessions.
    Terminals(Vec<TerminalInfo>),
    /// Native file metadata.
    Properties(Properties),
    /// Directory change versions.
    Watches(Vec<WatchStatus>),
    /// Supported services.
    Capabilities(Capabilities),
    /// Persisted browser settings.
    Preferences(Preferences),
    /// Native index status.
    IndexStatus(IndexStatus),
    /// A parsed Markdown tree.
    Markdown(arke_types::markdown::Doc),
    /// A PDF page.
    Pdf(PdfPreview),
    /// Archive member directory.
    Archive(ArchivePreview),
    /// A browser media stream.
    Media(MediaPreview),
    /// Directory snapshot.
    Listing(Listing),
    /// Metadata.
    Entry(Entry),
    /// Search handle.
    SearchStarted(u64),
    /// Search snapshot.
    Search(SearchSnapshot),
    /// Decoded text preview.
    Preview(TextPreview),
    /// A structured Office document, workbook or presentation.
    Office(OfficePreview),
    /// A decoded and correctly oriented photo or camera RAW preview.
    Image(ImagePreview),
    /// Saved connection states, with no credentials.
    Connections(Vec<Connection>),
    /// Private key file names in the server account's `~/.ssh`.
    SshKeys(Vec<String>),
    /// Trusted SFTP host keys.
    KnownHosts(Vec<KnownHost>),
    /// A connection was validated and can be opened.
    Connected(Connection),
    /// The observed SFTP host key must be explicitly confirmed before authentication.
    HostKey(HostKeyChallenge),
    /// Pending copy/move choices.
    CopyPlan(CopyPlan),
    /// Job handle.
    JobStarted(u64),
    /// Job snapshots.
    Jobs(Vec<Job>),
    /// Recent visits, newest first.
    Visits(Vec<RecentVisit>),
    /// Recycle bin items deleted from inside the export.
    Recycled(Vec<RecycledEntry>),
    /// Acknowledgement.
    Done,
}

/// Features actually connected to this service, not features merely present in its dependencies.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Capabilities {
    /// Protocol version.
    pub protocol: u32,
    /// Host OS, for explaining native behavior.
    pub os: String,
    /// Implemented service features.
    pub features: Vec<String>,
}

/// Portable directory entry, with no native path or OS handle.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    /// Lazy portable path identity for selection; never serialized.
    #[serde(skip)]
    pub selection_key: std::sync::OnceLock<std::sync::Arc<str>>,
    /// Name as listed.
    pub name: std::sync::Arc<str>,
    /// Export-relative path.
    pub path: String,
    /// Whether navigation into this entry is possible.
    pub directory: bool,
    /// File category from the existing native classifier.
    pub category: FileKind,
    /// Bytes, zero for folders.
    pub size: u64,
    /// Last modification, seconds after the Unix epoch; absent when unknown.
    pub modified: Option<i64>,
}

/// Directory contents in native sort order.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Listing {
    /// Export-relative directory path.
    pub path: String,
    /// Matching entries.
    pub entries: Vec<Entry>,
}

/// Latest native recursive search result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchSnapshot {
    /// Correlation handle.
    pub id: u64,
    /// Results so far.
    pub entries: Vec<Entry>,
    /// Search still executing.
    pub searching: bool,
    /// Entries examined.
    pub scanned: u64,
    /// Matching entries, including those beyond the displayed result limit.
    pub matched: u32,
    /// Folders that could not be read.
    pub errors: u32,
    /// Search hit the engine's scan limit.
    pub truncated: bool,
}

/// Bounded decoded text (never interpreted as HTML).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextPreview {
    /// Decoded text.
    pub text: String,
    /// Original size exceeds the preview limit.
    pub truncated: bool,
    /// Native syntax spans, as byte ranges and shared token kinds.
    #[serde(default)]
    pub marks: Vec<(std::ops::Range<usize>, arke_types::HighlightToken)>,
}

/// Latest operation status.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    /// User-facing operation summary, without credentials.
    #[serde(default)]
    pub label: String,
    /// Position in the native drive queue (zero before scheduling).
    #[serde(default)]
    pub queue_position: u32,
    /// Number of jobs waiting in the native drive queue.
    #[serde(default)]
    pub queue_length: u32,
    /// Correlation handle.
    pub id: u64,
    /// Lifecycle state.
    pub state: JobState,
    /// Completed native work units (items or bytes).
    pub done: u64,
    /// Total native work units when known.
    pub total: u64,
    /// Bytes copied when known.
    pub bytes: u64,
    /// Explanation of a failure or partial result.
    pub error: Option<String>,
    /// The native engine returned undo metadata.
    pub can_undo: bool,
    /// This job was undone and may be repeated.
    pub can_redo: bool,
    /// An extraction failed for want of the archive's password (none or a wrong one given):
    /// repeating it with the password can succeed.
    #[serde(default)]
    pub needs_password: bool,
}

/// Job lifecycle, separate from UI labels.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Waiting for the worker.
    Queued,
    /// Executing native code.
    Running,
    /// Finished successfully.
    Done,
    /// Failed; a partial operation is possible.
    Failed,
    /// Cancellation acknowledged.
    Cancelled,
}

/// Failure classifications are stable; messages are displayable details.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Failure {
    /// Machine-readable category.
    pub code: String,
    /// Human-readable explanation.
    pub message: String,
}

impl Failure {
    /// Construct an explicit failure.
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl arke_types::selection::NamedEntry for Entry {
    fn selection_name(&self) -> &std::sync::Arc<str> {
        self.selection_key
            .get_or_init(|| std::sync::Arc::from(self.path.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_name_search_hits_have_distinct_selection_identities() -> Result<(), serde_json::Error> {
        let entry = |path: &str| {
            serde_json::from_value::<Entry>(serde_json::json!({
                "path": path, "name": "report.txt", "directory": false, "category": "Text", "size": 1, "modified": null
            }))
        };
        let entries = vec![entry("/a/report.txt")?, entry("/b/report.txt")?];
        let mut selection = arke_types::selection::Selection::default();
        selection.select_only(&entries, 0);
        assert!(selection.contains("/a/report.txt"));
        assert!(!selection.contains("/b/report.txt"));
        selection.toggle(&entries, 1);
        assert_eq!(selection.len(), 2);
        assert!(
            serde_json::to_value(&entries[0])?
                .get("selection_key")
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn unicode_commands_round_trip() -> Result<(), serde_json::Error> {
        let request = Request {
            version: VERSION,
            id: 42,
            command: Command::Operate(Operation::Rename {
                path: "/資料.txt".into(),
                name: "報告.txt".into(),
            }),
        };
        let bytes = serde_json::to_vec(&request)?;
        let decoded: Request = serde_json::from_slice(&bytes)?;
        assert_eq!(decoded.id, 42);
        assert!(
            matches!(decoded.command, Command::Operate(Operation::Rename { name, .. }) if name == "報告.txt")
        );
        Ok(())
    }

    #[test]
    fn failures_are_unambiguous() -> Result<(), serde_json::Error> {
        let response = Response {
            version: VERSION,
            id: 9,
            result: Err(Failure::new("unsupported", "unavailable on this host")),
        };
        let decoded: Response = serde_json::from_slice(&serde_json::to_vec(&response)?)?;
        assert!(decoded.result.is_err());
        Ok(())
    }
}
