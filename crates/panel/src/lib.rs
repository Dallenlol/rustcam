//! [INPUT]: depends on app.rs for the window contents; depends on eframe for the window and Win32 for the work area
//! [OUTPUT]: provides run; provides Stage from stage.rs and the modules motion, notice, preview, remote, theme and widgets to the recorder
//! [POS]: entry point of the one window: small with the controls, big while the user records; crates/app starts it as its own process
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

mod app;
mod gimbal;
mod mapped;
pub mod motion;
pub mod notice;
mod picture;
pub mod preview;
pub mod remote;
pub mod sight;
pub mod stage;
pub mod theme;
mod update;
pub mod widgets;

use eframe::egui::{vec2, Context, IconData, Rect, Vec2, ViewportBuilder, ViewportCommand};
use rustcam_proto::CAMERA_NAME;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};

const SMALL: Vec2 = vec2(380.0, 552.0);
const SMALL_LEAST: Vec2 = vec2(340.0, 420.0);
const BIG: Vec2 = vec2(1080.0, 720.0);
const BIG_LEAST: Vec2 = vec2(960.0, 560.0);
/// Free space between the window and the edges of the screen.
const EDGE: f32 = 12.0;

/// Opens the control window and returns when the user closes it.
/// Runs in its own process (`rustcam.exe panel`), so closing it frees everything.
/// `recorder` makes what the window shows after a click on Record; without it there is no Record button.
pub fn run(recorder: Option<stage::NewStage>) -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(CAMERA_NAME)
            .with_inner_size(SMALL)
            .with_min_inner_size(SMALL_LEAST)
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native(
        CAMERA_NAME,
        options,
        Box::new(|cc| {
            place_near_tray(cc);
            let sight = sight::Sight::new(handle(cc));
            sight.guard_shutdown();
            Ok(Box::new(app::PanelApp::new(&cc.egui_ctx, sight, recorder)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("The RustCam window could not open: {e}"))
}

fn handle(cc: &eframe::CreationContext<'_>) -> Option<HWND> {
    match cc.winit_window()?.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as _)),
        _ => None,
    }
}

/// The least size, in logical units. egui's own command sends pixels, which then stay the same on a
/// screen with another scale: from 200% to 100% the window would be too big for the screen and could not shrink.
fn limit(window: &winit::window::Window, least: Vec2) {
    window.set_min_inner_size(Some(winit::dpi::LogicalSize::new(least.x, least.y)));
}

/// Bottom right corner, above the taskbar. eframe keeps the window hidden until its
/// first frame, so the move is never seen. On failure Windows picks the position.
fn place_near_tray(cc: &eframe::CreationContext<'_>) {
    let Some(window) = cc.winit_window() else { return };
    let mut area = RECT::default();
    let out = Some((&raw mut area).cast());
    if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, out, Default::default()) }.is_err() {
        return;
    }
    let gap = (EDGE as f64 * window.scale_factor()) as i32;
    let (mut size, inner) = (window.outer_size(), window.inner_size());
    let room = (area.bottom - area.top - 2 * gap).max(0) as u32;
    let shorter = inner.height.saturating_sub(size.height.saturating_sub(room));
    limit(window, SMALL_LEAST.min(vec2(SMALL_LEAST.x, (shorter as f64 / window.scale_factor()) as f32)));
    if shorter < inner.height {
        let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(inner.width, shorter));
        size.height = room;
    }
    let x = (area.right - size.width as i32 - gap).max(area.left);
    let y = (area.bottom - size.height as i32 - gap).max(area.top);
    window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
}

/// Makes the window big in the middle of its screen, or small again above the taskbar.
fn resize(ctx: &Context, frame: &eframe::Frame, sight: sight::Sight, big: bool) {
    let (size, least) = if big { (BIG, BIG_LEAST) } else { (SMALL, SMALL_LEAST) };
    let border = ctx.input(|i| {
        let window = i.viewport();
        window.outer_rect.zip(window.inner_rect).map_or(vec2(16.0, 39.0), |(outer, inner)| outer.size() - inner.size())
    });
    ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
    let area = sight.screen().map(|area| area / ctx.pixels_per_point());
    let size = area.map_or(size, |area| size.min(area.size() - border - Vec2::splat(2.0 * EDGE)));
    // The limit first: Windows would refuse a size below the old one.
    if let Some(window) = frame.winit_window() {
        limit(window, least.min(size));
    }
    let Some(area) = area else {
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        return;
    };
    let place = if big { Rect::from_center_size(area.center(), size + border).min } else { area.max - size - border - Vec2::splat(EDGE) };
    ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(place));
}

/// The app icon, 64 pixels wide, written by crates/app/assets/make_icons.py.
fn icon() -> IconData {
    IconData { rgba: include_bytes!("icon.rgba").to_vec(), width: 64, height: 64 }
}
