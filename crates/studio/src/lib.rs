//! [INPUT]: depends on app.rs; depends on the Stage seam of rustcam-panel
//! [OUTPUT]: provides recorder, which crates/app hands to the window
//! [POS]: entry point of the recorder: camera and microphone to an MP4 file, in 16:9 or 9:16
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

mod app;
mod base;
mod clock;
mod encode;
mod mic;
mod recorder;
mod relay;
mod save;
mod scale;
mod shape;
mod source;
mod take;
mod timeline;

use eframe::egui::Context;
use rustcam_panel::stage::Stage;

/// Starts the recorder's threads. The tray app must be running: it owns the camera.
pub fn recorder(ctx: &Context) -> Box<dyn Stage> {
    Box::new(app::Recording::new(ctx))
}
