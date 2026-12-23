//! [INPUT]: depends on IMFVirtualCamera from Media Foundation; depends on source_registered from install.rs and Engine for error reports
//! [OUTPUT]: provides VirtualCamera, is_supported
//! [POS]: puts "RustCam" into every app's camera list while the tray app runs; the source DLL asks for the pictures on a pipe that belongs to this one camera
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::engine::Engine;
use crate::{install, log};
use rustcam_proto::pipe::{camera_pipe, camera_secret, Clients, Server};
use rustcam_proto::{CAMERA_NAME, CAMERA_SECRET, SOURCE_CLSID_STR};
use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use windows::core::{s, w, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{E_ACCESSDENIED, E_NOTIMPL, E_UNEXPECTED, REGDB_E_CLASSNOTREG};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// Lives on its own thread, because Windows can take seconds to answer.
pub struct VirtualCamera {
    stop: Sender<()>,
    /// Disconnects when the thread has removed the camera.
    done: Receiver<()>,
}

impl VirtualCamera {
    pub fn start(engine: Arc<Engine>) -> Self {
        let (stop, stopped) = channel::<()>();
        let (finished, done) = channel::<()>();
        std::thread::spawn(move || {
            let _finished = finished;
            match create() {
                Ok((camera, pictures)) => {
                    log::write("virtual camera registered");
                    std::thread::spawn(move || engine.serve_frames(pictures));
                    // Returns when stop() drops the sender.
                    let _ = stopped.recv();
                    unsafe {
                        let _ = camera.Remove();
                        let _ = camera.Shutdown();
                    }
                }
                Err(why) => engine.set_camera_error(why),
            }
        });
        Self { stop, done }
    }

    /// Takes the camera out of every list. Windows does the same when the process ends, so a
    /// camera service that hangs only costs the timeout.
    pub fn stop(self) {
        drop(self.stop);
        let _ = self.done.recv_timeout(Duration::from_secs(3));
    }
}

/// The error text goes to the user as is.
fn create() -> Result<(IMFVirtualCamera, Server), String> {
    const NOT_INSTALLED: &str = "Other apps cannot see the camera until RustCam is installed.";
    if !install::source_registered() {
        return Err(NOT_INSTALLED.into());
    }
    register().map_err(|e| match e.code() {
        REGDB_E_CLASSNOTREG => NOT_INSTALLED.into(),
        E_ACCESSDENIED => "Windows is blocking the camera. Allow desktop apps in Settings > Privacy & security > Camera, then restart RustCam.".into(),
        _ => format!("Windows could not start the virtual camera: {e}"),
    })
}

/// The camera and the pipe on which its source asks for pictures.
fn register() -> windows::core::Result<(IMFVirtualCamera, Server)> {
    let secret = camera_secret()?;
    let pictures = Server::bind(&camera_pipe(&secret)?, Clients::CameraService)?;
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let (name, class) = (HSTRING::from(CAMERA_NAME), HSTRING::from(SOURCE_CLSID_STR));
        let mut camera: Option<IMFVirtualCamera> = None;
        let create = create_function().ok_or(E_NOTIMPL)?;
        create(
            MFVirtualCameraType_SoftwareCameraSource,
            MFVirtualCameraLifetime_Session,
            MFVirtualCameraAccess_CurrentUser,
            PCWSTR(name.as_ptr()),
            PCWSTR(class.as_ptr()),
            std::ptr::null(),
            0,
            (&raw mut camera).cast(),
        )
        .ok()?;
        let camera = camera.ok_or(E_UNEXPECTED)?;
        camera.SetString(&GUID::from_u128(CAMERA_SECRET), &HSTRING::from(secret))?;
        camera.Start(None)?;
        Ok((camera, pictures))
    }
}

/// MFCreateVirtualCamera as mfvirtualcamera.h declares it.
type CreateFunction = unsafe extern "system" fn(
    MFVirtualCameraType,
    MFVirtualCameraLifetime,
    MFVirtualCameraAccess,
    PCWSTR,
    PCWSTR,
    *const GUID,
    u32,
    *mut *mut c_void,
) -> HRESULT;

/// Windows before build 22000 does not have it. Imported the usual way it would keep the exe from
/// starting there, with an error that nobody understands.
fn create_function() -> Option<CreateFunction> {
    unsafe {
        let library = LoadLibraryExW(w!("mfsensorgroup.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let function = GetProcAddress(library, s!("MFCreateVirtualCamera"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateFunction>(function))
    }
}

pub fn is_supported() -> bool {
    create_function().is_some()
}
