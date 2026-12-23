//! [INPUT]: depends on Recorder from recorder.rs, MicChoice from mic.rs, Shape from shape.rs, save.rs; depends on theme, widgets and motion from rustcam-panel for the look and on its Stage seam
//! [OUTPUT]: provides Recording, the Stage behind recorder
//! [POS]: what the big window shows: the picture in the chosen shape, one row of controls under it
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::mic::{MicChoice, MicInfo};
use crate::recorder::{Recorder, View};
use crate::save::show_in_folder;
use crate::shape::Shape;
use eframe::egui::{
    lerp, pos2, vec2, Align, Color32, ComboBox, Context, CornerRadius, Id, Image, Label, Layout, Rect, Response,
    RichText, Role, Sense, Stroke, StrokeKind, TextWrapMode, TextureHandle, TextureOptions, Ui, Vec2, WidgetInfo,
};
use rustcam_panel::motion::{spring, MOVE, PRESS};
use rustcam_panel::stage::{Shown, Stage, Wish};
use rustcam_panel::theme::{body, now, semibold, BLUE, DARK, DIM, PICTURE};
use rustcam_panel::widgets::{button, segmented};
use std::time::Duration;

const BUTTON: f32 = 64.0;
const GAP: f32 = 12.0;
const NOTE: f32 = 18.0;
const ROUND: u8 = 12;
/// The level meter moves this often, also when no picture arrives.
const TICK: Duration = Duration::from_millis(50);

pub struct Recording {
    recorder: Recorder,
    shape: Shape,
    mic: MicChoice,
    texture: Option<TextureHandle>,
    /// Width divided by height of the camera picture.
    aspect: f32,
    /// What the meter shows, 0.0..=1.0.
    level: f32,
}

impl Recording {
    pub fn new(ctx: &Context) -> Self {
        Self {
            recorder: Recorder::start(ctx.clone()),
            shape: Shape::Wide,
            mic: MicChoice::default(),
            texture: None,
            aspect: 16.0 / 9.0,
            level: 0.0,
        }
    }
}

impl Stage for Recording {
    fn picture(&mut self, ui: &mut Ui) -> Shown {
        let room = ui.available_size();
        let view = self.recorder.view();
        self.draw(ui, room, &view)
    }

    fn bar_height(&self) -> f32 {
        BUTTON + self.notes().len() as f32 * (NOTE + GAP)
    }

    fn bar(&mut self, ui: &mut Ui, settings: &mut bool) -> Option<Wish> {
        ui.spacing_mut().item_spacing.y = GAP;
        for note in self.notes() {
            let line = Label::new(RichText::new(note.as_str()).color(now().orange)).truncate();
            ui.add_sized([ui.available_width(), NOTE], line).on_hover_text(note);
        }
        let view = self.recorder.view();
        let row = Layout::left_to_right(Align::Center);
        let wish = ui.allocate_ui_with_layout(vec2(ui.available_width(), BUTTON), row, |ui| self.controls(ui, &view, settings)).inner;
        // The level meter also moves while no picture arrives.
        ui.ctx().request_repaint_after(TICK);
        wish
    }

    fn busy(&self) -> bool {
        self.recorder.recording() || self.recorder.view().saving
    }

    fn finish(&mut self) {
        self.recorder.finish();
    }

    fn set_visible(&mut self, visible: bool) {
        self.recorder.set_visible(visible);
    }
}

impl Recording {
    /// What went wrong, for the lines above the row.
    fn notes(&self) -> Vec<String> {
        let mic = self.recorder.mic.view().problem.unwrap_or("").to_owned();
        let done = self.recorder.view().done.map_or(String::new(), |done| done.words);
        [mic, done].into_iter().filter(|words| !words.is_empty()).collect()
    }
}

// ----------------------------------------------------------------- picture
impl Recording {
    /// The whole camera picture is on the graphics card; the shape only chooses which part shows,
    /// so the change from one to the other is a smooth crop.
    fn draw(&mut self, ui: &mut Ui, room: Vec2, view: &View) -> Shown {
        if let Some(image) = self.recorder.take_image() {
            self.aspect = image.width() as f32 / image.height().max(1) as f32;
            match &mut self.texture {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => self.texture = Some(ui.ctx().load_texture("camera", image, TextureOptions::LINEAR)),
            }
        }
        let (area, _) = ui.allocate_exact_size(room, Sense::hover());
        let tall = spring(ui.ctx(), Id::unique("studio-shape"), (self.shape == Shape::Tall) as u8 as f32, MOVE);
        let aspect = lerp((16.0f32 / 9.0)..=(9.0 / 16.0), tall);
        let rect = Rect::from_center_size(area.center(), fit(area.size(), aspect));
        let part = visible_part(self.aspect, aspect);
        self.recorder.set_width(rect.width() / part.width() * ui.pixels_per_point());

        let round = CornerRadius::same(ROUND);
        ui.painter().rect_filled(rect, round, PICTURE);
        if let Some(texture) = &self.texture {
            Image::new((texture.id(), rect.size())).uv(part).corner_radius(ROUND).paint_at(ui, rect);
        }
        // A lost camera leaves its last view, dimmed, with the way out written on it.
        let away = spring(ui.ctx(), Id::unique("studio-away"), !view.live as u8 as f32, MOVE);
        if away > 0.0 {
            ui.painter().rect_filled(rect, round, DIM.gamma_multiply(away));
            let mut words = if view.hint.is_empty() { "Starting".to_owned() } else { view.hint.clone() };
            if view.since.is_some() {
                words += " Sound is still being recorded.";
            }
            let text = Label::new(RichText::new(words).font(body()).color(DARK.text.gamma_multiply(away))).wrap().halign(Align::Center);
            ui.place(rect.shrink2(vec2(24.0, 24.0)), text);
        }
        // A hairline keeps a dark picture from melting into the window.
        ui.painter().rect_stroke(rect, round, Stroke::new(1.0, Color32::from_white_alpha(18)), StrokeKind::Inside);
        Shown { rect, width: rect.width() / part.width(), live: view.live }
    }
}

/// The largest size with this shape that fits into `room`.
fn fit(room: Vec2, aspect: f32) -> Vec2 {
    let width = room.x.min(room.y * aspect);
    vec2(width, width / aspect)
}

/// The centred part of a picture of one shape that fills another, in 0..1 of the picture.
fn visible_part(picture: f32, wanted: f32) -> Rect {
    let size = vec2((wanted / picture).min(1.0), (picture / wanted).min(1.0));
    Rect::from_center_size(pos2(0.5, 0.5), size)
}

// ---------------------------------------------------------------- controls
impl Recording {
    fn controls(&mut self, ui: &mut Ui, view: &View, settings: &mut bool) -> Option<Wish> {
        let mut wish = None;
        let recording = self.recorder.recording();
        let busy = recording || view.saving;
        // One file has one shape.
        ui.add_enabled_ui(!busy, |ui| {
            segmented(ui, "shape", 128.0, &mut self.shape, &[(Shape::Wide, "16:9"), (Shape::Tall, "9:16")]);
        });
        self.recorder.set_shape(self.shape);
        ui.add_space(6.0);
        let mics = self.recorder.mic.view().mics;
        self.microphone(ui, &mics);
        ui.add_space(6.0);
        if button(ui, if *settings { "Hide settings" } else { "Camera settings" }, 128.0, false).clicked() {
            *settings = !*settings;
        }
        ui.add_enabled_ui(!busy, |ui| {
            if button(ui, "Small window", 104.0, false).clicked() {
                wish = Some(Wish::SmallWindow);
            }
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Stopping works always, starting needs a picture.
            let usable = recording || (view.live && !view.saving);
            let pressed = ui.add_enabled_ui(usable, |ui| record_button(ui, recording)).inner;
            if pressed.clicked() {
                self.recorder.record(!recording);
            }
            ui.add_space(6.0);
            if let Some(since) = view.since {
                // Right to left: the time first, then the red dot before it.
                ui.label(RichText::new(clock(since.elapsed())).font(semibold(20.0)).color(now().text));
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 5.0, now().red);
            } else if view.saving {
                ui.label(RichText::new("Saving").color(now().weak));
            } else if let Some(file) = view.done.as_ref().and_then(|done| done.file.as_ref()) {
                if button(ui, "Show in folder", 124.0, false).clicked() {
                    show_in_folder(file);
                }
                if view.done.as_ref().is_some_and(|done| done.words.is_empty()) {
                    ui.label("Saved");
                }
            }
        });
        wish
    }

    fn microphone(&mut self, ui: &mut Ui, mics: &[MicInfo]) {
        let name = match &self.mic {
            MicChoice::Automatic => "Default microphone",
            MicChoice::Off => "No sound",
            MicChoice::Device(id) => mics.iter().find(|m| m.id == *id).map_or("Unplugged microphone", |m| m.name.as_str()),
        };
        let before = self.mic.clone();
        let combo = ComboBox::from_id_salt("mic").width(200.0).truncate().selected_text(name).show_ui(ui, |ui| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
            ui.selectable_value(&mut self.mic, MicChoice::Automatic, "Default microphone");
            for mic in mics {
                ui.selectable_value(&mut self.mic, MicChoice::Device(mic.id.clone()), mic.name.as_str());
            }
            ui.selectable_value(&mut self.mic, MicChoice::Off, "No sound");
        });
        if self.mic != before {
            self.recorder.mic.choose(self.mic.clone());
        }

        // Up at once, down slowly, so that a short word can be seen.
        let fallen = self.level - ui.input(|i| i.stable_dt).min(0.1) * 1.4;
        self.level = loudness(self.recorder.mic.peak()).max(fallen).max(0.0);
        if self.mic == MicChoice::Off {
            return;
        }
        let under = combo.response.rect;
        let rail = Rect::from_min_size(under.left_bottom() + vec2(2.0, 6.0), vec2(under.width() - 4.0, 4.0));
        let bar = Rect::from_min_size(rail.min, vec2(rail.width() * self.level, 4.0));
        ui.painter().rect_filled(rail, CornerRadius::same(2), now().rail);
        // The last 3 dB before the sound breaks up.
        ui.painter().rect_filled(bar, CornerRadius::same(2), if self.level > 0.95 { now().orange } else { now().green });
    }
}

/// A white ring around a red disc, which becomes a square while it records.
fn record_button(ui: &mut Ui, recording: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(BUTTON), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, if recording { "Stop recording" } else { "Record" }));
    let on = spring(ui.ctx(), response.id, recording as u8 as f32, MOVE);
    let lit = spring(ui.ctx(), response.id.with("lit"), response.hovered() as u8 as f32, PRESS);
    let press = spring(ui.ctx(), response.id.with("press"), response.is_pointer_button_down_on() as u8 as f32, PRESS);
    let side: f32 = lerp(48.0f32..=24.0, on) * (1.0 - 0.08 * press);
    let round = (side / 2.0 * lerp(1.0f32..=0.25, on)).round() as u8;
    let painter = ui.painter();
    painter.circle_stroke(rect.center(), 29.0, Stroke::new(3.0, now().text));
    painter.rect_filled(
        Rect::from_center_size(rect.center(), Vec2::splat(side)),
        CornerRadius::same(round),
        now().red.lerp_to_gamma(Color32::WHITE, 0.12 * lit),
    );
    if response.has_focus() {
        painter.circle_stroke(rect.center(), 33.0, Stroke::new(2.0, BLUE));
    }
    response
}

/// 0 is -60 dB and quieter, 1 is the loudest the format can hold.
fn loudness(peak: f32) -> f32 {
    (peak.max(1e-6).log10() / 3.0 + 1.0).clamp(0.0, 1.0)
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_shows_the_same_part_as_the_file() {
        for shape in [Shape::Wide, Shape::Tall] {
            let (across, down) = shape.size();
            for (width, height) in [(1920, 1080), (1080, 1920)] {
                let part = visible_part(width as f32 / height as f32, across as f32 / down as f32);
                let crop = shape.crop(width, height);
                assert!((part.left() * width as f32 - crop.x as f32).abs() <= 2.0, "{part:?} {crop:?}");
                assert!((part.height() * height as f32 - crop.height as f32).abs() <= 2.0, "{part:?} {crop:?}");
            }
        }
    }

    #[test]
    fn the_picture_stays_inside_its_room() {
        assert_eq!(fit(vec2(1600.0, 1000.0), 16.0 / 9.0), vec2(1600.0, 900.0));
        let tall = fit(vec2(1600.0, 960.0), 9.0 / 16.0);
        assert!((tall - vec2(540.0, 960.0)).length() < 0.01);
    }

    #[test]
    fn time_and_loudness() {
        assert_eq!(clock(Duration::from_secs(7)), "0:07");
        assert_eq!(clock(Duration::from_secs(754)), "12:34");
        assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
        assert_eq!((loudness(0.0), loudness(1.0)), (0.0, 1.0));
        assert!((loudness(0.0316) - 0.5).abs() < 0.01, "-30 dB is the middle");
    }
}
