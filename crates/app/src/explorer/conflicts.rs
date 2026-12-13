//! Name conflicts of a copy or move, settled in Arke before anything runs, the way File Explorer
//! settles them, so Windows' "Replace or Skip Files" dialog never appears.
//!
//! - [`scan`] reads, on the job's background thread, what is in the destination: an item that
//!   meets a folder of its name and is a folder too merges into it without a question, and the
//!   names inside are checked the same way, at any depth. A link to a folder there (a junction or
//!   symlink, as tools that share folders make) counts as that folder, as in File Explorer, unless
//!   it points at the folder being copied or moved or around it (#713); a link being copied or
//!   moved is the link itself and is never merged. Every other item whose name is taken is
//!   a [`Conflict`]: a file against a file can be kept as both, replaced or skipped; a file
//!   against a folder (or anything with a link) only kept as both or skipped. A copy into the
//!   item's own folder keeps both without asking; a move into it has nothing to do.
//! - The user answers in one dialog for the whole operation (`conflict_dialog.rs`), one
//!   [`Choice`] per conflict, and [`settle`] turns the answers into a [`SettledOp`]: where every
//!   item lands. A folder that merges is never handed to the copy engine itself, only its items,
//!   each into the folder of the same name, so each one lands as it was decided.
//! - The platform layer refuses any target taken by something other than the files the user
//!   chose to replace, as they were listed ([`crate::shell::Seen`]): what appears or changes after
//!   the scan is reported, never written over.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arke_core::fs::Fs;

use super::AppEvent;
use crate::shell::{FileOp, OpOutcome, OpProgress, SettledOp};

pub(crate) use arke_platform::conflicts::{
    Choice, Conflict, Scan, Side, answered_before, scan, settle,
};

/// What a job asks the user about the names taken in its destination (`AppEvent::ConflictAsk`),
/// and where the answer goes: the choices, or `None` for Cancel.
pub(crate) struct Ask {
    pub(crate) scan: Arc<Scan>,
    /// The job's progress: its Cancel in the operation center closes the dialog too.
    pub(crate) progress: Arc<OpProgress>,
    pub(crate) reply: flume::Sender<Option<Vec<Choice>>>,
}

/// What the user chose for each conflict a job asked about, with the conflict as it was then.
pub(crate) type Answers = Vec<(Conflict, Choice)>;

/// How often a job waiting for the user's answer looks at its Cancel.
const ANSWER_POLL: Duration = Duration::from_millis(50);

/// Settles the name conflicts of `op` (a copy or move) before it runs, on the job's own thread:
/// reads the destination (the job's progress says it is checking), and when names are taken,
/// asks the user through `ask` and waits for the answer, unless `earlier` already holds the
/// answer to each of them ([`answered_before`]). `Err` when the user or the job's Cancel stopped
/// it; `Ok(None)` when nothing is left to do. Background thread.
pub(crate) fn settle_with_user(
    op: &FileOp,
    fs: &dyn Fs,
    progress: &Arc<OpProgress>,
    ask: &flume::Sender<AppEvent>,
    earlier: &[(Conflict, Choice)],
) -> Result<Option<SettledOp>, OpOutcome> {
    progress.checking.store(true, Ordering::Relaxed);
    let started = std::time::Instant::now();
    let scanned = scan(fs, op, &progress.cancel);
    progress.checking.store(false, Ordering::Relaxed);
    let scan = Arc::new(scanned.ok_or(OpOutcome::Cancelled)?);
    log::info!(
        "{} name conflicts found in {:?}",
        scan.conflicts.len(),
        started.elapsed()
    );
    if scan.conflicts.is_empty() {
        return Ok(settle(&scan, &[]));
    }
    if let Some(choices) = answered_before(&scan.conflicts, earlier) {
        return Ok(settle(&scan, &choices));
    }
    let (reply, answer) = flume::bounded(1);
    progress.asking.store(true, Ordering::Relaxed);
    let question = AppEvent::ConflictAsk(Box::new(Ask {
        scan: Arc::clone(&scan),
        progress: Arc::clone(progress),
        reply,
    }));
    // Asked in another window when the tab is gone.
    let choices = if crate::finish_first::deliver(ask, question) {
        loop {
            match answer.recv_timeout(ANSWER_POLL) {
                Ok(choices) => break choices,
                Err(flume::RecvTimeoutError::Timeout)
                    if !progress.cancel.load(Ordering::Relaxed) => {}
                // Cancelled in the operation center, or the dialog went away unanswered.
                Err(_) => break None,
            }
        }
    } else {
        None
    };
    progress.asking.store(false, Ordering::Relaxed);
    let choices = choices.ok_or(OpOutcome::Cancelled)?;
    Ok(settle(&scan, &choices))
}
