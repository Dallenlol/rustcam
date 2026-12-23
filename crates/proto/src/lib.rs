//! [INPUT]: depends on serde for the control messages; depends on pipe.rs for named-pipe transport
//! [OUTPUT]: provides Settings, Grade, SourceMode, OnClose, Appearance, CameraInfo, Ptz*, State, Status, Request, Response the product constants, and home, the folder with the user's files
//! [POS]: the shared contract of the workspace; app, panel and source all speak only these types
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use serde::{Deserialize, Serialize};

pub mod pipe;

/// Window property on the control window while a recording runs or is being saved.
pub const BUSY_MARK: &str = "RustCam.Busy";

// ---------------------------------------------------------------- constants
/// Name every webcam app shows in its camera list.
pub const CAMERA_NAME: &str = "RustCam";
/// COM class of the media source DLL, as registered under HKLM.
pub const SOURCE_CLSID: u128 = 0x7c1d3f52_9a4e_4b86_8f0b_2e6d51c7a903;
pub const SOURCE_CLSID_STR: &str = "{7C1D3F52-9A4E-4B86-8F0B-2E6D51C7A903}";
/// Attribute with the secret of one virtual camera, see pipe::camera_pipe. The app sets it, the DLL reads it.
pub const CAMERA_SECRET: u128 = 0x4b0de1a7_63c2_4f19_9d58_1f7a2c90e6b4;
/// The virtual camera has exactly one format: NV12, BT.709, limited range.
pub const OUT_WIDTH: u32 = 1920;
pub const OUT_HEIGHT: u32 = 1080;
pub const OUT_FPS: u32 = 30;
/// Tightly packed NV12: stride equals width, UV plane follows Y directly.
pub const OUT_BYTES: usize = (OUT_WIDTH * OUT_HEIGHT * 3 / 2) as usize;

/// The folder with the settings, the LUTs and the log. Not under AppData: packaged programs get a
/// private copy of that tree and would not see these files.
pub fn home() -> std::path::PathBuf {
    std::env::home_dir().unwrap_or_default().join(".rustcam")
}

// ----------------------------------------------------------------- settings
/// Colour controls. Every field is 0.0 at neutral and spans -1.0..=1.0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grade {
    /// Stops of gain: -1.0 is -2 EV, 1.0 is +2 EV.
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    /// Negative is cooler, positive is warmer.
    pub temperature: f32,
    /// Negative is greener, positive is more magenta.
    pub tint: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceMode {
    #[default]
    Hd1080,
    Uhd4k,
}

/// What the window's X does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnClose {
    #[default]
    Ask,
    KeepInTray,
    Quit,
}

/// The colours of the window. Auto follows Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `CameraInfo::id` of the camera to use. None picks the Pocket 3 first, then any webcam.
    pub camera: Option<String>,
    pub on_close: OnClose,
    pub appearance: Appearance,
    pub grade: Grade,
    /// File name inside the LUT folder, for example "DLogM.cube".
    pub lut: Option<String>,
    /// 0.0..=1.0 blend between the camera picture and the LUT output.
    pub lut_strength: f32,
    pub mirror: bool,
    pub source: SourceMode,
}

impl Default for Settings {
    fn default() -> Self {
        Self { camera: None, on_close: OnClose::default(), appearance: Appearance::default(), grade: Grade::default(), lut: None, lut_strength: 1.0, mirror: false, source: SourceMode::default() }
    }
}

impl Settings {
    /// Forces every number into its documented range; NaN becomes neutral.
    pub fn sanitized(mut self) -> Self {
        let unit = |v: f32| if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
        let g = &mut self.grade;
        for v in [&mut g.exposure, &mut g.contrast, &mut g.saturation, &mut g.temperature, &mut g.tint] {
            *v = unit(*v);
        }
        self.lut_strength = if self.lut_strength.is_finite() { self.lut_strength.clamp(0.0, 1.0) } else { 1.0 };
        self
    }
}

// ------------------------------------------------------------------- gimbal
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    Pan,
    Tilt,
    Roll,
    /// 100 is 1x, 400 is 4x.
    Zoom,
}

/// Units are the camera's own: degrees for pan, tilt and roll, percent for zoom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AxisState {
    pub min: i32,
    pub max: i32,
    pub value: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtzState {
    pub pan: Option<AxisState>,
    pub tilt: Option<AxisState>,
    pub roll: Option<AxisState>,
    pub zoom: Option<AxisState>,
}

// ----------------------------------------------------------------- messages
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Status {
    /// No app and no panel is watching; the camera is released.
    Idle,
    Starting,
    Live { fps: f32 },
    /// No camera is there, or the chosen one is unplugged. A Pocket 3 is there only in Webcam mode.
    NotConnected,
    /// Another program holds the camera.
    Busy,
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraInfo {
    /// The device's symbolic link: stable for one camera on one USB port.
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub settings: Settings,
    pub status: Status,
    /// None while no camera is open, and for a camera without a control interface.
    pub ptz: Option<PtzState>,
    /// File names in the LUT folder, sorted.
    pub luts: Vec<String>,
    /// Webcams that are plugged in, without our own virtual camera.
    pub cameras: Vec<CameraInfo>,
    /// Why the virtual camera is not registered, if it is not.
    pub camera_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Request {
    State,
    /// Replaces all settings.
    Apply(Settings),
    /// Moves one axis to an absolute value; clamped to the axis range.
    Move { axis: Axis, value: i32 },
    /// Copies a .cube file into the LUT folder and selects it.
    ImportLut { path: String },
    /// Ends the tray app; the virtual camera disappears with it.
    Quit,
}

/// Every request is answered with the state after the request took effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Response {
    State(State),
    Error(String),
}
