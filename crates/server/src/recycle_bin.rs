//! The server account's Recycle Bin (Windows) or trash (Linux), seen through the export: only
//! the items deleted from inside it are listed, restored or deleted for good.
use crate::root::Root;
use arke_platform::types::{OpOutcome, OpProgress, PutBack, Undo};
use arke_protocol::RecycledEntry;
use std::hash::{Hash as _, Hasher as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Most items listed: the newest.
const LISTED: usize = 2000;

/// One item of the bin.
struct Binned {
    /// Where it is in the bin; restore and purge take it by this.
    now: String,
    /// Where it was deleted from.
    original: PathBuf,
    deleted: Option<SystemTime>,
    is_dir: bool,
    size: u64,
    #[cfg(windows)]
    item: arke_platform::types::RecycledItem,
}

#[cfg(target_os = "linux")]
fn all() -> Vec<Binned> {
    let mut out = Vec::new();
    arke_platform::linux::trash::list_each(&mut |items| {
        out.extend(items.into_iter().filter_map(|item| {
            Some(Binned {
                now: item.in_trash.to_str()?.to_owned(),
                original: item.original,
                deleted: item.deleted,
                is_dir: item.is_dir,
                size: item.size,
            })
        }));
        true
    });
    out
}

#[cfg(windows)]
fn all() -> Vec<Binned> {
    arke_platform::windows::recycle::list()
        .unwrap_or_default()
        .into_iter()
        .map(|item| Binned {
            now: item.now.clone(),
            original: item.from.join(&item.name),
            deleted: item.deleted,
            is_dir: item.is_dir,
            size: item.size,
            item,
        })
        .collect()
}

/// The handle of the item at `now` in the bin: the same for the same item while the server runs.
fn id(now: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    now.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// The bin's items deleted from inside the export, newest first.
fn inside(root: &Root) -> Vec<Binned> {
    let mut items: Vec<Binned> = all()
        .into_iter()
        .filter(|item| root.check(&item.original).is_ok())
        .collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.deleted));
    items
}

fn unix(time: SystemTime) -> Option<i64> {
    let seconds = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(seconds).ok()
}

/// The items listed by [`crate::service`] for `Command::RecycleBin`.
pub(crate) fn list(root: &Root) -> Vec<RecycledEntry> {
    inside(root)
        .into_iter()
        .take(LISTED)
        .filter_map(|item| {
            let name = item.original.file_name()?.to_string_lossy().into_owned();
            let category = if item.is_dir {
                arke_types::FileKind::Folder
            } else {
                arke_core::filetype::kind_for_extension(
                    name.rsplit_once('.').map_or("", |(_, ext)| ext),
                )
            };
            Some(RecycledEntry {
                id: id(&item.now),
                original: root.virtual_path(&item.original).ok()?,
                name,
                deleted: item.deleted.and_then(unix),
                size: item.size,
                directory: item.is_dir,
                category,
            })
        })
        .collect()
}

/// The items with handles `ids`, all of them still in the bin and deleted from the export.
fn pick(root: &Root, ids: &[String]) -> Result<Vec<Binned>, String> {
    if ids.is_empty() || ids.len() > LISTED {
        return Err(format!("Choose 1 to {LISTED} items"));
    }
    let items: Vec<Binned> = inside(root)
        .into_iter()
        .filter(|item| ids.contains(&id(&item.now)))
        .collect();
    if items.len() != ids.len() {
        return Err("Some items are no longer in the recycle bin".into());
    }
    Ok(items)
}

/// Puts the items back where they were deleted from.
pub(crate) fn restore(
    root: &Root,
    ids: &[String],
    progress: &Arc<OpProgress>,
) -> Result<(OpOutcome, Option<Undo>), String> {
    let items = pick(root, ids)?
        .into_iter()
        .map(|item| {
            Some(PutBack {
                parent: item.original.parent()?.to_path_buf(),
                name: item.original.file_name()?.to_str()?.to_owned(),
                now: item.now,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or("An item has no name to restore")?;
    crate::jobs::undo_native(&Undo::PutBack(items), progress)
        .map(|outcome| (outcome, None))
        .map_err(|error| error.to_string())
}

/// Deletes the items for good.
#[cfg(target_os = "linux")]
pub(crate) fn purge(
    root: &Root,
    ids: &[String],
    progress: &Arc<OpProgress>,
) -> Result<(OpOutcome, Option<Undo>), String> {
    use std::sync::atomic::Ordering;
    let items = pick(root, ids)?;
    progress
        .work_total
        .store(items.len() as u64, Ordering::Relaxed);
    let mut failed = None;
    for item in items {
        let mut going = || !progress.cancel.load(Ordering::Relaxed);
        match arke_platform::linux::trash::purge(std::path::Path::new(&item.now), &mut going) {
            Ok(true) => (),
            Ok(false) => return Ok((OpOutcome::Cancelled, None)),
            Err(error) => {
                // The bin's own paths stay on the server: name the item as it was.
                let name = item
                    .original
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                failed.get_or_insert_with(|| format!("{name}: {}", error.error));
            }
        }
        progress.work_done.fetch_add(1, Ordering::Relaxed);
    }
    failed.map_or(Ok((OpOutcome::Done, None)), Err)
}

/// Deletes the items for good.
#[cfg(windows)]
pub(crate) fn purge(
    root: &Root,
    ids: &[String],
    progress: &Arc<OpProgress>,
) -> Result<(OpOutcome, Option<Undo>), String> {
    let items: Vec<_> = pick(root, ids)?.into_iter().map(|item| item.item).collect();
    arke_platform::windows::fileops::purge_recycled(&items, progress)
        .map(|outcome| (outcome, None))
        .map_err(|error| error.to_string())
}
