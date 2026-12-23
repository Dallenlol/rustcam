//! [INPUT]: depends on process_name from win.rs; depends on "rustcam.exe panel" showing a window titled RustCam
//! [OUTPUT]: provides open, close
//! [POS]: the tray app's side of the control window, which runs in its own process and frees everything on close
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::base::lock;
use crate::{log, win};
use std::process::{Child, Command};
use std::sync::Mutex;
use rustcam_proto::BUSY_MARK;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetPropW, GetWindowThreadProcessId, IsIconic, PostMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE, WM_CLOSE,
};

/// Writing the index of a long recording takes a moment.
const SAVING_MS: u32 = 10_000;

/// Shows the control window: brings the open one to the front or starts a new one.
pub fn open() {
    if let Some(window) = find() {
        unsafe {
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(window);
        }
        return;
    }
    // A double click must not start two: the first one has no window yet.
    static STARTED: Mutex<Option<Child>> = Mutex::new(None);
    let mut started = lock(&STARTED);
    if started.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None))) {
        return;
    }
    match std::env::current_exe().and_then(|exe| Command::new(exe).arg("panel").spawn()) {
        Ok(child) => *started = Some(child),
        Err(e) => log::write(&format!("cannot start the panel: {e}")),
    }
}

/// Ends the window without its "tray or quit?" question: the app is quitting already, and
/// every edit reached the engine when it was made.
pub fn close() {
    let Some(window) = find() else { return };
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        if let Ok(process) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) {
            if GetPropW(window, &HSTRING::from(BUSY_MARK)).is_invalid() {
                let _ = TerminateProcess(process, 0);
            } else {
                // A recording runs. The window saves it and closes without asking.
                let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                WaitForSingleObject(process, SAVING_MS);
            }
            let _ = CloseHandle(process);
        }
    }
}

/// The title alone is not enough: an Explorer window that shows our folder can have the same one.
/// The program is not always rustcam.exe: an update renames the running one to rustcam.<number>.old,
/// and a browser saves a second download as "rustcam (1).exe".
fn find() -> Option<HWND> {
    let mut last = None;
    while let Ok(window) = unsafe { FindWindowExW(None, last, None, w!("RustCam")) } {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if win::process_name(pid).is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().starts_with("rustcam")) {
            return Some(window);
        }
        last = Some(window);
    }
    None
}
