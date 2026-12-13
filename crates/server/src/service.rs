//! Transport-independent service dispatch backed by Arke's existing engines.
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use arke_core::index_query::{Clock, Query};
use arke_core::{Fs, SearchService, SortColumn, SortSpec};
use arke_protocol::{
    Capabilities, Command, Entry, Failure, Listing, Reply, Request, Response, SearchSnapshot,
    VERSION,
};
use parking_lot::Mutex;

use crate::connections::{Connections, PREFIX};
use crate::jobs::Jobs;
use crate::root::Root;

struct Search {
    engine: SearchService,
    snapshot: Arc<Mutex<SearchSnapshot>>,
}

/// One native backend, usable by HTTP and by in-process tests.
pub struct Service {
    pub(crate) root: Arc<Root>,
    jobs: Jobs,
    pub(crate) connections: Arc<Connections>,
    searches: Mutex<HashMap<u64, Search>>,
    next_search: AtomicU64,
}

impl Service {
    /// Export only this explicitly configured folder.
    pub fn new(root: &Path) -> std::io::Result<Self> {
        Self::with_state(root, None)
    }

    /// Configure a persistent connection/known-hosts directory outside the export.
    pub fn with_state(root: &Path, state: Option<&Path>) -> std::io::Result<Self> {
        let root = Arc::new(Root::new(root)?);
        let connections = Arc::new(Connections::new(state)?);
        if let Some(state) = state
            && root.virtual_path(&state.canonicalize()?).is_ok()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Connection state must be outside the exported folder",
            ));
        }
        Ok(Self {
            jobs: Jobs::new(Arc::clone(&root), Arc::clone(&connections))?,
            connections,
            root,
            searches: Mutex::default(),
            next_search: AtomicU64::new(1),
        })
    }

    /// Execute on a background worker, never on a UI or async runtime thread.
    pub fn dispatch(&self, request: Request) -> Response {
        Response {
            version: VERSION,
            id: request.id,
            result: if request.version == VERSION {
                self.execute(request.command)
            } else {
                Err(Failure::new("version", "Incompatible protocol version"))
            },
        }
    }

    fn execute(&self, command: Command) -> Result<Reply, Failure> {
        match command {
            Command::Capabilities => Ok(Reply::Capabilities(Capabilities {
                protocol: VERSION,
                os: std::env::consts::OS.into(),
                features: [
                    "listing",
                    "native_filter",
                    "recursive_search",
                    "content_search",
                    "text_preview",
                    "office_preview",
                    "raw_preview",
                    "remote_connections",
                    "native_file_operations",
                    "native_undo",
                    "job_cancel",
                    "upload",
                    "download",
                ]
                .map(String::from)
                .into(),
            })),
            Command::List {
                path,
                query,
                hidden,
            } => self.list(&path, &query, hidden),
            Command::Stat { path } => {
                if path.starts_with(PREFIX) {
                    let entry = self
                        .connections
                        .hub()?
                        .stat(&self.connections.resolve(&path)?)
                        .map_err(crate::connections::remote_error)?;
                    return Ok(Reply::Entry(remote_entry(&entry, path)));
                }
                let path = self.root.resolve(&path, false).map_err(io_failure)?;
                let entry = self.root.stat(&path).map_err(io_failure)?;
                Ok(Reply::Entry(self.entry(&entry, &path)?))
            }
            Command::Preview { path } => self.preview(&path, 0),
            Command::PreviewSheet { path, index } => self.preview(&path, index),
            Command::Remote(command) => self.connections.command(command),
            Command::Search {
                path,
                query,
                hidden,
            } => self.search(&path, &query, hidden),
            Command::SearchStatus { search } => {
                let snapshot = self
                    .searches
                    .lock()
                    .get(&search)
                    .map(|search| Arc::clone(&search.snapshot))
                    .ok_or_else(|| Failure::new("missing", "Search not found"))?;
                let snapshot = snapshot.lock().clone();
                Ok(Reply::Search(snapshot))
            }
            Command::CancelSearch { search } => {
                let search = self.searches.lock().remove(&search);
                if let Some(search) = search {
                    search.engine.stop();
                }
                Ok(Reply::Done)
            }
            Command::Operate(operation) => self.jobs.submit(operation).map(Reply::JobStarted),
            Command::Jobs => Ok(Reply::Jobs(self.jobs.snapshot())),
            Command::CancelJob { job } => {
                self.jobs.cancel(job)?;
                Ok(Reply::Done)
            }
        }
    }

    fn list(&self, path: &str, query: &str, hidden: bool) -> Result<Reply, Failure> {
        let remote = path.starts_with(PREFIX);
        let mut entries = if remote {
            self.connections.list(path)?
        } else {
            let folder = self.root.resolve(path, false).map_err(io_failure)?;
            self.root
                .read_dir(&folder)
                .map_err(io_failure)?
                .collect::<std::io::Result<Vec<_>>>()
                .map_err(io_failure)?
        };
        if !hidden {
            entries.retain(|entry| !entry.concealed(false) && !entry.name.starts_with('.'));
        }
        let query = Query::parse(query, clock());
        if query.content.is_some() {
            return Err(Failure::new(
                "search_required",
                "Use recursive search for file contents",
            ));
        }
        if let Some(filtered) = arke_core::filter::filter_by_query(&entries, &query) {
            entries = filtered;
        }
        SortSpec::by(SortColumn::Name, true, false).sort(&mut entries);
        let entries = if remote {
            entries
                .iter()
                .map(|entry| {
                    remote_entry(
                        entry,
                        format!("{}/{}", path.trim_end_matches('/'), entry.name),
                    )
                })
                .collect()
        } else {
            let folder = self.root.resolve(path, false).map_err(io_failure)?;
            entries
                .iter()
                .map(|entry| self.entry(entry, &folder.join(entry.name.as_ref())))
                .collect::<Result<_, _>>()?
        };
        Ok(Reply::Listing(Listing {
            path: path.into(),
            entries,
        }))
    }

    fn preview(&self, path: &str, index: usize) -> Result<Reply, Failure> {
        if path.starts_with(PREFIX) {
            let local = self.connections.local_preview(path)?;
            return crate::preview::load(&arke_core::RealFs, &local, index);
        }
        let path = self.root.resolve(path, false).map_err(io_failure)?;
        crate::preview::load(self.root.as_ref(), &path, index)
    }

    fn search(&self, path: &str, query: &str, hidden: bool) -> Result<Reply, Failure> {
        if path.starts_with(PREFIX) && Query::parse(query, clock()).content.is_some() {
            return Err(Failure::new(
                "unsupported",
                "Content search is unavailable on SFTP/WebDAV locations, as in the desktop app",
            ));
        }
        let remote_prefix = path
            .starts_with(PREFIX)
            .then(|| path.trim_end_matches('/').to_owned());
        let (fs, folder): (Arc<dyn Fs>, std::path::PathBuf) = if remote_prefix.is_some() {
            let hub = self.connections.hub()?;
            let folder = self.connections.resolve(path)?.to_path();
            (
                Arc::new(arke_remote::RoutingFs::new(
                    Arc::<Root>::clone(&self.root),
                    hub,
                )),
                folder,
            )
        } else {
            let folder = self.root.resolve(path, false).map_err(io_failure)?;
            if !folder.is_dir() {
                return Err(Failure::new("invalid", "Search root must be a directory"));
            }
            (Arc::<Root>::clone(&self.root), folder)
        };
        let mut searches = self.searches.lock();
        if searches.len() >= 16 {
            return Err(Failure::new(
                "limit",
                "Cancel an old search before starting another",
            ));
        }
        let id = self.next_search.fetch_add(1, Ordering::Relaxed);
        let snapshot = Arc::new(Mutex::new(SearchSnapshot {
            id,
            entries: vec![],
            searching: true,
            scanned: 0,
            matched: 0,
            errors: 0,
            truncated: false,
        }));
        let sink = Arc::clone(&snapshot);
        let root = Arc::clone(&self.root);
        let engine = SearchService::new(
            fs,
            Arc::new(move |results| {
                let entries = results
                    .hits
                    .iter()
                    .filter_map(|hit| {
                        let path = results.root.join(hit.rel.replace('\\', "/"));
                        if let Some(prefix) = &remote_prefix {
                            Some(remote_entry(
                                &hit.entry,
                                format!("{prefix}/{}", hit.rel.replace('\\', "/")),
                            ))
                        } else {
                            portable_entry(&root, &hit.entry, &path).ok()
                        }
                    })
                    .collect();
                *sink.lock() = SearchSnapshot {
                    id,
                    entries,
                    searching: results.searching,
                    scanned: results.scanned,
                    matched: results.matched,
                    errors: results.errors,
                    truncated: results.truncated,
                };
            }),
        );
        engine.start(folder, hidden, query, clock());
        searches.insert(id, Search { engine, snapshot });
        drop(searches);
        Ok(Reply::SearchStarted(id))
    }

    fn entry(&self, entry: &arke_core::Entry, path: &Path) -> Result<Entry, Failure> {
        portable_entry(&self.root, entry, path)
    }
}

fn portable_entry(root: &Root, entry: &arke_core::Entry, path: &Path) -> Result<Entry, Failure> {
    Ok(Entry {
        name: Arc::clone(&entry.name),
        path: root.virtual_path(path).map_err(io_failure)?,
        directory: entry.is_dir_like(),
        category: arke_core::filetype::file_kind(entry),
        size: entry.size,
        modified: entry
            .modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|duration| i64::try_from(duration.as_secs()).ok()),
    })
}

fn clock() -> Clock {
    #[cfg(windows)]
    {
        arke_platform::windows::time::clock()
    }
    #[cfg(target_os = "linux")]
    {
        arke_platform::linux::time::clock()
    }
}

fn io_failure(error: std::io::Error) -> Failure {
    use std::io::ErrorKind;
    let code = match error.kind() {
        ErrorKind::PermissionDenied => "forbidden",
        ErrorKind::NotFound => "missing",
        ErrorKind::AlreadyExists => "conflict",
        ErrorKind::InvalidInput => "invalid",
        _ => "io",
    };
    Failure::new(code, error.to_string())
}

fn remote_entry(entry: &arke_core::Entry, path: String) -> Entry {
    Entry {
        name: Arc::clone(&entry.name),
        path,
        directory: entry.is_dir_like(),
        category: arke_core::filetype::file_kind(entry),
        size: entry.size,
        modified: entry
            .modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|duration| i64::try_from(duration.as_secs()).ok()),
    }
}
