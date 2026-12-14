//! Jobs crossing a remote boundary reuse the native hub and never replace a destination.
use crate::{
    connections::{Connections, PREFIX},
    root::Root,
};
use arke_core::{Entry, EntryKind, Fs, remote::RemoteUrl};
use arke_platform::types::{OpOutcome, OpProgress};
use arke_protocol::Operation;
use arke_remote::{RemoteError, Remotes, TransferSink};
use std::{
    io::{self, Seek as _},
    path::PathBuf,
    sync::atomic::Ordering,
};

type Result<T> = std::result::Result<T, String>;
fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn needed(operation: &Operation) -> bool {
    match operation {
        Operation::NewFile { path }
        | Operation::Mkdir { path }
        | Operation::Rename { path, .. } => path.starts_with(PREFIX),
        Operation::Copy { paths, destination } | Operation::Move { paths, destination } => {
            destination.starts_with(PREFIX) || paths.iter().any(|p| p.starts_with(PREFIX))
        }
        Operation::RenameMany { items } => items.iter().any(|(path, _)| path.starts_with(PREFIX)),
        Operation::Delete { paths } | Operation::Recycle { paths } => {
            paths.iter().any(|p| p.starts_with(PREFIX))
        }
        Operation::Undo { .. }
        | Operation::Redo { .. }
        | Operation::Compress { .. }
        | Operation::Extract { .. }
        | Operation::Verify { .. }
        | Operation::Restore { .. }
        | Operation::Purge { .. } => false,
    }
}

#[derive(Clone)]
enum Location {
    Local(PathBuf),
    Remote(RemoteUrl),
}
impl Location {
    fn child(&self, name: &str) -> Result<Self> {
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':', '\0']) {
            return Err("Expected a single file name".into());
        }
        Ok(match self {
            Self::Local(path) => Self::Local(path.join(name)),
            Self::Remote(url) => Self::Remote(url.join(name)),
        })
    }
    fn contains(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local(a), Self::Local(b)) => b.starts_with(a),
            (Self::Remote(a), Self::Remote(b)) => {
                a.origin() == b.origin()
                    && (a.path == b.path
                        || b.path
                            .starts_with(&format!("{}/", a.path.trim_end_matches('/'))))
            }
            _ => false,
        }
    }
}
struct Engine<'a> {
    root: &'a Root,
    connections: &'a Connections,
    hub: std::sync::Arc<Remotes>,
    progress: &'a OpProgress,
}
struct Progress<'a>(&'a OpProgress);
impl TransferSink for Progress<'_> {
    fn cancelled(&self) -> bool {
        self.0.cancel.load(Ordering::Relaxed)
    }
    fn add_bytes(&self, bytes: u64) {
        self.0.bytes.fetch_add(bytes, Ordering::Relaxed);
    }
}
impl Engine<'_> {
    fn location(&self, path: &str, mutation: bool) -> Result<Location> {
        if path.starts_with(PREFIX) {
            let url = self.connections.resolve(path).map_err(|e| e.message)?;
            if mutation {
                let (_, rest) = path
                    .strip_prefix(PREFIX)
                    .ok_or("Invalid remote path")?
                    .split_once('/')
                    .unwrap_or(("", ""));
                if rest.trim_matches('/').is_empty() {
                    return Err("Cannot modify a connection root".into());
                }
            }
            Ok(Location::Remote(url))
        } else {
            self.root
                .resolve(path, mutation)
                .map(Location::Local)
                .map_err(message)
        }
    }
    fn stat(&self, path: &Location) -> Result<Entry> {
        match path {
            Location::Local(p) => self.root.stat(p).map_err(message),
            Location::Remote(u) => self.hub.stat(u).map_err(message),
        }
    }
    fn absent(&self, path: &Location) -> Result<()> {
        match path {
            Location::Local(p) => {
                self.root.check(p).map_err(message)?;
                if p.try_exists().map_err(message)? {
                    return Err("Destination already exists".into());
                }
            }
            Location::Remote(u) => match self.hub.stat(u) {
                Err(RemoteError::NotFound) => (),
                Ok(_) => return Err("Destination already exists".into()),
                Err(e) => return Err(message(e)),
            },
        }
        Ok(())
    }
    fn mkdir(&self, path: &Location) -> Result<()> {
        self.absent(path)?;
        match path {
            Location::Local(p) => std::fs::create_dir(p).map_err(message),
            Location::Remote(u) => self.hub.mkdir(u).map_err(message),
        }
    }
    fn children(&self, path: &Location) -> Result<Vec<Entry>> {
        match path {
            Location::Local(p) => self
                .root
                .read_dir(p)
                .map_err(message)?
                .collect::<io::Result<Vec<_>>>()
                .map_err(message),
            Location::Remote(u) => self.hub.list(u).map_err(message),
        }
    }
    fn cancelled(&self) -> Result<()> {
        if self.progress.cancel.load(Ordering::Relaxed) {
            Err("Operation cancelled".into())
        } else {
            Ok(())
        }
    }
    fn copy(&self, source: &Location, target: &Location, depth: usize) -> Result<()> {
        self.cancelled()?;
        if depth > 128 {
            return Err("Folder nesting exceeds transfer limit".into());
        }
        self.absent(target)?;
        let entry = self.stat(source)?;
        match entry.kind {
            EntryKind::Dir => {
                self.mkdir(target)?;
                for child in self.children(source)? {
                    self.copy(
                        &source.child(&child.name)?,
                        &target.child(&child.name)?,
                        depth + 1,
                    )?;
                }
            }
            EntryKind::File => self.file(source, target, entry.size)?,
            EntryKind::Link { .. } => {
                return Err(
                    "Remote transfers do not follow symbolic links or special files".into(),
                );
            }
        }
        self.progress.work_done.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn file(&self, source: &Location, target: &Location, len: u64) -> Result<()> {
        let mut temporary = match target {
            Location::Local(p) => {
                tempfile::NamedTempFile::new_in(p.parent().ok_or("Missing destination parent")?)
            }
            Location::Remote(_) => tempfile::NamedTempFile::new(),
        }
        .map_err(message)?;
        match source {
            Location::Local(p) => {
                self.root.check_tree(p).map_err(message)?;
                let mut input = std::fs::File::open(p).map_err(message)?;
                io::copy(&mut input, temporary.as_file_mut()).map_err(message)?;
            }
            Location::Remote(u) => self
                .hub
                .download_to(u, temporary.as_file_mut(), &Progress(self.progress))
                .map_err(message)?,
        }
        self.cancelled()?;
        temporary.as_file_mut().rewind().map_err(message)?;
        match target {
            Location::Local(p) => {
                self.root.check(p).map_err(message)?;
                temporary.persist_noclobber(p).map_err(message)?;
            }
            Location::Remote(u) => self
                .hub
                .upload_new_file(u, temporary.as_file_mut(), len, &Progress(self.progress))
                .map_err(message)?,
        }
        Ok(())
    }
    fn delete(&self, path: &Location) -> Result<()> {
        self.cancelled()?;
        match path {
            Location::Local(p) => {
                self.root.check_tree(p).map_err(message)?;
                if p.is_dir() {
                    std::fs::remove_dir_all(p)
                } else {
                    std::fs::remove_file(p)
                }
                .map_err(message)
            }
            Location::Remote(u) => self
                .hub
                .delete(u, &Progress(self.progress))
                .map_err(message),
        }
    }
    fn transfer(&self, paths: Vec<String>, destination: &str, moving: bool) -> Result<()> {
        if paths.is_empty() || paths.len() > 1000 {
            return Err("Select 1 to 1000 items".into());
        }
        let destination = self.location(destination, false)?;
        if self.stat(&destination)?.kind != EntryKind::Dir {
            return Err("Destination is not a directory".into());
        }
        let mut items = Vec::new();
        for path in &paths {
            let source = self.location(path, moving)?;
            if let Location::Local(path) = &source {
                self.root.check_tree(path).map_err(message)?;
            }
            let entry = self.stat(&source)?;
            if source.contains(&destination) {
                return Err("Cannot put a folder inside itself".into());
            }
            if items
                .iter()
                .any(|(other, _)| source.contains(other) || other.contains(&source))
            {
                return Err("Duplicate or nested sources".into());
            }
            let target = destination.child(&entry.name)?;
            self.absent(&target)?;
            items.push((source, target));
        }
        for (source, target) in items {
            self.cancelled()?;
            if moving
                && let (Location::Remote(a), Location::Remote(b)) = (&source, &target)
                && a.origin() == b.origin()
            {
                self.hub.rename(a, b).map_err(message)?;
            } else {
                self.copy(&source, &target, 0)?;
                if moving {
                    self.delete(&source)?;
                }
            }
        }
        Ok(())
    }
    fn execute(&self, operation: Operation) -> Result<()> {
        match operation {
            Operation::NewFile { path } => {
                let Location::Remote(url) = self.location(&path, true)? else {
                    return Err("Expected remote file".into());
                };
                self.hub
                    .upload_new_file(&url, &mut std::io::empty(), 0, &Progress(self.progress))
                    .map_err(message)
            }
            Operation::RenameMany { items } => {
                for (path, name) in items {
                    self.execute(Operation::Rename { path, name })?;
                }
                Ok(())
            }
            Operation::Compress { .. }
            | Operation::Extract { .. }
            | Operation::Verify { .. }
            | Operation::Restore { .. }
            | Operation::Purge { .. }
            | Operation::Redo { .. } => Err("This tool requires local export paths".into()),
            Operation::Mkdir { path } => self.mkdir(&self.location(&path, true)?),
            Operation::Rename { path, name } => {
                let Location::Remote(source) = self.location(&path, true)? else {
                    return Err("Expected remote location".into());
                };
                let target =
                    Location::Remote(source.parent().ok_or("Cannot rename root")?).child(&name)?;
                self.absent(&target)?;
                let Location::Remote(target) = target else {
                    return Err("Expected remote target".into());
                };
                self.hub.rename(&source, &target).map_err(message)
            }
            Operation::Copy { paths, destination } => self.transfer(paths, &destination, false),
            Operation::Move { paths, destination } => self.transfer(paths, &destination, true),
            Operation::Delete { paths } | Operation::Recycle { paths } => {
                if paths.is_empty()
                    || paths.len() > 1000
                    || paths.iter().any(|p| !p.starts_with(PREFIX))
                {
                    return Err("Select remote items separately from local items".into());
                }
                let locations = paths
                    .iter()
                    .map(|p| self.location(p, true))
                    .collect::<Result<Vec<_>>>()?;
                for location in locations {
                    self.delete(&location)?;
                }
                Ok(())
            }
            Operation::Undo { .. } => Err("Remote operations cannot be undone".into()),
        }
    }
}

pub(crate) fn execute(
    root: &Root,
    connections: &Connections,
    operation: Operation,
    progress: &OpProgress,
) -> Result<OpOutcome> {
    let engine = Engine {
        root,
        connections,
        hub: connections.hub().map_err(|e| e.message)?,
        progress,
    };
    match engine.execute(operation) {
        Err(_) if progress.cancel.load(Ordering::Relaxed) => Ok(OpOutcome::Cancelled),
        result => result.map(|()| OpOutcome::Done),
    }
}
