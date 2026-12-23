//! [INPUT]: depends on remote.rs to send Move requests; depends on PtzState for the axis ranges
//! [OUTPUT]: provides Gimbal (the pose the panel shows) and aim, the one place that decides movement signs
//! [POS]: pan, tilt and zoom logic between the gestures in picture.rs, the controls in app.rs and the control pipe
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::remote::Remote;
use eframe::egui::{vec2, Vec2};
use rustcam_proto::{Axis, AxisState, PtzState};
use std::time::{Duration, Instant};

/// Degrees the picture spans from left to right at 1.0x (20 mm equivalent lens, 16:9).
const FIELD_OF_VIEW: f32 = 80.0;
/// Picture widths per second with the stick all the way out.
const GLIDE: f32 = 0.9;
/// The gimbal has arrived, or gave up, once its reported value stands still this long.
/// Longer than two questions about the state, which come every 500 ms.
const STILL: Duration = Duration::from_millis(1200);

/// Where pan (x) and tilt (y) must go so that the picture follows a drag.
///
/// Positive pan turns the camera clockwise seen from above (to its own right) and positive
/// tilt points it up (IAMCameraControl). So a drag to the right turns the camera left, unless
/// the picture is mirrored, and a drag down tilts the camera up in both cases.
/// `drag` and `width` are in screen points, y grows downwards.
pub fn aim(from: Vec2, drag: Vec2, width: f32, zoom: f32, mirror: bool) -> Vec2 {
    let degrees = drag * (FIELD_OF_VIEW / (width * zoom));
    vec2(if mirror { from.x + degrees.x } else { from.x - degrees.x }, from.y + degrees.y)
}

/// Straight ahead, or straight at the user when the camera is turned around.
fn centre_pan(pan: f32) -> f32 {
    if pan > 90.0 { 180.0 } else { 0.0 }
}

/// One axis: what the window shows, and what the camera says.
#[derive(Clone, Copy)]
struct Track {
    /// The requested value while the camera travels. Fractions survive so slow gestures add up.
    shown: f32,
    reported: i32,
    /// Set by a request, renewed by every sign of travel.
    travelling: Option<Instant>,
}

impl Track {
    fn at(value: i32) -> Self {
        Self { shown: value as f32, reported: value, travelling: None }
    }

    fn request(&mut self, to: f32, now: Instant) {
        self.shown = to;
        self.travelling = Some(now);
    }

    /// The camera reports every angle on its way, and the engine repeats a request before the
    /// camera has moved. So neither a wrong value nor the right one ends the travel; only a
    /// value that stands still does.
    fn hear(&mut self, value: i32, now: Instant) {
        let moving = value != self.reported;
        self.reported = value;
        if let Some(since) = self.travelling {
            if moving {
                self.travelling = Some(now);
            }
            if moving || now.saturating_duration_since(since) < STILL {
                return;
            }
            self.travelling = None;
        }
        if self.shown.round() as i32 != value {
            self.shown = value as f32;
        }
    }
}

pub struct Gimbal {
    ptz: Option<PtzState>,
    /// Indexed by `Axis`.
    tracks: [Track; 4],
    drag_from: Vec2,
}

impl Gimbal {
    pub fn new() -> Self {
        Self { ptz: None, tracks: [0, 0, 0, 100].map(Track::at), drag_from: Vec2::ZERO }
    }

    /// Takes the camera's reported pose. An axis on its way to a request keeps showing the
    /// request. `settled` is false while the report is older than the last request.
    pub fn adopt(&mut self, ptz: Option<PtzState>, settled: bool) {
        self.ptz = ptz;
        if !settled {
            return;
        }
        let now = Instant::now();
        for axis in [Axis::Pan, Axis::Tilt, Axis::Roll, Axis::Zoom] {
            if let Some(range) = self.range(axis) {
                self.tracks[axis as usize].hear(range.value, now);
            }
        }
    }

    pub fn can_aim(&self) -> bool {
        self.range(Axis::Pan).is_some() && self.range(Axis::Tilt).is_some()
    }

    pub fn range(&self, axis: Axis) -> Option<AxisState> {
        let ptz = self.ptz?;
        match axis {
            Axis::Pan => ptz.pan,
            Axis::Tilt => ptz.tilt,
            Axis::Roll => ptz.roll,
            Axis::Zoom => ptz.zoom,
        }
    }

    /// 1.0 to 4.0.
    pub fn zoom(&self) -> f32 {
        self.value(Axis::Zoom) / 100.0
    }

    pub fn zoom_to(&mut self, remote: &Remote, zoom: f32) {
        self.steer(remote, Axis::Zoom, zoom * 100.0);
    }

    pub fn start_drag(&mut self) {
        self.drag_from = self.heading();
    }

    /// `drag` is the whole way since `start_drag`, not the last step.
    pub fn drag(&mut self, remote: &Remote, drag: Vec2, width: f32, mirror: bool) {
        self.head_for(remote, aim(self.drag_from, drag, width, self.zoom(), mirror));
    }

    /// Looks one step towards `direction`, as if the picture was dragged the other way.
    pub fn nudge(&mut self, remote: &Remote, direction: Vec2, mirror: bool) {
        self.look(remote, direction * 0.05, mirror);
    }

    /// Keeps turning while the stick is held. Squared, so a small lean is slow enough to frame with.
    pub fn glide(&mut self, remote: &Remote, lean: Vec2, seconds: f32, mirror: bool) {
        self.look(remote, lean * (lean.length() * GLIDE * seconds), mirror);
    }

    pub fn centre(&mut self, remote: &Remote) {
        self.face(remote, centre_pan(self.heading().x));
    }

    /// Turns to a pan angle, level and upright.
    pub fn face(&mut self, remote: &Remote, pan: f32) {
        self.head_for(remote, vec2(pan, 0.0));
        self.steer(remote, Axis::Roll, 0.0);
    }

    pub fn value(&self, axis: Axis) -> f32 {
        self.tracks[axis as usize].shown
    }

    pub fn set(&mut self, remote: &Remote, axis: Axis, value: f32) {
        self.steer(remote, axis, value);
    }

    /// `way` is in picture widths.
    fn look(&mut self, remote: &Remote, way: Vec2, mirror: bool) {
        self.head_for(remote, aim(self.heading(), -way, 1.0, self.zoom(), mirror));
    }

    fn heading(&self) -> Vec2 {
        vec2(self.value(Axis::Pan), self.value(Axis::Tilt))
    }

    fn head_for(&mut self, remote: &Remote, to: Vec2) {
        self.steer(remote, Axis::Pan, to.x);
        self.steer(remote, Axis::Tilt, to.y);
    }

    /// The camera only knows whole units, so smaller steps are kept here and not sent.
    fn steer(&mut self, remote: &Remote, axis: Axis, to: f32) {
        let Some(range) = self.range(axis) else { return };
        let to = to.max(range.min as f32).min(range.max as f32);
        let track = &mut self.tracks[axis as usize];
        let changed = track.shown.round() != to.round();
        track.request(to, Instant::now());
        if changed {
            remote.move_to(axis, to.round() as i32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_follows_the_finger() {
        let from = vec2(10.0, 5.0);
        // Right: the camera turns left. Down: it looks up.
        let to = aim(from, vec2(40.0, 20.0), 400.0, 1.0, false);
        assert_eq!(to, vec2(2.0, 9.0));
        // Mirrored, right and left swap; up and down do not.
        let to = aim(from, vec2(40.0, 20.0), 400.0, 1.0, true);
        assert_eq!(to, vec2(18.0, 9.0));
        // Zoomed in, the same drag covers a smaller angle.
        let to = aim(from, vec2(40.0, 20.0), 400.0, 4.0, false);
        assert_eq!(to, vec2(8.0, 6.0));
    }

    #[test]
    fn a_travelling_axis_shows_where_it_is_going() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut pan = Track::at(0);
        pan.request(180.0, start);
        // The engine repeats the request at once, then come the camera's own readings.
        for (ms, value) in [(10, 180), (500, 2), (1000, 60), (1500, 118), (2000, 176), (2500, 180), (3000, 180)] {
            pan.hear(value, after(ms));
            assert_eq!(pan.shown, 180.0, "after {ms} ms");
        }
        // Arrived. From here on the camera leads, for example when a hand turns it.
        pan.hear(180, after(4000));
        pan.hear(170, after(4500));
        assert_eq!(pan.shown, 170.0);
    }

    #[test]
    fn an_axis_that_is_stuck_shows_where_it_is() {
        let start = Instant::now();
        let mut tilt = Track::at(-11);
        tilt.request(40.0, start);
        tilt.hear(-11, start + Duration::from_millis(500));
        assert_eq!(tilt.shown, 40.0);
        tilt.hear(-11, start + STILL);
        assert_eq!(tilt.shown, -11.0);
    }

    #[test]
    fn a_report_of_the_same_unit_keeps_the_fraction() {
        let mut zoom = Track::at(100);
        zoom.shown = 100.4;
        zoom.hear(100, Instant::now());
        assert_eq!(zoom.shown, 100.4);
    }

    #[test]
    fn centre_keeps_the_side_the_camera_faces() {
        assert_eq!(centre_pan(-35.0), 0.0);
        assert_eq!(centre_pan(60.0), 0.0);
        assert_eq!(centre_pan(150.0), 180.0);
        assert_eq!(centre_pan(215.0), 180.0);
    }
}
