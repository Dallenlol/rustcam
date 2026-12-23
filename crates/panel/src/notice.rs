//! [INPUT]: depends on Link from remote.rs and Status from rustcam-proto
//! [OUTPUT]: provides Notice, Tone, UNSEEN and describe
//! [POS]: every sentence about the state of the camera; picture.rs and app.rs show them
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::remote::Link;
use rustcam_proto::Status;

/// The one thing every warning means to the user.
pub const UNSEEN: &str = "Other apps cannot see RustCam";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Good,
    Waiting,
    Trouble,
}

pub struct Notice {
    pub tone: Tone,
    /// A few words, on the picture.
    pub short: String,
    /// What to do about it; stands where the picture would be.
    pub hint: String,
    /// Something is wrong although the picture may be fine. UNSEEN is its title.
    pub warning: Option<String>,
}

pub fn describe(link: &Link) -> Notice {
    let say = |tone, short: &str, hint: &str| Notice { tone, short: short.to_owned(), hint: hint.to_owned(), warning: None };
    let state = match link {
        Link::Connecting => return say(Tone::Waiting, "Connecting", ""),
        Link::Offline => return say(Tone::Trouble, "RustCam is not running", "Start RustCam. This window connects by itself."),
        Link::Online(state) => state,
    };
    let mut notice = match &state.status {
        Status::Idle | Status::Starting => say(Tone::Waiting, "Starting", ""),
        Status::Live { fps } => say(Tone::Good, &format!("Live, {fps:.0} fps"), ""),
        Status::NotConnected => say(Tone::Trouble, "No camera", "Plug in your camera. On a Pocket 3, choose Webcam on its screen."),
        Status::Busy => say(Tone::Trouble, "Camera in use", "Another app has the camera. Close that app, or pick RustCam as the camera in it."),
        Status::Error(why) => say(Tone::Trouble, "Camera problem", &format!("{why}. Unplug the camera and plug it in again.")),
    };
    // Without this other apps see nothing, even when the preview is fine.
    notice.warning = state.camera_error.clone();
    notice
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustcam_proto::{Settings, State};

    #[test]
    fn a_hidden_virtual_camera_is_never_reported_as_fine() {
        let state = State {
            settings: Settings::default(),
            status: Status::Live { fps: 30.0 },
            ptz: None,
            luts: vec![],
            cameras: vec![],
            camera_error: Some("not registered".into()),
        };
        let notice = describe(&Link::Online(state));
        assert_eq!(notice.tone, Tone::Good);
        assert_eq!(notice.short, "Live, 30 fps");
        assert_eq!(notice.warning.as_deref(), Some("not registered"));
    }
}
