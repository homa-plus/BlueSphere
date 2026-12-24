//! [`lock_briefly`] and [`lock_within`]: a lock no thread waits long for because of a thread at
//! a lowered priority.

use std::cell::Cell;
use std::hint;
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

/// How often [`lock_briefly`] looks again before it gives up: some microseconds, longer than a
/// running thread holds the lock of a small pool or cache.
const TRIES: u32 = 200;

thread_local! {
    /// Whether [`super::set_class`] lowered this thread's priority.
    static LOWERED: Cell<bool> = const { Cell::new(false) };
}

/// Notes whether the calling thread runs at a lowered priority from now on.
pub(super) fn note_lowered(lowered: bool) {
    LOWERED.set(lowered);
}

/// Locks `mutex`, or gives `None` when it stays locked for more than some microseconds. For
/// pools and caches that threads at different priorities share and that the caller can do
/// without: a holder at a lowered priority that lost its core on a busy host gets it back
/// after seconds, and a tick that waited for it would stand still as long.
///
/// A thread that [`super::set_class`] put at a lowered priority itself waits as with
/// [`Mutex::lock`]: no tick waits for the time that takes, and it need not repeat work another
/// worker is just storing.
pub fn lock_briefly<T: ?Sized>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    for _ in 0..TRIES {
        match mutex.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) if LOWERED.get() => {
                return Some(mutex.lock().unwrap_or_else(PoisonError::into_inner));
            }
            Err(TryLockError::WouldBlock) => hint::spin_loop(),
        }
    }
    None
}

/// [`lock_briefly`] for a value that is dear to make: tries for up to `patience`, about as long
/// as making it takes, before it gives `None` and the caller makes the value itself.
pub fn lock_within<T: ?Sized>(mutex: &Mutex<T>, patience: Duration) -> Option<MutexGuard<'_, T>> {
    let started = crate::time::now();
    loop {
        if let Some(guard) = lock_briefly(mutex) {
            return Some(guard);
        }
        if started.elapsed() >= patience {
            return None;
        }
        super::sleep(Duration::from_millis(1));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    use super::{lock_briefly, lock_within};
    use crate::thread::{ThreadClass, nice, set_class};

    #[test]
    fn only_a_lowered_thread_waits_for_the_holder() {
        let mutex = Mutex::new(1);
        let held = mutex.lock().unwrap();
        assert!(lock_briefly(&mutex).is_none());
        assert!(lock_within(&mutex, Duration::from_millis(5)).is_none());
        std::thread::scope(|scope| {
            let (tx, rx) = mpsc::channel();
            let mutex = &mutex;
            scope.spawn(move || {
                set_class(ThreadClass::Nice(nice() + 1)).unwrap();
                tx.send(None).unwrap();
                tx.send(lock_briefly(mutex).map(|value| *value)).unwrap();
            });
            assert_eq!(rx.recv(), Ok(None));
            assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
            drop(held);
            assert_eq!(rx.recv(), Ok(Some(1)));
        });
        assert_eq!(lock_briefly(&mutex).as_deref(), Some(&1));
        assert_eq!(lock_within(&mutex, Duration::ZERO).as_deref(), Some(&1));
    }
}
