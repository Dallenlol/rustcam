//! [INPUT]: depends on the known Videos folder, the local time, free disk space and Explorer
//! [OUTPUT]: provides new_file, free_space, show_in_folder
//! [POS]: everything about where recordings go; recorder.rs asks it for a path before each recording
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::base::take_text;
use anyhow::Context;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::HSTRING;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

/// A path that does not exist yet, inside Videos\RustCam. Creates the folder.
pub fn new_file() -> anyhow::Result<PathBuf> {
    let videos = unsafe { take_text(SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None)?) };
    let folder = PathBuf::from(videos.to_os_string()).join("RustCam");
    std::fs::create_dir_all(&folder).with_context(|| format!("cannot create {}", folder.display()))?;
    let now = unsafe { GetLocalTime() };
    let free = (1..).map(|copy| folder.join(file_name(&now, copy))).find(|path| !path.exists());
    free.context("no free file name")
}

/// Sorts by time in every file list and has no character that Windows forbids.
fn file_name(at: &SYSTEMTIME, copy: u32) -> String {
    let SYSTEMTIME { wYear, wMonth, wDay, wHour, wMinute, wSecond, .. } = at;
    let copy = if copy > 1 { format!(" ({copy})") } else { String::new() };
    format!("RustCam {wYear:04}-{wMonth:02}-{wDay:02} {wHour:02}.{wMinute:02}.{wSecond:02}{copy}.mp4")
}

/// Bytes this user may still write next to `file`. None when Windows does not say.
pub fn free_space(file: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(file.parent()?), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// Opens Explorer with the file selected.
pub fn show_in_folder(file: &Path) {
    // Explorer reads its command line itself; the usual quoting around the whole argument confuses it.
    // Windows forbids quotes in file names, so the path cannot end this one.
    let _ = Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", file.display())).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_by_time_and_never_collide() {
        let at = SYSTEMTIME { wYear: 2026, wMonth: 3, wDay: 9, wHour: 8, wMinute: 5, wSecond: 7, ..Default::default() };
        assert_eq!(file_name(&at, 1), "RustCam 2026-03-09 08.05.07.mp4");
        assert_eq!(file_name(&at, 2), "RustCam 2026-03-09 08.05.07 (2).mp4");
        assert!(!file_name(&at, 12).contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']));
    }
}
