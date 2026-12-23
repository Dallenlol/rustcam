//! [INPUT]: depends on theme.rs for colours and type, motion.rs for in-between values; depends on egui for input and painting
//! [OUTPUT]: provides button, segmented, switch, Slider, stick, card, tall_card, note, caption, placeholder and the pieces they share: focus_ring, knob_shadow, gradient
//! [POS]: the controls of the window, drawn here so that all of them move and focus the same way
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::motion::{place, spring, MOVE, PRESS};
use crate::theme::{body, now, semibold, small, BLUE, BLUE_FILL};
use eframe::egui::{
    lerp, pos2, vec2, Align, Align2, Color32, CornerRadius, DragValue, EventFilter, Frame, Id, Key, Label, Margin, Mesh, Painter, Rect, Response,
    RichText, Sense, Shadow, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, Role,
};
use std::ops::RangeInclusive;

/// Radius of a slider's knob.
pub const KNOB: f32 = 8.0;
/// Room for the words left of a slider.
pub const LABEL: f32 = 84.0;

/// The keyboard focus mark around a control.
pub fn focus_ring(painter: &Painter, rect: Rect, radius: u8) {
    painter.rect_stroke(rect.expand(2.0), CornerRadius::same(radius + 2), Stroke::new(2.0, BLUE), StrokeKind::Outside);
}

pub fn knob_shadow(painter: &Painter, center: eframe::egui::Pos2, radius: f32) {
    let shadow = Shadow { offset: [0, 1], blur: 4, spread: 0, color: Color32::from_black_alpha(90) };
    painter.add(shadow.as_shape(Rect::from_center_size(center, Vec2::splat(radius * 2.0)), CornerRadius::same(radius as u8)));
}

/// A group of rows on a lighter surface.
pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    tall_card(ui, 0.0, content)
}

/// A card that is at least `height` high, so a short page ends where a long one does.
pub fn tall_card<R>(ui: &mut Ui, height: f32, content: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = Margin::symmetric(14, 12);
    Frame::new()
        .fill(now().card)
        .corner_radius(12)
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Rounded down: half a pixel too much would bring up the scroll bar.
            ui.set_min_height((height - margin.sum().y).floor().max(0.0));
            content(ui)
        })
        .inner
}

// ------------------------------------------------------------------ button
pub fn button(ui: &mut Ui, text: &str, width: f32, primary: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    let hover = spring(ui.ctx(), response.id.with("hover"), response.hovered() as u8 as f32, PRESS);
    let press = spring(ui.ctx(), response.id.with("press"), response.is_pointer_button_down_on() as u8 as f32, PRESS);
    let (rest, lit) = if primary { (BLUE_FILL, BLUE_FILL.lerp_to_gamma(Color32::WHITE, 0.08)) } else { (now().control, now().hover) };
    let fill = rest.lerp_to_gamma(lit, hover).lerp_to_gamma(Color32::BLACK, press * 0.18);
    let painter = ui.painter();
    let face = rect.shrink2(vec2(rect.width() * 0.012, rect.height() * 0.03) * press);
    painter.rect_filled(face, CornerRadius::same(7), fill);
    let ink = if primary { Color32::WHITE } else { now().text };
    painter.text(rect.center(), Align2::CENTER_CENTER, text, body(), ink);
    if response.has_focus() {
        focus_ring(painter, rect, 7);
    }
    response
}

// --------------------------------------------------------------- segmented
/// One choice out of a few; the marker slides to it.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, salt: &str, width: f32, chosen: &mut T, options: &[(T, &str)]) {
    let (track, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let id = ui.scope_id().with(salt);
    let cell = track.width() / options.len() as f32;
    let cell_rect = |i: f32| Rect::from_min_size(track.min + vec2(cell * i, 0.0), vec2(cell, track.height()));
    let responses: Vec<Response> = options
        .iter()
        .enumerate()
        .map(|(i, (value, text))| {
            let response = ui.interact(cell_rect(i as f32), id.with(i), Sense::click());
            if response.clicked() {
                *chosen = *value;
            }
            let on = *chosen == *value;
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, *text));
            response
        })
        .collect();

    let at = options.iter().position(|(value, _)| value == chosen).unwrap_or(0);
    let slide = spring(ui.ctx(), id, at as f32, MOVE);
    let painter = ui.painter();
    painter.rect_filled(track, CornerRadius::same(8), now().control.gamma_multiply(0.75));
    let marker = cell_rect(slide).shrink(2.0);
    let shadow = Shadow { offset: [0, 1], blur: 5, spread: 0, color: Color32::from_black_alpha(80) };
    painter.add(shadow.as_shape(marker, CornerRadius::same(6)));
    painter.rect_filled(marker, CornerRadius::same(6), now().thumb);
    for (i, (response, (_, text))) in responses.iter().zip(options).enumerate() {
        let near = (1.0 - (slide - i as f32).abs()).clamp(0.0, 1.0);
        let ink = if response.hovered() { now().text } else { now().weak.lerp_to_gamma(now().text, near) };
        painter.text(response.rect.center(), Align2::CENTER_CENTER, text, if i == at { semibold(13.0) } else { body() }, ink);
        if response.has_focus() {
            focus_ring(painter, response.rect.shrink(2.0), 6);
        }
    }
}

// ------------------------------------------------------------------ switch
/// On and off differ by knob position as well as colour.
pub fn switch(ui: &mut Ui, label: &str, on: &mut bool) {
    const TRACK: Vec2 = vec2(38.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(TRACK, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let state = *on;
    response.widget_info(|| WidgetInfo::selected(Role::Switch, true, state, label));
    let slide = spring(ui.ctx(), response.id, state as u8 as f32, MOVE);
    let press = spring(ui.ctx(), response.id.with("press"), response.is_pointer_button_down_on() as u8 as f32, PRESS);
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(11), now().rail.lerp_to_gamma(now().green, slide));
    // The knob stretches towards the middle while it is held.
    let reach = 4.0 * press;
    let left = lerp((rect.left() + 2.0)..=(rect.right() - 20.0 - reach), slide);
    let knob = Rect::from_min_size(pos2(left, rect.top() + 2.0), vec2(18.0 + reach, 18.0));
    knob_shadow(painter, knob.center(), 9.0);
    painter.rect_filled(knob, CornerRadius::same(9), Color32::WHITE);
    if response.has_focus() {
        focus_ring(painter, rect, 11);
    }
}

// ------------------------------------------------------------------ slider
pub struct Slider<'a> {
    pub label: &'a str,
    pub value: f32,
    pub range: RangeInclusive<f32>,
    /// Double-click goes here. The fill starts here too when it lies inside the range.
    pub neutral: f32,
    pub step: f32,
    /// Number field: decimals, unit and the factor between value and number.
    pub number: (usize, &'static str, f32),
    /// Rail colours from low to high, for scales that are colours themselves.
    pub tint: Option<[Color32; 2]>,
}

impl Slider<'_> {
    /// Returns the new value when the user changed it.
    pub fn show(self, ui: &mut Ui) -> Option<f32> {
        let (low, high) = (*self.range.start(), *self.range.end());
        let span = (high - low).max(f32::EPSILON);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let hit = Rect::from_x_y_ranges((row.left() + LABEL)..=(row.right() - 62.0), row.y_range());
        let track = hit.x_range().shrink(KNOB);
        let id = ui.make_persistent_id(self.label);
        let response = ui.interact(hit, id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::slider(true, self.value as f64, self.label));

        // ---------------------------------------------------------- input
        let mut value = self.value;
        if let Some(pointer) = response.interact_pointer_pos() {
            let t = ((pointer.x - track.min) / track.span()).clamp(0.0, 1.0);
            value = ((low + t * span) / self.step).round() * self.step;
        }
        if response.has_focus() {
            // Left and right belong to the slider; up, down and Tab still move the focus.
            let keep = EventFilter { horizontal_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, keep));
            let steps = ui.input(|i| i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32);
            value += steps * self.step;
        }
        if response.double_clicked() {
            value = self.neutral;
        }
        let (decimals, unit, factor) = self.number;
        let mut number = value * factor;
        let field = Rect::from_x_y_ranges((row.right() - 54.0)..=row.right(), row.y_range().shrink(1.0));
        let typed = DragValue::new(&mut number).speed(self.step * factor).fixed_decimals(decimals).suffix(unit);
        let entry = ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = field.height();
            ui.spacing_mut().button_padding.y = 0.0;
            ui.put(field, typed).labelled_by(response.id)
        });
        if entry.inner.on_hover_text("Click to type a number").changed() {
            value = number / factor;
        }
        // Only an edit is clamped: a value that arrives out of range is not the user's change.
        if value != self.value {
            value = value.max(low).min(high);
        }

        // ---------------------------------------------------------- paint
        let y = row.center().y;
        let part = ((value - low) / span).clamp(0.0, 1.0);
        let glide = id.with("glide");
        if response.dragged() {
            place(ui.ctx(), glide, part);
        }
        let x_of = |t: f32| lerp(track.min..=track.max, t);
        let at = x_of(spring(ui.ctx(), glide, part, MOVE));
        let grip = response.hovered() || response.is_pointer_button_down_on();
        let grown = spring(ui.ctx(), id.with("grip"), grip as u8 as f32, PRESS);
        let painter = ui.painter();
        painter.text(pos2(row.left(), y), Align2::LEFT_CENTER, self.label, body(), now().text);

        let bar = |from: f32, to: f32| Rect::from_x_y_ranges(from.min(to)..=from.max(to), (y - 2.0)..=(y + 2.0));
        let whole = bar(track.min - KNOB / 2.0, track.max + KNOB / 2.0);
        let two_sided = self.neutral > low && self.neutral < high;
        let origin = if two_sided { x_of((self.neutral - low) / span) } else { whole.left() };
        match self.tint {
            Some([from, to]) => {
                painter.add(gradient(whole, from, to));
            }
            None => {
                painter.rect_filled(whole, 2.0, now().rail);
                painter.rect_filled(bar(origin, at), 2.0, BLUE);
            }
        }
        if two_sided {
            painter.vline(origin, (y - 5.0)..=(y + 5.0), Stroke::new(1.0, now().weak));
        }
        let knob = pos2(at, y);
        knob_shadow(painter, knob, KNOB + grown);
        painter.circle_filled(knob, KNOB + grown, Color32::WHITE);
        if response.has_focus() {
            painter.circle_stroke(knob, KNOB + 3.0, Stroke::new(2.0, BLUE));
        }
        (value != self.value).then_some(value)
    }
}

/// A bar that runs from one colour to the other.
pub fn gradient(rect: Rect, from: Color32, to: Color32) -> Shape {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), from);
    mesh.colored_vertex(rect.right_top(), to);
    mesh.colored_vertex(rect.left_bottom(), from);
    mesh.colored_vertex(rect.right_bottom(), to);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    Shape::mesh(mesh)
}

// ------------------------------------------------------------------- stick
/// What the user does with the stick right now.
pub enum Push {
    /// Held this far out, each axis -1..=1: the further, the faster.
    Hold(Vec2),
    /// Single steps from the arrow keys.
    Step(Vec2),
    Centre,
}

/// A joystick: hold it to one side to turn the camera, let go to stop. Double-click centres.
pub fn stick(ui: &mut Ui, side: f32) -> Option<Push> {
    const CAP: f32 = 21.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Application, enabled, "Aim the camera. Use the arrow keys."));
    let reach = side / 2.0 - CAP - 5.0;
    let held = response.is_pointer_button_down_on().then(|| response.interact_pointer_pos()).flatten();
    let lean = held.map(|at| {
        let out = (at - rect.center()) / reach;
        out / out.length().max(1.0)
    });

    // ------------------------------------------------------------- paint
    let ids: [Id; 2] = [response.id.with("x"), response.id.with("y")];
    let at = match lean {
        Some(lean) => {
            place(ui.ctx(), ids[0], lean.x);
            place(ui.ctx(), ids[1], lean.y);
            lean
        }
        None => vec2(spring(ui.ctx(), ids[0], 0.0, MOVE), spring(ui.ctx(), ids[1], 0.0, MOVE)),
    };
    let lit = spring(ui.ctx(), response.id.with("lit"), (response.hovered() || held.is_some()) as u8 as f32, PRESS);
    let painter = ui.painter();
    painter.circle_filled(rect.center(), side / 2.0, now().window);
    for way in [vec2(0.0, -1.0), vec2(1.0, 0.0), vec2(0.0, 1.0), vec2(-1.0, 0.0)] {
        // The arrow on the side it leans to lights up.
        let towards = at.dot(way).clamp(0.0, 1.0);
        let tip = rect.center() + way * (side / 2.0 - 9.0);
        let wing = vec2(-way.y, way.x) * 5.0;
        let back = way * 4.5;
        let ink = Stroke::new(1.8, now().rail.lerp_to_gamma(now().text, towards.max(lit * 0.4)));
        painter.line(vec![tip - back + wing, tip, tip - back - wing], ink);
    }
    let cap = rect.center() + at * reach;
    knob_shadow(painter, cap, CAP);
    painter.circle_filled(cap, CAP, now().thumb.lerp_to_gamma(now().text, lit * 0.25 + if held.is_some() { 0.3 } else { 0.0 }));
    if response.has_focus() {
        painter.circle_stroke(rect.center(), side / 2.0 + 2.0, Stroke::new(2.0, BLUE));
    }

    // ------------------------------------------------------------- input
    if response.double_clicked() {
        return Some(Push::Centre);
    }
    if let Some(lean) = lean {
        return Some(Push::Hold(lean));
    }
    if response.has_focus() {
        let keep = EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, keep));
        let presses = |key: Key| ui.input(|i| i.num_presses(key)) as f32;
        let step = vec2(presses(Key::ArrowRight) - presses(Key::ArrowLeft), presses(Key::ArrowDown) - presses(Key::ArrowUp));
        return (step != Vec2::ZERO).then_some(Push::Step(step));
    }
    None
}

/// One quiet line about trouble. A click opens the full explanation under it.
pub fn note(ui: &mut Ui, title: &str, detail: &str, open: &mut bool) {
    const ROW: f32 = 32.0;
    const INDENT: f32 = 26.0;
    let corner = ui.available_rect_before_wrap().min;
    let width = ui.available_width();
    let row = Rect::from_min_size(corner, vec2(width, ROW));
    let response = ui.interact(row, ui.make_persistent_id(title), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{title}. {detail}")));
    if response.clicked() {
        *open = !*open;
    }
    let shown = spring(ui.ctx(), response.id, *open as u8 as f32, MOVE);
    let lit = spring(ui.ctx(), response.id.with("lit"), response.hovered() as u8 as f32, PRESS);
    let text = ui.painter().layout(detail.to_owned(), small(), Color32::PLACEHOLDER, width - 2.0 * INDENT);
    let (_, face) = ui.allocate_space(vec2(width, ROW + shown * (text.size().y + 10.0)));

    let painter = ui.painter();
    painter.rect_filled(face, CornerRadius::same(10), now().card);
    painter.circle_filled(pos2(row.left() + 14.0, row.center().y), 3.5, now().orange);
    painter.text(pos2(row.left() + INDENT, row.center().y), Align2::LEFT_CENTER, title, body(), now().text);
    // Points down while closed and up while open.
    let tip = pos2(row.right() - 17.0, row.center().y);
    let bend = 2.0 - 4.0 * shown;
    let ink = Stroke::new(1.5, now().weak.lerp_to_gamma(now().text, lit));
    painter.line(vec![tip + vec2(-4.0, -bend), tip + vec2(0.0, bend), tip + vec2(4.0, -bend)], ink);
    if shown > 0.0 {
        let at = pos2(row.left() + INDENT, row.bottom() - 2.0);
        painter.with_clip_rect(face).galley(at, text, now().weak.gamma_multiply(shown));
    }
    if response.has_focus() {
        focus_ring(painter, face, 10);
    }
}

/// Quiet explanation under a control.
pub fn caption(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(small()).color(now().weak));
}

/// Says in the middle of an empty card what will appear there.
pub fn placeholder(ui: &mut Ui, text: &str) {
    let label = Label::new(RichText::new(text).font(small()).color(now().weak)).wrap().halign(Align::Center);
    let middle = ui.min_rect().shrink2(vec2(24.0, 0.0));
    ui.place(middle, label);
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{CentralPanel, Context, Event, Modifiers, PointerButton, Pos2, RawInput};

    /// Draws one frame with the pointer at `at`, pressed or not.
    fn frame(ctx: &Context, time: f64, at: Pos2, button: Option<bool>, content: impl FnMut(&mut Ui)) {
        let mut events = vec![Event::PointerMoved(at)];
        if let Some(pressed) = button {
            events.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        }
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 200.0));
        let mut content = content;
        let input = RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            CentralPanel::default().frame(Frame::NONE).show(ui, |ui| content(ui));
        });
        output.textures_delta.clear(); // nothing is drawn here
    }

    #[test]
    fn a_click_picks_the_segment_under_it() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut chosen = 0;
        let at = pos2(250.0, 14.0);
        for (i, button) in [None, Some(true), Some(false), None].into_iter().enumerate() {
            frame(&ctx, i as f64 * 0.05, at, button, |ui| segmented(ui, "s", 300.0, &mut chosen, &[(0, "a"), (1, "b"), (2, "c")]));
        }
        assert_eq!(chosen, 2);
    }

    #[test]
    fn a_note_opens_with_a_click_and_grows_by_its_explanation() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let (mut open, mut height) = (false, 0.0);
        let at = pos2(150.0, 16.0);
        let mut closed = 0.0;
        for i in 0..20 {
            let button = match i {
                1 => Some(true),
                2 => Some(false),
                _ => None,
            };
            frame(&ctx, i as f64 * 0.05, at, button, |ui| {
                let shown = ui.scope(|ui| note(ui, "Title", "What to do about it", &mut open));
                height = shown.response.rect.height();
            });
            if i == 0 {
                closed = height;
            }
        }
        assert!(open);
        assert_eq!(closed, 32.0);
        assert!(height > closed + 10.0, "{height}");
    }

    #[test]
    fn the_stick_pushes_the_way_it_leans_and_stops_when_let_go() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut push = None;
        let (middle, right) = (pos2(50.0, 50.0), pos2(95.0, 50.0));
        for (i, (at, button)) in [(middle, None), (middle, Some(true)), (right, None)].into_iter().enumerate() {
            frame(&ctx, i as f64 * 0.05, at, button, |ui| push = stick(ui, 100.0));
        }
        assert!(matches!(push, Some(Push::Hold(lean)) if lean.x > 0.9 && lean.y.abs() < 0.1));
        frame(&ctx, 0.2, right, Some(false), |ui| push = stick(ui, 100.0));
        frame(&ctx, 0.25, right, None, |ui| push = stick(ui, 100.0));
        assert!(push.is_none());
    }
}
