//! [INPUT]: depends on Win32 registry, known folders, message boxes and process queries
//! [OUTPUT]: provides read_string, write_string, delete_value, delete_key, known_folder, ask, tell, process_name
//! [POS]: safe wrappers for the Win32 calls that more than one module of the app needs
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use std::ffi::OsString;
use std::path::PathBuf;
use windows::core::{Result, GUID, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_SETFOREGROUND, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
};

// ----------------------------------------------------------------- registry
/// An empty `name` is the key's default value. None when it is missing or not text.
pub fn read_string(root: HKEY, key: &str, name: &str) -> Option<String> {
    let mut text = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&text) as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    let end = text.iter().position(|&c| c == 0)?;
    status.is_ok().then(|| String::from_utf16_lossy(&text[..end]))
}

/// Creates the key when it is missing.
pub fn write_string(root: HKEY, key: &str, name: &str, value: &str) -> Result<()> {
    let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
    unsafe {
        RegSetKeyValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(name),
            REG_SZ.0,
            Some(wide.as_ptr().cast()),
            std::mem::size_of_val(wide.as_slice()) as u32,
        )
        .ok()
    }
}

pub fn delete_value(root: HKEY, key: &str, name: &str) -> Result<()> {
    gone(unsafe { RegDeleteKeyValueW(root, &HSTRING::from(key), &HSTRING::from(name)) })
}

/// Deletes the key with everything below it.
pub fn delete_key(root: HKEY, key: &str) -> Result<()> {
    gone(unsafe { RegDeleteTreeW(root, &HSTRING::from(key)) })
}

/// Deleting what does not exist is a success.
fn gone(status: WIN32_ERROR) -> Result<()> {
    if status == ERROR_FILE_NOT_FOUND { Ok(()) } else { status.ok() }
}

// ------------------------------------------------------------------ folders
/// Asks Windows instead of the environment, which the user (or malware) can change.
pub fn known_folder(id: &GUID) -> Result<PathBuf> {
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = PathBuf::from(text.to_hstring().to_os_string());
        CoTaskMemFree(Some(text.0 as *const _));
        Ok(path)
    }
}

// ------------------------------------------------------------------ dialogs
/// The caption differs from the panel's title, because panel.rs finds the panel by that title.
pub fn ask(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("RustCam message"), style | MB_SETFOREGROUND) }
}

pub fn tell(text: &str, icon: MESSAGEBOX_STYLE) {
    ask(text, icon);
}

// ---------------------------------------------------------------- processes
/// File name of a running program, for example "rustcam.exe".
pub fn process_name(pid: u32) -> Option<OsString> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        named.ok()?;
    }
    let path = PathBuf::from(String::from_utf16_lossy(&path[..len as usize]));
    path.file_name().map(OsString::from)
}
