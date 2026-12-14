//! Host-private persistence of the desktop frecency model, scoped by the service export.
use arke_core::frecency::{Frecency, FrecencySnapshot, Visit};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Serialize, Deserialize)]
struct StoredVisit {
    path: PathBuf,
    is_dir: bool,
    weight: f64,
    last: u64,
}
pub(crate) struct History {
    state: Option<PathBuf>,
    visits: Mutex<Frecency>,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
impl History {
    pub(crate) fn new(state: Option<&Path>) -> std::io::Result<Self> {
        let stored: Vec<StoredVisit> = if let Some(state) = state {
            let path = state.join("visits.json");
            match std::fs::metadata(&path) {
                Ok(meta) if meta.len() > 2 * 1024 * 1024 => {
                    return Err(std::io::Error::other(
                        "Visit history exceeds its size limit",
                    ));
                }
                Ok(_) => {
                    serde_json::from_slice(&std::fs::read(path)?).map_err(std::io::Error::other)?
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(error) => return Err(error),
            }
        } else {
            Vec::new()
        };
        Ok(Self {
            state: state.map(Path::to_path_buf),
            visits: Mutex::new(Frecency::from_visits(
                stored.into_iter().map(|v| Visit {
                    path: v.path,
                    is_dir: v.is_dir,
                    weight: v.weight,
                    last: v.last,
                }),
                now(),
            )),
        })
    }
    fn save(&self, data: &Frecency) -> std::io::Result<()> {
        if let Some(state) = &self.state {
            let visits: Vec<_> = data
                .visits()
                .map(|v| StoredVisit {
                    path: v.path.clone(),
                    is_dir: v.is_dir,
                    weight: v.weight,
                    last: v.last,
                })
                .collect();
            let bytes = serde_json::to_vec(&visits).map_err(std::io::Error::other)?;
            if bytes.len() > 2 * 1024 * 1024 {
                return Err(std::io::Error::other(
                    "Visit history exceeds its size limit",
                ));
            }
            let mut file = tempfile::NamedTempFile::new_in(state)?;
            file.write_all(&bytes)?;
            file.persist(state.join("visits.json"))?;
        }
        Ok(())
    }
    pub(crate) fn record(&self, path: &Path, is_dir: bool) -> std::io::Result<()> {
        let mut visits = self.visits.lock();
        let mut next = visits.clone();
        next.record(path, is_dir, now());
        self.save(&next)?;
        *visits = next;
        drop(visits);
        Ok(())
    }
    pub(crate) fn visits(&self) -> Vec<Visit> {
        self.visits.lock().visits().cloned().collect()
    }
    pub(crate) fn snapshot(&self) -> Arc<FrecencySnapshot> {
        Arc::new(self.visits.lock().snapshot(now()))
    }
    pub(crate) fn clear(&self) -> std::io::Result<()> {
        let mut visits = self.visits.lock();
        let empty = Frecency::default();
        self.save(&empty)?;
        *visits = empty;
        drop(visits);
        Ok(())
    }
}
