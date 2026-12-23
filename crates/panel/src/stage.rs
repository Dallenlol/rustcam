//! [INPUT]: depends on eframe for Ui and Rect
//! [OUTPUT]: provides Stage, NewStage, Shown, Wish
//! [POS]: the seam between the window and the recorder: this crate owns the window, crates/studio fills it while the user records
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use eframe::egui::{Context, Rect, Ui};

/// The recorder as the window sees it. It exists only while the window is big; dropping it ends its threads.
pub trait Stage {
    /// Draws the live picture as large as the free space allows.
    fn picture(&mut self, ui: &mut Ui) -> Shown;
    /// Height of the row under the picture.
    fn bar_height(&self) -> f32;
    /// Draws that row. `settings` tells whether the camera settings are open; a click changes it.
    fn bar(&mut self, ui: &mut Ui, settings: &mut bool) -> Option<Wish>;
    /// A recording runs or is being saved: the window must not end now.
    fn busy(&self) -> bool;
    /// Ends a running recording and waits until its file is complete.
    fn finish(&mut self);
    /// A hidden window that records nothing lets go of the camera and the microphone.
    fn set_visible(&mut self, visible: bool);
}

pub type NewStage = fn(&Context) -> Box<dyn Stage>;

/// Where the picture landed.
pub struct Shown {
    pub rect: Rect,
    /// Width in points of the whole camera picture, of which `rect` may show only the middle.
    pub width: f32,
    pub live: bool,
}

pub enum Wish {
    SmallWindow,
}
