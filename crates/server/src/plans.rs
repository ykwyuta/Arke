//! Native conflict scans stay on the service until the user supplies choices.
use crate::{jobs, root::Root};
use arke_core::Fs as _;
use arke_platform::{
    conflicts::{self, Choice, Scan},
    types::{FileOp, SettledOp},
};
use arke_protocol::{Conflict, ConflictChoice, CopyPlan, Failure, Operation};
use parking_lot::Mutex;
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};
struct Pending {
    scan: Scan,
    operation: Operation,
    created: Instant,
}
#[derive(Default)]
pub(crate) struct Plans {
    pending: Mutex<BTreeMap<u64, Pending>>,
    next: AtomicU64,
}
fn error(error: impl std::fmt::Display) -> Failure {
    Failure::new("plan", error.to_string())
}
impl Plans {
    pub(crate) fn scan(
        &self,
        root: &Root,
        paths: Vec<String>,
        destination: String,
        moving: bool,
    ) -> Result<CopyPlan, Failure> {
        let sources = jobs::sources(root, paths.clone()).map_err(error)?;
        let dest = root.resolve(&destination, false).map_err(error)?;
        if !root.stat(&dest).map_err(error)?.is_dir_like() {
            return Err(Failure::new("invalid", "Destination is not a folder"));
        }
        if sources.iter().any(|source| dest.starts_with(source)) {
            return Err(Failure::new("invalid", "Cannot put a folder inside itself"));
        }
        let op = if moving {
            FileOp::Move { sources, dest }
        } else {
            FileOp::Copy { sources, dest }
        };
        let scan = conflicts::scan(root, &op, &AtomicBool::new(false))
            .ok_or_else(|| Failure::new("cancelled", "Copy scan was cancelled"))?;
        let conflicts = scan
            .conflicts
            .iter()
            .map(|c| Conflict {
                name: c.rel.to_string(),
                incoming: c.incoming.size,
                existing: c.existing.size,
                replaceable: c.replaceable,
            })
            .collect();
        let operation = if moving {
            Operation::Move { paths, destination }
        } else {
            Operation::Copy { paths, destination }
        };
        let mut pending = self.pending.lock();
        pending.retain(|_, p| p.created.elapsed() < Duration::from_mins(10));
        if pending.len() >= 32 {
            return Err(Failure::new(
                "limit",
                "Too many unanswered conflict dialogs",
            ));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        pending.insert(
            id,
            Pending {
                scan,
                operation,
                created: Instant::now(),
            },
        );
        drop(pending);
        Ok(CopyPlan { id, conflicts })
    }
    pub(crate) fn apply(
        &self,
        id: u64,
        choices: Vec<ConflictChoice>,
    ) -> Result<Option<(SettledOp, Operation)>, Failure> {
        let pending = self
            .pending
            .lock()
            .remove(&id)
            .ok_or_else(|| Failure::new("expired", "Copy plan expired; try again"))?;
        if pending.created.elapsed() > Duration::from_mins(10)
            || choices.len() != pending.scan.conflicts.len()
        {
            return Err(Failure::new(
                "invalid",
                "Conflict choices do not match the observed scan",
            ));
        }
        let choices: Vec<_> = choices
            .into_iter()
            .map(|choice| match choice {
                ConflictChoice::KeepBoth => Choice::KeepBoth,
                ConflictChoice::Replace => Choice::Replace,
                ConflictChoice::Skip => Choice::Skip,
            })
            .collect();
        if pending
            .scan
            .conflicts
            .iter()
            .zip(&choices)
            .any(|(conflict, choice)| !conflict.allows(*choice))
        {
            return Err(Failure::new(
                "invalid",
                "This conflict cannot replace the existing item",
            ));
        }
        Ok(conflicts::settle(&pending.scan, &choices).map(|op| (op, pending.operation)))
    }
    pub(crate) fn discard(&self, id: u64) {
        self.pending.lock().remove(&id);
    }
}
