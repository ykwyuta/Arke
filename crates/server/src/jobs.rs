//! The server schedules work; filesystem semantics and undo remain in arke-platform.
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

use arke_platform::types::{FileOp, OpOutcome, OpProgress, SettledOp, Undo};
use arke_protocol::{Failure, Job, JobState, Operation};
use parking_lot::Mutex;

use crate::root::Root;

struct Record {
    label: String,
    progress: Arc<OpProgress>,
    operation: Option<Operation>,
    planned: Option<SettledOp>,
    undone: AtomicBool,
    /// The extraction failed for want of the archive's password.
    needs_password: AtomicBool,
    state: Mutex<(JobState, Option<String>, Option<Undo>)>,
}

type Records = Arc<Mutex<BTreeMap<u64, Arc<Record>>>>;

enum Work {
    Plain(Operation),
    Planned(SettledOp),
}

/// A bounded native operation queue, independent of any client window.
pub(crate) struct Jobs {
    records: Records,
    sender: mpsc::SyncSender<(u64, Work)>,
    next: AtomicU64,
    queue: Arc<arke_platform::queue::Queue>,
}

impl Jobs {
    /// Bounded workers use the desktop queue to serialize work touching the same drive.
    pub(crate) fn new(
        root: Arc<Root>,
        connections: Arc<crate::connections::Connections>,
    ) -> io::Result<Self> {
        let records: Records = Arc::default();
        let (sender, receiver) = mpsc::sync_channel(32);
        let receiver = Arc::new(Mutex::new(receiver));
        let queue = Arc::new(arke_platform::queue::Queue::default());
        for worker in 0..8 {
            let worker_records = Arc::clone(&records);
            let worker_queue = Arc::clone(&queue);
            let receiver = Arc::clone(&receiver);
            let root = Arc::clone(&root);
            let connections = Arc::clone(&connections);
            std::thread::Builder::new()
                .name(format!("web-file-operations-{worker}"))
                .spawn(move || {
                    loop {
                        let packet = receiver.lock().recv();
                        let Ok((id, work)) = packet else {
                            break;
                        };
                        let Some(record) = worker_records.lock().get(&id).cloned() else {
                            continue;
                        };
                        if record.progress.cancel.load(Ordering::Relaxed) {
                            record.state.lock().0 = JobState::Cancelled;
                            continue;
                        }
                        let original = match &work {
                            Work::Plain(operation) => Some(operation),
                            Work::Planned(_) => record.operation.as_ref(),
                        };
                        let keys = original.map_or_else(
                            || vec!["export".into()],
                            |operation| drive_keys(&root, &connections, &worker_records, operation),
                        );
                        let Some(_turn) = worker_queue.enter(keys, true, &record.progress) else {
                            record.state.lock().0 = JobState::Cancelled;
                            continue;
                        };
                        record.state.lock().0 = JobState::Running;
                        let result = match work {
                            Work::Plain(operation) => {
                                if crate::remote_ops::needed(&operation) {
                                    crate::remote_ops::execute(
                                        &root,
                                        &connections,
                                        operation,
                                        &record.progress,
                                    )
                                    .map(|outcome| (outcome, None))
                                } else {
                                    execute(&root, &worker_records, &record, operation)
                                }
                            }
                            Work::Planned(operation) => execute_planned(&root, &record, operation),
                        };
                        let mut state = record.state.lock();
                        match result {
                            Ok((outcome, undo)) => {
                                state.0 = if matches!(outcome, OpOutcome::Cancelled) {
                                    JobState::Cancelled
                                } else {
                                    JobState::Done
                                };
                                state.2 = undo;
                            }
                            Err(error) => {
                                state.0 = JobState::Failed;
                                state.1 = Some(error);
                            }
                        }
                    }
                })?;
        }
        Ok(Self {
            records,
            sender,
            next: AtomicU64::new(1),
            queue,
        })
    }

    pub(crate) fn pause(&self, paused: bool) {
        self.queue.set_paused(paused);
    }

    /// Queue without waiting for disk I/O.
    pub(crate) fn submit(&self, operation: Operation) -> Result<u64, Failure> {
        if let Operation::Redo { job } = operation {
            let original = self
                .records
                .lock()
                .get(&job)
                .cloned()
                .ok_or_else(|| Failure::new("missing", "Job not found"))?;
            if !original.undone.swap(false, Ordering::Relaxed) {
                return Err(Failure::new(
                    "invalid",
                    "Undo the operation before redoing it",
                ));
            }
            let result = if let Some(planned) = original.planned.clone() {
                self.enqueue(Work::Planned(planned), original.operation.clone())
            } else if let Some(operation) = original.operation.clone() {
                self.submit(operation)
            } else {
                Err(Failure::new("invalid", "This job cannot be repeated"))
            };
            if result.is_err() {
                original.undone.store(true, Ordering::Relaxed);
            }
            return result;
        }
        let original = (!matches!(operation, Operation::Undo { .. })).then(|| operation.clone());
        self.enqueue(Work::Plain(operation), original)
    }

    pub(crate) fn submit_planned(
        &self,
        operation: SettledOp,
        original: Operation,
    ) -> Result<u64, Failure> {
        self.enqueue(Work::Planned(operation), Some(original))
    }

    fn enqueue(&self, work: Work, original: Option<Operation>) -> Result<u64, Failure> {
        let mut records = self.records.lock();
        if records.len() >= 256 {
            return Err(Failure::new(
                "limit",
                "Job history is full; clear completed history from Job history after reviewing its undo records",
            ));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        records.insert(
            id,
            Arc::new(Record {
                progress: Arc::default(),
                label: match &work {
                    Work::Plain(op) => label(op),
                    Work::Planned(_) => original.as_ref().map_or_else(String::new, label),
                },
                operation: original,
                planned: match &work {
                    Work::Planned(op) => Some(op.clone()),
                    Work::Plain(_) => None,
                },
                undone: AtomicBool::new(false),
                needs_password: AtomicBool::new(false),
                state: Mutex::new((JobState::Queued, None, None)),
            }),
        );
        if self.sender.try_send((id, work)).is_err() {
            records.remove(&id);
            drop(records);
            return Err(Failure::new("busy", "Operation queue is full"));
        }
        drop(records);
        Ok(id)
    }

    /// Snapshot progress without waiting for the native worker.
    pub(crate) fn snapshot(&self) -> Vec<Job> {
        self.records
            .lock()
            .iter()
            .map(|(&id, record)| {
                let state = record.state.lock();
                Job {
                    id,
                    label: record.label.clone(),
                    queue_position: record.progress.queue_place.load(Ordering::Relaxed),
                    queue_length: record.progress.queue_total.load(Ordering::Relaxed),
                    state: state.0,
                    error: state.1.clone(),
                    can_undo: state.2.is_some(),
                    can_redo: record.undone.load(Ordering::Relaxed),
                    needs_password: record.needs_password.load(Ordering::Relaxed),
                    done: record.progress.work_done.load(Ordering::Relaxed),
                    total: record.progress.work_total.load(Ordering::Relaxed),
                    bytes: record.progress.bytes.load(Ordering::Relaxed),
                }
            })
            .collect()
    }

    pub(crate) fn clear(&self) -> Result<(), Failure> {
        let mut records = self.records.lock();
        if records
            .values()
            .any(|r| matches!(r.state.lock().0, JobState::Queued | JobState::Running))
        {
            return Err(Failure::new(
                "busy",
                "Wait for or cancel active jobs before clearing history",
            ));
        }
        records.clear();
        drop(records);
        Ok(())
    }

    /// Cancellation is cooperative and preserves the native engine's undo metadata.
    pub(crate) fn cancel(&self, id: u64) -> Result<(), Failure> {
        let record = self
            .records
            .lock()
            .get(&id)
            .cloned()
            .ok_or_else(|| Failure::new("missing", "Job not found"))?;
        record.progress.cancel.store(true, Ordering::Relaxed);
        Ok(())
    }
}

fn label(operation: &Operation) -> String {
    match operation {
        Operation::Copy { paths, destination } => {
            format!("Copy {} items → {destination}", paths.len())
        }
        Operation::Move { paths, destination } => {
            format!("Move {} items → {destination}", paths.len())
        }
        Operation::Compress { paths, destination } => {
            format!("Compress {} items → {destination}", paths.len())
        }
        Operation::Delete { paths } => format!("Delete {} items permanently", paths.len()),
        Operation::Recycle { paths } => format!("Recycle {} items", paths.len()),
        Operation::NewFile { path } => format!("New file {path}"),
        Operation::Mkdir { path } => format!("New folder {path}"),
        Operation::Rename { path, name } => format!("Rename {path} → {name}"),
        Operation::RenameMany { items } => format!("Rename {} items", items.len()),
        Operation::Extract {
            path, destination, ..
        } => format!("Extract {path} → {destination}"),
        Operation::Verify { source, copy } => format!("Verify {source} ↔ {copy}"),
        Operation::Restore { items } => format!("Restore {} items", items.len()),
        Operation::Purge { items } => format!("Delete {} recycled items permanently", items.len()),
        Operation::Undo { job } => format!("Undo #{job}"),
        Operation::Redo { job } => format!("Redo #{job}"),
    }
}

fn drive_keys(
    root: &Root,
    connections: &crate::connections::Connections,
    records: &Records,
    operation: &Operation,
) -> Vec<String> {
    let paths: Vec<&str> = match operation {
        Operation::Copy { paths, destination }
        | Operation::Move { paths, destination }
        | Operation::Compress { paths, destination } => paths
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(destination.as_str()))
            .collect(),
        Operation::Delete { paths } | Operation::Recycle { paths } => {
            paths.iter().map(String::as_str).collect()
        }
        Operation::NewFile { path }
        | Operation::Mkdir { path }
        | Operation::Rename { path, .. } => vec![path],
        Operation::RenameMany { items } => items.iter().map(|(path, _)| path.as_str()).collect(),
        Operation::Extract {
            path, destination, ..
        } => vec![path, destination],
        Operation::Verify { source, copy } => vec![source, copy],
        Operation::Restore { .. } | Operation::Purge { .. } => return vec!["export".into()],
        Operation::Undo { job } | Operation::Redo { job } => {
            let original = records.lock().get(job).and_then(|r| r.operation.clone());
            return original.map_or_else(
                || vec!["export".into()],
                |op| drive_keys(root, connections, records, &op),
            );
        }
    };
    let mut keys = Vec::new();
    for path in paths {
        let key = if path.starts_with(crate::connections::PREFIX) {
            connections
                .resolve(path)
                .map_or_else(|_| "remote".into(), |url| url.origin())
        } else {
            root.resolve(path, true).map_or_else(
                |_| "export".into(),
                |path| arke_platform::queue::drive_key(&path),
            )
        };
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    if keys.is_empty() {
        keys.push("export".into());
    }
    keys
}

fn execute_planned(
    root: &Root,
    current: &Record,
    operation: SettledOp,
) -> Result<(OpOutcome, Option<Undo>), String> {
    for item in &operation.items {
        root.check_tree(&item.source).map_err(|e| e.to_string())?;
        root.check(&item.folder).map_err(|e| e.to_string())?;
    }
    for seen in &operation.replaced {
        root.check(&seen.path).map_err(|e| e.to_string())?;
    }
    for folder in &operation.emptied {
        root.check(folder).map_err(|e| e.to_string())?;
    }
    let (result, undo) = run_planned(&operation, &current.progress);
    match result {
        Ok(outcome) => Ok((outcome, undo)),
        Err(error) => {
            current.state.lock().2 = undo;
            Err(error.to_string())
        }
    }
}
#[cfg(target_os = "linux")]
fn run_planned(
    operation: &SettledOp,
    progress: &Arc<OpProgress>,
) -> (
    Result<OpOutcome, arke_platform::error::PlatformError>,
    Option<Undo>,
) {
    arke_platform::linux::file_ops::run_settled(
        operation,
        progress,
        &arke_platform::linux::file_ops::Words {
            into_itself: "Cannot put a folder inside itself".into(),
        },
    )
}
#[cfg(windows)]
fn run_planned(
    operation: &SettledOp,
    progress: &Arc<OpProgress>,
) -> (
    Result<OpOutcome, arke_platform::error::PlatformError>,
    Option<Undo>,
) {
    arke_platform::windows::fileops::perform_settled(operation, None, progress)
}

fn execute(
    root: &Root,
    records: &Records,
    current: &Record,
    operation: Operation,
) -> Result<(OpOutcome, Option<Undo>), String> {
    let progress = &current.progress;
    if let Operation::Undo { job } = operation {
        let record = records.lock().get(&job).cloned().ok_or("Job not found")?;
        let undo = record
            .state
            .lock()
            .2
            .take()
            .ok_or("Operation cannot be undone")?;
        // Recheck destinations: an external writer may have changed the export since the job.
        let validate = match &undo {
            Undo::Remove(paths) => paths.iter().try_for_each(|path| root.check_tree(path)),
            Undo::PutBack(items) => items.iter().try_for_each(|item| {
                root.check(&item.parent)?;
                let target = item.parent.join(&item.name);
                if target.exists() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "Undo destination exists",
                    ));
                }
                Ok(())
            }),
        };
        if let Err(error) = validate {
            record.state.lock().2 = Some(undo);
            return Err(error.to_string());
        }
        let result = undo_native(&undo, progress);
        // A cancelled or failed undo can have put some items back: the job keeps only the rest,
        // and counts as undone (so it can be redone) only once nothing is left.
        let rest = match &result {
            Ok(OpOutcome::Done) => None,
            _ => not_undone(&undo),
        };
        if rest.is_none() {
            record.undone.store(true, Ordering::Relaxed);
        }
        record.state.lock().2 = rest;
        return match result {
            Ok(outcome) => Ok((outcome, None)),
            Err(error) => Err(error.to_string()),
        };
    }
    match &operation {
        Operation::Restore { items } => return crate::recycle_bin::restore(root, items, progress),
        Operation::Purge { items } => return crate::recycle_bin::purge(root, items, progress),
        _ => (),
    }
    let mut partial = None;
    if let Some(result) = crate::archive_ops::execute(
        root,
        &operation,
        progress,
        &mut partial,
        &current.needs_password,
    ) {
        if result.is_err() {
            current.state.lock().2 = partial;
        }
        return result;
    }
    let op = prepare(root, operation).map_err(|error| error.to_string())?;
    let (result, undo) = run_native(&op, progress);
    // Even failed native operations can have completed some items. Preserve their undo record.
    match result {
        Ok(outcome) => Ok((outcome, undo)),
        Err(error) => {
            current.state.lock().2 = undo;
            Err(error.to_string())
        }
    }
}

fn name(value: &str) -> io::Result<&str> {
    if value.is_empty()
        || value == "."
        || value == ".."
        || value.contains('/')
        || value.contains(crate::root::NOT_IN_NAMES)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a single file name",
        ));
    }
    Ok(value)
}

pub(super) fn sources(root: &Root, paths: Vec<String>) -> io::Result<Vec<PathBuf>> {
    if paths.is_empty() || paths.len() > 1000 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Select 1 to 1000 items",
        ));
    }
    let paths: Vec<_> = paths
        .iter()
        .map(|path| root.resolve(path, true))
        .collect::<io::Result<_>>()?;
    for (index, path) in paths.iter().enumerate() {
        root.check_tree(path)?;
        if paths
            .iter()
            .enumerate()
            .any(|(other_index, other)| index != other_index && path.starts_with(other))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Duplicate or nested sources",
            ));
        }
    }
    Ok(paths)
}

fn prepare_batch(root: &Root, items: Vec<(String, String)>) -> io::Result<FileOp> {
    if items.is_empty() || items.len() > 1000 {
        return Err(io::Error::other("Select 1 to 1000 items"));
    }
    let mut prepared = Vec::new();
    let mut targets = std::collections::HashSet::new();
    for (path, new_name) in items {
        name(&new_name)?;
        let source = root.resolve(&path, true)?;
        root.check_tree(&source)?;
        let target = source.with_file_name(&new_name);
        root.check(&target)?;
        absent(&target)?;
        if !targets.insert(target) {
            return Err(io::Error::other("Duplicate destination"));
        }
        prepared.push((source, new_name));
    }
    Ok(FileOp::RenameMany { items: prepared })
}

fn prepare(root: &Root, operation: Operation) -> io::Result<FileOp> {
    let moving = matches!(operation, Operation::Move { .. });
    match operation {
        Operation::NewFile { path } => {
            let target = root.resolve(&path, true)?;
            absent(&target)?;
            Ok(FileOp::NewFile {
                parent: target
                    .parent()
                    .ok_or_else(|| io::Error::other("Missing parent"))?
                    .into(),
                name: target
                    .file_name()
                    .ok_or_else(|| io::Error::other("Missing name"))?
                    .to_string_lossy()
                    .into_owned(),
            })
        }
        Operation::RenameMany { items } => prepare_batch(root, items),
        Operation::Delete { paths } => Ok(FileOp::Delete {
            paths: sources(root, paths)?,
            recycle: false,
        }),
        Operation::Compress { .. }
        | Operation::Extract { .. }
        | Operation::Verify { .. }
        | Operation::Restore { .. }
        | Operation::Purge { .. }
        | Operation::Redo { .. } => Err(io::Error::other("Expected a native file operation")),
        Operation::Mkdir { path } => {
            let target = root.resolve(&path, true)?;
            absent(&target)?;
            Ok(FileOp::NewFolder {
                parent: target
                    .parent()
                    .ok_or_else(|| io::Error::other("Missing parent"))?
                    .into(),
                name: target
                    .file_name()
                    .ok_or_else(|| io::Error::other("Missing name"))?
                    .to_string_lossy()
                    .into_owned(),
            })
        }
        Operation::Rename {
            path,
            name: new_name,
        } => {
            name(&new_name)?;
            let path = root.resolve(&path, true)?;
            let target = path.with_file_name(&new_name);
            root.check(&target)?;
            absent(&target)?;
            Ok(FileOp::Rename { path, new_name })
        }
        Operation::Copy { paths, destination } | Operation::Move { paths, destination } => {
            let sources = sources(root, paths)?;
            let dest = root.resolve(&destination, false)?;
            if !dest.is_dir() {
                return Err(io::Error::other("Destination is not a directory"));
            }
            for source in &sources {
                if dest.starts_with(source) {
                    return Err(io::Error::other("Cannot put a folder inside itself"));
                }
                absent(
                    &dest.join(
                        source
                            .file_name()
                            .ok_or_else(|| io::Error::other("Missing name"))?,
                    ),
                )?;
            }
            if moving {
                Ok(FileOp::Move { sources, dest })
            } else {
                Ok(FileOp::Copy { sources, dest })
            }
        }
        Operation::Recycle { paths } => Ok(FileOp::Delete {
            paths: sources(root, paths)?,
            recycle: true,
        }),
        Operation::Undo { .. } => Err(io::Error::other("Undo must use recorded engine metadata")),
    }
}

pub(super) fn absent(path: &Path) -> io::Result<()> {
    if path.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Destination already exists",
        ));
    }
    Ok(())
}

/// What of `undo` is still to do: the items still where the operation left them. `None` when
/// none is.
fn not_undone(undo: &Undo) -> Option<Undo> {
    let rest = match undo {
        Undo::PutBack(items) => Undo::PutBack(
            items
                .iter()
                .filter(|item| std::fs::symlink_metadata(&item.now).is_ok())
                .cloned()
                .collect(),
        ),
        Undo::Remove(paths) => Undo::Remove(
            paths
                .iter()
                .filter(|path| std::fs::symlink_metadata(path).is_ok())
                .cloned()
                .collect(),
        ),
    };
    (!rest.is_empty()).then_some(rest)
}

#[cfg(target_os = "linux")]
fn run_native(
    op: &FileOp,
    progress: &Arc<OpProgress>,
) -> (
    Result<OpOutcome, arke_platform::error::PlatformError>,
    Option<Undo>,
) {
    use arke_platform::linux::file_ops::{self, Trash, Words};
    file_ops::run(
        op,
        progress,
        &Trash,
        &Words {
            into_itself: "Cannot put a folder inside itself".into(),
        },
    )
}
#[cfg(windows)]
fn run_native(
    op: &FileOp,
    progress: &Arc<OpProgress>,
) -> (
    Result<OpOutcome, arke_platform::error::PlatformError>,
    Option<Undo>,
) {
    let _com = match arke_platform::windows::fileops::Com::init() {
        Ok(com) => com,
        Err(error) => return (Err(error), None),
    };
    arke_platform::windows::fileops::perform_tracked(op, None, progress)
}
#[cfg(target_os = "linux")]
pub(crate) fn undo_native(
    undo: &Undo,
    progress: &Arc<OpProgress>,
) -> Result<OpOutcome, arke_platform::error::PlatformError> {
    use arke_platform::linux::file_ops::{self, Trash, Words};
    file_ops::undo(
        undo,
        progress,
        &Trash,
        &Words {
            into_itself: "Cannot put a folder inside itself".into(),
        },
    )
}
#[cfg(windows)]
pub(crate) fn undo_native(
    undo: &Undo,
    progress: &Arc<OpProgress>,
) -> Result<OpOutcome, arke_platform::error::PlatformError> {
    arke_platform::windows::fileops::undo_tracked(undo, None, progress)
}

impl Drop for Jobs {
    fn drop(&mut self) {
        for record in self.records.lock().values() {
            record.progress.cancel.store(true, Ordering::Relaxed);
        }
        self.queue.set_paused(false);
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a failing test should stop right there")]
mod tests {
    use super::*;
    use arke_platform::types::PutBack;

    #[test]
    fn a_partial_undo_keeps_only_what_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let still = dir.path().join("still");
        std::fs::write(&still, "x").unwrap();
        let gone = dir.path().join("gone");
        let back = |now: &Path| PutBack {
            now: now.to_string_lossy().into_owned(),
            parent: dir.path().to_path_buf(),
            name: "old".into(),
        };
        assert_eq!(
            not_undone(&Undo::PutBack(vec![back(&still), back(&gone)])),
            Some(Undo::PutBack(vec![back(&still)]))
        );
        assert_eq!(
            not_undone(&Undo::Remove(vec![gone.clone(), still.clone()])),
            Some(Undo::Remove(vec![still]))
        );
        assert_eq!(not_undone(&Undo::Remove(vec![gone])), None);
    }
}
