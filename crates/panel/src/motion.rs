//! [INPUT]: depends on egui's per-window memory and frame time; depends on the Windows "Animation effects" switch
//! [OUTPUT]: provides spring, place, PRESS, MOVE and redraw
//! [POS]: the only source of motion; widgets.rs, picture.rs and app.rs ask it for in-between values, preview.rs and remote.rs for a new pass
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use eframe::egui::{Context, Id};
use std::f32::consts::TAU;
use std::sync::OnceLock;
use std::time::Duration;
use windows::core::BOOL;
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};

/// Seconds until a press or hover has settled.
pub const PRESS: f32 = 0.16;
/// Seconds until something that changes place has settled.
pub const MOVE: f32 = 0.28;
/// Below this distance nobody sees a difference, in pixels as well as in 0..1.
const REST: f32 = 0.002;

#[derive(Clone, Copy)]
struct Spring {
    value: f32,
    speed: f32,
    target: f32,
}

impl Spring {
    fn still(at: f32) -> Self {
        Self { value: at, speed: 0.0, target: at }
    }

    /// Exact step of a critically damped spring: no bounce, and a new target keeps the speed,
    /// so an interrupted move bends instead of restarting.
    fn step(self, target: f32, duration: f32, dt: f32) -> Self {
        let pull = TAU / duration;
        let away = self.value - target;
        let drift = self.speed + pull * away;
        let decay = (-pull * dt).exp();
        let next = Self { value: target + (away + drift * dt) * decay, speed: (self.speed - pull * drift * dt) * decay, target };
        if (next.value - target).abs() < REST && next.speed.abs() < REST * pull { Self::still(target) } else { next }
    }
}

/// The value on its way to `target`. Keeps the window drawing only until it arrives.
pub fn spring(ctx: &Context, id: Id, target: f32, duration: f32) -> f32 {
    let old = ctx.data(|d| d.get_temp::<Spring>(id)).unwrap_or(Spring::still(target));
    if old.value == target && old.speed == 0.0 && old.target == target {
        place(ctx, id, target);
        return target;
    }
    // A spring that was at rest starts now, however long ago the last frame was.
    let dt = if old.value == old.target { 1.0 / 60.0 } else { ctx.input(|i| i.stable_dt).min(0.05) };
    let new = if animations_on() { old.step(target, duration, dt) } else { Spring::still(target) };
    ctx.data_mut(|d| d.insert_temp(id, new));
    if new.value != target {
        ctx.request_repaint();
    }
    new.value
}

/// Sets the value without motion: what a finger holds follows it exactly.
pub fn place(ctx: &Context, id: Id, value: f32) {
    ctx.data_mut(|d| d.insert_temp(id, Spring::still(value)));
}

/// Draws the window one more time; works from any thread. `Context::request_repaint` draws it
/// twice, because egui answers a request without a delay with two passes.
pub fn redraw(ctx: &Context) {
    ctx.request_repaint_after(Duration::from_nanos(1));
}

/// Settings > Accessibility > Visual effects > Animation effects, read once per window.
fn animations_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let mut on = BOOL(1);
        let out = Some((&raw mut on).cast());
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, out, Default::default()) }.is_err() || on.as_bool()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_arrives_without_bounce_and_stops() {
        let mut spring = Spring::still(0.0);
        let mut steps = 0;
        while spring.value != 1.0 {
            let next = spring.step(1.0, MOVE, 1.0 / 60.0);
            assert!(next.value >= spring.value && next.value <= 1.0, "{} after {}", next.value, spring.value);
            spring = next;
            steps += 1;
            assert!(steps < 60, "still moving after a second");
        }
    }

    #[test]
    fn a_new_target_keeps_the_speed() {
        let moving = Spring::still(0.0).step(1.0, MOVE, 0.05);
        let turned = moving.step(0.0, MOVE, 0.001);
        assert!(moving.speed > 0.0 && turned.speed > 0.0, "it bends instead of snapping back");
    }

    #[test]
    fn long_frames_stay_stable() {
        let spring = Spring::still(0.0).step(1.0, PRESS, 0.05);
        assert!((0.0..=1.0).contains(&spring.value));
    }
}
