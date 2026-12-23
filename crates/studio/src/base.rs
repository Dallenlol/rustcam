//! [INPUT]: depends on std and on CoTaskMemFree
//! [OUTPUT]: provides lock, take_text
//! [POS]: the bottom of the studio crate; every other module may use it, and it uses none of them
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::System::Com::CoTaskMemFree;

/// A panic in one thread must not lose a recording in another, so poisoning is ignored.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Copies a text that Windows allocated and gives its memory back.
///
/// Safety: `text` must be a terminated string from CoTaskMemAlloc and must not be used again.
pub unsafe fn take_text(text: PWSTR) -> HSTRING {
    unsafe {
        let copy = text.to_hstring();
        CoTaskMemFree(Some(text.0 as *const _));
        copy
    }
}
