//! [INPUT]: depends on Relay and CameraSource for pictures, Mic for sound, Take for the file, save.rs for its place; depends on shrink from rustcam-panel for the preview
//! [OUTPUT]: provides Recorder (never blocks the window, except in finish), View, Done
//! [POS]: the worker thread of the window: pulls pictures, shows them, and runs at most one Take
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::base::lock;
use crate::clock::{Clock, SECOND};
use crate::mic::{Mic, Sound};
use crate::relay::Relay;
use crate::save;
use crate::shape::Shape;
use crate::source::{CameraSource, Picture};
use crate::take::Take;
use eframe::egui::{ColorImage, Context};
use rustcam_panel::motion::redraw;
use rustcam_panel::preview::{shrink, Pool};
use rustcam_panel::sight::on_power_loss;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Media::MediaFoundation::{MFShutdown, MFStartup, MFSTARTUP_LITE, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

/// A recording needs this much to begin, about eight minutes.
const ROOM_TO_START: u64 = 1 << 30;
/// Below this it ends by itself, because the index of the file still has to fit.
const ROOM_TO_END: u64 = 300 << 20;
const ROOM_CHECK: Duration = Duration::from_secs(2);
/// A recording that got no picture after this long is given up.
const FIRST_PICTURE: Duration = Duration::from_secs(4);
/// A graphics card encoder that fails this early is replaced by the software one.
const TRIAL: Duration = Duration::from_secs(3);
/// How long the end waits for the last packets from the microphone.
const LAST_SOUND: Duration = Duration::from_millis(200);
/// A round takes milliseconds. After a gap this long the PC was asleep.
const ASLEEP: i64 = 10 * SECOND;
/// Windows waits two seconds for a program before the PC sleeps.
const POWER_LOSS: Duration = Duration::from_millis(1900);
const HIDDEN: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    /// None when nothing was saved.
    pub file: Option<PathBuf>,
    /// What went wrong. Empty when nothing did.
    pub words: String,
}

/// What the window draws.
#[derive(Clone, Default)]
pub struct View {
    /// Pictures arrive.
    pub live: bool,
    /// What to do about a missing picture. Can be empty.
    pub hint: String,
    /// Recording since then.
    pub since: Option<Instant>,
    pub saving: bool,
    /// The last recording.
    pub done: Option<Done>,
}

#[derive(Clone, Copy)]
struct Orders {
    shape: Shape,
    record: bool,
    visible: bool,
    quit: bool,
}

struct Shared {
    orders: Mutex<Orders>,
    view: Mutex<View>,
    image: Mutex<Option<Arc<ColorImage>>>,
    /// Width in physical pixels at which a whole camera picture would be shown.
    width: AtomicUsize,
}

impl Shared {
    fn record(&self, on: bool) {
        {
            // Counts as saving from this moment, or a quit in between would end the process without an index in the file.
            let mut view = lock(&self.view);
            if on {
                view.done = None;
            } else {
                view.saving |= view.since.is_some();
            }
        }
        lock(&self.orders).record = on;
    }

    fn save_now(&self) {
        self.record(false);
        let start = Instant::now();
        while lock(&self.view).saving && start.elapsed() < POWER_LOSS {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

pub struct Recorder {
    shared: Arc<Shared>,
    pub mic: Arc<Mic>,
    thread: Option<JoinHandle<()>>,
}

// ---------------------------------------------------------- for the window
impl Recorder {
    pub fn start(ctx: Context) -> Self {
        let shared = Arc::new(Shared {
            orders: Mutex::new(Orders { shape: Shape::Wide, record: false, visible: true, quit: false }),
            view: Mutex::default(),
            image: Mutex::new(None),
            width: AtomicUsize::new(960),
        });
        let mic = Arc::new(Mic::start());
        let (for_worker, its_mic) = (shared.clone(), mic.clone());
        let for_sleep = Arc::downgrade(&shared);
        on_power_loss(move || for_sleep.upgrade().iter().for_each(|shared| shared.save_now()));
        let thread = std::thread::spawn(move || Worker::new(for_worker, its_mic, ctx).run());
        Self { shared, mic, thread: Some(thread) }
    }

    pub fn view(&self) -> View {
        lock(&self.shared.view).clone()
    }

    /// Counts from the next recording on.
    pub fn set_shape(&self, shape: Shape) {
        lock(&self.shared.orders).shape = shape;
    }

    pub fn recording(&self) -> bool {
        lock(&self.shared.orders).record
    }

    pub fn record(&self, on: bool) {
        self.shared.record(on);
    }

    /// A hidden window that records nothing lets go of the camera and the microphone.
    pub fn set_visible(&self, visible: bool) {
        let recording = {
            let mut orders = lock(&self.shared.orders);
            orders.visible = visible;
            orders.record
        };
        self.mic.set_wanted(visible || recording);
    }

    pub fn set_width(&self, pixels: f32) {
        self.shared.width.store(pixels as usize, Relaxed);
    }

    /// The newest picture, once.
    pub fn take_image(&self) -> Option<Arc<ColorImage>> {
        lock(&self.shared.image).take()
    }

    /// Ends a running recording properly and waits until its file is complete.
    pub fn finish(&mut self) {
        lock(&self.shared.orders).quit = true;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish();
    }
}

// ----------------------------------------------------------- worker thread
struct Worker {
    shared: Arc<Shared>,
    mic: Arc<Mic>,
    ctx: Context,
    clock: Clock,
    relay: Relay,
    sound: Sound,
    pool: Pool,
}

/// A Take and what only the worker needs to know about it.
struct Running {
    take: Take,
    since: Instant,
    room_checked: Instant,
    /// When the last round of `feed` ran.
    fed: i64,
}

/// Why a recording ends before the user ends it.
enum Stop {
    NoPicture,
    DiskFull,
    Slept,
    Failed(windows::core::Error),
}

impl From<windows::core::Error> for Stop {
    fn from(error: windows::core::Error) -> Self {
        Self::Failed(error)
    }
}

impl Worker {
    fn new(shared: Arc<Shared>, mic: Arc<Mic>, ctx: Context) -> Self {
        let clock = Clock::new();
        Self { shared, mic, ctx, clock, relay: Relay::new(Box::new(CameraSource::new(clock))), sound: Sound::default(), pool: Pool::default() }
    }

    fn run(mut self) {
        let ready = unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().and_then(|()| MFStartup(MF_VERSION, MFSTARTUP_LITE))
        };
        if let Err(e) = &ready {
            lock(&self.shared.view).hint = format!("Windows video support did not start: {e}");
            return;
        }
        let mut running: Option<Running> = None;
        loop {
            let orders = *lock(&self.shared.orders);
            if orders.quit {
                break;
            }
            match (orders.record, running.is_some()) {
                (true, false) => match self.begin(orders.shape) {
                    Ok(new) => running = Some(new),
                    Err(error) => self.report(Done { file: None, words: format!("{error:#}") }),
                },
                (false, true) => {
                    if let Some(old) = running.take() {
                        self.end(old, None);
                    }
                }
                _ => {}
            }
            if running.is_none() && !orders.visible {
                self.relay.rest();
                std::thread::sleep(HIDDEN);
                continue;
            }

            let until = self.relay.step();
            self.tell();
            if until.is_some() && orders.visible {
                self.preview();
            }
            if let Some(mut now) = running.take() {
                running = match self.feed(&mut now, until) {
                    Ok(()) => Some(now),
                    Err(stop) => self.recover(now, stop),
                };
            }
        }
        if let Some(old) = running {
            self.end(old, None);
        }
        // Everything from Media Foundation is gone by now: the Take owned it.
        let _ = unsafe { MFShutdown() };
    }

    // ----------------------------------------------------------- recording
    fn begin(&self, shape: Shape) -> anyhow::Result<Running> {
        let path = save::new_file()?;
        if save::free_space(&path).is_some_and(|free| free < ROOM_TO_START) {
            anyhow::bail!("The disk is almost full. Free 1 GB and try again.");
        }
        self.mic.collect(true);
        let take = self.open(path, shape, true).or_else(|(path, _)| self.open(path, shape, false));
        match take {
            Ok(take) => {
                stay_awake(true);
                Ok(self.running(take))
            }
            Err((path, error)) => {
                let _ = std::fs::remove_file(path);
                self.mic.collect(false);
                Err(anyhow::anyhow!("The recording did not start: {}", error.message()))
            }
        }
    }

    fn running(&self, take: Take) -> Running {
        Running { take, since: Instant::now(), room_checked: Instant::now(), fed: self.clock.now() }
    }

    /// Gives the path back when it fails, for the next try.
    fn open(&self, path: PathBuf, shape: Shape, hardware: bool) -> Result<Take, (PathBuf, windows::core::Error)> {
        Take::begin(path.clone(), shape, hardware, self.clock.now()).map_err(|error| (path, error))
    }

    /// One round: the picture that just became final, the sound since the last round, the disk.
    fn feed(&mut self, running: &mut Running, until: Option<i64>) -> Result<(), Stop> {
        // The clock runs on while the PC sleeps, and hours of silence would follow.
        let now = self.clock.now();
        if now - running.fed > ASLEEP {
            return Err(Stop::Slept);
        }
        running.fed = now;
        let take = &mut running.take;
        if let Some(picture) = self.relay.shown() {
            if let Some(until) = until {
                let waiting = !take.started();
                take.picture(picture, until)?;
                if waiting && take.started() {
                    lock(&self.shared.view).since = Some(Instant::now());
                }
            }
            take.freeze(picture, self.clock.now())?;
        }
        if !take.started() {
            return if running.since.elapsed() > FIRST_PICTURE { Err(Stop::NoPicture) } else { Ok(()) };
        }
        self.mic.take(&mut self.sound);
        take.sound(&self.sound, self.clock.now())?;
        if running.room_checked.elapsed() > ROOM_CHECK {
            running.room_checked = Instant::now();
            if save::free_space(take.path()).is_some_and(|free| free < ROOM_TO_END) {
                return Err(Stop::DiskFull);
            }
        }
        Ok(())
    }

    /// Goes on in software when the graphics card gave up at once; ends the recording otherwise.
    fn recover(&mut self, running: Running, stop: Stop) -> Option<Running> {
        if let Stop::Failed(_) = stop {
            if running.take.hardware() && running.since.elapsed() < TRIAL {
                let (path, shape) = (running.take.path().to_owned(), running.take.shape());
                drop(running); // closes the file
                self.mic.collect(true);
                lock(&self.shared.view).since = None;
                return match self.open(path, shape, false) {
                    Ok(take) => Some(self.running(take)),
                    Err((path, error)) => {
                        let _ = std::fs::remove_file(path);
                        self.report(Done { file: None, words: format!("The recording did not start: {}", error.message()) });
                        None
                    }
                };
            }
        }
        self.end(running, Some(stop));
        None
    }

    /// Finishes the file. `early` is the reason when the user did not ask for the end.
    fn end(&mut self, running: Running, early: Option<Stop>) {
        let mut take = running.take;
        {
            let mut view = lock(&self.shared.view);
            view.saving = true;
            view.since = None;
        }
        self.ctx.request_repaint();

        let now = self.clock.now();
        let end = if now - running.fed > ASLEEP { running.fed } else { now };
        let path = take.path().to_owned();
        if early.is_none() {
            if let (Some(_), Some(picture)) = (self.relay.release(), self.relay.shown()) {
                let _ = take.picture(picture, end);
            }
            let deadline = Instant::now() + LAST_SOUND;
            while take.started() && !take.heard(end) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
                self.mic.take(&mut self.sound);
                if take.sound(&self.sound, self.clock.now()).is_err() {
                    break;
                }
            }
        }
        let (started, left_out) = (take.started(), take.left_out());
        let finished = take.end(end);
        self.report(if started { outcome(path, early, finished, left_out) } else { nothing(path, early) });
    }

    /// The recording is over: the window may start the next one.
    fn report(&self, done: Done) {
        stay_awake(false);
        self.mic.collect(false);
        lock(&self.shared.orders).record = false;
        {
            let mut view = lock(&self.shared.view);
            view.saving = false;
            view.since = None;
            view.done = Some(done);
        }
        self.ctx.request_repaint();
    }

    // -------------------------------------------------------------- window
    /// Tells the window when pictures start or stop.
    fn tell(&self) {
        let live = self.relay.trouble().is_none() && self.relay.shown().is_some();
        let hint = self.relay.trouble().map_or("", |trouble| trouble.words.as_str());
        let mut view = lock(&self.shared.view);
        if view.live != live || view.hint != hint {
            view.live = live;
            view.hint = hint.to_owned();
            drop(view);
            self.ctx.request_repaint();
        }
    }

    /// Skipped while the window has not drawn the last one, so a slow window costs nothing here.
    fn preview(&mut self) {
        let Some(Picture { data, width, height, .. }) = self.relay.shown() else { return };
        if lock(&self.shared.image).is_some() {
            return;
        }
        // Enlarging by an eighth cannot be seen in a preview and saves three quarters of the pixels.
        let step = (width * 9 / 8 / self.shared.width.load(Relaxed).max(1)).clamp(1, 4);
        let mut image = self.pool.take();
        if shrink(data, *width, *height, step, Arc::make_mut(&mut image)) {
            self.pool.keep(&image);
            *lock(&self.shared.image) = Some(image);
            redraw(&self.ctx);
        }
    }
}

/// While a recording runs, the PC does not go to sleep by itself.
fn stay_awake(on: bool) {
    let state = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    unsafe { SetThreadExecutionState(state) };
}

// ------------------------------------------------------------------- words
fn outcome(path: PathBuf, early: Option<Stop>, finished: windows::core::Result<()>, left_out: u32) -> Done {
    if let Err(error) = finished {
        // Whatever is on the disk stays there: a repair tool may still read it.
        return Done { words: format!("The recording could not be finished: {}", error.message()), file: path.exists().then_some(path) };
    }
    let words = match early {
        Some(Stop::Slept) => "The PC went to sleep. Everything up to then is saved.".to_owned(),
        Some(Stop::DiskFull) => "The disk is full. Everything up to here is saved.".to_owned(),
        Some(Stop::Failed(error)) => format!("The recording stopped early: {}", error.message()),
        Some(Stop::NoPicture) | None if left_out > 0 => format!("This PC was too slow for {left_out} pictures."),
        Some(Stop::NoPicture) | None => String::new(),
    };
    Done { file: Some(path), words }
}

/// The recording ended before its first picture.
fn nothing(path: PathBuf, early: Option<Stop>) -> Done {
    let _ = std::fs::remove_file(path);
    let words = if early.is_some() { "The camera sends no picture." } else { "Too short, nothing was saved." };
    Done { file: None, words: words.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::E_FAIL;

    #[test]
    fn the_user_hears_why_a_recording_ended() {
        let path = PathBuf::from(r"C:\nowhere\a.mp4");
        let good = outcome(path.clone(), None, Ok(()), 0);
        assert_eq!(good, Done { file: Some(path.clone()), words: String::new() });
        let full = outcome(path.clone(), Some(Stop::DiskFull), Ok(()), 3);
        assert!(full.file.is_some() && full.words.contains("full"));
        let slow = outcome(path.clone(), None, Ok(()), 3);
        assert!(slow.words.contains('3'));
        let broken = outcome(path, None, Err(E_FAIL.into()), 0);
        assert!(broken.file.is_none() && !broken.words.is_empty(), "a file that is not there is not offered");
    }
}
