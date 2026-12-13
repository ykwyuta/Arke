//! Native watch versions are polled in a single bounded RPC; directory I/O stays off UI threads.
use crate::root::Root;
use arke_core::Fs as _;
use arke_protocol::{Failure, Reply, WatchStatus};
use parking_lot::Mutex;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
const LEASE: Duration = Duration::from_secs(60);
struct Watch {
    version: Arc<AtomicU64>,
    seen: Instant,
    _guard: Box<dyn Send>,
}
#[derive(Default)]
pub(crate) struct Watches {
    entries: Mutex<BTreeMap<u64, Watch>>,
    next: AtomicU64,
}
impl Watches {
    pub(crate) fn start(&self, root: &Root, path: &str) -> Result<Reply, Failure> {
        let path = root
            .resolve(path, false)
            .map_err(|e| Failure::new("watch", e.to_string()))?;
        let mut entries = self.entries.lock();
        entries.retain(|_, watch| watch.seen.elapsed() < LEASE);
        if entries.len() >= 128 {
            return Err(Failure::new("limit", "Too many open directory watches"));
        }
        let version = Arc::new(AtomicU64::new(0));
        let changed = Arc::clone(&version);
        let guard = root
            .watch(
                &path,
                Box::new(move |_| {
                    changed.fetch_add(1, Ordering::Relaxed);
                }),
            )
            .map_err(|e| Failure::new("watch", e.to_string()))?;
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        entries.insert(
            id,
            Watch {
                version,
                seen: Instant::now(),
                _guard: guard,
            },
        );
        drop(entries);
        Ok(Reply::Watches(vec![WatchStatus { id, version: 0 }]))
    }
    pub(crate) fn status(&self, ids: &[u64]) -> Reply {
        let mut entries = self.entries.lock();
        entries.retain(|_, watch| watch.seen.elapsed() < LEASE);
        let result = Reply::Watches(
            ids.iter()
                .filter_map(|id| {
                    entries.get_mut(id).map(|watch| {
                        watch.seen = Instant::now();
                        WatchStatus {
                            id: *id,
                            version: watch.version.load(Ordering::Relaxed),
                        }
                    })
                })
                .collect(),
        );
        drop(entries);
        result
    }
    pub(crate) fn remove(&self, id: u64) {
        self.entries.lock().remove(&id);
    }
}
