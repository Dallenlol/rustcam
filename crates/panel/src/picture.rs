//! [INPUT]: depends on Feed from preview.rs, Gimbal from gimbal.rs, Notice from notice.rs, motion.rs and theme.rs
//! [OUTPUT]: provides Picture; provides controls, which lays the same status, gestures and zoom steps over the picture of the recorder
//! [POS]: the live picture at the top of the window; it is also the most direct gimbal control: drag to aim, scroll or tap to zoom. Its Record button makes the window big
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::gimbal::Gimbal;
use crate::motion::{spring, MOVE, PRESS};
use crate::notice::{Notice, Tone};
use crate::preview::Feed;
use crate::remote::Remote;
use crate::sight::Sight;
use crate::theme::{body, semibold, small, BLUE, DARK, DIM, PICTURE, YELLOW};
use eframe::egui::{
    pos2, vec2, Align2, Color32, Context, CornerRadius, CursorIcon, Id, Image, Label, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, WidgetInfo, Role,
};
use rustcam_proto::Axis;

const ROUND: u8 = 12;
const ZOOMS: [f32; 4] = [1.0, 2.0, 3.0, 4.0];

pub struct Picture {
    feed: Feed,
    texture: Option<TextureHandle>,
}

impl Picture {
    pub fn new(ctx: &Context, sight: Sight) -> Self {
        Self { feed: Feed::start(ctx.clone(), sight), texture: None }
    }

    /// True when the user clicks Record, which shows only with a `recorder`.
    #[allow(clippy::too_many_arguments)]
    pub fn show(&mut self, ui: &mut Ui, notice: &Notice, gimbal: &mut Gimbal, remote: &Remote, mirror: bool, height: f32, recorder: bool) -> bool {
        let live = notice.tone == Tone::Good;
        if let Some(image) = self.feed.take() {
            match &mut self.texture {
                // Same size: only the pixels go to the graphics card, its memory stays.
                Some(texture) if texture.resolution() == image.resolution() => texture.set_partial([0, 0], image, TextureOptions::LINEAR),
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => self.texture = Some(ui.ctx().load_texture("preview", image, TextureOptions::LINEAR)),
            }
        }

        let room = ui.available_width();
        let size = vec2(room, (room * 9.0 / 16.0).min(height));
        let can_aim = live && gimbal.can_aim();
        let (rect, response) = ui.allocate_exact_size(size, if can_aim { Sense::click_and_drag() } else { Sense::hover() });
        let shown = Rect::from_center_size(rect.center(), vec2(16.0, 9.0) * (rect.width() / 16.0).min(rect.height() / 9.0));
        self.feed.set_width(shown.width() * ui.pixels_per_point());

        // ------------------------------------------------------- picture
        // The picture fades in when it starts and out when it is lost, instead of cutting.
        let seen = spring(ui.ctx(), response.id.with("seen"), (live && self.texture.is_some()) as u8 as f32, MOVE);
        ui.painter().rect_filled(rect, CornerRadius::same(ROUND), PICTURE);
        if let Some(texture) = self.texture.as_ref().filter(|_| seen > 0.0) {
            Image::new((texture.id(), shown.size()))
                .corner_radius(ROUND)
                .tint(Color32::WHITE.gamma_multiply(seen))
                .paint_at(ui, shown);
        } else if !live {
            self.texture = None;
        }
        if !live {
            ui.scope(|ui| {
                ui.set_opacity(1.0 - seen);
                let text = Label::new(RichText::new(&notice.hint).font(body()).color(DARK.weak)).wrap().halign(eframe::egui::Align::Center);
                ui.place(rect.shrink2(vec2(44.0, 24.0)), text);
            });
        }
        // A hairline keeps a dark picture from melting into the window.
        ui.painter().rect_stroke(rect, CornerRadius::same(ROUND), Stroke::new(1.0, Color32::from_white_alpha(18)), StrokeKind::Inside);
        status(ui, rect, notice);
        if can_aim {
            gestures(ui, rect, shown.width(), &response, gimbal, remote, mirror);
        }
        if live {
            zoom_chips(ui, rect, gimbal, remote);
        }
        recorder && record_chip(ui, rect)
    }
}

/// Everything the small picture can do, for a picture that the recorder draws. `width` is the
/// width of the whole camera picture on the screen.
#[allow(clippy::too_many_arguments)]
pub fn controls(ui: &mut Ui, rect: Rect, width: f32, live: bool, notice: &Notice, gimbal: &mut Gimbal, remote: &Remote, mirror: bool) {
    status(ui, rect, notice);
    if live && gimbal.can_aim() {
        let response = ui.interact(rect, Id::unique("aim"), Sense::click_and_drag());
        gestures(ui, rect, width, &response, gimbal, remote, mirror);
    }
    if live {
        zoom_chips(ui, rect, gimbal, remote);
    }
}

#[allow(clippy::too_many_arguments)]
fn gestures(ui: &Ui, rect: Rect, width: f32, response: &Response, gimbal: &mut Gimbal, remote: &Remote, mirror: bool) {
    response.widget_info(|| WidgetInfo::labeled(Role::Application, true, "Camera picture. Drag to aim, scroll to zoom."));
    if response.drag_started() {
        gimbal.start_drag();
    }
    if let Some(way) = response.total_drag_delta() {
        gimbal.drag(remote, way, width, mirror);
    }
    let scroll = ui.input(|i| i.smooth_scroll_delta().y);
    if response.hovered() && scroll != 0.0 {
        gimbal.zoom_to(remote, gimbal.zoom() * (scroll * 0.004).exp());
    }
    if response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    let hold = spring(ui.ctx(), response.id.with("hold"), response.dragged() as u8 as f32, PRESS);
    if hold > 0.0 {
        // A cross marks the spot the camera points at while it turns.
        let ink = Stroke::new(1.5, Color32::WHITE.gamma_multiply(hold * 0.8));
        let c = rect.center();
        ui.painter().line_segment([c - vec2(9.0, 0.0), c + vec2(9.0, 0.0)], ink);
        ui.painter().line_segment([c - vec2(0.0, 9.0), c + vec2(0.0, 9.0)], ink);
    }
}

/// A dark capsule in the corner: a coloured dot and a few words.
fn status(ui: &mut Ui, rect: Rect, notice: &Notice) {
    let colour = match notice.tone {
        Tone::Good => DARK.green,
        Tone::Waiting => DARK.weak,
        Tone::Trouble => DARK.orange,
    };
    let text = ui.painter().layout_no_wrap(notice.short.clone(), small(), DARK.text);
    let width = spring(ui.ctx(), Id::unique("status"), text.size().x + 28.0, MOVE);
    let pill = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(width, 22.0));
    let painter = ui.painter().with_clip_rect(pill);
    painter.rect_filled(pill, CornerRadius::same(11), DIM);
    painter.circle_filled(pos2(pill.left() + 11.0, pill.center().y), 3.5, colour);
    painter.galley(pos2(pill.left() + 19.0, pill.center().y - text.size().y / 2.0), text, DARK.text);
}

/// Bottom right corner of the picture, level with the zoom steps. True on a click.
fn record_chip(ui: &mut Ui, rect: Rect) -> bool {
    let chip = Rect::from_min_size(rect.max - vec2(82.0, 41.0), vec2(72.0, 28.0));
    let response = ui.interact(chip, Id::unique("record"), Sense::click()).on_hover_text("Makes the window big for recording");
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Record"));
    let lit = spring(ui.ctx(), response.id.with("lit"), response.hovered() as u8 as f32, PRESS);
    let press = spring(ui.ctx(), response.id.with("press"), response.is_pointer_button_down_on() as u8 as f32, PRESS);
    let painter = ui.painter();
    painter.rect_filled(chip.shrink(press), CornerRadius::same(14), DIM.lerp_to_gamma(DARK.control, lit));
    painter.circle_filled(pos2(chip.left() + 13.0, chip.center().y), 4.5, DARK.red);
    painter.text(pos2(chip.left() + 23.0, chip.center().y), Align2::LEFT_CENTER, "Record", small(), DARK.text);
    if response.has_focus() {
        painter.rect_stroke(chip, CornerRadius::same(14), Stroke::new(2.0, BLUE), StrokeKind::Outside);
    }
    response.clicked()
}

/// Zoom steps on the picture. The active one shows the exact zoom.
fn zoom_chips(ui: &mut Ui, rect: Rect, gimbal: &mut Gimbal, remote: &Remote) {
    let Some(range) = gimbal.range(Axis::Zoom) else { return };
    let (low, high) = (range.min as f32 / 100.0, range.max as f32 / 100.0);
    let steps: Vec<f32> = ZOOMS.into_iter().filter(|z| (low..=high).contains(z)).collect();
    if steps.len() < 2 {
        return;
    }
    const CELL: f32 = 34.0;
    let size = vec2(CELL * steps.len() as f32 + 6.0, 34.0);
    let bar = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 27.0), size);
    let cell = |i: f32| pos2(bar.left() + 3.0 + CELL * (i + 0.5), bar.center().y);
    let spot = |i: usize| Rect::from_center_size(cell(i as f32), Vec2::splat(CELL));
    // Clicks first, so that this very pass already draws their result.
    let chips: Vec<Response> = (0..steps.len()).map(|i| ui.interact(spot(i), Id::unique(("zoom", i)), Sense::click())).collect();
    if let Some(i) = chips.iter().position(|chip| chip.clicked()) {
        gimbal.zoom_to(remote, steps[i]);
    }

    let zoom = gimbal.zoom();
    let active = steps.iter().rposition(|&z| zoom >= z - 0.005).unwrap_or(0);
    ui.painter().rect_filled(bar, CornerRadius::same(17), DIM);
    let slide = spring(ui.ctx(), Id::unique("zoom"), active as f32, MOVE);
    ui.painter().circle_filled(cell(slide), 14.0, Color32::from_black_alpha(130));
    for (i, (step, chip)) in steps.iter().zip(&chips).enumerate() {
        chip.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, i == active, format!("Zoom {step:.0}x")));
        let on = i == active;
        let text = match (on, (zoom - step).abs() < 0.05) {
            (true, false) => format!("{zoom:.1}\u{d7}"),
            (true, true) => format!("{step:.0}\u{d7}"),
            _ => format!("{step:.0}"),
        };
        let lit = spring(ui.ctx(), chip.id.with("lit"), chip.hovered() as u8 as f32, PRESS);
        let ink = if on { YELLOW } else { DARK.text.gamma_multiply(0.8 + 0.2 * lit) };
        ui.painter().text(chip.rect.center(), Align2::CENTER_CENTER, text, semibold(12.5), ink);
        if chip.has_focus() {
            ui.painter().circle_stroke(chip.rect.center(), 15.0, Stroke::new(2.0, BLUE));
        }
    }
}
