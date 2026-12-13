//! Native fair operation scheduling, shared by desktop and browser services.
use crate::types::OpProgress;
use parking_lot::{Condvar, Mutex};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How often a waiting job checks for Cancel even without a wake-up.
const POLL: Duration = Duration::from_millis(200);

struct Waiter {
    ticket: u64,
    keys: Vec<String>,
    /// Wait for earlier jobs on the same drives (the setting, read when the job started).
    serialize: bool,
}

#[derive(Default)]
struct State {
    paused: bool,
    next_ticket: u64,
    /// Not started yet, in arrival order.
    waiting: Vec<Waiter>,
    /// Running jobs and their drive keys.
    running: Vec<(u64, Vec<String>)>,
}

impl State {
    /// Whether the job with this ticket may start now: not paused, and (when it serializes) no
    /// running job and no job that arrived earlier shares a drive with it. Waiting behind an
    /// earlier job keeps the order fair, so a job on two drives can't be starved.
    fn may_start(&self, ticket: u64) -> bool {
        if self.paused {
            return false;
        }
        let Some(pos) = self.waiting.iter().position(|w| w.ticket == ticket) else {
            return false;
        };
        let me = &self.waiting[pos];
        if !me.serialize {
            return true;
        }
        let clash = |keys: &[String]| keys.iter().any(|k| me.keys.contains(k));
        !self.running.iter().any(|(_, keys)| clash(keys))
            && !self.waiting[..pos].iter().any(|w| clash(&w.keys))
    }

    fn take_waiter(&mut self, ticket: u64) -> Option<Waiter> {
        let pos = self.waiting.iter().position(|w| w.ticket == ticket)?;
        Some(self.waiting.remove(pos))
    }
}

/// Physical drive or network server touched by a local path. Background threads only.
#[must_use]
pub fn drive_key(path: &std::path::Path) -> String {
    #[cfg(target_os = "linux")]
    {
        crate::linux::udisks::drive_key(path).unwrap_or_default()
    }
    #[cfg(windows)]
    {
        let volume = arke_core::watches::volume_key(path).unwrap_or_default();
        match volume.strip_suffix(':').and_then(|l| l.chars().next()) {
            Some(letter) if volume.len() == 2 => {
                crate::windows::eject::physical_device(letter).unwrap_or(volume)
            }
            _ => volume
                .strip_prefix(r"\\")
                .and_then(|rest| rest.split('\\').next())
                .map_or_else(|| volume.clone(), |server| format!(r"\\{server}")),
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = path;
        String::new()
    }
}

/// The queue. One per process ([`enter`] and friends); tests make their own.
#[derive(Default)]
pub struct Queue {
    state: Mutex<State>,
    changed: Condvar,
}

/// A job's turn; dropping it lets the next job on its drives start.
pub struct Turn<'a> {
    queue: &'a Queue,
    ticket: u64,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.queue
            .state
            .lock()
            .running
            .retain(|(t, _)| *t != self.ticket);
        self.queue.changed.notify_all();
    }
}

impl Queue {
    /// Waits until this job may start (see [`State::may_start`]). `None` if it was cancelled while
    /// waiting. Background thread.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the lock is held across the wait loop; every exit drops it before notifying"
    )]
    pub fn enter(
        &self,
        keys: Vec<String>,
        serialize: bool,
        progress: &OpProgress,
    ) -> Option<Turn<'_>> {
        let mut state = self.state.lock();
        state.next_ticket += 1;
        let ticket = state.next_ticket;
        state.waiting.push(Waiter {
            ticket,
            keys,
            serialize,
        });
        // The jobs already waiting have a new line length to show.
        self.changed.notify_all();
        loop {
            if progress.cancel.load(Ordering::Relaxed) {
                state.take_waiter(ticket);
                drop(state);
                progress.queued.store(false, Ordering::Relaxed);
                // Jobs behind this one may be free now.
                self.changed.notify_all();
                return None;
            }
            if state.may_start(ticket) {
                let me = state.take_waiter(ticket)?;
                state.running.push((ticket, me.keys));
                drop(state);
                progress.queued.store(false, Ordering::Relaxed);
                self.changed.notify_all();
                return Some(Turn {
                    queue: self,
                    ticket,
                });
            }
            let place = state
                .waiting
                .iter()
                .position(|w| w.ticket == ticket)
                .map_or(0, |ix| ix + 1);
            progress
                .queue_place
                .store(u32::try_from(place).unwrap_or(u32::MAX), Ordering::Relaxed);
            progress.queue_total.store(
                u32::try_from(state.waiting.len()).unwrap_or(u32::MAX),
                Ordering::Relaxed,
            );
            progress.queued.store(true, Ordering::Relaxed);
            self.changed.wait_for(&mut state, POLL);
        }
    }

    /// Pause or resume work which has not started.
    pub fn set_paused(&self, paused: bool) {
        self.state.lock().paused = paused;
        self.changed.notify_all();
    }

    /// Current pause state.
    pub fn paused(&self) -> bool {
        self.state.lock().paused
    }

    /// Something changed for a waiting job (Cancel pressed): check now instead of at the next poll.
    pub fn wake(&self) {
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn waiter(ticket: u64, keys: &[&str]) -> Waiter {
        Waiter {
            ticket,
            keys: keys.iter().map(|k| (*k).to_owned()).collect(),
            serialize: true,
        }
    }

    #[test]
    fn same_drive_waits_other_drives_run() {
        let state = State {
            running: vec![(1, vec!["disk1".into()])],
            waiting: vec![waiter(2, &["disk1"]), waiter(3, &["disk2"])],
            ..State::default()
        };
        assert!(!state.may_start(2), "disk1 is busy");
        assert!(state.may_start(3), "disk2 is free");
    }

    #[test]
    fn later_jobs_keep_their_place_in_line() {
        // Job 2 needs disk1 and disk2; job 3 only disk2. Job 3 must not jump ahead of 2.
        let state = State {
            running: vec![(1, vec!["disk1".into()])],
            waiting: vec![waiter(2, &["disk1", "disk2"]), waiter(3, &["disk2"])],
            ..State::default()
        };
        assert!(!state.may_start(3));
    }

    #[test]
    fn pause_holds_everything_and_the_setting_off_runs_side_by_side() {
        let mut state = State {
            running: vec![(1, vec!["disk1".into()])],
            waiting: vec![Waiter {
                serialize: false,
                ..waiter(2, &["disk1"])
            }],
            ..State::default()
        };
        assert!(
            state.may_start(2),
            "queue off: no waiting for the same drive"
        );
        state.paused = true;
        assert!(!state.may_start(2), "paused: nothing new starts");
    }

    #[test]
    fn a_queued_job_starts_when_the_first_finishes_and_can_be_cancelled() {
        let queue = Arc::new(Queue::default());
        let first = OpProgress::default();
        let turn = queue.enter(vec!["disk1".into()], true, &first);
        assert!(turn.is_some());

        let second = Arc::new(OpProgress::default());
        let started = {
            let (queue, second) = (Arc::clone(&queue), Arc::clone(&second));
            std::thread::spawn(move || queue.enter(vec!["disk1".into()], true, &second).is_some())
        };
        while !second.queued.load(Ordering::Relaxed) {
            std::thread::yield_now();
        }
        drop(turn);
        assert!(started.join().unwrap(), "runs once the first is done");
        assert!(!second.queued.load(Ordering::Relaxed));

        // Cancelled while waiting: leaves the line without running.
        let holder = OpProgress::default();
        let _held = queue.enter(vec!["disk1".into()], true, &holder);
        let third = Arc::new(OpProgress::default());
        let cancelled = {
            let (queue, third) = (Arc::clone(&queue), Arc::clone(&third));
            std::thread::spawn(move || queue.enter(vec!["disk1".into()], true, &third).is_none())
        };
        while !third.queued.load(Ordering::Relaxed) {
            std::thread::yield_now();
        }
        third.cancel.store(true, Ordering::Relaxed);
        queue.wake();
        assert!(cancelled.join().unwrap());
    }

    #[test]
    fn waiting_jobs_know_their_place_in_line() {
        let queue = Arc::new(Queue::default());
        let first = OpProgress::default();
        let turn = queue.enter(vec!["disk2".into()], true, &first);
        let mut handles = Vec::new();
        let mut jobs = Vec::new();
        for _ in 0..3 {
            let job = Arc::new(OpProgress::default());
            let (shared, waiter) = (Arc::clone(&queue), Arc::clone(&job));
            handles.push(std::thread::spawn(move || {
                shared.enter(vec!["disk2".into()], true, &waiter).is_some()
            }));
            // One at a time, so the arrival order is the order they were made in.
            while !job.queued.load(Ordering::Relaxed) {
                std::thread::yield_now();
            }
            jobs.push(job);
        }
        let places = |jobs: &[Arc<OpProgress>]| -> Vec<u32> {
            jobs.iter()
                .map(|j| j.queue_place.load(Ordering::Relaxed))
                .collect()
        };
        // The ones that were waiting first learn of the later ones on the wake-up.
        while !jobs
            .iter()
            .all(|j| j.queue_total.load(Ordering::Relaxed) == 3)
        {
            std::thread::yield_now();
        }
        assert_eq!(places(&jobs), [1, 2, 3]);
        drop(turn);
        for handle in handles {
            assert!(handle.join().expect("job thread"));
        }
    }

    #[test]
    fn paused_jobs_wait_until_resumed() {
        let queue = Arc::new(Queue::default());
        queue.set_paused(true);
        let job = Arc::new(OpProgress::default());
        let started = {
            let (queue, job) = (Arc::clone(&queue), Arc::clone(&job));
            std::thread::spawn(move || queue.enter(vec!["disk9".into()], true, &job).is_some())
        };
        while !job.queued.load(Ordering::Relaxed) {
            std::thread::yield_now();
        }
        queue.set_paused(false);
        assert!(started.join().unwrap());
    }
}
