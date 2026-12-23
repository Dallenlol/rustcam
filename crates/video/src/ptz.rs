//! [INPUT]: depends on IAMCameraControl of an open IMFMediaSource; depends on Axis and PtzState from rustcam-proto
//! [OUTPUT]: provides Ptz
//! [POS]: the only path to the gimbal and zoom; capture.rs creates it, and only an explicit set moves the camera
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use anyhow::Context;
use rustcam_proto::{Axis, AxisState, PtzState};
use windows::core::Interface;
use windows::Win32::Media::DirectShow::*;
use windows::Win32::Media::MediaFoundation::IMFMediaSource;

/// Gimbal and zoom of an open camera (UVC controls through IAMCameraControl).
pub struct Ptz {
    control: IAMCameraControl,
}

impl Ptz {
    /// None when the source has no camera control interface. Reads and writes nothing.
    pub(crate) fn new(source: &IMFMediaSource) -> Option<Self> {
        Some(Self { control: source.cast().ok()? })
    }

    pub fn state(&self) -> PtzState {
        PtzState {
            pan: self.axis(Axis::Pan),
            tilt: self.axis(Axis::Tilt),
            roll: self.axis(Axis::Roll),
            zoom: self.axis(Axis::Zoom),
        }
    }

    /// Clamps to the axis range. Fails if the axis does not exist.
    pub fn set(&self, axis: Axis, value: i32) -> anyhow::Result<()> {
        let (min, max) = self.range(axis).with_context(|| format!("this camera has no {axis:?} control"))?;
        // Not i32::clamp: it panics when a device reports min above max.
        let value = value.max(min).min(max);
        unsafe { self.control.Set(property(axis), value, CameraControl_Flags_Manual.0) }
            .with_context(|| format!("the camera refused {axis:?} {value}"))
    }

    fn axis(&self, axis: Axis) -> Option<AxisState> {
        let (min, max) = self.range(axis)?;
        let (mut value, mut flags) = (0, 0);
        unsafe { self.control.Get(property(axis), &mut value, &mut flags) }.ok()?;
        Some(AxisState { min, max, value })
    }

    fn range(&self, axis: Axis) -> Option<(i32, i32)> {
        let (mut min, mut max, mut step, mut default, mut caps) = (0, 0, 0, 0, 0);
        unsafe { self.control.GetRange(property(axis), &mut min, &mut max, &mut step, &mut default, &mut caps) }.ok()?;
        Some((min, max))
    }
}

fn property(axis: Axis) -> i32 {
    match axis {
        Axis::Pan => CameraControl_Pan.0,
        Axis::Tilt => CameraControl_Tilt.0,
        Axis::Roll => CameraControl_Roll.0,
        Axis::Zoom => CameraControl_Zoom.0,
    }
}
