//! Durable browser state and the original background index, confined to the export.
use crate::root::Root;
use arke_core::index_service::{IndexOptions, IndexService};
use arke_protocol::{Failure, Preferences, Reply};
use parking_lot::Mutex;
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub(crate) struct Workspace {
    state: Option<PathBuf>,
    preferences: Mutex<Preferences>,
    index: Mutex<Option<Arc<IndexService>>>,
}
fn failure(error: impl std::fmt::Display) -> Failure {
    Failure::new("state", error.to_string())
}
impl Workspace {
    pub(crate) fn new(state: Option<&Path>) -> std::io::Result<Self> {
        let preferences = if let Some(state) = state {
            match std::fs::read(state.join("workspace.json")) {
                Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    Preferences::default()
                }
                Err(error) => return Err(error),
            }
        } else {
            Preferences::default()
        };
        Ok(Self {
            state: state.map(Path::to_path_buf),
            preferences: Mutex::new(preferences),
            index: Mutex::default(),
        })
    }
    pub(crate) fn preferences(&self, value: Option<Preferences>) -> Result<Reply, Failure> {
        if let Some(value) = value {
            let bytes = serde_json::to_vec_pretty(&value).map_err(failure)?;
            if bytes.len() > 512 * 1024
                || value.workspaces.len() > 64
                || value.session.len() > 64
                || value.history.len() > 200
                || value.favorites.len() > 200
                || value.shelf.len() > 2000
                || value
                    .workspaces
                    .iter()
                    .any(|w| w.tabs.len() > 64 || w.name.len() > 256)
            {
                return Err(Failure::new(
                    "limit",
                    "Workspace exceeds the saved-state limits",
                ));
            }
            let mut preferences = self.preferences.lock();
            if let Some(state) = &self.state {
                let mut file = tempfile::NamedTempFile::new_in(state).map_err(failure)?;
                file.write_all(&bytes).map_err(failure)?;
                file.persist(state.join("workspace.json"))
                    .map_err(failure)?;
            }
            *preferences = value;
            drop(preferences);
        }
        Ok(Reply::Preferences(self.preferences.lock().clone()))
    }
    pub(crate) fn index(&self, root: &Arc<Root>) -> Result<Arc<IndexService>, Failure> {
        let mut index = self.index.lock();
        if let Some(index) = index.as_ref() {
            return Ok(Arc::clone(index));
        }
        let folder = root.resolve("/", false).map_err(failure)?;
        let service = Arc::new(IndexService::start(
            Arc::<Root>::clone(root),
            IndexOptions {
                roots: vec![folder],
                cache: self.state.as_ref().map(|p| p.join("index")),
                threads: 4,
                thread_init: Arc::new(|| {}),
                refresh_after: Duration::from_hours(24),
                journal: None,
                can_build: Arc::new(|| true),
                skip_build_dirs: true,
                passive: false,
                excluded: vec![],
                max_items: None,
                incremental: false,
            },
            || {},
        ));
        *index = Some(Arc::clone(&service));
        drop(index);
        Ok(service)
    }
}

pub(crate) fn sort(options: &arke_protocol::ViewOptions) -> arke_core::SortSpec {
    use arke_core::SortColumn as Native;
    use arke_protocol::SortColumn;
    let column = match options.sort {
        SortColumn::Name => Native::Name,
        SortColumn::Modified => Native::Modified,
        SortColumn::Type => Native::Type,
        SortColumn::Size => Native::Size,
        SortColumn::Created => Native::Created,
        SortColumn::Extension => Native::Extension,
        SortColumn::Attributes => Native::Attributes,
        SortColumn::Dimensions => Native::Dimensions,
    };
    let mut sort = arke_core::SortSpec::by(
        column,
        options.ascending,
        options.folders == arke_protocol::FolderOrder::Mixed,
    );
    sort.always_first = options.folders == arke_protocol::FolderOrder::First;
    sort
}

pub(crate) fn sorted(
    fs: &dyn arke_core::Fs,
    folder: &Path,
    entries: &[arke_core::Entry],
    options: &arke_protocol::ViewOptions,
) -> Vec<arke_core::Entry> {
    use arke_protocol::SortColumn;
    let mut sizes = std::collections::HashMap::new();
    let mut pixels = std::collections::HashMap::new();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for entry in entries {
        let path = folder.join(entry.name.as_ref());
        if options.sort == SortColumn::Size && entry.is_dir_like() {
            if let Some(total) = arke_core::dirsize::dir_size(fs, &path, &cancel) {
                sizes.insert(Arc::clone(&entry.name), total.bytes);
            }
        } else if options.sort == SortColumn::Dimensions
            && arke_core::filetype::file_kind(entry) == arke_core::filetype::FileKind::Image
            && let Some(meta) = arke_core::photo_meta::read(fs, &path)
        {
            pixels.insert(
                Arc::clone(&entry.name),
                u64::from(meta.width) * u64::from(meta.height),
            );
        }
    }
    sort(options).sorted_with_extras(entries, Some(&sizes), Some(&pixels))
}
