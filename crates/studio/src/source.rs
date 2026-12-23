//! [INPUT]: depends on FrameClient and ControlClient from rustcam-proto; depends on Clock from clock.rs; depends on describe from rustcam-panel for the wording
//! [OUTPUT]: provides Picture, Arrival, Trouble, PictureSource, CameraSource
//! [POS]: where pictures come from; recorder.rs sees only the trait. The camera itself belongs to the engine process
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::clock::{Clock, SECOND};
use rustcam_panel::notice::{describe, Tone};
use rustcam_panel::remote::Link;
use rustcam_proto::pipe::{frame_pipe, ControlClient, FrameClient};
use rustcam_proto::{Request, Response};
use std::io;
use std::time::Duration;

/// The engine stamps a picture when it is finished. The light reached the sensor earlier: exposure,
/// encoding in the camera, USB, decoding and grading come first. Without this the sound would run ahead.
/// An estimate until a clap in front of the camera has been measured.
const CAMERA_DELAY: i64 = SECOND * 80 / 1000;
/// A stamp further from now than this comes from another clock and is replaced by the arrival time.
const BELIEVABLE: i64 = 2 * SECOND;
const RETRY: Duration = Duration::from_millis(200);
/// Smaller pictures do not exist on any camera and would leave nothing to scale.
const SMALLEST: usize = 64;

/// A tightly packed NV12 picture of any size.
#[derive(Default)]
pub struct Picture {
    pub data: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// When it was taken, on the clock from clock.rs.
    pub at: i64,
}

pub enum Arrival {
    Picture,
    /// The source works but had nothing new within about 200 ms.
    Nothing,
    /// The source is away. It is tried again with the next call.
    Gone,
}

pub struct Trouble {
    /// True: there is no picture, and the newest one may be a message instead of a view. False: it is starting.
    pub lost: bool,
    /// What the user can do about it. Can be empty.
    pub words: String,
}

pub trait PictureSource {
    /// Waits at most about 200 ms for a picture newer than the last one and puts it into `picture`,
    /// whose buffer is reused.
    fn next(&mut self, picture: &mut Picture) -> Arrival;
    /// Asked when pictures stay away.
    fn trouble(&mut self) -> Option<Trouble>;
    /// Nobody looks and nothing records: lets go of the device until `next`.
    fn rest(&mut self);
}

/// Client of the engine's frame pipe. The open pipe is what keeps the camera on.
pub struct CameraSource {
    clock: Clock,
    frames: Option<FrameClient>,
    control: Option<ControlClient>,
}

impl CameraSource {
    pub fn new(clock: Clock) -> Self {
        Self { clock, frames: None, control: None }
    }

    fn pull(&mut self, picture: &mut Picture) -> io::Result<bool> {
        let frames = match &mut self.frames {
            Some(frames) => frames,
            None => self.frames.insert(FrameClient::connect(&frame_pipe())?),
        };
        let Some((width, height, stamp)) = frames.next(&mut picture.data)? else { return Ok(false) };
        (picture.width, picture.height) = (width as usize, height as usize);
        let whole = picture.data.len() == picture.width * picture.height * 3 / 2;
        if !whole || picture.width.min(picture.height) < SMALLEST || (width | height) % 2 != 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a picture size that cannot be recorded"));
        }
        picture.at = believable(self.clock.from_media(stamp), self.clock.now()) - CAMERA_DELAY;
        Ok(true)
    }

    fn ask(&mut self) -> io::Result<Response> {
        let control = match &mut self.control {
            Some(control) => control,
            None => self.control.insert(ControlClient::connect()?),
        };
        control.call(&Request::State)
    }
}

impl PictureSource for CameraSource {
    fn next(&mut self, picture: &mut Picture) -> Arrival {
        match self.pull(picture) {
            Ok(true) => Arrival::Picture,
            Ok(false) => Arrival::Nothing,
            Err(_) => {
                self.frames = None;
                std::thread::sleep(RETRY);
                Arrival::Gone
            }
        }
    }

    fn trouble(&mut self) -> Option<Trouble> {
        let link = match self.ask() {
            Ok(Response::State(state)) => Link::Online(state),
            Ok(Response::Error(_)) | Err(_) => {
                self.control = None;
                Link::Offline
            }
        };
        let notice = describe(&link);
        (notice.tone != Tone::Good).then(|| Trouble { lost: notice.tone == Tone::Trouble, words: notice.hint })
    }

    fn rest(&mut self) {
        self.frames = None;
    }
}

fn believable(stamp: i64, now: i64) -> i64 {
    if (now - stamp).abs() > BELIEVABLE { now } else { stamp }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_from_another_clock_becomes_the_arrival_time() {
        let now = 500 * SECOND;
        assert_eq!(believable(now - SECOND / 30, now), now - SECOND / 30);
        assert_eq!(believable(0, now), now);
        assert_eq!(believable(now + 60 * SECOND, now), now);
    }
}
