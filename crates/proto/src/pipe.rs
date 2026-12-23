//! [INPUT]: depends on std::fs::File for pipe IO; depends on Win32 CreateNamedPipeW and SDDL for the server end
//! [OUTPUT]: provides Server, Clients, serve, the pipe names, ControlClient, FrameClient, Frame, answer_control, answer_frames
//! [POS]: the only transport between processes; the frame pipe crosses from the user session into the Windows camera service
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::{Request, Response};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::FromRawHandle;
use std::sync::Arc;
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HLOCAL, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, LocalFree};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCryptHash, BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;

/// Pictures for the window and the recorder.
pub fn frame_pipe() -> String {
    session_pipe("frames")
}

pub fn control_pipe() -> String {
    session_pipe("control")
}

/// Every signed-in user runs their own RustCam.
fn session_pipe(what: &str) -> String {
    let mut session = 0;
    let _ = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    format!(r"\\.\pipe\rustcam-{what}-{session}")
}

/// A new secret for one virtual camera, as text that fits into an attribute.
pub fn camera_secret() -> io::Result<String> {
    let mut bytes = [0; 32];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok()?;
    Ok(hex(&bytes))
}

/// Pictures for the camera service. Another user can create a virtual camera from our DLL too, and the
/// service loads it for them. So the app puts a secret on its own camera, Windows hands it to the DLL,
/// and the name is a hash of it: everybody can list the names of pipes, but nobody gets the secret from one.
pub fn camera_pipe(secret: &str) -> io::Result<String> {
    if secret.len() != 64 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut hash = [0; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, secret.as_bytes(), &mut hash) }.ok()?;
    Ok(format!(r"\\.\pipe\rustcam-camera-{}", hex(&hash)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Who can open a pipe.
#[derive(Clone, Copy)]
pub enum Clients {
    /// Programs of the user who owns the pipe.
    Owner,
    /// Also LocalService, the account of the Windows camera service.
    CameraService,
}

impl Clients {
    fn rule(self) -> PCWSTR {
        match self {
            Self::Owner => w!("D:P(A;;GA;;;OW)"),
            Self::CameraService => w!("D:P(A;;GA;;;LS)(A;;GA;;;OW)"),
        }
    }
}

const MAGIC: u32 = u32::from_le_bytes(*b"PKT3");
const HEADER: usize = 32;
/// Longest JSON line either control end accepts.
const MAX_LINE: u64 = 64 * 1024;

// ------------------------------------------------------------------- frames
/// One finished NV12 picture. `seq` grows by at least one per picture and starts at 1.
#[derive(Clone, Debug)]
pub struct Frame {
    pub seq: u64,
    pub pts_100ns: i64,
    pub width: u32,
    pub height: u32,
    pub data: Arc<Vec<u8>>,
}

/// Pull client: asks for a picture newer than the last one it received.
pub struct FrameClient {
    pipe: File,
    last_seq: u64,
}

impl FrameClient {
    pub fn connect(name: &str) -> io::Result<Self> {
        Ok(Self { pipe: open_client(name)?, last_seq: 0 })
    }

    /// Fills `out` and returns the picture's (width, height, pts). Returns None when
    /// the app has no newer picture within its wait window (about 200 ms).
    pub fn next(&mut self, out: &mut Vec<u8>) -> io::Result<Option<(u32, u32, i64)>> {
        self.pipe.write_all(&self.last_seq.to_le_bytes())?;
        let mut h = [0u8; HEADER];
        self.pipe.read_exact(&mut h)?;
        let u32_at = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap());
        if u32_at(0) != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad frame header"));
        }
        let (w, hgt, len) = (u32_at(4), u32_at(8), u32_at(12) as usize);
        if len == 0 {
            return Ok(None);
        }
        if len > crate::OUT_BYTES || len as u64 != w as u64 * hgt as u64 * 3 / 2 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad frame size"));
        }
        out.resize(len, 0);
        self.pipe.read_exact(out)?;
        self.last_seq = u64::from_le_bytes(h[16..24].try_into().unwrap());
        Ok(Some((w, hgt, i64::from_le_bytes(h[24..32].try_into().unwrap()))))
    }
}

/// Server side of one FrameClient. `wait_newer(seq)` blocks up to about 200 ms.
/// Returns when the client disconnects.
pub fn answer_frames(mut pipe: File, wait_newer: impl Fn(u64) -> Option<Frame>) -> io::Result<()> {
    let mut ask = [0u8; 8];
    loop {
        pipe.read_exact(&mut ask)?;
        let mut h = [0u8; HEADER];
        h[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        match wait_newer(u64::from_le_bytes(ask)) {
            None => pipe.write_all(&h)?,
            Some(f) => {
                h[4..8].copy_from_slice(&f.width.to_le_bytes());
                h[8..12].copy_from_slice(&f.height.to_le_bytes());
                h[12..16].copy_from_slice(&(f.data.len() as u32).to_le_bytes());
                h[16..24].copy_from_slice(&f.seq.to_le_bytes());
                h[24..32].copy_from_slice(&f.pts_100ns.to_le_bytes());
                pipe.write_all(&h)?;
                pipe.write_all(&f.data)?;
            }
        }
    }
}

// ------------------------------------------------------------------ control
/// JSON lines: one Request out, one Response back.
pub struct ControlClient {
    pipe: BufReader<File>,
}

impl ControlClient {
    pub fn connect() -> io::Result<Self> {
        Ok(Self { pipe: BufReader::new(open_client(&control_pipe())?) })
    }

    pub fn call(&mut self, request: &Request) -> io::Result<Response> {
        write_line(self.pipe.get_mut(), request)?;
        read_line(&mut self.pipe)?.ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }
}

/// Server side of one ControlClient. Returns when the client disconnects.
pub fn answer_control(pipe: File, handle: impl Fn(Request) -> Response) -> io::Result<()> {
    let mut pipe = BufReader::new(pipe);
    while let Some(request) = read_line(&mut pipe)? {
        write_line(pipe.get_mut(), &handle(request))?;
    }
    Ok(())
}

fn write_line(pipe: &mut File, value: &impl serde::Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    pipe.write_all(&line)
}

fn read_line<T: serde::de::DeserializeOwned>(pipe: &mut BufReader<File>) -> io::Result<Option<T>> {
    let mut line = Vec::new();
    pipe.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&line)?))
}

// ---------------------------------------------------------------- transport
/// A pipe name that this process owns. Clients can connect before `run` accepts them.
pub struct Server {
    name: HSTRING,
    clients: Clients,
    pipe: File,
}

impl Server {
    /// Fails with PermissionDenied if the name is already taken (another RustCam is running).
    pub fn bind(name: &str, clients: Clients) -> io::Result<Self> {
        let name = HSTRING::from(name);
        let pipe = create_instance(&name, clients, true)?;
        Ok(Self { name, clients, pipe })
    }

    /// Accepts clients until the process ends, one thread per client.
    pub fn run(self, on_client: impl Fn(File) + Send + Sync + 'static) {
        let Self { name, clients, mut pipe } = self;
        let on_client = Arc::new(on_client);
        loop {
            let connected = unsafe { ConnectNamedPipe(raw(&pipe), None) };
            // A client that connects between create and accept reports ERROR_PIPE_CONNECTED.
            let ok = match &connected {
                Ok(()) => true,
                Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
            };
            // Windows can be short of memory for a moment. This client waits, and the name stays ours.
            let next = loop {
                match create_instance(&name, clients, false) {
                    Ok(next) => break next,
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            };
            let client = std::mem::replace(&mut pipe, next);
            if ok {
                let on_client = on_client.clone();
                // Without a thread the client is dropped, and it connects again.
                let _ = std::thread::Builder::new().spawn(move || on_client(client));
            }
        }
    }
}

/// `Server::bind` and `run` in one call. Returns only if the bind fails.
pub fn serve(name: &str, clients: Clients, on_client: impl Fn(File) + Send + Sync + 'static) -> io::Result<()> {
    Server::bind(name, clients)?.run(on_client);
    Ok(())
}

fn create_instance(name: &HSTRING, clients: Clients, first: bool) -> io::Result<File> {
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(clients.rule(), SDDL_REVISION_1, &mut sd, None)?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let mut open = PIPE_ACCESS_DUPLEX;
        if first {
            open |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let handle = CreateNamedPipeW(
            name,
            open,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            1 << 20,
            1 << 16,
            0,
            Some(&sa),
        );
        let err = io::Error::last_os_error();
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        if handle.is_invalid() {
            return Err(err);
        }
        Ok(File::from_raw_handle(handle.0))
    }
}

fn raw(pipe: &File) -> windows::Win32::Foundation::HANDLE {
    use std::os::windows::io::AsRawHandle;
    windows::Win32::Foundation::HANDLE(pipe.as_raw_handle())
}

fn open_client(name: &str) -> io::Result<File> {
    for _ in 0..20 {
        // Identification only: a process that squats on the name must not act as the camera service.
        match OpenOptions::new().read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION.0).open(name) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => std::thread::sleep(Duration::from_millis(10)),
            Ok(pipe) => return if from_our_session(&pipe) { Ok(pipe) } else { Err(io::ErrorKind::PermissionDenied.into()) },
            other => return other,
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

/// Pipe names belong to the whole PC, so another signed-in user can take ours first. The camera
/// service runs in session 0 and asks a user's app, so it has nothing to compare.
fn from_our_session(pipe: &File) -> bool {
    let (mut ours, mut theirs) = (0, 0);
    unsafe {
        let _ = ProcessIdToSessionId(std::process::id(), &mut ours);
        ours == 0 || (GetNamedPipeServerSessionId(raw(pipe), &mut theirs).is_ok() && ours == theirs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Settings, State, Status};

    #[test]
    fn frames_and_control_round_trip() {
        const F: &str = r"\\.\pipe\rustcam-test-frames";
        const C: &str = r"\\.\pipe\rustcam-test-control";
        let data = Arc::new((0..crate::OUT_BYTES).map(|i| i as u8).collect::<Vec<_>>());
        let sent = data.clone();
        std::thread::spawn(move || {
            serve(F, Clients::CameraService, move |p| {
                let data = sent.clone();
                let _ = answer_frames(p, move |seen| {
                    (seen < 7).then(|| Frame { seq: 7, pts_100ns: 42, width: 1920, height: 1080, data: data.clone() })
                });
            })
        });
        std::thread::spawn(|| {
            serve(C, Clients::Owner, |p| {
                let _ = answer_control(p, |r| match r {
                    Request::Apply(settings) => Response::State(State {
                        settings, status: Status::Idle, ptz: None, luts: vec![], cameras: vec![], camera_error: None,
                    }),
                    _ => Response::Error("no".into()),
                });
            })
        });
        std::thread::sleep(Duration::from_millis(200));

        let mut frames = FrameClient { pipe: open_client(F).unwrap(), last_seq: 0 };
        let mut out = Vec::new();
        assert_eq!(frames.next(&mut out).unwrap(), Some((1920, 1080, 42)));
        assert_eq!(out, *data);
        assert_eq!(frames.next(&mut out).unwrap(), None, "same picture is not sent twice");

        let mut control = ControlClient { pipe: BufReader::new(open_client(C).unwrap()) };
        let settings = Settings { lut: Some("a.cube".into()), ..Default::default() };
        let Response::State(s) = control.call(&Request::Apply(settings.clone())).unwrap() else { panic!() };
        assert_eq!(s.settings, settings);
        assert_eq!(control.call(&Request::State).unwrap(), Response::Error("no".into()));
        // A second server on the same name must fail: that is the single-instance guard.
        assert!(serve(C, Clients::Owner, |_| {}).is_err());
    }

    #[test]
    fn each_virtual_camera_has_its_own_pipe() {
        let (ours, theirs) = (camera_secret().unwrap(), camera_secret().unwrap());
        let pipe = camera_pipe(&ours).unwrap();
        assert_eq!(pipe, camera_pipe(&ours).unwrap());
        assert_ne!(pipe, camera_pipe(&theirs).unwrap());
        assert!(!pipe.contains(&ours[..16]), "the name must not give the secret away");
        assert!(camera_pipe("").is_err() && camera_pipe("short").is_err());
    }
}
