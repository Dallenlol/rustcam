//! [INPUT]: depends on the window handle from lib.rs; depends on Win32 for what covers the window
//! [OUTPUT]: provides Sight: whether the user can see the window right now, whether they are using it, and which screen it is on; marks the window as busy and colours its title bar, holds up a shutdown while a recording is saved, and tells the recorder with on_power_loss when the PC goes to sleep
//! [POS]: all questions to Windows about our window; the workers in preview.rs and remote.rs rest while nobody sees their result
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use eframe::egui::{pos2, Color32, Rect};
use rustcam_proto::BUSY_MARK;
use std::sync::{Mutex, PoisonError};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Shutdown::ShutdownBlockReasonCreate;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetCursorPos, GetForegroundWindow, GetPropW, IsIconic, IsWindowVisible, PostMessageW, RemovePropW, SetPropW, WindowFromPoint,
    PBT_APMSUSPEND, WM_CLOSE, WM_ENDSESSION, WM_POWERBROADCAST, WM_QUERYENDSESSION,
};

/// Holds the window handle as a number, because the workers ask from their own threads.
#[derive(Clone, Copy)]
pub struct Sight(Option<isize>);

impl Sight {
    pub fn new(window: Option<HWND>) -> Self {
        Self(window.map(|window| window.0 as isize))
    }

    /// False while the window is minimised, on another desktop or behind other windows.
    /// Windows tells nobody when a window gets covered, so this tries points of the window
    /// until the mouse could reach one. For a window in the open that is the first point.
    pub fn visible(self) -> bool {
        let Some(window) = self.0.map(|window| HWND(window as _)) else { return true };
        unsafe {
            // eframe shows the window with its first frame: hidden means about to appear.
            if !IsWindowVisible(window).as_bool() {
                return true;
            }
            if IsIconic(window).as_bool() {
                return false;
            }
            let mut area = RECT::default();
            if GetClientRect(window, &mut area).is_err() {
                return true;
            }
            spots(area.right, area.bottom).any(|mut spot| ClientToScreen(window, &mut spot).as_bool() && WindowFromPoint(spot) == window)
        }
    }

    /// The part of the window's screen that the taskbar leaves free, in physical pixels.
    pub fn screen(self) -> Option<Rect> {
        let window = HWND(self.0? as _);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe { GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info) }.as_bool().then(|| {
            let area = info.rcWork;
            Rect::from_min_max(pos2(area.left as f32, area.top as f32), pos2(area.right as f32, area.bottom as f32))
        })
    }

    /// Gives the title bar the colour of the window, so both read as one surface.
    pub fn paint_title_bar(self, colour: Color32, dark: bool) {
        let Some(window) = self.0.map(|window| HWND(window as _)) else { return };
        let caption = u32::from_le_bytes([colour.r(), colour.g(), colour.b(), 0]);
        for (what, value) in [(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32), (DWMWA_CAPTION_COLOR, caption)] {
            let _ = unsafe { DwmSetWindowAttribute(window, what, (&raw const value).cast(), 4) };
        }
    }

    /// Lets the tray app see that it has to wait for a file before the window may end.
    pub fn mark_busy(self, busy: bool) {
        let Some(window) = self.0.map(|window| HWND(window as _)) else { return };
        let mark = HSTRING::from(BUSY_MARK);
        unsafe {
            if busy {
                let _ = SetPropW(window, &mark, Some(HANDLE(1 as _)));
            } else {
                let _ = RemovePropW(window, &mark);
            }
        }
    }

    /// A shutdown or sign-out waits until a running recording has been saved.
    pub fn guard_shutdown(self) {
        if let Some(window) = self.0.map(|window| HWND(window as _)) {
            // winit has subclass 0.
            let _ = unsafe { SetWindowSubclass(window, Some(on_shutdown), 1, 0) };
        }
    }

    /// True while the window has the keyboard or the mouse is over it.
    pub fn in_use(self) -> bool {
        let Some(window) = self.0.map(|window| HWND(window as _)) else { return true };
        let mut mouse = POINT::default();
        unsafe { GetForegroundWindow() == window || (GetCursorPos(&mut mouse).is_ok() && WindowFromPoint(mouse) == window) }
    }
}

type Save = Box<dyn Fn() + Send>;
static SAVE: Mutex<Option<Save>> = Mutex::new(None);

/// `save` ends a running recording and returns when its file is complete. Windows gives two seconds
/// before the PC sleeps, and after a forced shutdown the process ends without another word.
pub fn on_power_loss(save: impl Fn() + Send + 'static) {
    *SAVE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(save));
}

/// Windows goes on by itself once the window that held it up is closed.
unsafe extern "system" fn on_shutdown(window: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    unsafe {
        if message == WM_QUERYENDSESSION && !GetPropW(window, &HSTRING::from(BUSY_MARK)).is_invalid() {
            let _ = ShutdownBlockReasonCreate(window, w!("Saving the recording"));
            // The way of the X: it saves the file and closes the window.
            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        if (message == WM_ENDSESSION && w.0 != 0) || (message == WM_POWERBROADCAST && w.0 == PBT_APMSUSPEND as usize) {
            if let Some(save) = &*SAVE.lock().unwrap_or_else(PoisonError::into_inner) {
                save();
            }
        }
        DefSubclassProc(window, message, w, l)
    }
}

/// The middles of 5 by 5 equal fields.
fn spots(width: i32, height: i32) -> impl Iterator<Item = POINT> {
    (0..25).map(move |i| POINT { x: width * (2 * (i % 5) + 1) / 10, y: height * (2 * (i / 5) + 1) / 10 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spots_spread_over_the_whole_window() {
        let spots: Vec<POINT> = spots(380, 550).collect();
        assert!(spots.iter().all(|p| (0..380).contains(&p.x) && (0..550).contains(&p.y)));
        assert_eq!((spots[0].x, spots[0].y), (38, 55));
        assert_eq!((spots[24].x, spots[24].y), (342, 495));
    }

    #[test]
    fn without_a_window_nothing_rests() {
        assert!(Sight::new(None).visible() && Sight::new(None).in_use());
    }
}
