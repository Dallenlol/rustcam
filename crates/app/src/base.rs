//! [INPUT]: depends on std; passes on home from rustcam-proto
//! [OUTPUT]: provides home, lock
//! [POS]: the bottom of the app crate; every other module may use it, and it uses none of them
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

pub use rustcam_proto::home;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A panic in one thread must not take the others down, so poisoning is ignored.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
