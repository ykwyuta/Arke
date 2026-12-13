//! Operation queue: copies, moves and deletes that touch the same physical drive run one after
//! another instead of all at once (several jobs fighting over one disk are slower together than
//! in turn, especially on hard disks and USB sticks). Jobs on different drives still run side by
//! side. Turned off in settings, a job only waits while the queue is paused.
//!
//! A job's background thread calls [`enter`] before starting and holds the returned [`Turn`] until
//! it is done. While it waits, its progress says `queued` (the progress center shows "Queued"),
//! and Cancel takes it out of the line without doing anything.
//!
//! Pausing holds jobs that haven't started yet. Windows' copy engine can't pause a job halfway, so
//! a running job finishes first; the progress center says so.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::shell::{OpProgress, Shell};

pub(crate) use arke_platform::queue::{Queue, Turn};

fn queue() -> &'static Queue {
    static QUEUE: LazyLock<Queue> = LazyLock::new(Queue::default);
    &QUEUE
}

/// [`Queue::enter`] on the process queue.
pub(crate) fn enter(
    keys: Vec<String>,
    serialize: bool,
    progress: &OpProgress,
) -> Option<Turn<'static>> {
    queue().enter(keys, serialize, progress)
}

/// Holds (or releases) jobs that haven't started.
pub(crate) fn set_paused(paused: bool) {
    queue().set_paused(paused);
}

pub(crate) fn paused() -> bool {
    queue().paused()
}

/// See [`Queue::wake`]; wakes the archive queue too.
pub(crate) fn wake() {
    queue().wake();
    archive_queue().wake();
}

/// Extractions and compressions (#407): one at a time per tab, the next waiting in line. Apart
/// from the file operation queue, so pausing that doesn't hold them, as before.
fn archive_queue() -> &'static Queue {
    static QUEUE: LazyLock<Queue> = LazyLock::new(Queue::default);
    &QUEUE
}

/// [`Queue::enter`] on the archive queue, behind the earlier jobs of the same tab (`tab`: its
/// `archives.line`). Background thread.
pub(crate) fn enter_archive(tab: u64, progress: &OpProgress) -> Option<Turn<'static>> {
    archive_queue().enter(vec![format!("archive:{tab}")], true, progress)
}

/// Physical drives the paths are on, one key each ([`Shell::drive_key`], asked once per volume).
/// Background thread: the real shell asks the drive for its disk number.
pub(crate) fn drive_keys<'a>(
    shell: &dyn Shell,
    paths: impl IntoIterator<Item = &'a Path>,
) -> Vec<String> {
    let mut volumes: Vec<String> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    for path in paths {
        // Server paths have no volume: their connection stands in for it.
        let volume = arke_core::watches::volume_key(path)
            .or_else(|| arke_core::remote::RemoteUrl::from_path(path).map(|url| url.origin()))
            .unwrap_or_default();
        if volumes.contains(&volume) {
            continue;
        }
        volumes.push(volume);
        let key = shell.drive_key(path);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// Drives an undo touches: where items are now and where they go back to.
pub(crate) fn undo_paths(undo: &crate::shell::Undo) -> Vec<PathBuf> {
    match undo {
        crate::shell::Undo::PutBack(items) => items
            .iter()
            .flat_map(|i| [PathBuf::from(&i.now), i.parent.clone()])
            .collect(),
        crate::shell::Undo::Remove(paths) => paths.clone(),
    }
}
