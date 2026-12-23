//! [INPUT]: depends on Engine for state and settings, panel.rs, install.rs for the autostart switch; depends on icons 2 and 3 of assets/app.rc
//! [OUTPUT]: provides run, close_running
//! [POS]: the only user interface of the tray process and its main thread; plain Win32, so it costs no toolkit memory
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::engine::Engine;
use crate::{install, log, panel, win};
use rustcam_proto::Settings;
use std::cell::{OnceCell, RefCell};
use std::sync::Arc;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A recording that is being saved, a camera service and a driver that hang: each has its own limit, and this is more than their sum.
const CLOSING_MS: u32 = 30_000;
const CLASS: PCWSTR = w!("RustCamTray");
const ICON_IDLE: usize = 2;
const ICON_LIVE: usize = 3;

/// Mouse and keyboard events of the tray icon.
const TRAY_EVENT: u32 = WM_APP;
/// Posted by the engine from any thread.
const ENGINE_CHANGED: u32 = WM_APP + 1;
/// NIN_SELECT with the NINF_KEY bit; the windows crate leaves this macro out.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

/// Restarted by every change, so a moving slider writes settings.json once, when it rests.
const SAVE_TIMER: usize = 1;
const SAVE_DELAY_MS: u32 = 500;

const CMD_OPEN: usize = 1;
const CMD_MIRROR: usize = 2;
const CMD_AUTOSTART: usize = 3;
const CMD_LUT_FOLDER: usize = 4;
const CMD_QUIT: usize = 5;
const CMD_NO_LUT: usize = 100;
/// CMD_FIRST_LUT + index into the list the menu was built from.
const CMD_FIRST_LUT: usize = 101;

struct Tray {
    window: HWND,
    engine: Arc<Engine>,
    /// Explorer broadcasts this after a restart, when all tray icons are gone.
    taskbar_created: u32,
    /// What the icon shows now: live or not, and the tooltip.
    shown: RefCell<(bool, String)>,
}

thread_local! {
    static TRAY: OnceCell<Tray> = const { OnceCell::new() };
}

/// Shows the tray icon and runs the message loop. Returns after Quit.
pub fn run(engine: Arc<Engine>) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        // Not a message-only window: those miss the TaskbarCreated broadcast.
        let window =
            CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, CLASS, WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(instance.into()), None)?;
        let address = window.0 as isize;
        engine.on_change(move || {
            let _ = PostMessageW(Some(HWND(address as _)), ENGINE_CHANGED, WPARAM(0), LPARAM(0));
        });
        let tray = Tray {
            window,
            engine,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            shown: RefCell::default(),
        };
        tray.add_icon();
        TRAY.with(|cell| {
            let _ = cell.set(tray);
        });

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// Asks a running tray app to quit and waits until its process is gone. False when it stays.
pub fn close_running() -> bool {
    unsafe {
        let Ok(window) = FindWindowW(CLASS, None) else { return true };
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid);
        let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        let Ok(process) = process else { return true }; // gone already
        let gone = WaitForSingleObject(process, CLOSING_MS) == WAIT_OBJECT_0;
        let _ = CloseHandle(process);
        gone
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let handled = TRAY.with(|cell| cell.get().is_some_and(|tray| tray.on_message(message, wparam, lparam)));
    if handled { LRESULT(0) } else { unsafe { DefWindowProcW(window, message, wparam, lparam) } }
}

impl Tray {
    /// Re-entered while the menu is open, so nothing here may stay borrowed across a call.
    fn on_message(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        match message {
            TRAY_EVENT => match lparam.0 as u32 & 0xFFFF {
                NIN_SELECT | NIN_KEYSELECT => panel::open(),
                WM_CONTEXTMENU => {
                    let (x, y) = (wparam.0 as u16 as i16, (wparam.0 >> 16) as u16 as i16);
                    self.menu(x.into(), y.into());
                }
                _ => {}
            },
            ENGINE_CHANGED if self.engine.quit_asked() => {
                let _ = unsafe { DestroyWindow(self.window) };
            }
            ENGINE_CHANGED => {
                let now = self.engine.summary();
                let news = *self.shown.borrow() != now;
                if news {
                    self.notify(NIM_MODIFY);
                }
                unsafe { SetTimer(Some(self.window), SAVE_TIMER, SAVE_DELAY_MS, None) };
            }
            WM_TIMER => {
                let _ = unsafe { KillTimer(Some(self.window), SAVE_TIMER) };
                self.engine.save();
            }
            // The icon must be loaded again in the new size.
            WM_DPICHANGED | WM_DISPLAYCHANGE => self.notify(NIM_MODIFY),
            // Logging off ends the process right after this message.
            WM_ENDSESSION if wparam.0 != 0 => self.engine.save(),
            WM_DESTROY => {
                self.notify(NIM_DELETE);
                unsafe { PostQuitMessage(0) };
            }
            _ if message == self.taskbar_created => self.add_icon(),
            _ => return false,
        }
        true
    }

    // ----------------------------------------------------------------- icon
    /// Fails while Explorer is not up yet; its TaskbarCreated message then brings us back here.
    fn add_icon(&self) {
        self.notify(NIM_ADD);
        self.notify(NIM_SETVERSION);
    }

    fn notify(&self, action: NOTIFY_ICON_MESSAGE) {
        let (live, tip) = self.engine.summary();
        let icon = self.load_icon(if live { ICON_LIVE } else { ICON_IDLE });
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: TRAY_EVENT,
            hIcon: icon,
            Anonymous: NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 },
            ..Default::default()
        };
        // The last unit stays 0 as the terminator.
        for (to, from) in data.szTip[..127].iter_mut().zip(tip.encode_utf16()) {
            *to = from;
        }
        unsafe {
            let _ = Shell_NotifyIconW(action, &data);
            let _ = DestroyIcon(icon); // the taskbar made its own copy
        }
        *self.shown.borrow_mut() = (live, tip);
    }

    /// The hidden window sits on the primary monitor, and so does the tray.
    fn load_icon(&self, id: usize) -> HICON {
        unsafe {
            let size = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(self.window));
            GetModuleHandleW(None)
                .and_then(|exe| LoadImageW(Some(exe.into()), PCWSTR(id as _), IMAGE_ICON, size, size, LR_DEFAULTCOLOR))
                .map(|image| HICON(image.0))
                .unwrap_or_default()
        }
    }

    // ----------------------------------------------------------------- menu
    fn menu(&self, x: i32, y: i32) {
        let settings = self.engine.settings();
        let luts = self.engine.luts();
        let Ok(menu) = build_menu(&settings, &luts, install::autostart()) else { return };
        let command = unsafe {
            // Without this the menu stays open when the user clicks elsewhere.
            let _ = SetForegroundWindow(self.window);
            let command = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, None, self.window, None);
            let _ = PostMessageW(Some(self.window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            command.0 as usize
        };
        match command {
            CMD_OPEN => panel::open(),
            CMD_MIRROR => self.change(|s| s.mirror = !s.mirror),
            CMD_AUTOSTART => {
                if let Err(e) = install::set_autostart(!install::autostart()) {
                    win::tell(&format!("Windows did not save the start setting: {e:#}"), MB_ICONERROR);
                }
            }
            CMD_LUT_FOLDER => unsafe {
                let folder = HSTRING::from(self.engine.lut_dir());
                ShellExecuteW(None, w!("open"), &folder, None, None, SW_SHOWNORMAL);
            },
            CMD_QUIT => {
                let _ = unsafe { DestroyWindow(self.window) };
            }
            CMD_NO_LUT => self.change(|s| s.lut = None),
            _ => {
                // 0, an aborted menu, underflows to None as well.
                if let Some(name) = command.checked_sub(CMD_FIRST_LUT).and_then(|i| luts.get(i)) {
                    self.change(|s| s.lut = Some(name.clone()));
                }
            }
        }
    }

    fn change(&self, edit: impl FnOnce(&mut Settings)) {
        if let Err(why) = self.engine.change(edit) {
            log::write(&why);
            win::tell(&why, MB_ICONWARNING);
        }
    }
}

fn build_menu(settings: &Settings, luts: &[String], autostart: bool) -> Result<HMENU> {
    let tick = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
    unsafe {
        let lut_menu = CreatePopupMenu()?;
        AppendMenuW(lut_menu, tick(settings.lut.is_none()), CMD_NO_LUT, w!("None"))?;
        for (i, name) in luts.iter().enumerate() {
            // A single & would underline the next letter.
            let label = HSTRING::from(name.replace('&', "&&"));
            AppendMenuW(lut_menu, tick(settings.lut.as_ref() == Some(name)), CMD_FIRST_LUT + i, &label)?;
        }

        let menu = CreatePopupMenu()?;
        AppendMenuW(menu, MF_STRING, CMD_OPEN, w!("Open RustCam"))?;
        AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
        AppendMenuW(menu, MF_POPUP, lut_menu.0 as usize, w!("LUT"))?;
        AppendMenuW(menu, tick(settings.mirror), CMD_MIRROR, w!("Mirror"))?;
        AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
        AppendMenuW(menu, tick(autostart), CMD_AUTOSTART, w!("Start with Windows"))?;
        AppendMenuW(menu, MF_STRING, CMD_LUT_FOLDER, w!("Open LUT folder"))?;
        AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
        AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quit"))?;
        Ok(menu)
    }
}
