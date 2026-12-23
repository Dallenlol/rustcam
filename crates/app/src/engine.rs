//! [INPUT]: depends on Gpu, Camera, Grader and OpenError from rustcam-video; depends on Store from store.rs, slate.rs and the rustcam-proto messages
//! [OUTPUT]: provides Engine
//! [POS]: the heart of the tray app: owns the settings, the newest picture and the thread that holds the camera while somebody watches
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::base::lock;
use crate::store::Store;
use crate::{log, slate};
use rustcam_proto::pipe::{self, Frame, Server};
use rustcam_proto::{Axis, CameraInfo, PtzState, Request, Response, Settings, SourceMode, State, Status, OUT_BYTES, OUT_HEIGHT, OUT_WIDTH};
use rustcam_video::{cameras, Camera, Gpu, Grader, OpenError};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use windows::Win32::Media::MediaFoundation::{MFGetSystemTime, MFStartup, MFSTARTUP_FULL, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// The camera stays on this long after the last request for a picture, so switching apps does not restart it.
const LINGER: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(2);
/// How long a frame client waits for a newer picture; part of the frame pipe contract.
const FRAME_WAIT: Duration = Duration::from_millis(200);
/// Asking Windows for its cameras takes milliseconds, so the list is reused this long.
const CAMERA_LIST_AGE: Duration = Duration::from_secs(3);
/// Reading the gimbal costs USB round trips on the video thread.
const PTZ_POLL: Duration = Duration::from_millis(300);
/// While the zoom still moves, a reading says nothing about where it will stop.
const ZOOM_TRAVEL: Duration = Duration::from_secs(2);

pub struct Engine {
    store: Store,
    shared: Mutex<Shared>,
    /// Signals the video thread that somebody watches again or that `quit` changed.
    wake: Condvar,
    /// Never lock this while `shared` is locked.
    picture: Mutex<Option<Frame>>,
    fresh: Condvar,
    saved: Mutex<Settings>,
    camera_list: Mutex<(Option<Instant>, Vec<CameraInfo>)>,
    on_change: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

struct Shared {
    settings: Settings,
    status: Status,
    ptz: Option<PtzState>,
    /// Somebody asked for the state since the last gimbal reading.
    ptz_asked: bool,
    /// Gimbal targets for the video thread, at most one per axis. It alone may touch the camera's COM objects.
    moves: Vec<(Axis, i32)>,
    /// The last zoom that somebody asked for, and when. Never a reading: the Pocket 3 reports one
    /// less than it was told, so sending readings back would creep towards 1x.
    zoom_asked: Option<(i32, Instant)>,
    /// The zoom to ask for again when the camera is open in its new mode.
    /// With the camera choice it belongs to.
    zoom_back: Option<(Option<String>, i32)>,
    camera_error: Option<String>,
    /// When a frame client last asked for a picture. A connection alone does not count: a frozen
    /// program keeps its pipe open and would keep the camera on.
    picture_asked: Option<Instant>,
    quit: bool,
    /// The window asked to end the app; the tray obeys.
    quit_asked: bool,
}

impl Shared {
    fn watched(&self) -> bool {
        !self.quit && self.picture_asked.is_some_and(|at| at.elapsed() < LINGER)
    }
}

// ------------------------------------------------------- settings and state
impl Engine {
    pub fn new(store: Store) -> Self {
        let settings = store.load_settings();
        Self {
            store,
            saved: Mutex::new(settings.clone()),
            camera_list: Mutex::default(),
            shared: Mutex::new(Shared {
                settings,
                status: Status::Idle,
                ptz: None,
                ptz_asked: false,
                moves: Vec::new(),
                zoom_asked: None,
                zoom_back: None,
                camera_error: None,
                picture_asked: None,
                quit: false,
                quit_asked: false,
            }),
            wake: Condvar::new(),
            picture: Mutex::new(None),
            fresh: Condvar::new(),
            on_change: OnceLock::new(),
        }
    }

    /// `notify` runs on any thread after the settings, the status or the camera error changed.
    pub fn on_change(&self, notify: impl Fn() + Send + Sync + 'static) {
        let _ = self.on_change.set(Box::new(notify));
    }

    fn changed(&self) {
        if let Some(notify) = self.on_change.get() {
            notify();
        }
    }

    pub fn settings(&self) -> Settings {
        lock(&self.shared).settings.clone()
    }

    pub fn luts(&self) -> Vec<String> {
        self.store.luts()
    }

    pub fn lut_dir(&self) -> &Path {
        self.store.lut_dir()
    }

    /// Edits the settings. A newly chosen LUT must load, otherwise nothing changes.
    pub fn change(&self, edit: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let before = self.settings();
        let mut after = before.clone();
        edit(&mut after);
        let after = after.sanitized();
        if after.lut != before.lut {
            if let Some(name) = &after.lut {
                self.store.load_lut(name)?;
            }
        }
        lock(&self.shared).settings = after;
        self.changed();
        Ok(())
    }

    /// Writes the settings if they differ from the file.
    pub fn save(&self) {
        let settings = self.settings();
        let mut saved = lock(&self.saved);
        if *saved != settings {
            match self.store.save_settings(&settings) {
                Ok(()) => *saved = settings,
                Err(e) => log::write(&format!("cannot save settings.json: {e}")),
            }
        }
    }

    /// Records why other apps cannot see the camera.
    pub fn set_camera_error(&self, error: String) {
        log::write(&error);
        lock(&self.shared).camera_error = Some(error);
        self.changed();
    }

    /// Whether the camera is live, and one line for the tray tooltip.
    pub fn summary(&self) -> (bool, String) {
        let shared = lock(&self.shared);
        let text = match (&shared.camera_error, &shared.status) {
            (Some(error), _) => error.as_str(),
            (_, Status::Idle) => "ready, the camera is off",
            (_, Status::Starting) => "starting the camera",
            (_, Status::Live { .. }) => "live",
            (_, Status::NotConnected) => "no camera connected",
            (_, Status::Busy) => "another app is using the camera",
            (_, Status::Error(error)) => error.as_str(),
        };
        (matches!(shared.status, Status::Live { .. }), format!("RustCam: {text}"))
    }

    fn set_status(&self, status: Status) {
        let mut shared = lock(&self.shared);
        let both_live = matches!((&shared.status, &status), (Status::Live { .. }, Status::Live { .. }));
        let news = !both_live && shared.status != status;
        if news {
            log::write(&format!("status: {status:?}"));
        }
        shared.status = status;
        drop(shared);
        if news {
            self.changed();
        }
    }
}

// ------------------------------------------------------------- control pipe
impl Engine {
    /// Answers the panel and the command line until the process ends.
    pub fn serve_control(self: Arc<Self>, server: Server) {
        server.run(move |client| {
            // An error here is a client that left.
            let _ = pipe::answer_control(client, |request| self.handle(request));
        })
    }

    fn handle(&self, request: Request) -> Response {
        let done = match request {
            Request::State => Ok(()),
            Request::Apply(settings) => self.change(|now| *now = settings),
            Request::Move { axis, value } => self.aim(axis, value),
            Request::Quit => {
                lock(&self.shared).quit_asked = true;
                self.changed();
                Ok(())
            }
            Request::ImportLut { path } => self
                .store
                .import_lut(Path::new(&path))
                .and_then(|name| self.change(|now| now.lut = Some(name))),
        };
        match done {
            Ok(()) => Response::State(self.state()),
            Err(why) => Response::Error(why),
        }
    }

    fn state(&self) -> State {
        let luts = self.store.luts();
        let cameras = self.cameras();
        let mut shared = lock(&self.shared);
        shared.ptz_asked = true;
        State {
            settings: shared.settings.clone(),
            status: shared.status.clone(),
            ptz: shared.ptz,
            luts,
            cameras,
            camera_error: shared.camera_error.clone(),
        }
    }

    fn cameras(&self) -> Vec<CameraInfo> {
        let mut list = lock(&self.camera_list);
        if list.0.is_none_or(|at| at.elapsed() > CAMERA_LIST_AGE) {
            // Fails only while Media Foundation is still starting.
            *list = (Some(Instant::now()), cameras().unwrap_or_default());
        }
        list.1.clone()
    }

    pub fn quit_asked(&self) -> bool {
        lock(&self.shared).quit_asked
    }

    /// Queues a gimbal target and reports it at once; the video thread sends it with the next picture.
    fn aim(&self, axis: Axis, value: i32) -> Result<(), String> {
        let mut shared = lock(&self.shared);
        let ptz = shared.ptz.as_mut().ok_or("The camera is not on.")?;
        let state = match axis {
            Axis::Pan => &mut ptz.pan,
            Axis::Tilt => &mut ptz.tilt,
            Axis::Roll => &mut ptz.roll,
            Axis::Zoom => &mut ptz.zoom,
        };
        let state = state.as_mut().ok_or("This camera cannot move that way.")?;
        // Not i32::clamp: it panics when a device reports min above max.
        let target = value.max(state.min).min(state.max);
        state.value = target;
        shared.moves.retain(|(queued, _)| *queued != axis);
        shared.moves.push((axis, target));
        if axis == Axis::Zoom {
            shared.zoom_asked = Some((target, Instant::now()));
        }
        Ok(())
    }

    /// The Pocket 3 falls back to 1x when its picture size changes. `now` is its zoom just before that.
    /// A zoom that was changed on the camera itself does not match and is left alone.
    fn keep_zoom(&self, now: Option<i32>, same_camera: bool) {
        let mut shared = lock(&self.shared);
        let kept = shared.zoom_asked.filter(|(asked, at)| {
            same_camera && (at.elapsed() < ZOOM_TRAVEL || now.is_some_and(|now| (asked - now).abs() <= 1))
        });
        shared.zoom_asked = kept;
        shared.zoom_back = kept.map(|(asked, _)| (shared.settings.camera.clone(), asked));
    }

    fn put_zoom_back(&self, camera: &Option<String>) {
        let mut shared = lock(&self.shared);
        if let Some((_, zoom)) = shared.zoom_back.take().filter(|(owner, _)| owner == camera) {
            shared.moves.push((Axis::Zoom, zoom));
            shared.zoom_asked = Some((zoom, Instant::now()));
        }
    }
}

// --------------------------------------------------------------- frame pipe
impl Engine {
    /// Answers the camera service and the panel preview until the process ends.
    pub fn serve_frames(self: Arc<Self>, server: Server) {
        server.run(move |client| {
            // An error here is a client that left.
            let _ = pipe::answer_frames(client, |seen| self.wait_newer(seen));
        })
    }

    fn wait_newer(&self, seen: u64) -> Option<Frame> {
        self.note_viewer();
        let stale = |picture: &mut Option<Frame>| picture.as_ref().is_none_or(|frame| frame.seq <= seen);
        let (picture, _) = self
            .fresh
            .wait_timeout_while(lock(&self.picture), FRAME_WAIT, stale)
            .unwrap_or_else(PoisonError::into_inner);
        picture.as_ref().filter(|frame| frame.seq > seen).cloned()
    }

    fn note_viewer(&self) {
        let mut shared = lock(&self.shared);
        let was_watched = shared.watched();
        shared.picture_asked = Some(Instant::now());
        if !was_watched {
            self.wake.notify_all();
        }
    }
}

// ------------------------------------------------------------- video thread
/// Buffers of 3 MB each, reused once no client is still reading them.
#[derive(Default)]
struct Pictures {
    last_seq: u64,
    pool: Vec<Arc<Vec<u8>>>,
}

impl Pictures {
    fn buffer(&mut self) -> Vec<u8> {
        match self.pool.iter().position(|data| Arc::strong_count(data) == 1) {
            Some(free) => Arc::try_unwrap(self.pool.swap_remove(free)).unwrap_or_default(),
            None => Vec::with_capacity(OUT_BYTES),
        }
    }
}

/// Everything on the GPU. Dropped when nobody watches.
struct Studio {
    gpu: Gpu,
    grader: Grader,
    /// Name of the LUT the grader holds.
    lut: Option<String>,
}

impl Studio {
    fn is_lost(&self) -> bool {
        unsafe { self.gpu.device.GetDeviceRemovedReason() }.is_err()
    }
}

impl Engine {
    /// Ends the video thread at its next picture or wait.
    pub fn quit(&self) {
        lock(&self.shared).quit = true;
        self.wake.notify_all();
    }

    /// Body of the video thread: sleeps until a frame client asks for a picture, films while one keeps asking.
    pub fn run_video(&self) {
        // Never undone: Media Foundation is needed until the process ends.
        let ready = unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().and_then(|()| MFStartup(MF_VERSION, MFSTARTUP_FULL))
        };
        if let Err(e) = ready {
            self.set_status(Status::Error(format!("Windows video support did not start: {e}")));
            return;
        }
        let mut pictures = Pictures::default();
        while self.wait_for_viewer() {
            let mut studio: Option<Studio> = None;
            while self.watched() {
                // A panic lets go of the camera while it unwinds. Without this the thread would be gone and
                // every app would keep the last picture.
                let end = catch_unwind(AssertUnwindSafe(|| self.film(&mut studio, &mut pictures)))
                    .unwrap_or_else(|_| Err(Status::Error("RustCam made a mistake and is trying again.".into())));
                {
                    let mut shared = lock(&self.shared);
                    shared.ptz = None;
                    shared.moves.clear();
                }
                if let Err(status) = end {
                    // A lost graphics device can look like a busy or missing camera.
                    if matches!(status, Status::Error(_)) || studio.as_ref().is_some_and(Studio::is_lost) {
                        studio = None;
                    }
                    // An open that ended because the last viewer left is not a problem.
                    if self.watched() {
                        self.show_problem(status, &mut pictures);
                    }
                }
            }
            drop(studio);
            pictures.pool.clear();
            *lock(&self.picture) = None;
            self.set_status(Status::Idle);
        }
    }

    /// False means quit.
    fn wait_for_viewer(&self) -> bool {
        let shared = self
            .wake
            .wait_while(lock(&self.shared), |shared| !shared.watched() && !shared.quit)
            .unwrap_or_else(PoisonError::into_inner);
        !shared.quit
    }

    fn watched(&self) -> bool {
        lock(&self.shared).watched()
    }

    /// Opens the camera and publishes pictures. Ok means that nobody watches or that the
    /// source mode or the camera choice changed; Err is the status to show until the next try.
    fn film(&self, studio: &mut Option<Studio>, pictures: &mut Pictures) -> Result<(), Status> {
        let (mode, wanted, problem) = {
            let shared = lock(&self.shared);
            (shared.settings.source, shared.settings.camera.clone(), matches!(shared.status, Status::NotConnected | Status::Busy | Status::Error(_)))
        };
        // A retry keeps the old message up instead of flickering between two states.
        if !problem {
            self.set_status(Status::Starting);
        }
        let studio = match studio {
            Some(studio) => studio,
            None => {
                let gpu = Gpu::new().map_err(fault)?;
                let grader = Grader::new(&gpu).map_err(fault)?;
                studio.insert(Studio { gpu, grader, lut: None })
            }
        };
        let mut camera = Camera::open(&studio.gpu, mode, wanted.as_deref(), &|| self.watched()).map_err(|e| match e {
            OpenError::NotConnected => Status::NotConnected,
            OpenError::Busy => Status::Busy,
            OpenError::Other(e) => fault(e),
        })?;

        self.put_zoom_back(&wanted);
        let mut last_ptz: Option<Instant> = None;
        let mut filmed = false;
        // The first rate comes after 10 pictures, later ones about once a second.
        let (mut counted, mut count_to, mut since) = (0, 10, Instant::now());
        while self.watched() {
            let (settings, moves, read_ptz) = {
                let mut shared = lock(&self.shared);
                let due = last_ptz.is_none_or(|t| shared.ptz_asked && t.elapsed() >= PTZ_POLL);
                (shared.settings.clone(), std::mem::take(&mut shared.moves), due)
            };
            if settings.source != mode || settings.camera != wanted {
                let zoom = camera.ptz().and_then(|ptz| ptz.state().zoom);
                self.keep_zoom(zoom.map(|zoom| zoom.value), settings.camera == wanted);
                return Ok(());
            }
            if let Some(ptz) = camera.ptz() {
                for (axis, value) in moves {
                    if let Err(e) = ptz.set(axis, value) {
                        log::write(&format!("{e:#}"));
                    }
                }
                if read_ptz {
                    let state = ptz.state();
                    last_ptz = Some(Instant::now());
                    let mut shared = lock(&self.shared);
                    shared.ptz_asked = false;
                    // A target queued meanwhile is newer than this reading.
                    if shared.moves.is_empty() {
                        shared.ptz = Some(state);
                    }
                }
            }
            if settings.lut != studio.lut {
                self.load_lut(studio, settings.lut.clone())?;
            }

            let frame = match camera.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => continue,
                Err(e) if filmed => {
                    log::write(&format!("lost the camera: {e:#}"));
                    return Err(Status::NotConnected);
                }
                Err(e) => return Err(fault(e)),
            };
            let mut data = pictures.buffer();
            studio.grader.render(&frame, &settings, &mut data).map_err(fault)?;
            drop(frame); // gives the surface back to the decoder
            self.publish(data, pictures);

            filmed = true;
            counted += 1;
            if counted == count_to {
                self.set_status(Status::Live { fps: counted as f32 / since.elapsed().as_secs_f32() });
                (counted, count_to, since) = (0, 30, Instant::now());
            }
        }
        if mode == SourceMode::Uhd4k {
            // The next opening goes through a small picture first, see Camera::find.
            let zoom = camera.ptz().and_then(|ptz| ptz.state().zoom);
            self.keep_zoom(zoom.map(|zoom| zoom.value), true);
        }
        Ok(())
    }

    /// A LUT file that disappeared is deselected, so the panel shows what the picture shows.
    fn load_lut(&self, studio: &mut Studio, name: Option<String>) -> Result<(), Status> {
        let lut = name.as_deref().and_then(|name| match self.store.load_lut(name) {
            Ok(lut) => Some(lut),
            Err(e) => {
                log::write(&e);
                let mut shared = lock(&self.shared);
                if shared.settings.lut.as_deref() == Some(name) {
                    shared.settings.lut = None;
                }
                None
            }
        });
        studio.grader.set_lut(lut.as_ref()).map_err(fault)?;
        studio.lut = name;
        Ok(())
    }

    /// Shows the problem as a picture in every app, then waits before the next try.
    fn show_problem(&self, status: Status, pictures: &mut Pictures) {
        let shown = lock(&self.picture).is_some();
        let known = lock(&self.shared).status == status;
        if !(shown && known) {
            let mut data = pictures.buffer();
            match slate::render(&slate_text(&status), &mut data) {
                Ok(()) => self.publish(data, pictures),
                Err(e) => log::write(&format!("cannot draw the message picture: {e}")),
            }
            self.set_status(status);
        }
        let _ = self.wake.wait_timeout_while(lock(&self.shared), RETRY, |shared| !shared.quit);
    }

    /// Stamps with the system clock, because the camera's own clock restarts with every open.
    fn publish(&self, data: Vec<u8>, pictures: &mut Pictures) {
        let data = Arc::new(data);
        pictures.pool.push(data.clone());
        pictures.last_seq += 1;
        *lock(&self.picture) = Some(Frame {
            seq: pictures.last_seq,
            pts_100ns: unsafe { MFGetSystemTime() },
            width: OUT_WIDTH,
            height: OUT_HEIGHT,
            data,
        });
        self.fresh.notify_all();
    }
}

fn fault(error: anyhow::Error) -> Status {
    Status::Error(format!("{error:#}"))
}

fn slate_text(status: &Status) -> String {
    match status {
        Status::NotConnected => "No camera connected.\nPlug it in. On a Pocket 3, choose Webcam.".into(),
        Status::Busy => "Another app is using the camera.\nClose that app and the picture comes back.".into(),
        Status::Error(why) => format!("The camera did not start.\n{why}"),
        Status::Idle | Status::Starting | Status::Live { .. } => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustcam_proto::AxisState;

    fn engine(test: &str) -> Engine {
        let dir = std::env::temp_dir().join(format!("rustcam-engine-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Engine::new(Store::open(dir))
    }

    #[test]
    fn buffers_are_reused_only_when_nobody_reads_them() {
        let engine = engine("buffers");
        let mut pictures = Pictures::default();
        let first = pictures.buffer();
        engine.publish(first, &mut pictures);
        let reading = engine.wait_newer(0).unwrap();
        assert_eq!(reading.seq, 1);
        assert!(engine.wait_newer(1).is_none(), "the same picture is not handed out twice");

        for _ in 0..5 {
            let data = pictures.buffer();
            engine.publish(data, &mut pictures);
        }
        // One held by the slow client, one in the slot, one spare.
        assert_eq!(pictures.pool.len(), 3);
        drop(reading);
    }

    #[test]
    fn asking_for_a_picture_is_what_counts_as_watching() {
        let engine = engine("watched");
        assert!(!engine.watched());
        assert!(engine.wait_newer(0).is_none(), "there is no picture yet");
        assert!(engine.watched());
        engine.quit();
        assert!(!engine.watched());
    }

    #[test]
    fn moves_are_clamped_and_only_the_newest_per_axis_is_kept() {
        let engine = engine("moves");
        assert!(engine.aim(Axis::Pan, 0).is_err(), "no camera is open");
        let axis = |min, max| Some(AxisState { min, max, value: 0 });
        lock(&engine.shared).ptz = Some(PtzState { pan: axis(-35, 215), tilt: axis(-90, 90), roll: None, zoom: None });
        engine.aim(Axis::Pan, 10).unwrap();
        engine.aim(Axis::Tilt, -500).unwrap();
        engine.aim(Axis::Pan, 999).unwrap();
        assert!(engine.aim(Axis::Roll, 1).is_err());
        assert_eq!(lock(&engine.shared).moves, [(Axis::Tilt, -90), (Axis::Pan, 215)]);
        assert_eq!(engine.state().ptz.unwrap().pan.unwrap().value, 215);
    }

    #[test]
    fn a_new_mode_gets_the_zoom_that_was_asked_for_and_never_a_reading() {
        let engine = engine("zoom");
        lock(&engine.shared).ptz = Some(PtzState { zoom: Some(AxisState { min: 100, max: 400, value: 100 }), ..Default::default() });
        let back = |now: i32, same_camera: bool, settled: bool| {
            lock(&engine.shared).moves.clear();
            engine.aim(Axis::Zoom, 165).unwrap();
            lock(&engine.shared).moves.clear();
            if settled {
                lock(&engine.shared).zoom_asked = Some((165, Instant::now().checked_sub(ZOOM_TRAVEL).unwrap()));
            }
            engine.keep_zoom(Some(now), same_camera);
            engine.put_zoom_back(&None);
            lock(&engine.shared).moves.clone()
        };
        assert_eq!(back(164, true, true), [(Axis::Zoom, 165)], "the camera reads one less");
        assert_eq!(back(120, true, false), [(Axis::Zoom, 165)], "still on its way");
        assert!(back(120, true, true).is_empty(), "zoomed on the camera itself");
        assert!(back(164, false, true).is_empty(), "another camera");
    }

    #[test]
    fn a_missing_lut_changes_nothing() {
        let engine = engine("lut");
        let reply = engine.handle(Request::Apply(Settings { mirror: true, lut: Some("gone.cube".into()), ..Default::default() }));
        assert!(matches!(reply, Response::Error(_)));
        assert_eq!(engine.settings(), Settings::default());
        engine.change(|s| s.mirror = true).unwrap();
        assert!(engine.settings().mirror);
    }
}
