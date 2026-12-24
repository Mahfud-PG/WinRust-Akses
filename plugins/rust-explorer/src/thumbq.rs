//! rust-explorer: which picture of a folder is made next. The rows on screen come first (top to bottom, those Windows has in its
//! thumbnail cache before those that have to be made), then their neighbours: a list scrolled past hundreds of pictures used to
//! make all of them before the ones the user was looking at.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};

/// One picture: the listing it belongs to (`GEN`), its row, and whether Windows' cache was already asked for it in vain.
pub(crate) struct Ask { pub era: u32, pub row: usize, pub path: PathBuf, pub make: bool }

pub(crate) struct Queue { asks: Mutex<Vec<Ask>>, more: Condvar, view: AtomicU64 } // view: first row on screen << 32 | last one

pub(crate) static THUMBS: Queue = Queue::new();

/// Lower goes first.
fn rank(row: usize, make: bool, (first, last): (usize, usize)) -> (usize, bool, usize) {
    let away = first.saturating_sub(row).max(row.saturating_sub(last));
    (away, make, row)
}

impl Queue {
    const fn new() -> Self { Self { asks: Mutex::new(Vec::new()), more: Condvar::new(), view: AtomicU64::new(0) } }

    pub fn push(&self, ask: Ask) {
        self.asks.lock().unwrap_or_else(|e| e.into_inner()).push(ask);
        self.more.notify_one();
    }

    /// The rows on screen now.
    pub fn look_at(&self, first: usize, last: usize) { self.view.store((first as u64) << 32 | last as u64 & 0xFFFF_FFFF, Relaxed); }

    fn view(&self) -> (usize, usize) {
        let v = self.view.load(Relaxed);
        ((v >> 32) as usize, (v & 0xFFFF_FFFF) as usize)
    }

    /// The next picture of the listing `now()`; waits for one. Those of older listings are dropped.
    pub fn next(&self, now: impl Fn() -> u32) -> Ask {
        let mut asks = self.asks.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let (era, view) = (now(), self.view());
            asks.retain(|a| a.era == era);
            if let Some(i) = (0..asks.len()).min_by_key(|&i| rank(asks[i].row, asks[i].make, view)) { return asks.swap_remove(i); }
            asks = self.more.wait(asks).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// The rows to have ready beside those on screen: a screenful after them, then one before them.
pub(crate) fn neighbours(first: usize, last: usize, rows: usize) -> impl Iterator<Item = usize> {
    let page = last.saturating_sub(first) + 1;
    (last + 1..(last + 1 + page).min(rows)).chain(first.saturating_sub(page)..first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(q: &Queue, n: usize) -> Vec<(usize, bool)> { (0..n).map(|_| { let a = q.next(|| 1); (a.row, a.make) }).collect() }
    fn ask(row: usize, make: bool) -> Ask { Ask { era: 1, row, path: PathBuf::new(), make } }

    #[test]
    fn rows_on_screen_come_before_the_ones_scrolled_past() {
        let q = Queue::new();
        (0..8).for_each(|row| q.push(ask(row, false)));
        q.look_at(5, 6);
        assert_eq!(order(&q, 8).into_iter().map(|a| a.0).collect::<Vec<_>>(), [5, 6, 4, 7, 3, 2, 1, 0]);
    }

    #[test]
    fn cached_pictures_do_not_wait_for_the_ones_to_make() {
        let q = Queue::new();
        q.look_at(0, 3);
        [ask(0, true), ask(1, false), ask(9, false), ask(2, true), ask(3, false)].into_iter().for_each(|a| q.push(a));
        assert_eq!(order(&q, 5), [(1, false), (3, false), (0, true), (2, true), (9, false)]);
    }

    #[test]
    fn pictures_of_an_older_listing_are_dropped() {
        let q = Queue::new();
        q.push(Ask { era: 0, ..ask(0, false) });
        q.push(ask(7, false));
        assert_eq!(order(&q, 1), [(7, false)]);
        assert!(q.asks.lock().unwrap().is_empty());
    }

    #[test]
    fn neighbours_stay_inside_the_folder() {
        assert_eq!(neighbours(4, 5, 100).collect::<Vec<_>>(), [6, 7, 2, 3]);
        assert_eq!(neighbours(0, 2, 4).collect::<Vec<_>>(), [3]);
        assert_eq!(neighbours(0, 0, 0).count(), 0);
    }
}
