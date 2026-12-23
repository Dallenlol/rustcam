//! [INPUT]: depends on remote.rs for the engine's state, picture.rs for the live picture, gimbal.rs for aiming, sight.rs for the workers, notice.rs for wording, widgets.rs, motion.rs and theme.rs for the look
//! [OUTPUT]: provides PanelApp, the eframe App behind run
//! [POS]: layout of the window: small with the picture and one of four pages, or big with the recorder and the same pages beside it; holds the control values the user edits
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::gimbal::Gimbal;
use crate::motion::{place, spring, MOVE, PRESS};
use crate::notice::{describe, Notice, UNSEEN};
use crate::picture::{self, Picture};
use crate::remote::{Link, Remote};
use crate::sight::Sight;
use crate::stage::{NewStage, Stage, Wish};
use crate::theme::{follow, now, BLUE};
use crate::update::{Step, Updater};
use crate::widgets::{button, caption, note, placeholder, segmented, stick, switch, tall_card, Push, Slider};
use eframe::egui::{
    pos2, vec2, Align, Align2, Color32, ComboBox, Context, CornerRadius, Frame, Id, LayerId, Layout, Margin, Modal, Order, RawInput, Rect, ScrollArea,
    Stroke, StrokeKind, TextStyle, TextWrapMode, Theme, Ui, UiBuilder, ViewportCommand, Visuals,
};
use rustcam_proto::{Appearance, Axis, Grade, OnClose, Settings, SourceMode, State};
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;

/// Width of the camera settings beside the big picture.
const SIDE: f32 = 340.0;
const GAP: f32 = 12.0;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Aim,
    Look,
    Camera,
    App,
}

pub struct PanelApp {
    remote: Remote,
    /// None while the recorder shows the picture.
    picture: Option<Picture>,
    /// The recorder. The window is big exactly while it exists.
    stage: Option<Box<dyn Stage>>,
    recorder: Option<NewStage>,
    sight: Sight,
    /// The camera settings are open beside the big picture.
    adjusting: bool,
    /// What the window is marked as.
    busy: bool,
    /// The title bar has the colours of the window.
    painted: bool,
    updater: Updater,
    gimbal: Gimbal,
    settings: Settings,
    page: Page,
    /// The warning under the picture shows its explanation.
    explained: bool,
    /// The close question is on screen; the flag is its "remember" switch.
    closing: Option<bool>,
}

impl PanelApp {
    pub fn new(ctx: &Context, sight: Sight, recorder: Option<NewStage>) -> Self {
        crate::theme::install(ctx);
        Self {
            remote: Remote::start(ctx.clone(), sight),
            picture: None,
            stage: None,
            recorder,
            sight,
            adjusting: false,
            busy: false,
            painted: false,
            updater: Updater::new(ctx.clone()),
            gimbal: Gimbal::new(),
            settings: Settings::default(),
            page: Page::Aim,
            explained: false,
            closing: None,
        }
    }
}

impl eframe::App for PanelApp {
    /// Also runs while minimised, when `ui` does not.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if let Some(stage) = &mut self.stage {
            stage.set_visible(self.sight.visible());
        }
        self.close_request(ctx);
    }

    /// egui makes its picture of all letters as wide as the graphics card allows: 16384 pixels
    /// by 32, which is 2 MB for a few hundred letters. 2048 is egui's own portable width and
    /// still holds a preview at full size.
    fn raw_input_hook(&mut self, _ctx: &Context, input: &mut RawInput) {
        input.max_texture_side = input.max_texture_side.map(|side| side.min(2048));
    }

    fn clear_color(&self, visuals: &Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let view = self.remote.view();
        let state = match &view.link {
            Link::Online(state) => Some(state),
            _ => None,
        };
        if let Some(state) = state {
            if view.settled && !ui.ctx().egui_is_using_pointer() {
                self.settings = state.settings.clone();
            }
        }
        if follow(ui.ctx(), self.settings.appearance) || !self.painted {
            self.painted = true;
            self.sight.paint_title_bar(now().window, ui.ctx().theme() == Theme::Dark);
            // This pass still has the old widget colours.
            ui.ctx().request_repaint();
        }
        self.gimbal.adopt(state.and_then(|s| s.ptz), view.settled);
        let before = self.settings.clone();
        for file in ui.input(|i| i.raw.dropped_files.clone()) {
            self.remote.import(file.path());
            self.page = Page::Look;
        }

        let notice = describe(&view.link);
        let mirror = self.settings.mirror;
        match self.stage.take() {
            None => self.small(ui, frame, &notice, state, view.problem.as_deref()),
            Some(stage) => self.big(stage, ui, frame, &notice, state, view.problem.as_deref(), mirror),
        }

        self.close_question(ui.ctx());
        // One comparison covers every control above.
        if self.settings != before {
            self.remote.apply(self.settings.clone());
        }
        drop_hint(ui);
    }
}

// ------------------------------------------------------------ two layouts
impl PanelApp {
    /// The virtual camera: the picture on top, the controls under it.
    fn small(&mut self, ui: &mut Ui, frame: &eframe::Frame, notice: &Notice, state: Option<&State>, problem: Option<&str>) {
        Frame::new().inner_margin(Margin { left: 12, right: 12, top: 4, bottom: 12 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            let room = ui.available_height() * 0.6;
            let sight = self.sight;
            let picture = self.picture.get_or_insert_with(|| Picture::new(ui.ctx(), sight));
            if picture.show(ui, notice, &mut self.gimbal, &self.remote, self.settings.mirror, room, self.recorder.is_some()) {
                if let Some(new) = self.recorder {
                    // The recorder reads the pictures itself, so the small preview ends.
                    self.picture = None;
                    self.stage = Some(new(ui.ctx()));
                    crate::resize(ui.ctx(), frame, sight, true);
                    place(ui.ctx(), Id::unique("stage-fade"), 0.0);
                }
            }
            self.controls(ui, frame, notice, state, problem);
        });
    }

    /// The recorder: the picture fills the window, the same controls slide in beside it.
    #[allow(clippy::too_many_arguments)]
    fn big(
        &mut self, mut stage: Box<dyn Stage>, ui: &mut Ui, frame: &eframe::Frame, notice: &Notice, state: Option<&State>, problem: Option<&str>,
        mirror: bool,
    ) {
        let mut wish = None;
        let appear = spring(ui.ctx(), Id::unique("stage-fade"), 1.0, MOVE);
        Frame::new().inner_margin(Margin { left: 16, right: 16, top: 4, bottom: 14 }).show(ui, |ui| {
            ui.set_opacity(appear);
            let room = ui.available_rect_before_wrap();
            let top = Rect::from_min_max(room.min, pos2(room.right(), room.bottom() - stage.bar_height() - GAP));
            let open = spring(ui.ctx(), Id::unique("settings"), self.adjusting as u8 as f32, MOVE);
            let split = top.right() - open * (SIDE + GAP);

            let left = Rect::from_min_max(top.min, pos2(split, top.bottom()));
            let shown = ui.scope_builder(UiBuilder::new().max_rect(left), |ui| stage.picture(ui)).inner;
            picture::controls(ui, shown.rect, shown.width, shown.live, notice, &mut self.gimbal, &self.remote, mirror);
            if open > 0.0 {
                // At its full width from the start: it slides in, nothing inside moves.
                let side = Rect::from_min_size(pos2(split + GAP, top.top()), vec2(SIDE, top.height()));
                ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
                    ui.shrink_clip_rect(top.expand(4.0));
                    ui.set_opacity(open * appear);
                    ui.spacing_mut().item_spacing.y = 10.0;
                    self.controls(ui, frame, notice, state, problem);
                });
            }
            let bar = Rect::from_min_max(pos2(room.left(), top.bottom() + GAP), room.max);
            wish = ui.scope_builder(UiBuilder::new().max_rect(bar), |ui| stage.bar(ui, &mut self.adjusting)).inner;
            ui.advance_cursor_after_rect(room);
        });

        let busy = stage.busy();
        if busy != self.busy {
            self.busy = busy;
            self.sight.mark_busy(busy);
            self.updater.hold.store(busy, Relaxed);
        }
        match wish {
            Some(Wish::SmallWindow) => crate::resize(ui.ctx(), frame, self.sight, false),
            None => self.stage = Some(stage),
        }
    }

    /// The four pages, the same in both layouts.
    fn controls(&mut self, ui: &mut Ui, frame: &eframe::Frame, notice: &Notice, state: Option<&State>, problem: Option<&str>) {
        if let Some(warning) = &notice.warning {
            note(ui, UNSEEN, warning, &mut self.explained);
        }
        let width = ui.available_width();
        let old = self.page;
        segmented(ui, "page", width, &mut self.page, &[(Page::Aim, "Aim"), (Page::Look, "Look"), (Page::Camera, "Camera"), (Page::App, "Settings")]);
        // A new page fades in from almost visible, so it is readable at once.
        let fade = Id::unique("page-fade");
        if old != self.page {
            place(ui.ctx(), fade, 0.35);
        }
        let shown = spring(ui.ctx(), fade, 1.0, MOVE);
        let height = ui.available_height();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.multiply_opacity(shown);
            ui.add_enabled_ui(state.is_some() || self.page == Page::App, |ui| {
                tall_card(ui, height, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    match self.page {
                        Page::Aim => self.aim_page(ui),
                        Page::Look => {
                            let luts = state.map_or(&[] as &[String], |s| s.luts.as_slice());
                            self.look_page(ui, frame, luts, problem);
                        }
                        Page::Camera => self.camera_page(ui, state),
                        Page::App => self.app_page(ui),
                    }
                });
            });
        });
    }
}

// ------------------------------------------------------------------- pages
impl PanelApp {
    /// Everything the gimbal does: hold the stick, pick a side, or set numbers.
    fn aim_page(&mut self, ui: &mut Ui) {
        if self.gimbal.can_aim() {
            ui.horizontal(|ui| {
                self.stick(ui);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.add_space(3.0);
                    let width = ui.available_width();
                    if button(ui, "Face me", width, false).clicked() {
                        self.gimbal.face(&self.remote, 180.0);
                    }
                    if button(ui, "Face away", width, false).clicked() {
                        self.gimbal.face(&self.remote, 0.0);
                    }
                    if button(ui, "Level and centre", width, false).clicked() {
                        self.gimbal.centre(&self.remote);
                    }
                });
            });
            ui.add_space(6.0);
        }
        let mut any = false;
        for (axis, label) in [(Axis::Pan, "Pan"), (Axis::Tilt, "Tilt"), (Axis::Roll, "Roll"), (Axis::Zoom, "Zoom")] {
            let Some(range) = self.gimbal.range(axis) else { continue };
            any = true;
            let zoom = axis == Axis::Zoom;
            let slider = Slider {
                label,
                value: self.gimbal.value(axis),
                range: range.min as f32..=range.max as f32,
                neutral: if zoom { range.min as f32 } else { 0.0 },
                step: 1.0,
                number: if zoom { (2, "\u{d7}", 0.01) } else { (0, "\u{b0}", 1.0) },
                tint: None,
            };
            if let Some(value) = slider.show(ui) {
                self.gimbal.set(&self.remote, axis, value);
            }
        }
        if !any {
            placeholder(ui, "Gimbal and zoom appear here when a camera that has them is live.");
        }
    }

    fn stick(&mut self, ui: &mut Ui) {
        let seconds = ui.input(|i| i.stable_dt.min(0.1));
        match stick(ui, 112.0) {
            Some(Push::Hold(lean)) => {
                self.gimbal.glide(&self.remote, lean, seconds, self.settings.mirror);
                ui.ctx().request_repaint();
            }
            Some(Push::Step(way)) => self.gimbal.nudge(&self.remote, way, self.settings.mirror),
            Some(Push::Centre) => self.gimbal.centre(&self.remote),
            None => {}
        }
    }

    fn look_page(&mut self, ui: &mut Ui, frame: &eframe::Frame, luts: &[String], problem: Option<&str>) {
        ui.horizontal(|ui| {
            let lut = &mut self.settings.lut;
            let chosen = lut.as_deref().map_or("No LUT".to_owned(), lut_name);
            let width = ui.available_width() - 92.0;
            ComboBox::from_id_salt("lut").width(width).truncate().selected_text(chosen).show_ui(ui, |ui| {
                ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
                ui.selectable_value(lut, None, "No LUT");
                for file in luts {
                    ui.selectable_value(lut, Some(file.clone()), lut_name(file));
                }
            });
            if button(ui, "Add LUT", 84.0, false).clicked() {
                self.ask_for_lut(frame);
            }
        });
        if let Some(problem) = problem {
            ui.colored_label(now().red, problem);
        }
        if self.settings.lut.is_some() {
            if let Some(value) = percent("Strength", self.settings.lut_strength, 0.0, 1.0, None).show(ui) {
                self.settings.lut_strength = value;
            }
        } else if luts.is_empty() {
            caption(ui, "Or drop a .cube file on this window.");
        }
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(4.0);

        let blue_amber = [Color32::from_rgb(74, 144, 226), Color32::from_rgb(235, 160, 50)];
        let green_magenta = [Color32::from_rgb(70, 170, 90), Color32::from_rgb(200, 80, 180)];
        let grade = &mut self.settings.grade;
        for (label, value, tint) in [
            ("Exposure", &mut grade.exposure, None),
            ("Contrast", &mut grade.contrast, None),
            ("Saturation", &mut grade.saturation, None),
            ("Warmth", &mut grade.temperature, Some(blue_amber)),
            ("Tint", &mut grade.tint, Some(green_magenta)),
        ] {
            if let Some(new) = percent(label, *value, -1.0, 0.0, tint).show(ui) {
                *value = new;
            }
        }
        ui.add_space(4.0);
        let changed = *grade != Grade::default();
        ui.add_enabled_ui(changed, |ui| {
            let width = ui.available_width();
            if button(ui, "Reset colour", width, false).clicked() {
                self.settings.grade = Grade::default();
            }
        });
    }

    /// The dialog blocks its thread until the user is done.
    fn ask_for_lut(&self, frame: &eframe::Frame) {
        let dialog = rfd::FileDialog::new().set_title("Add a LUT").add_filter("LUT (.cube)", &["cube"]).set_parent(frame);
        let remote = self.remote.clone();
        std::thread::spawn(move || {
            if let Some(path) = dialog.pick_file() {
                remote.import(&path);
            }
        });
    }

    fn camera_page(&mut self, ui: &mut Ui, state: Option<&State>) {
        const CONTROL: f32 = 196.0;
        ui.spacing_mut().item_spacing.y = 10.0;
        let settings = &mut self.settings;
        row(ui, "Camera", |ui| {
            let cameras = state.map_or(&[] as &[_], |s| s.cameras.as_slice());
            let chosen = &mut settings.camera;
            let name = match &*chosen {
                None => "Automatic",
                Some(id) => cameras.iter().find(|c| c.id == *id).map_or("Unplugged camera", |c| c.name.as_str()),
            };
            ComboBox::from_id_salt("camera").width(CONTROL).truncate().selected_text(name).show_ui(ui, |ui| {
                ui.selectable_value(chosen, None, "Automatic");
                for camera in cameras {
                    ui.selectable_value(chosen, Some(camera.id.clone()), &camera.name);
                }
            });
        });
        row(ui, "Quality", |ui| {
            segmented(ui, "quality", CONTROL, &mut settings.source, &[(SourceMode::Hd1080, "1080p"), (SourceMode::Uhd4k, "4K")]);
        });
        row(ui, "Mirror picture", |ui| switch(ui, "Mirror picture", &mut settings.mirror));
        caption(ui, "4K films in 4K and sends 1080p, so a zoomed picture stays sharp.");
    }

    fn app_page(&mut self, ui: &mut Ui) {
        const WIDE: f32 = 196.0;
        ui.spacing_mut().item_spacing.y = 10.0;
        row(ui, "Appearance", |ui| {
            let choices = [(Appearance::Auto, "Auto"), (Appearance::Light, "Light"), (Appearance::Dark, "Dark")];
            segmented(ui, "appearance", WIDE, &mut self.settings.appearance, &choices);
        });
        row(ui, "Closing the window", |ui| {
            let choices = [(OnClose::Ask, "Ask me"), (OnClose::KeepInTray, "Keep in tray"), (OnClose::Quit, "Quit RustCam")];
            let name = choices.iter().find(|(value, _)| *value == self.settings.on_close).map_or("", |(_, name)| name);
            ComboBox::from_id_salt("on-close").width(WIDE).selected_text(name).show_ui(ui, |ui| {
                for (value, name) in choices {
                    ui.selectable_value(&mut self.settings.on_close, value, name);
                }
            });
        });
        ui.separator();
        let step = self.updater.step();
        row(ui, concat!("Version ", env!("CARGO_PKG_VERSION")), |ui| {
            let (words, usable) = match &step {
                Step::Idle | Step::Current | Step::Failed(_) => ("Check for updates".to_owned(), true),
                Step::Checking => ("Checking".to_owned(), false),
                Step::Found(release) => (format!("Update to {}", release.version), true),
                Step::Loading(part) => (format!("Downloading {:.0}%", part * 100.0), false),
                Step::Installing => ("Installing".to_owned(), false),
            };
            // The installer closes this window, and a recording must not end by surprise.
            ui.add_enabled_ui(usable && !self.busy, |ui| {
                if button(ui, &words, WIDE, matches!(step, Step::Found(_))).clicked() {
                    self.updater.go();
                }
            });
        });
        match &step {
            Step::Current => caption(ui, "You have the newest version."),
            Step::Found(_) => caption(ui, "RustCam closes, updates and opens again. Windows asks for permission."),
            Step::Failed(why) => {
                ui.colored_label(now().red, why);
            }
            _ => caption(ui, "Updates come from GitHub."),
        }
    }

    // ------------------------------------------------------------- closing
    /// The X asks once: stay in the tray or quit. Without a running app there is nothing to ask.
    fn close_request(&mut self, ctx: &Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        // The X during a recording means "I am done": the file is saved first and nothing is asked.
        if self.busy {
            self.stage.as_mut().into_iter().for_each(|stage| stage.finish());
            if self.settings.on_close == OnClose::Quit {
                Remote::quit_app(self.settings.clone());
            }
            return;
        }
        if matches!(self.remote.view().link, Link::Online(_)) {
            match self.settings.on_close {
                OnClose::KeepInTray => {}
                OnClose::Quit => Remote::quit_app(self.settings.clone()),
                OnClose::Ask => {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    // The question needs a window that can be seen.
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    if self.closing.is_none() {
                        place(ctx, Id::unique("close-fade"), 0.0);
                    }
                    self.closing = Some(false);
                }
            }
        }
    }

    fn close_question(&mut self, ctx: &Context) {
        let Some(mut remember) = self.closing else { return };
        let shown = spring(ctx, Id::unique("close-fade"), 1.0, PRESS * 1.4);
        let mut answer = None;
        let face = Frame::popup(&ctx.global_style()).inner_margin(18).corner_radius(14);
        let modal = Modal::new(Id::unique("close")).frame(face).show(ctx, |ui| {
            ui.set_opacity(shown);
            ui.set_width(268.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.heading("Keep RustCam in the tray?");
            ui.label("In the tray it stays ready for your calls. If you quit, apps lose the RustCam camera.");
            ui.add_space(2.0);
            row(ui, "Remember my choice", |ui| switch(ui, "Remember my choice", &mut remember));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 8.0) / 2.0;
                if button(ui, "Quit", width, false).clicked() {
                    answer = Some(OnClose::Quit);
                }
                if button(ui, "Keep in tray", width, true).clicked() || ui.input(|i| i.key_pressed(eframe::egui::Key::Enter)) {
                    answer = Some(OnClose::KeepInTray);
                }
            });
        });
        self.closing = (!modal.should_close()).then_some(remember);
        let Some(answer) = answer else { return };
        if remember {
            self.settings.on_close = answer;
        }
        if answer == OnClose::Quit {
            Remote::quit_app(self.settings.clone());
        } else if remember {
            Remote::save(self.settings.clone());
        }
        // Past the question, so the next close request must not ask again.
        std::process::exit(0);
    }
}

// ------------------------------------------------------------------ pieces
/// Words on the left, the control at the right edge.
fn row(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

fn percent(label: &str, value: f32, low: f32, neutral: f32, tint: Option<[Color32; 2]>) -> Slider<'_> {
    Slider { label, value, range: low..=1.0, neutral, step: 0.01, number: (0, "", 100.0), tint }
}

/// Covers the window while a file hangs over it.
fn drop_hint(ui: &Ui) {
    let over = ui.input(|i| !i.raw.hovered_files.is_empty());
    let shown = spring(ui.ctx(), Id::unique("drop"), over as u8 as f32, PRESS);
    if shown == 0.0 {
        return;
    }
    let window = ui.ctx().content_rect();
    let painter = ui.ctx().layer_painter(LayerId::new(Order::Foreground, Id::unique("drop-hint")));
    painter.rect_filled(window, CornerRadius::ZERO, now().window.gamma_multiply(0.94 * shown));
    painter.rect_stroke(window.shrink(10.0), CornerRadius::same(14), Stroke::new(2.0, BLUE.gamma_multiply(shown)), StrokeKind::Inside);
    let ink = now().text.gamma_multiply(shown);
    painter.text(window.center() + vec2(0.0, 0.0), Align2::CENTER_CENTER, "Drop to add this LUT", TextStyle::Heading.resolve(ui.style()), ink);
}

fn lut_name(file: &str) -> String {
    Path::new(file).file_stem().map_or_else(|| file.to_owned(), |stem| stem.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lut_names_lose_only_the_extension() {
        assert_eq!(lut_name("DLogM to Rec.709.cube"), "DLogM to Rec.709");
    }
}
