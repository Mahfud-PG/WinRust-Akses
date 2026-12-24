//! Coalesced single-flight background reads for topbar flyouts (Quick Settings, Wi-Fi, Brightness, Bluetooth).
//!
//! Pure and host-testable: opening again or polling while a read is in flight coalesces into one pending
//! request, stale replies from an older opening (`generation`) or invalidated revision (`revision`) are
//! dropped on `take`, and worker completion notifies the UI through a caller-supplied `wake` callback.

use std::{io, sync::mpsc, thread};

/// One in-flight query per data source. Opening again or polling while it runs coalesces
/// into one pending read; the UI alone applies replies.
pub(super) struct ReadSlot<T> {
    requested: bool,
    revision: u64,
    job: Option<ReadJob<T>>,
}

struct ReadJob<T> {
    generation: u64,
    revision: u64,
    rx: mpsc::Receiver<T>,
}

trait Spawner {
    fn spawn<F: FnOnce() + Send + 'static>(&mut self, f: F) -> io::Result<()>;
}

struct ThreadSpawner;

impl Spawner for ThreadSpawner {
    fn spawn<F: FnOnce() + Send + 'static>(&mut self, f: F) -> io::Result<()> {
        thread::Builder::new().spawn(f).map(|_| ())
    }
}

/// Ensures `wake` runs after `tx` is dropped on both normal completion and worker panic,
/// unless disarmed because the receiver was already gone.
struct WakeGuard<W: FnOnce()>(Option<W>);

impl<W: FnOnce()> WakeGuard<W> {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl<W: FnOnce()> Drop for WakeGuard<W> {
    fn drop(&mut self) {
        if let Some(wake) = self.0.take() {
            wake();
        }
    }
}

impl<T: Send + 'static> ReadSlot<T> {
    pub(super) const fn new() -> Self {
        Self { requested: false, revision: 0, job: None }
    }

    pub(super) fn request(&mut self) {
        self.requested = true;
    }

    pub(super) fn set_requested(&mut self, want: bool) {
        self.requested = want;
    }

    pub(super) fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn refresh(&mut self) {
        self.invalidate();
        self.requested = true;
    }

    pub(super) fn take(&mut self, generation: u64) -> Option<T> {
        let job = self.job.as_ref()?;
        let reply = job.rx.try_recv();
        if matches!(reply, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        let current = job.generation == generation && job.revision == self.revision;
        self.job = None;
        if current { reply.ok() } else { None }
    }

    pub(super) fn start(
        &mut self,
        generation: u64,
        read: impl FnOnce() -> T + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        self.start_with(generation, read, wake, &mut ThreadSpawner)
    }

    fn start_with(
        &mut self,
        generation: u64,
        read: impl FnOnce() -> T + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
        spawner: &mut impl Spawner,
    ) -> bool {
        if self.job.is_some() || !self.requested {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let res = spawner.spawn(move || {
            // `tx` is declared after `guard` so on panic `tx` drops (disconnecting `rx`) before `wake` fires.
            let mut guard = WakeGuard(Some(wake));
            let tx = tx;
            if tx.send(read()).is_err() {
                guard.disarm();
            }
        });
        if res.is_err() {
            return false;
        }
        self.requested = false;
        self.job = Some(ReadJob { generation, revision: self.revision, rx });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

    struct QueueSpawner(Vec<Box<dyn FnOnce() + Send>>);

    impl Spawner for QueueSpawner {
        fn spawn<F: FnOnce() + Send + 'static>(&mut self, f: F) -> io::Result<()> {
            self.0.push(Box::new(f));
            Ok(())
        }
    }

    struct FailingSpawner;

    impl Spawner for FailingSpawner {
        fn spawn<F: FnOnce() + Send + 'static>(&mut self, _f: F) -> io::Result<()> {
            Err(io::Error::other("thread creation failed"))
        }
    }

    #[test]
    fn only_replies_for_this_opening_and_revision_are_accepted() {
        let ready = |generation, revision| {
            let (tx, rx) = mpsc::channel();
            tx.send(42).unwrap();
            ReadSlot { job: Some(ReadJob { generation, revision, rx }), revision: 3, ..ReadSlot::new() }
        };
        assert_eq!(ready(6, 3).take(7), None);
        assert_eq!(ready(7, 2).take(7), None);
        assert_eq!(ready(7, 3).take(7), Some(42));
    }

    #[test]
    fn a_refresh_can_wait_behind_an_in_flight_read() {
        let (tx, rx) = mpsc::channel();
        let mut slot = ReadSlot { job: Some(ReadJob { generation: 1, revision: 0, rx }), ..ReadSlot::new() };
        slot.request();
        let wakes = Arc::new(AtomicUsize::new(0));
        let mut spawner = QueueSpawner(Vec::new());

        assert_eq!(slot.take(2), None); // the previous opening is still reading
        assert!(!slot.start_with(2, || 9, || {}, &mut spawner));
        assert!(slot.requested);
        assert!(spawner.0.is_empty());

        tx.send(1).unwrap();
        assert_eq!(slot.take(2), None); // old reply is discarded and frees the worker slot

        let w2 = wakes.clone();
        assert!(slot.start_with(2, || 9, move || { w2.fetch_add(1, Ordering::Relaxed); }, &mut spawner));
        assert!(!slot.requested);
        assert_eq!(spawner.0.len(), 1);
        spawner.0.pop().unwrap()();
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert_eq!(slot.take(2), Some(9));
    }

    #[test]
    fn refresh_mid_flight_discards_old_reply_and_runs_fresh_read() {
        let mut slot = ReadSlot::new();
        let mut spawner = QueueSpawner(Vec::new());
        slot.request();
        assert!(slot.start_with(1, || 10, || {}, &mut spawner));

        // An invalidating refresh arrives while the first read is still running.
        slot.refresh();
        assert!(!slot.start_with(1, || 20, || {}, &mut spawner));

        // First read completes: discarded because revision bumped.
        spawner.0.remove(0)();
        assert_eq!(slot.take(1), None);

        // Coalesced refresh now starts and delivers the fresh value.
        assert!(slot.start_with(1, || 20, || {}, &mut spawner));
        spawner.0.remove(0)();
        assert_eq!(slot.take(1), Some(20));
    }

    #[test]
    fn panicking_worker_wakes_and_clears_slot_for_next_request() {
        let mut slot = ReadSlot::new();
        let mut spawner = QueueSpawner(Vec::new());
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();

        slot.request();
        assert!(slot.start_with(
            1,
            || -> i32 { panic!("simulated worker panic") },
            move || { w.fetch_add(1, Ordering::Relaxed); },
            &mut spawner,
        ));
        slot.request(); // coalesced retry waiting behind the panicking worker

        let job = spawner.0.remove(0);
        assert!(catch_unwind(AssertUnwindSafe(job)).is_err());
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert_eq!(slot.take(1), None); // sees Disconnected and clears the slot

        assert!(slot.start_with(1, || 7, || {}, &mut spawner));
        spawner.0.remove(0)();
        assert_eq!(slot.take(1), Some(7));
    }

    #[test]
    fn dropped_receiver_suppresses_wake() {
        let mut slot = ReadSlot::new();
        let mut spawner = QueueSpawner(Vec::new());
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();

        slot.request();
        assert!(slot.start_with(1, || 5, move || { w.fetch_add(1, Ordering::Relaxed); }, &mut spawner));
        drop(slot);

        spawner.0.remove(0)();
        assert_eq!(wakes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn failed_spawn_keeps_request_pending_without_panicking() {
        let mut slot = ReadSlot::new();
        slot.request();
        assert!(!slot.start_with(1, || 3, || {}, &mut FailingSpawner));
        assert!(slot.requested);
        assert!(slot.job.is_none());

        let mut spawner = QueueSpawner(Vec::new());
        assert!(slot.start_with(1, || 3, || {}, &mut spawner));
        spawner.0.remove(0)();
        assert_eq!(slot.take(1), Some(3));
    }

    #[test]
    fn set_requested_false_clears_pending_flag_only() {
        let mut slot = ReadSlot::new();
        let mut spawner = QueueSpawner(Vec::new());
        slot.request();
        assert!(slot.start_with(1, || 11, || {}, &mut spawner));
        slot.request();
        slot.set_requested(false);
        assert!(!slot.requested);

        spawner.0.remove(0)();
        assert_eq!(slot.take(1), Some(11));
        assert!(!slot.start_with(1, || 12, || {}, &mut spawner));
    }
}
