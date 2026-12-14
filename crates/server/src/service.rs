//! Transport-independent service dispatch backed by Arke's existing engines.
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use arke_core::index_query::{Clock, Query};
use arke_core::{Fs, SearchService};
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
    plans: crate::plans::Plans,
    watches: crate::watches::Watches,
    workspace: crate::workspace::Workspace,
    thumbnails: arke_core::thumb_cache::ThumbCache,
    pub(crate) connections: Arc<Connections>,
    searches: Mutex<HashMap<u64, Search>>,
    next_search: AtomicU64,
    pub(crate) terminals: crate::terminals::Terminals,
    pub(crate) uploads: crate::uploads::Uploads,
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
            watches: crate::watches::Watches::default(),
            plans: crate::plans::Plans::default(),
            workspace: crate::workspace::Workspace::new(state)?,
            thumbnails: arke_core::thumb_cache::ThumbCache::new(
                32 * 1024 * 1024,
                state.map(|p| (p.join("thumbnails"), 512 * 1024 * 1024)),
            ),
            root,
            searches: Mutex::default(),
            next_search: AtomicU64::new(1),
            terminals: crate::terminals::Terminals::new(true),
            uploads: crate::uploads::Uploads::default(),
        })
    }

    /// The embedded terminal's sessions (`terminals.rs`).
    fn terminal(&self, command: Command) -> Result<Reply, Failure> {
        match command {
            Command::TerminalOpen { path, cols, rows } => {
                if path.starts_with(PREFIX) {
                    return Err(Failure::new(
                        "terminal",
                        "Terminals open in folders of this server, not of a connection",
                    ));
                }
                let dir = self.root.resolve(&path, false).map_err(io_failure)?;
                let virtual_path = self.root.virtual_path(&dir).map_err(io_failure)?;
                self.terminals
                    .open(&dir, virtual_path, cols, rows)
                    .map(Reply::Terminal)
            }
            Command::TerminalList => self.terminals.list().map(Reply::Terminals),
            Command::TerminalClose { terminal } => {
                self.terminals.close(terminal)?;
                Ok(Reply::Done)
            }
            _ => Err(Failure::new("terminal", "Not a terminal command")),
        }
    }

    /// Turn the embedded terminal off: no shell can be started from the browser.
    #[must_use]
    pub fn without_terminals(mut self) -> Self {
        self.terminals = crate::terminals::Terminals::new(false);
        self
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
            command @ (Command::TerminalOpen { .. }
            | Command::TerminalList
            | Command::TerminalClose { .. }) => self.terminal(command),
            Command::Visit { path } => self.workspace.visit(&self.root, &path),
            Command::ForgetVisits => self.workspace.forget_visits(),
            Command::RecycleBin => Ok(Reply::Recycled(crate::recycle_bin::list(&self.root))),
            Command::RecentVisits { limit } => Ok(self.workspace.recent(&self.root, limit)),
            Command::ClearJobs => {
                self.jobs.clear()?;
                Ok(Reply::Done)
            }
            Command::PlanCopy {
                paths,
                destination,
                moving,
            } => {
                let plan = self.plans.scan(&self.root, paths, destination, moving)?;
                if plan.conflicts.is_empty() {
                    self.apply_copy(plan.id, vec![])
                } else {
                    Ok(Reply::CopyPlan(plan))
                }
            }
            Command::ApplyCopy { plan, choices } => self.apply_copy(plan, choices),
            Command::DiscardCopy { plan } => {
                self.plans.discard(plan);
                Ok(Reply::Done)
            }
            Command::PauseQueue { paused } => {
                self.jobs.pause(paused);
                Ok(Reply::Done)
            }
            Command::Checksum { path } => self.checksum(path),
            Command::Watch { path } => self.watches.start(&self.root, &path),
            Command::WatchStatus { watches } => Ok(self.watches.status(&watches)),
            Command::Unwatch { watch } => {
                self.watches.remove(watch);
                Ok(Reply::Done)
            }
            Command::Properties { path } => self.properties(&path),
            Command::Preferences(value) => self.workspace.preferences(value),
            Command::Browse {
                path,
                query,
                options,
            } => self.list_with(&path, &query, &options),
            Command::IndexStatus => self.index_status(),
            Command::RebuildIndex => {
                self.workspace.index(&self.root)?.rebuild();
                Ok(Reply::Done)
            }
            Command::IndexedSearch { query, hidden } => self.indexed_search(query, hidden),
            Command::PreviewPage { path, page } => {
                let local = self.preview_path(&path)?;
                crate::rich_preview::pdf(&local, page)
            }
            Command::Capabilities => Ok(self.capabilities()),
            Command::List {
                path,
                query,
                hidden,
            } => self.list(&path, &query, hidden),
            Command::Stat { path } => self.stat(&path),
            Command::Thumbnail { path } => self.thumbnail(path),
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

    fn apply_copy(
        &self,
        plan: u64,
        choices: Vec<arke_protocol::ConflictChoice>,
    ) -> Result<Reply, Failure> {
        match self.plans.apply(plan, choices)? {
            Some((operation, original)) => self
                .jobs
                .submit_planned(operation, original)
                .map(Reply::JobStarted),
            None => Ok(Reply::Done),
        }
    }

    fn capabilities(&self) -> Reply {
        let mut capabilities = Capabilities {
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
                "workspace_persistence",
                "indexed_search",
                "native_ranking",
                "visit_history",
                "directory_watches",
                "thumbnails",
                "markdown_preview",
                "archive_preview",
                "media_preview",
                "properties",
                "sha256",
                "batch_rename",
                "conflict_resolution",
                "native_redo",
                "queue_pause",
                "archive_create_extract",
                "copy_verification",
            ]
            .map(String::from)
            .into(),
        };
        if self.terminals.enabled() {
            capabilities.features.push("terminal".into());
        }
        capabilities.features.push("pdf_preview".into());
        Reply::Capabilities(capabilities)
    }

    fn stat(&self, path: &str) -> Result<Reply, Failure> {
        if path.starts_with(PREFIX) {
            let entry = self
                .connections
                .hub()?
                .stat(&self.connections.resolve(path)?)
                .map_err(crate::connections::remote_error)?;
            return Ok(Reply::Entry(remote_entry(&entry, path.into())));
        }
        let path = self.root.resolve(path, false).map_err(io_failure)?;
        let entry = self.root.stat(&path).map_err(io_failure)?;
        Ok(Reply::Entry(self.entry(&entry, &path)?))
    }

    fn checksum(&self, path: String) -> Result<Reply, Failure> {
        let local = self.preview_path(&path)?;
        let entry = arke_core::RealFs.stat(&local).map_err(io_failure)?;
        let value = arke_core::checksum::hash_file(
            &arke_core::RealFs,
            &local,
            entry.size,
            &std::sync::atomic::AtomicBool::new(false),
            &mut |_| {},
        )
        .map_err(io_failure)?
        .ok_or_else(|| Failure::new("cancelled", "Checksum cancelled"))?;
        Ok(Reply::Properties(arke_protocol::Properties {
            path,
            fields: vec![("SHA-256".into(), value)],
        }))
    }

    fn index_status(&self) -> Result<Reply, Failure> {
        let status = self.workspace.index(&self.root)?.status();
        Ok(Reply::IndexStatus(arke_protocol::IndexStatus {
            source: if status.live {
                arke_protocol::IndexSource::Journal
            } else {
                arke_protocol::IndexSource::Watching
            },
            count: status.count,
            building: status.scanning.is_some(),
            scanned: status.scanning.unwrap_or(0),
            waiting: status.waiting,
            partial: status.partial,
        }))
    }

    fn indexed_search(&self, query: String, hidden: bool) -> Result<Reply, Failure> {
        if Query::parse(&query, clock()).content.is_some() {
            return Err(Failure::new(
                "search_required",
                "Use recursive search for file contents",
            ));
        }
        let clock = clock();
        let parsed = Query::parse(&query, clock);
        let index = self.workspace.index(&self.root)?;
        let history = self.workspace.frecency();
        let extra = history.as_ref().map_or_else(Vec::new, |snapshot| {
            index.frecent_hits(
                &query,
                clock,
                arke_core::index_query::NameMatch::Any,
                hidden,
                snapshot,
                64,
            )
        });
        let hits = arke_core::rank::merge(
            index.search(&query, clock, 1000, hidden),
            extra,
            &parsed,
            &arke_core::rank::RankSignals::new(history, None, &[]),
            1000,
        );
        let entries = hits
            .iter()
            .filter_map(|hit| {
                self.root
                    .stat(&hit.path)
                    .ok()
                    .and_then(|entry| self.entry(&entry, &hit.path).ok())
            })
            .collect();
        Ok(Reply::Listing(Listing {
            path: "/".into(),
            entries,
        }))
    }

    fn thumbnail(&self, path: String) -> Result<Reply, Failure> {
        let local = self.preview_path(&path)?;
        let entry = arke_core::RealFs.stat(&local).map_err(io_failure)?;
        let key = arke_core::thumb_cache::ThumbKey {
            path: local.clone(),
            modified: entry.modified,
            size: entry.size,
            px: 256,
        };
        let image = self
            .thumbnails
            .load(&key, || self.decode_thumbnail(&path, &local).ok())
            .ok_or_else(|| Failure::new("image", "No supported thumbnail was found"))?;
        crate::rich_preview::image(&image).map(Reply::Image)
    }

    fn decode_thumbnail(
        &self,
        path: &str,
        local: &Path,
    ) -> Result<arke_core::thumbs::Thumbnail, Failure> {
        let ext = local
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        if ext.eq_ignore_ascii_case("pdf") {
            return crate::rich_preview::render_pdf(local, 0, (256, 256)).map(|(_, image)| image);
        }
        if arke_formats::raw::is_raw_extension(ext) {
            return arke_core::thumbs::raw_photo(&arke_core::RealFs, local, 256)
                .map(|p| p.image)
                .ok_or_else(|| Failure::new("image", "No embedded thumbnail"));
        }
        if let Some(design) = arke_core::filetype::design_file(ext) {
            return arke_core::thumbs::design_thumbnail(&arke_core::RealFs, local, design, 256)
                .ok_or_else(|| Failure::new("image", "No embedded thumbnail"));
        }
        arke_core::thumbs::decode_thumbnail(&self.root_or_cached_read(path, local)?, 256)
            .map_err(|e| Failure::new("image", e.to_string()))
    }

    fn list(&self, path: &str, query: &str, hidden: bool) -> Result<Reply, Failure> {
        self.list_with(
            path,
            query,
            &arke_protocol::ViewOptions {
                hidden,
                ..Default::default()
            },
        )
    }

    fn list_with(
        &self,
        path: &str,
        query: &str,
        options: &arke_protocol::ViewOptions,
    ) -> Result<Reply, Failure> {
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
        if !options.hidden {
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
        entries = if remote {
            let fs = arke_remote::RoutingFs::new(
                Arc::<Root>::clone(&self.root),
                self.connections.hub()?,
            );
            crate::workspace::sorted(
                &fs,
                &self.connections.resolve(path)?.to_path(),
                &entries,
                options,
            )
        } else {
            crate::workspace::sorted(
                self.root.as_ref(),
                &self.root.resolve(path, false).map_err(io_failure)?,
                &entries,
                options,
            )
        };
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

    fn properties(&self, path: &str) -> Result<Reply, Failure> {
        let (fs, local): (Arc<dyn Fs>, std::path::PathBuf) = if path.starts_with(PREFIX) {
            let url = self.connections.resolve(path)?;
            (
                Arc::new(arke_remote::RoutingFs::new(
                    Arc::<Root>::clone(&self.root),
                    self.connections.hub()?,
                )),
                url.to_path(),
            )
        } else {
            (
                Arc::<Root>::clone(&self.root),
                self.root.resolve(path, false).map_err(io_failure)?,
            )
        };
        let entry = fs.stat(&local).map_err(io_failure)?;
        let mut fields = vec![
            ("Name".into(), entry.name.to_string()),
            ("Location".into(), path.into()),
            ("Type".into(), arke_core::format::type_label(&entry)),
            ("Size".into(), arke_core::format::format_size(entry.size)),
            ("Attributes".into(), entry.attributes_shown().into()),
            ("Permissions".into(), format!("{:o}", entry.mode & 0o7777)),
        ];
        for (name, time) in [("Modified", entry.modified), ("Created", entry.created)] {
            if let Some([year, month, day, hour, minute, second]) =
                time.and_then(crate::archive_ops::local_time)
            {
                fields.push((
                    name.into(),
                    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"),
                ));
            }
        }
        if entry.is_dir_like()
            && let Some(total) = arke_core::dirsize::dir_size(
                fs.as_ref(),
                &local,
                &std::sync::atomic::AtomicBool::new(false),
            )
        {
            fields.push(("Folder bytes".into(), total.bytes.to_string()));
            fields.push(("Files".into(), total.files.to_string()));
            fields.push(("Partial".into(), total.partial.to_string()));
        }
        Ok(Reply::Properties(arke_protocol::Properties {
            path: path.into(),
            fields,
        }))
    }

    fn root_or_cached_read(&self, path: &str, local: &Path) -> Result<Vec<u8>, Failure> {
        if path.starts_with(PREFIX) {
            arke_core::RealFs
                .read(local, 64 * 1024 * 1024)
                .map_err(io_failure)
        } else {
            self.root.read(local, 64 * 1024 * 1024).map_err(io_failure)
        }
    }

    fn preview_path(&self, path: &str) -> Result<std::path::PathBuf, Failure> {
        if path.starts_with(PREFIX) {
            self.connections.local_preview(path)
        } else {
            self.root.resolve(path, false).map_err(io_failure)
        }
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
                        // The index separates names with the OS's separator.
                        let path = if cfg!(windows) {
                            results.root.join(hit.rel.replace('\\', "/"))
                        } else {
                            results.root.join(&*hit.rel)
                        };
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
        selection_key: std::sync::OnceLock::new(),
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
        selection_key: std::sync::OnceLock::new(),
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
