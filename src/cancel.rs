//! One-way cancellation that also wakes whatever is blocked.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

/// Goes on after a panic on another thread. No section under a lock leaves its data half changed.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Set once, never cleared. Clones share the same state.
#[derive(Clone, Default)]
pub struct Cancel(Arc<State>);

#[derive(Default)]
struct State {
    tripped: AtomicBool,
    wakers: Mutex<Wakers>,
    changed: Condvar,
}

#[derive(Default)]
struct Wakers {
    next: u64,
    list: Vec<(u64, Box<dyn Fn() + Send>)>,
}

/// Removes its waker when dropped.
pub struct OnTrip {
    state: Arc<State>,
    id: u64,
}

impl Cancel {
    pub fn trip(&self) {
        let mut wakers = self.0.wakers();
        if !self.0.tripped.swap(true, Ordering::SeqCst) {
            for (_, wake) in std::mem::take(&mut wakers.list) {
                wake();
            }
        }
        self.0.changed.notify_all();
    }

    pub fn tripped(&self) -> bool {
        self.0.tripped.load(Ordering::SeqCst)
    }

    /// Calls `wake` when tripped, at once if that has already happened. `wake` must not block or use this
    /// value again.
    pub fn on_trip(&self, wake: impl Fn() + Send + 'static) -> OnTrip {
        let mut wakers = self.0.wakers();
        let id = wakers.next;
        wakers.next += 1;
        if self.tripped() {
            wake();
        } else {
            wakers.list.push((id, Box::new(wake)));
        }
        OnTrip { state: self.0.clone(), id }
    }

    /// Runs `work` on a thread of its own and waits for its result. Once this is tripped or the deadline has passed, it
    /// waits no longer and the work goes on alone. There is no result then, nor if the work panics.
    pub fn attend<T: Send + 'static>(
        &self,
        deadline: Option<Instant>,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> io::Result<Option<T>> {
        /// Rings whatever happens to its thread.
        struct Bell<T>(Sender<Option<T>>);
        impl<T> Drop for Bell<T> {
            fn drop(&mut self) {
                let _ = self.0.send(None);
            }
        }
        if self.tripped() {
            return Ok(None);
        }
        let (send, receive) = channel();
        let (bell, stop) = (Bell(send.clone()), send);
        let _waker = self.on_trip(move || drop(stop.send(None)));
        thread::Builder::new().spawn(move || {
            let result = work();
            let _ = bell.0.send(Some(result));
        })?;
        Ok(match deadline {
            None => receive.recv().ok(),
            Some(deadline) => receive.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok(),
        }
        .flatten())
    }

    /// Blocks until tripped or until the deadline. Returns whether it was tripped.
    pub fn wait_until(&self, deadline: Option<Instant>) -> bool {
        let mut wakers = self.0.wakers();
        while !self.tripped() {
            wakers = match deadline.map(|deadline| deadline.saturating_duration_since(Instant::now())) {
                None => self.0.changed.wait(wakers).unwrap_or_else(PoisonError::into_inner),
                Some(left) if left.is_zero() => return false,
                Some(left) => self.0.changed.wait_timeout(wakers, left).unwrap_or_else(PoisonError::into_inner).0,
            };
        }
        true
    }
}

impl State {
    fn wakers(&self) -> MutexGuard<'_, Wakers> {
        lock(&self.wakers)
    }
}

impl Drop for OnTrip {
    fn drop(&mut self) {
        self.state.wakers().list.retain(|(id, _)| *id != self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    fn counter() -> (Arc<AtomicU32>, impl Fn() + Send + 'static) {
        let count = Arc::new(AtomicU32::new(0));
        let inner = count.clone();
        (count, move || {
            inner.fetch_add(1, Ordering::SeqCst);
        })
    }

    #[test]
    fn tripping_wakes_every_waiter_once() {
        let cancel = Cancel::default();
        let ((first, wake_first), (second, wake_second)) = (counter(), counter());
        let _first = cancel.on_trip(wake_first);
        let _second = cancel.on_trip(wake_second);
        assert!(!cancel.tripped());
        cancel.trip();
        cancel.trip();
        assert!(cancel.tripped());
        assert_eq!((first.load(Ordering::SeqCst), second.load(Ordering::SeqCst)), (1, 1));
    }

    #[test]
    fn a_late_waiter_is_woken_at_once_and_a_dropped_one_never() {
        let cancel = Cancel::default();
        let ((dropped, wake_dropped), (late, wake_late)) = (counter(), counter());
        drop(cancel.on_trip(wake_dropped));
        cancel.trip();
        let _late = cancel.on_trip(wake_late);
        assert_eq!((dropped.load(Ordering::SeqCst), late.load(Ordering::SeqCst)), (0, 1));
    }

    #[test]
    fn attended_work_is_left_alone_once_tripped() {
        let cancel = Cancel::default();
        assert_eq!(cancel.attend(None, || 7).unwrap(), Some(7));
        assert_eq!(cancel.attend(None, || -> u32 { std::panic::resume_unwind(Box::new(())) }).unwrap(), None);
        for is_late in [true, false] {
            let (stop, (go, gone), (send, done)) = (cancel.clone(), channel(), channel());
            let work = move || {
                if !is_late {
                    stop.trip();
                }
                gone.recv().unwrap();
                send.send("finished").unwrap();
            };
            let deadline = is_late.then(|| Instant::now() + Duration::from_millis(1));
            assert_eq!(cancel.attend(deadline, work).unwrap(), None);
            go.send(()).unwrap();
            assert_eq!(done.recv().unwrap(), "finished");
        }
        assert_eq!(cancel.attend(None, || 7).unwrap(), None);
    }

    #[test]
    fn waiting_ends_on_a_trip_or_at_the_deadline() {
        let cancel = Cancel::default();
        assert!(!cancel.wait_until(Some(Instant::now() + Duration::from_millis(1))));
        let other = cancel.clone();
        let waiter = std::thread::spawn(move || other.wait_until(None));
        cancel.trip();
        assert!(waiter.join().unwrap());
    }
}
