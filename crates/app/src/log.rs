//! [INPUT]: depends on home and lock from base.rs; depends on GetLocalTime
//! [OUTPUT]: provides write
//! [POS]: the only diagnostics channel; a windowless program has no console to print to
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::base::{home, lock};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Mutex;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// The full log moves to rustcam.log.old, so both files together stay under twice this size.
const CAP: u64 = 256 * 1024;

/// Appends one line. Errors and state changes only: never call this once per picture.
pub fn write(line: &str) {
    static ONE_WRITER: Mutex<()> = Mutex::new(());
    let _guard = lock(&ONE_WRITER);
    let path = home().join("rustcam.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > CAP) {
        let _ = fs::rename(&path, path.with_extension("log.old"));
    }
    let t = unsafe { GetLocalTime() };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(
            file,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {line}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        );
    }
}
