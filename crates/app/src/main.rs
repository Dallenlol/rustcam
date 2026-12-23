//! [INPUT]: depends on every module of this crate; depends on rustcam-panel for the "panel" mode and on the pipes of rustcam-proto
//! [OUTPUT]: provides rustcam.exe: no argument, silent, panel, install, uninstall, ctl <json>
//! [POS]: picks the mode and wires the tray app together; the logic lives in the modules
//! [PROTOCOL]: Update this header on change, then check AGENTS.md
#![windows_subsystem = "windows"]

mod base;
mod engine;
mod install;
mod log;
mod panel;
mod slate;
mod store;
mod tray;
mod vcam;
mod win;

use anyhow::{ensure, Context, Result};
use engine::Engine;
use rustcam_proto::pipe::{control_pipe, frame_pipe, Clients, ControlClient, Server};
use rustcam_proto::{Request, Response};
use std::io::ErrorKind;
use std::process::exit;
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;
use store::Store;
use vcam::VirtualCamera;
use windows::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_UNKNOWN};
use windows::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
use windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR;

fn main() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect();
    let done = match args.first().map(String::as_str) {
        None => run_app(true),
        Some(install::SILENT) => run_app(false),
        Some("panel") => {
            log_panics();
            rustcam_panel::run(Some(rustcam_studio::recorder))
        }
        Some("install") => needs_windows_11().and_then(|()| install::install()),
        Some("uninstall") => install::uninstall(),
        Some(install::STEP_INSTALL) => install::install_machine(),
        Some(install::STEP_UNINSTALL) => install::uninstall_machine(),
        Some("ctl") => exit(ctl(&args[1..].join(" "))),
        Some(other) => Err(anyhow::anyhow!("\"{other}\" is not a RustCam command.")),
    };
    if let Err(e) = done {
        win::tell(&format!("{e:#}"), MB_ICONERROR);
        exit(1);
    }
}

/// A windowless program has nowhere to print a panic.
fn log_panics() {
    std::panic::set_hook(Box::new(|info| log::write(&info.to_string())));
}

fn needs_windows_11() -> Result<()> {
    ensure!(vcam::is_supported(), "RustCam needs Windows 11, build 22000 or later.");
    Ok(())
}

/// `by_hand` is false at sign-in, when nothing may pop up.
fn run_app(by_hand: bool) -> Result<()> {
    needs_windows_11()?;
    if by_hand && !install::running_installed()? && !install::offer()? {
        return Ok(());
    }
    ensure!(
        !install::raised_by_user()?,
        "RustCam does not run as administrator, because its own window could not reach it. Start it the normal way."
    );
    // Both names before any thread: the control pipe decides which of two copies stays, and only that
    // one goes on to the frame pipe.
    let control_server = match Server::bind(&control_pipe(), Clients::Owner) {
        Ok(pipe) => pipe,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            ensure!(
                !ControlClient::connect().is_err_and(|e| e.kind() == ErrorKind::PermissionDenied),
                "RustCam could not start, because another user of this PC holds its channel."
            );
            if by_hand {
                panel::open();
            }
            return Ok(());
        }
        Err(e) => return Err(anyhow::Error::new(e).context("RustCam could not start")),
    };
    let frame_server = Server::bind(&frame_pipe(), Clients::Owner).context("RustCam could not start, because another program uses its picture channel")?;
    log_panics();
    let engine = Arc::new(Engine::new(Store::open(base::home())));

    let control = engine.clone();
    std::thread::spawn(move || control.serve_control(control_server));
    let frames = engine.clone();
    std::thread::spawn(move || frames.serve_frames(frame_server));
    let (finished, video_done) = channel::<()>();
    let video = engine.clone();
    std::thread::spawn(move || {
        let _finished = finished;
        video.run_video();
    });
    let camera = VirtualCamera::start(engine.clone());

    if by_hand {
        panel::open();
    }
    let shown = tray::run(engine.clone());

    panel::close();
    engine.quit();
    engine.save();
    camera.stop();
    // Lets go of the camera in an orderly way; a stuck driver must not keep the app alive.
    let _ = video_done.recv_timeout(Duration::from_secs(3));
    shown.context("RustCam could not show its icon near the clock")
}

/// Sends one request to the running app and prints the reply. Returns the exit code.
fn ctl(json: &str) -> i32 {
    // A windowless program starts without a console, unless its output is redirected.
    unsafe {
        let redirected = GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|out| GetFileType(out) != FILE_TYPE_UNKNOWN);
        if !redirected {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    let reply = || -> Result<(Response, String)> {
        let request: Request = serde_json::from_str(json).context("not a valid request")?;
        let mut client = ControlClient::connect().context("RustCam is not running")?;
        let response = client.call(&request).context("RustCam did not answer")?;
        let text = serde_json::to_string(&response)?;
        Ok((response, text))
    };
    match reply() {
        Ok((response, text)) => {
            println!("{text}");
            matches!(response, Response::Error(_)) as i32
        }
        Err(e) => {
            eprintln!("{e:#}");
            1
        }
    }
}
