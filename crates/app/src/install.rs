//! [INPUT]: depends on win.rs for registry, folders and dialogs; depends on tray.rs to stop a running app; depends on SOURCE_CLSID_STR; depends on build.rs for the path of the DLL to embed
//! [OUTPUT]: provides running_installed, raised_by_user, source_registered, offer, install, uninstall, install_machine, uninstall_machine, autostart, set_autostart
//! [POS]: the installer inside the app. The *_machine functions run elevated, take no input and touch only fixed places
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::base::home;
use crate::{tray, win};
use anyhow::{ensure, Context, Result};
use rustcam_proto::SOURCE_CLSID_STR;
use std::fs;
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TokenElevationType, TokenElevationTypeFull, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE,
    TOKEN_INFORMATION_CLASS, TOKEN_QUERY,
};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject, INFINITE,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const EXE: &str = "rustcam.exe";
/// Every version of the DLL has a file name that starts like this.
const DLL_PREFIX: &str = "rustcam_source";
/// Inside the exe, so there is one file to download and nobody can swap the DLL that a Windows
/// service will load.
const SOURCE_DLL: &[u8] = include_bytes!(env!("SOURCE_DLL"));
const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\RustCam";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "RustCam";

/// Command line word of the start at sign-in: only the tray icon, no window and no questions.
pub const SILENT: &str = "silent";
/// Command line words for the elevated half; main.rs maps them to the *_machine functions.
pub const STEP_INSTALL: &str = "install-machine";
pub const STEP_UNINSTALL: &str = "uninstall-machine";

// ------------------------------------------------------------------- places
fn target_dir() -> Result<PathBuf> {
    Ok(win::known_folder(&FOLDERID_ProgramFiles)?.join("RustCam"))
}

/// A new DLL gets a new name. The camera service keeps a DLL loaded and finds it by its path, so under
/// the old name it would go on with the old code.
fn dll_name() -> String {
    let mut hash = DefaultHasher::new();
    hash.write(SOURCE_DLL);
    format!("{DLL_PREFIX}-{:016x}.dll", hash.finish())
}

fn installed_dlls(dir: &Path) -> Vec<PathBuf> {
    let is_ours = |path: &PathBuf| {
        path.extension().is_some_and(|ext| ext == "dll") && path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(DLL_PREFIX))
    };
    fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).filter(is_ours).collect()
}

fn shortcut() -> Result<PathBuf> {
    Ok(win::known_folder(&FOLDERID_CommonPrograms)?.join("RustCam.lnk"))
}

fn class_key() -> String {
    format!(r"SOFTWARE\Classes\CLSID\{SOURCE_CLSID_STR}")
}

/// Whether this process is the copy in Program Files.
pub fn running_installed() -> Result<bool> {
    let exe = std::env::current_exe()?;
    Ok(exe.parent().is_some_and(|dir| target_dir().is_ok_and(|target| target.as_os_str().eq_ignore_ascii_case(dir))))
}

/// Whether Windows can load the media source DLL.
pub fn source_registered() -> bool {
    win::read_string(HKEY_LOCAL_MACHINE, &format!(r"{}\InprocServer32", class_key()), "")
        .is_some_and(|dll| Path::new(&dll).is_file())
}

// ---------------------------------------------------------------- user side
/// Asks what to do with a copy that runs outside Program Files. True means run it from here.
pub fn offer() -> Result<bool> {
    system_dlls_only();
    let text = if source_registered() {
        "Update the installed RustCam with this copy?\n\nNo runs this copy once and changes nothing."
    } else {
        "Install RustCam?\n\nZoom, Meet, Discord and OBS can see the camera only after it is installed. Windows will ask for permission once.\n\nNo runs it without installing: you get the control window, but no camera in other apps."
    };
    match win::ask(text, MB_YESNOCANCEL | MB_ICONQUESTION) {
        IDYES => install().map(|()| false),
        IDNO => Ok(true),
        _ => Ok(false),
    }
}

pub fn install() -> Result<()> {
    system_dlls_only();
    let elevated = is_elevated()?;
    if elevated {
        install_machine()?;
    } else if !run_elevated(STEP_INSTALL)? {
        return Ok(());
    }
    ensure!(
        tray::close_running(),
        "RustCam is installed, but the old version is still running. Quit it with the lens icon near the clock, then start RustCam again."
    );

    let dir = target_dir()?;
    if autostart() {
        // It can still name the copy that was switched on before the install.
        write_autostart(&dir.join(EXE))?;
    }
    // The app must not run as administrator: the panel and the command line could not reach it.
    // Explorer hands a program to the desktop shell, which runs with the user's normal rights.
    let mut start = if elevated {
        let mut explorer = Command::new(win::known_folder(&FOLDERID_Windows)?.join("explorer.exe"));
        explorer.arg(dir.join(EXE));
        explorer
    } else {
        Command::new(dir.join(EXE))
    };
    start.current_dir(&dir).spawn().context("RustCam is installed but did not start")?;
    win::tell(
        "RustCam is installed and running.\n\nChoose \"RustCam\" as the camera in Zoom, Meet, Discord or OBS. Click the lens icon near the clock for LUTs, colour and gimbal control.",
        MB_ICONINFORMATION,
    );
    Ok(())
}

pub fn uninstall() -> Result<()> {
    system_dlls_only();
    let question = format!("Remove RustCam?\n\nYour LUTs and settings stay in {}.", home().display());
    if win::ask(&question, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return Ok(());
    }
    if is_elevated()? {
        uninstall_machine()?;
    } else if !run_elevated(STEP_UNINSTALL)? {
        return Ok(());
    }
    tray::close_running();
    set_autostart(false)?;
    let done = format!(
        "RustCam is removed. Windows deletes the last program files at the next restart.\n\nYour LUTs and settings are still in {}. Delete that folder if you do not need them.",
        home().display()
    );
    win::tell(&done, MB_ICONINFORMATION);
    Ok(())
}

pub fn autostart() -> bool {
    win::read_string(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE).is_some()
}

pub fn set_autostart(on: bool) -> Result<()> {
    if on {
        write_autostart(&std::env::current_exe()?)?;
    } else {
        win::delete_value(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE)?;
    }
    Ok(())
}

fn write_autostart(exe: &Path) -> Result<()> {
    Ok(win::write_string(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, &format!("\"{}\" {SILENT}", exe.display()))?)
}

// ---------------------------------------------------------------- elevation
fn is_elevated() -> Result<bool> {
    Ok(own_token::<TOKEN_ELEVATION>(TokenElevation)?.TokenIsElevated != 0)
}

/// Whether this process has administrator rights that the user's other programs do not have. False
/// with user account control switched off, because then all programs have the same rights.
pub fn raised_by_user() -> Result<bool> {
    Ok(own_token::<TOKEN_ELEVATION_TYPE>(TokenElevationType)? == TokenElevationTypeFull)
}

/// `T` must be the type that Windows documents for `class`.
fn own_token<T: Default>(class: TOKEN_INFORMATION_CLASS) -> Result<T> {
    let mut value = T::default();
    let size = std::mem::size_of::<T>() as u32;
    let mut returned = 0;
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let read = GetTokenInformation(token, class, Some((&raw mut value).cast()), size, &mut returned);
        let _ = CloseHandle(token);
        read?;
    }
    Ok(value)
}

/// Runs this exe as administrator and waits. False means that the user said no or that the
/// elevated half failed and already showed why.
fn run_elevated(step: &str) -> Result<bool> {
    let exe = HSTRING::from(std::env::current_exe()?.as_path());
    let step = HSTRING::from(step);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(step.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let mut code = 1;
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(false) } else { Err(e.into()) };
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let read = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        read?;
    }
    Ok(code == 0)
}

/// The installer runs in the download folder, where anybody can have left a DLL with a system name.
/// The link flag in build.rs covers what the exe itself loads, this covers what Windows loads later.
fn system_dlls_only() {
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

// ------------------------------------------------------------ elevated half
/// Puts the exe and the DLL inside it into Program Files and registers both with Windows.
pub fn install_machine() -> Result<()> {
    system_dlls_only();
    let dir = target_dir()?;
    let (exe, dll) = (dir.join(EXE), dir.join(dll_name()));
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    remove_leftovers(&dir);
    // The DLL first: its name is new with every change, so a stop between the two leaves the old version whole.
    replace(SOURCE_DLL, &dll)?;
    if !running_installed()? {
        replace(&fs::read(std::env::current_exe()?)?, &exe)?;
    }
    let old_dlls = installed_dlls(&dir).into_iter().filter(|old| *old != dll);
    let (exe, dll) = (exe.display().to_string(), dll.display().to_string());

    let class = class_key();
    let server = format!(r"{class}\InprocServer32");
    let machine = |key: &str, name: &str, value: &str| win::write_string(HKEY_LOCAL_MACHINE, key, name, value);
    machine(&class, "", "RustCam")?;
    machine(&server, "", &dll)?;
    machine(&server, "ThreadingModel", "Both")?;
    for old in old_dlls {
        let _ = set_aside(&old); // no longer registered, so one that stays does no harm
    }

    machine(UNINSTALL_KEY, "DisplayName", "RustCam")?;
    machine(UNINSTALL_KEY, "DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    machine(UNINSTALL_KEY, "Publisher", "RustCam")?;
    machine(UNINSTALL_KEY, "DisplayIcon", &exe)?;
    machine(UNINSTALL_KEY, "InstallLocation", &dir.display().to_string())?;
    machine(UNINSTALL_KEY, "UninstallString", &format!("\"{exe}\" uninstall"))?;

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.SetDescription(w!("Your webcam with LUTs, colour and gimbal control"))?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(shortcut()?.as_path()), true)
            .context("cannot create the Start menu shortcut")?;
    }
    Ok(())
}

pub fn uninstall_machine() -> Result<()> {
    system_dlls_only();
    if let Err(e) = fs::remove_file(shortcut()?) {
        ensure!(e.kind() == ErrorKind::NotFound, "cannot remove the Start menu shortcut: {e}");
    }
    win::delete_key(HKEY_LOCAL_MACHINE, &class_key())?;
    let dir = target_dir()?;
    if dir.is_dir() {
        remove_leftovers(&dir);
        for file in installed_dlls(&dir).into_iter().chain([dir.join(EXE)]) {
            set_aside(&file).with_context(|| format!("cannot remove {}", file.display()))?;
        }
        // This exe itself runs from there, so the folder usually stays until the restart. A new
        // install before that is safe: Windows does not delete a folder that has files in it.
        if fs::remove_dir(&dir).is_err() {
            // An empty folder may stay, but the entry in Windows Settings must go: its program is gone.
            let _ = delete_at_restart(&dir);
        }
    }
    // Last, so a failed removal can be tried again from Windows Settings.
    win::delete_key(HKEY_LOCAL_MACHINE, UNINSTALL_KEY)?;
    Ok(())
}

// ------------------------------------------------------------ files in use
/// Puts a new file in place even while Windows still runs the old one. When that fails, the old file
/// is back where it was. It takes the content and not
/// a path, because a copy would keep the "downloaded from the internet" mark.
fn replace(content: &[u8], to: &Path) -> Result<()> {
    let fresh = to.with_extension("new");
    let place = || {
        fs::write(&fresh, content)?;
        // Replaces a file that no program runs.
        if fs::rename(&fresh, to).is_ok() {
            return Ok(());
        }
        let old = old_name(to);
        fs::rename(to, &old)?;
        if let Err(e) = fs::rename(&fresh, to) {
            let _ = fs::rename(&old, to);
            return Err(e);
        }
        let _ = delete_at_restart(&old);
        Ok(())
    };
    place().with_context(|| format!("cannot write {}", to.display()))
}

/// Deletes a file. A program that is running cannot be deleted but can be renamed, so then it
/// gets a name that no later install uses, and Windows deletes it at the next restart.
fn set_aside(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => {}
    }
    let old = old_name(path);
    fs::rename(path, &old)?;
    // Security software can refuse this. The old copy is out of the way, and the next install removes it.
    let _ = delete_at_restart(&old);
    Ok(())
}

fn old_name(path: &Path) -> PathBuf {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    path.with_extension(format!("{stamp}.old"))
}

fn delete_at_restart(path: &Path) -> windows::core::Result<()> {
    unsafe { MoveFileExW(&HSTRING::from(path), None, MOVEFILE_DELAY_UNTIL_REBOOT) }
}

/// Old copies from earlier updates and new ones from an update that broke off. One that is still
/// running stays for the next time.
fn remove_leftovers(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "old" || ext == "new") {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exe_carries_the_dll() {
        assert!(SOURCE_DLL.starts_with(b"MZ"));
    }

    #[test]
    fn only_our_dlls_are_found() {
        let dir = std::env::temp_dir().join(format!("rustcam-dlls-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for name in [dll_name().as_str(), "rustcam_source.dll", "rustcam_source-1.2.old", "other.dll", EXE] {
            fs::write(dir.join(name), "x").unwrap();
        }
        let mut found = installed_dlls(&dir);
        found.sort();
        assert_eq!(found, [dir.join(dll_name()), dir.join("rustcam_source.dll")]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replace_swaps_the_file_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("rustcam-replace-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let to = dir.join(EXE);
        replace(b"two", &to).unwrap();
        replace(b"three", &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"three");

        fs::write(dir.join("rustcam.123.old"), "one").unwrap();
        fs::write(dir.join("rustcam.new"), "half").unwrap();
        remove_leftovers(&dir);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
