//! Native compression, extraction and verify-after-copy jobs.
use crate::{jobs, root::Root};
use arke_platform::types::{OpOutcome, OpProgress, Undo};
use arke_protocol::Operation;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
type Result = std::result::Result<(OpOutcome, Option<Undo>), String>;
fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn execute(
    root: &Root,
    operation: &Operation,
    progress: &Arc<OpProgress>,
    partial: &mut Option<Undo>,
    needs_password: &AtomicBool,
) -> Option<Result> {
    Some(match operation {
        Operation::Compress { paths, destination } => compress(root, paths, destination, progress),
        Operation::Extract {
            path,
            destination,
            password,
        } => extract(
            root,
            path,
            destination,
            password.as_ref().map(|s| s.0.as_str()),
            progress,
            partial,
            needs_password,
        ),
        Operation::Verify { source, copy } => verify(root, source, copy, progress),
        _ => return None,
    })
}
fn report(progress: &OpProgress, now: arke_core::archive::ExtractProgress) {
    progress.bytes.store(now.done, Ordering::Relaxed);
    progress.work_done.store(now.done, Ordering::Relaxed);
    progress.work_total.store(now.total, Ordering::Relaxed);
}
fn compress(root: &Root, paths: &[String], destination: &str, progress: &OpProgress) -> Result {
    let sources = jobs::sources(root, paths.to_vec()).map_err(message)?;
    let target = root.resolve(destination, true).map_err(message)?;
    jobs::absent(&target).map_err(message)?;
    if sources.iter().any(|p| target.starts_with(p)) {
        return Err("Cannot put an archive inside its source".into());
    }
    let temporary = tempfile::TempDir::new_in(target.parent().ok_or("Missing destination parent")?)
        .map_err(message)?;
    let staged = temporary.path().join("archive.zip");
    let summary = arke_core::archive::compress(
        &sources,
        &staged,
        &arke_core::archive::CompressOptions {
            cancel: &progress.cancel,
            progress: &|now| report(progress, now),
            local_time: &local_time,
        },
    )
    .map_err(message)?;
    if summary.cancelled {
        return Ok((OpOutcome::Cancelled, None));
    }
    root.check(&target).map_err(message)?;
    let file = tempfile::NamedTempFile::from_parts(
        std::fs::File::open(&staged).map_err(message)?,
        tempfile::TempPath::try_from_path(staged).map_err(message)?,
    );
    file.persist_noclobber(&target).map_err(message)?;
    Ok((OpOutcome::Done, Some(Undo::Remove(vec![target]))))
}
fn extract(
    root: &Root,
    path: &str,
    destination: &str,
    password: Option<&str>,
    progress: &OpProgress,
    partial: &mut Option<Undo>,
    needs_password: &AtomicBool,
) -> Result {
    let source = root.resolve(path, true).map_err(message)?;
    let destination = root.resolve(destination, true).map_err(message)?;
    jobs::absent(&destination).map_err(message)?;
    if destination.starts_with(&source) {
        return Err("Invalid extraction folder".into());
    }
    let kind = arke_core::archive::archive_kind(
        source
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default(),
    )
    .ok_or("Unsupported archive")?;
    let summary = arke_core::archive::extract(
        &source,
        &destination,
        kind,
        &arke_core::archive::ExtractOptions {
            cancel: &progress.cancel,
            progress: &|now| report(progress, now),
            decode_legacy: &|bytes| String::from_utf8_lossy(bytes).into_owned(),
            password,
            workers: 1,
        },
    );
    let summary = summary.map_err(|error| {
        if matches!(
            error,
            arke_core::archive::ArchiveError::Encrypted
                | arke_core::archive::ArchiveError::WrongPassword
        ) {
            // The folder was absent before: what is in it now came from this attempt, and the
            // next one, with the password, extracts it all again into the same folder.
            needs_password.store(true, Ordering::Relaxed);
            let _ = std::fs::remove_dir_all(&destination);
        }
        if destination.exists() {
            *partial = Some(Undo::Remove(vec![destination.clone()]));
        }
        message(error)
    })?;
    Ok((
        if summary.cancelled {
            OpOutcome::Cancelled
        } else {
            OpOutcome::Done
        },
        destination
            .exists()
            .then(|| Undo::Remove(vec![destination])),
    ))
}
fn verify(root: &Root, source: &str, copy: &str, progress: &OpProgress) -> Result {
    let source = root.resolve(source, false).map_err(message)?;
    let copy = root.resolve(copy, false).map_err(message)?;
    root.check_tree(&source).map_err(message)?;
    root.check_tree(&copy).map_err(message)?;
    let mismatches = arke_core::verify::compare(&source, &copy, &progress.cancel, &mut |bytes| {
        progress.bytes.fetch_add(bytes, Ordering::Relaxed);
    });
    if progress.cancel.load(Ordering::Relaxed) {
        return Ok((OpOutcome::Cancelled, None));
    }
    if !mismatches.is_empty() {
        return Err(format!(
            "Verification found {} mismatch(es): {}",
            mismatches.len(),
            mismatches
                .iter()
                .take(10)
                .map(|m| format!("{}: {:?}", m.path.display(), m.problem))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    Ok((OpOutcome::Done, None))
}
pub(crate) fn local_time(time: SystemTime) -> Option<[u16; 6]> {
    let seconds = i64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
    #[cfg(windows)]
    let offset = arke_platform::windows::time::utc_offset(time)?;
    #[cfg(target_os = "linux")]
    let offset = i64::from(arke_platform::linux::time::local_time(seconds)?.utc_offset);
    let seconds = seconds + offset;
    let (year, month, day) = arke_core::time::civil_from_days(seconds.div_euclid(86400));
    let day_seconds = seconds.rem_euclid(86400);
    Some([
        u16::try_from(year).ok()?,
        u16::try_from(month).ok()?,
        u16::try_from(day).ok()?,
        u16::try_from(day_seconds / 3600).ok()?,
        u16::try_from(day_seconds / 60 % 60).ok()?,
        u16::try_from(day_seconds % 60).ok()?,
    ])
}
