//! [INPUT]: depends on ControlClient for the control pipe; depends on redraw from motion.rs to wake the window and Sight from sight.rs
//! [OUTPUT]: provides Remote (never blocks the UI), View and Link
//! [POS]: the panel's only path to the engine; one worker thread sends the latest value of each control, and polls State while the window can be seen
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::motion::redraw;
use crate::sight::Sight;
use eframe::egui::Context;
use rustcam_proto::pipe::ControlClient;
use rustcam_proto::{Axis, Request, Response, Settings, State, Status};
use std::io;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(500);
/// While the camera starts, so that the first picture shows without delay.
const POLL_STARTING: Duration = Duration::from_millis(100);
/// Shortest time between two rounds of commands: one per picture. The engine moves the camera
/// once per picture, so more rounds would only replace each other there.
const PACE: Duration = Duration::from_millis(33);

#[derive(Clone, PartialEq)]
pub enum Link {
    Connecting,
    Offline,
    Online(State),
}

/// What the window draws in one frame.
pub struct View {
    pub link: Link,
    /// The state includes every edit made here, so it may replace the controls' values.
    pub settled: bool,
    /// Why the last look change or LUT import failed.
    pub problem: Option<String>,
}

/// Edits not sent yet. A newer value for the same control replaces the older one.
#[derive(Default)]
struct Pending {
    settings: Option<Settings>,
    luts: Vec<String>,
    moves: Vec<(Axis, i32)>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.settings.is_none() && self.luts.is_empty() && self.moves.is_empty()
    }
}

struct Desk {
    pending: Pending,
    /// Edits made, and how many of them the current link has seen.
    edits: u64,
    seen: u64,
    link: Link,
    problem: Option<String>,
}

#[derive(Clone)]
pub struct Remote {
    desk: Arc<(Mutex<Desk>, Condvar)>,
    ctx: Context,
}

impl Remote {
    pub fn start(ctx: Context, sight: Sight) -> Self {
        let desk = Desk { pending: Pending::default(), edits: 0, seen: 0, link: Link::Connecting, problem: None };
        let remote = Self { desk: Arc::new((Mutex::new(desk), Condvar::new())), ctx };
        let worker = remote.clone();
        std::thread::spawn(move || worker.work(sight));
        remote
    }

    pub fn view(&self) -> View {
        let desk = self.desk.0.lock().unwrap();
        View { link: desk.link.clone(), settled: desk.edits == desk.seen, problem: desk.problem.clone() }
    }

    pub fn apply(&self, settings: Settings) {
        self.edit(|pending| pending.settings = Some(settings));
    }

    pub fn move_to(&self, axis: Axis, value: i32) {
        self.edit(|pending| {
            pending.moves.retain(|(other, _)| *other != axis);
            pending.moves.push((axis, value));
        });
    }

    pub fn import(&self, path: &Path) {
        self.edit(|pending| pending.luts.push(path.to_string_lossy().into_owned()));
    }

    /// Saves on the caller's thread: the window's process ends right after and would take
    /// the worker with it.
    pub fn save(settings: Settings) {
        if let Ok(mut client) = ControlClient::connect() {
            let _ = client.call(&Request::Apply(settings));
        }
    }

    pub fn quit_app(settings: Settings) {
        Self::save(settings);
        if let Ok(mut client) = ControlClient::connect() {
            let _ = client.call(&Request::Quit);
        }
    }

    fn edit(&self, change: impl FnOnce(&mut Pending)) {
        let (desk, wake) = &*self.desk;
        let mut desk = desk.lock().unwrap();
        change(&mut desk.pending);
        desk.edits += 1;
        drop(desk);
        wake.notify_one();
        // Controls drawn before this edit show it in the next pass, not when the engine answers.
        redraw(&self.ctx);
    }

    fn work(&self, sight: Sight) {
        let (desk, wake) = &*self.desk;
        let mut client = None;
        let mut problem = None;
        let mut poll = Duration::ZERO; // the first round starts at once
        let mut sent: Option<Instant> = None;
        loop {
            let guard = desk.lock().unwrap();
            let (guard, _) = wake.wait_timeout_while(guard, poll, |d| d.pending.is_empty()).unwrap();
            let edited = !guard.pending.is_empty();
            drop(guard);
            if edited {
                // Only edits wait for each other. What arrives meanwhile replaces older values.
                if let Some(sent) = sent {
                    std::thread::sleep(PACE.saturating_sub(sent.elapsed()));
                }
                sent = Some(Instant::now());
            } else if !sight.visible() {
                poll = POLL;
                continue;
            }
            let (pending, edits) = {
                let mut desk = desk.lock().unwrap();
                (std::mem::take(&mut desk.pending), desk.edits)
            };
            let link = round(&mut client, pending, &mut problem).map_or(Link::Offline, Link::Online);
            poll = poll_after(&link);
            let news = {
                let mut desk = desk.lock().unwrap();
                let news = desk.link != link || desk.problem != problem;
                desk.seen = edits;
                desk.link = link;
                desk.problem = problem.clone();
                news
            };
            if edited || news {
                redraw(&self.ctx);
            }
        }
    }
}

fn poll_after(link: &Link) -> Duration {
    match link {
        Link::Online(State { status: Status::Idle | Status::Starting, .. }) => POLL_STARTING,
        _ => POLL,
    }
}

/// One round over the pipe. A broken client is dropped, so the next round reconnects.
fn round(client: &mut Option<ControlClient>, pending: Pending, problem: &mut Option<String>) -> io::Result<State> {
    let mut pipe = match client.take() {
        Some(pipe) => pipe,
        None => ControlClient::connect()?,
    };
    let state = exchange(pending, problem, |request| pipe.call(request))?;
    *client = Some(pipe);
    Ok(state)
}

/// Sends the edits, or asks for the state when no edit brought one back.
/// Settings go before imports: they still name the old LUT, and an import selects the new one.
fn exchange(
    pending: Pending,
    problem: &mut Option<String>,
    mut call: impl FnMut(&Request) -> io::Result<Response>,
) -> io::Result<State> {
    if pending.settings.is_some() || !pending.luts.is_empty() {
        *problem = None;
    }
    let settings = pending.settings.into_iter().map(Request::Apply);
    let luts = pending.luts.into_iter().map(|path| Request::ImportLut { path });
    let moves = pending.moves.into_iter().map(|(axis, value)| Request::Move { axis, value });
    let mut state = None;
    for request in settings.chain(luts).chain(moves) {
        match call(&request)? {
            Response::State(new) => state = Some(new),
            // A refused move shows up by itself: the status changes or the control goes back.
            Response::Error(_) if matches!(request, Request::Move { .. }) => {}
            Response::Error(why) => *problem = Some(why),
        }
    }
    match state {
        Some(state) => Ok(state),
        None => match call(&Request::State)? {
            Response::State(state) => Ok(state),
            Response::Error(why) => Err(io::Error::other(why)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Response {
        Response::State(State { settings: Settings::default(), status: Status::Idle, ptz: None, luts: vec![], cameras: vec![], camera_error: None })
    }

    #[test]
    fn a_starting_camera_is_asked_more_often() {
        let Response::State(mut state) = state() else { panic!() };
        assert_eq!(poll_after(&Link::Online(state.clone())), POLL_STARTING);
        state.status = Status::Live { fps: 30.0 };
        assert_eq!(poll_after(&Link::Online(state)), POLL);
        assert_eq!(poll_after(&Link::Offline), POLL);
    }

    #[test]
    fn a_failed_import_is_reported_until_the_look_changes() {
        let mut problem = None;
        let pending = Pending { luts: vec!["a.txt".into()], ..Default::default() };
        let answer = exchange(pending, &mut problem, |request| {
            Ok(if *request == Request::State { state() } else { Response::Error("not a LUT".into()) })
        });
        assert!(answer.is_ok());
        assert_eq!(problem.as_deref(), Some("not a LUT"));

        exchange(Pending::default(), &mut problem, |_| Ok(state())).unwrap();
        assert!(problem.is_some(), "a poll keeps the message");

        let pending = Pending { settings: Some(Settings::default()), ..Default::default() };
        exchange(pending, &mut problem, |_| Ok(state())).unwrap();
        assert!(problem.is_none());
    }

    #[test]
    fn settings_go_before_imports_and_a_quiet_round_polls() {
        let mut sent = Vec::new();
        let pending = Pending {
            settings: Some(Settings::default()),
            luts: vec!["b.cube".into()],
            moves: vec![(Axis::Zoom, 200)],
        };
        exchange(pending, &mut None, |r| { sent.push(r.clone()); Ok(state()) }).unwrap();
        assert!(matches!(sent[..], [Request::Apply(_), Request::ImportLut { .. }, Request::Move { .. }]));

        sent.clear();
        exchange(Pending::default(), &mut None, |r| { sent.push(r.clone()); Ok(state()) }).unwrap();
        assert_eq!(sent, [Request::State]);
    }
}
