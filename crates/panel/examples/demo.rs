//! [INPUT]: depends on the pipe servers from rustcam-proto; must not run next to the real app
//! [OUTPUT]: provides a make-believe engine: a moving test picture and a gimbal that obeys, no camera needed
//! [POS]: development stand for the control window: cargo run -p rustcam-panel --example demo -- [live|busy|unplugged] [picture.nv12]
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use rustcam_proto::pipe::{self, Clients, Frame};
use rustcam_proto::*;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let status = match std::env::args().nth(1).as_deref() {
        Some("busy") => Status::Busy,
        Some("unplugged") => Status::NotConnected,
        _ => Status::Live { fps: 30.0 },
    };
    let axis = |min, max, value| Some(AxisState { min, max, value });
    let live = matches!(status, Status::Live { .. });
    let ptz = PtzState { pan: axis(-35, 215, 180), tilt: axis(-90, 90, -11), roll: axis(-30, 30, 0), zoom: axis(100, 400, 165) };
    let camera = |id: &str, name: &str| CameraInfo { id: id.into(), name: name.into() };
    let state = Arc::new(Mutex::new(State {
        settings: Settings::default(),
        status,
        ptz: live.then_some(ptz),
        luts: vec!["DLogM to Rec.709.cube".into(), "Warm film.cube".into()],
        cameras: vec![camera("a", "OsmoPocket3"), camera("b", "Logitech C920")],
        camera_error: None,
    }));

    let shared = state.clone();
    std::thread::spawn(move || {
        pipe::serve(&pipe::control_pipe(), Clients::Owner, move |client| {
            let _ = pipe::answer_control(client, |request| Response::State(obey(&mut shared.lock().unwrap(), request)));
        })
    });
    // 1920x1080 as raw NV12, for screenshots.
    let still = std::env::args().nth(2).map(std::fs::read).transpose()?.map(Arc::new);
    let started = Instant::now();
    pipe::serve(&pipe::frame_pipe(), Clients::Owner, move |client| {
        let _ = pipe::answer_frames(client, |seen| {
            std::thread::sleep(Duration::from_millis(33));
            if let Some(data) = &still {
                return Some(Frame { seq: seen + 1, pts_100ns: 0, width: OUT_WIDTH, height: OUT_HEIGHT, data: data.clone() });
            }
            let ptz = state.lock().unwrap().ptz?;
            Some(paint(seen + 1, started.elapsed().as_secs_f32(), ptz))
        });
    })?;
    Ok(())
}

fn obey(state: &mut State, request: Request) -> State {
    match request {
        Request::Apply(settings) => state.settings = settings,
        Request::Move { axis, value } => {
            if let Some(ptz) = &mut state.ptz {
                let axis = match axis {
                    Axis::Pan => &mut ptz.pan,
                    Axis::Tilt => &mut ptz.tilt,
                    Axis::Roll => &mut ptz.roll,
                    Axis::Zoom => &mut ptz.zoom,
                };
                axis.as_mut().unwrap().value = value;
            }
        }
        Request::Quit => std::process::exit(0),
        Request::State | Request::ImportLut { .. } => {}
    }
    state.clone()
}

/// A soft landscape grid that shifts with pan and tilt and grows with zoom.
fn paint(seq: u64, _time: f32, ptz: PtzState) -> Frame {
    let (w, h) = (OUT_WIDTH as usize, OUT_HEIGHT as usize);
    let at = |axis: Option<AxisState>| axis.map_or(0, |a| a.value) as f32;
    let scale = at(ptz.zoom) / 100.0;
    let mut data = vec![128u8; OUT_BYTES];
    for y in 0..h {
        let v = (y as f32 - 540.0) / scale - at(ptz.tilt) * 24.0;
        for x in 0..w {
            let u = (x as f32 - 960.0) / scale + at(ptz.pan) * 24.0;
            let line = u.rem_euclid(240.0) < 3.0 || v.rem_euclid(240.0) < 3.0;
            data[y * w + x] = if line { 120 } else { (70.0 + 30.0 * (v / 700.0).clamp(-1.0, 1.0)) as u8 };
        }
    }
    for pair in data[w * h..].chunks_exact_mut(2) {
        (pair[0], pair[1]) = (140, 118);
    }
    Frame { seq, pts_100ns: 0, width: OUT_WIDTH, height: OUT_HEIGHT, data: Arc::new(data) }
}
