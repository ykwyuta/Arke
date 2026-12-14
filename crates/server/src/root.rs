//! Export boundary shared by listings, previews, searches and operation validation.
use std::io;
use std::path::{Component, Path, PathBuf};

use arke_core::fs::{DirIter, Fs, ReadSeek, WatchCallback};
use arke_core::path::unverbatim;
use arke_core::{Entry, EntryKind, RealFs};

/// Characters no name in the export may hold on this OS, besides `/`, which separates names
/// everywhere: Windows takes `\\` as a separator too and `:` for drives and streams; Linux
/// takes any byte but NUL.
#[cfg(windows)]
pub(crate) const NOT_IN_NAMES: &[char] = &['\\', ':', '\0'];
/// Characters no name in the export may hold on this OS, besides `/`.
#[cfg(not(windows))]
pub(crate) const NOT_IN_NAMES: &[char] = &['\0'];

/// A single explicitly exported folder; never the host's implicit filesystem root.
#[derive(Debug)]
pub(crate) struct Root {
    path: PathBuf,
}

impl Root {
    /// Resolve an existing export directory once at startup.
    pub(crate) fn new(path: &Path) -> io::Result<Self> {
        // Native shell operations need ordinary paths; Rust canonicalize adds a Windows verbatim prefix.
        let path = unverbatim(&path.canonicalize()?);
        if !path.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Export must be a directory",
            ));
        }
        Ok(Self { path })
    }

    /// Resolve a portable path and check every existing component.
    pub(crate) fn resolve(&self, virtual_path: &str, change_root: bool) -> io::Result<PathBuf> {
        if virtual_path.contains(NOT_IN_NAMES) {
            return Err(denied());
        }
        let mut path = self.path.clone();
        for part in virtual_path.split('/').filter(|p| !p.is_empty()) {
            if part == "." || part == ".." {
                return Err(denied());
            }
            #[cfg(windows)]
            {
                let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
                let reserved = [
                    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6",
                    "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7",
                    "LPT8", "LPT9",
                ];
                if part.ends_with(['.', ' ']) || reserved.contains(&stem.as_str()) {
                    return Err(denied());
                }
            }
            path.push(part);
        }
        if change_root && path == self.path {
            return Err(denied());
        }
        self.check(&path)?;
        Ok(path)
    }

    /// Verify a native path obtained from trusted engine state or a directory listing.
    pub(crate) fn check(&self, path: &Path) -> io::Result<()> {
        let path = unverbatim(path);
        let relative = path
            .strip_prefix(&self.path)
            .map_err(|_outside_export| denied())?;
        let mut current = self.path.clone();
        for component in relative.components() {
            if !matches!(component, Component::Normal(_)) {
                return Err(denied());
            }
            current.push(component);
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) if metadata.file_type().is_symlink() => return Err(denied()),
                Ok(_) => {
                    if !unverbatim(&current.canonicalize()?).starts_with(&self.path) {
                        return Err(denied());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Convert a native path back into a portable, export-relative path.
    pub(crate) fn virtual_path(&self, path: &Path) -> io::Result<String> {
        self.check(path)?;
        let path = unverbatim(path);
        let relative = path
            .strip_prefix(&self.path)
            .map_err(|_outside_export| denied())?;
        Ok(format!(
            "/{}",
            relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        ))
    }

    /// Preflight a tree before the native copy/move engine is allowed to consume it.
    pub(crate) fn check_tree(&self, path: &Path) -> io::Result<()> {
        self.check(path)?;
        let metadata = std::fs::symlink_metadata(path)?;
        if metadata.is_dir() {
            for child in std::fs::read_dir(path)? {
                self.check_tree(&child?.path())?;
            }
        } else if !metadata.is_file() {
            return Err(denied());
        }
        Ok(())
    }
}

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Path is outside the export or is a symbolic link",
    )
}

impl Fs for Root {
    fn read_dir(&self, path: &Path) -> io::Result<DirIter> {
        self.check(path)?;
        // Links are not advertised as navigable entries. Search therefore never enters them.
        Ok(Box::new(RealFs.read_dir(path)?.filter(|entry| {
            !matches!(entry.as_ref().map(|e| e.kind), Ok(EntryKind::Link { .. }))
        })))
    }

    fn stat(&self, path: &Path) -> io::Result<Entry> {
        self.check(path)?;
        RealFs.stat(path)
    }

    fn watch(&self, path: &Path, callback: WatchCallback) -> io::Result<Box<dyn Send>> {
        self.check(path)?;
        RealFs.watch(path, callback)
    }

    fn watch_tree(&self, path: &Path, callback: WatchCallback) -> io::Result<Box<dyn Send>> {
        self.check(path)?;
        RealFs.watch_tree(path, callback)
    }

    fn read(&self, path: &Path, max_len: u64) -> io::Result<Vec<u8>> {
        self.check_file(path)?;
        RealFs.read(path, max_len)
    }

    fn read_head(&self, path: &Path, len: u64) -> io::Result<Vec<u8>> {
        self.check_file(path)?;
        RealFs.read_head(path, len)
    }

    fn open_sequential(&self, path: &Path) -> io::Result<Box<dyn ReadSeek>> {
        self.check_file(path)?;
        RealFs.open_sequential(path)
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn ReadSeek>> {
        self.check_file(path)?;
        RealFs.open(path)
    }
}

impl Root {
    fn check_file(&self, path: &Path) -> io::Result<()> {
        self.check(path)?;
        if !std::fs::metadata(path)?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a regular file",
            ));
        }
        Ok(())
    }
}
