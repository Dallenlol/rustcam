//! [INPUT]: depends on WinHTTP and BCrypt from Windows; depends on serde_json for GitHub's answer and on home from rustcam-proto
//! [OUTPUT]: provides Updater, Step, Release
//! [POS]: finds the newest release on GitHub, downloads its rustcam.exe and starts it with "install"; the installer in crates/app does the rest
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use anyhow::{bail, ensure, Context as _, Result};
use eframe::egui::Context;
use rustcam_proto::home;
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

/// Owner and name of the repository whose releases are the updates.
const REPOSITORY: &str = "Dallenlol/rustcam";
/// The file every release carries. It is the whole program and its own installer.
const FILE: &str = "rustcam.exe";
const ANSWER_LIMIT: usize = 4 << 20;
const FILE_LIMIT: usize = 200 << 20;
const TIMEOUT_MS: i32 = 15_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
    size: usize,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Idle,
    Checking,
    Current,
    Found(Release),
    /// 0.0..=1.0
    Loading(f32),
    Installing,
    Failed(String),
}

pub struct Updater {
    step: Arc<Mutex<Step>>,
    /// A recording runs. The installer closes the window, so it waits.
    pub hold: Arc<AtomicBool>,
    ctx: Context,
}

impl Updater {
    pub fn new(ctx: Context) -> Self {
        // The file of the last update. While its installer still runs, it stays for the next time.
        let _ = std::fs::remove_dir_all(folder());
        Self { step: Arc::new(Mutex::new(Step::Idle)), hold: Arc::default(), ctx }
    }

    pub fn step(&self) -> Step {
        self.step.lock().unwrap().clone()
    }

    /// Checks for an update, or installs the one that was found.
    pub fn go(&self) {
        let found = match self.step() {
            Step::Found(release) => Some(release),
            Step::Checking | Step::Loading(_) | Step::Installing => return,
            _ => None,
        };
        let (step, ctx, hold) = (self.step.clone(), self.ctx.clone(), self.hold.clone());
        let show = move |new: Step| {
            *step.lock().unwrap() = new;
            ctx.request_repaint();
        };
        show(if found.is_some() { Step::Loading(0.0) } else { Step::Checking });
        std::thread::spawn(move || {
            let done = match found {
                None => latest(REPOSITORY, FILE).map(|release| {
                    if number(&release.version) > number(env!("CARGO_PKG_VERSION")) { Step::Found(release) } else { Step::Current }
                }),
                Some(release) => download(&release, |part| show(Step::Loading(part))).and_then(|(file, _unchanged)| {
                    while hold.load(Relaxed) {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    show(Step::Installing);
                    // Ends when the update is in, which closes this window first, or when the user said no.
                    std::process::Command::new(file).arg("install").status().context("The update did not start")?;
                    Ok(Step::Idle)
                }),
            };
            show(done.unwrap_or_else(|error| Step::Failed(format!("{error:#}"))));
        });
    }
}

fn folder() -> PathBuf {
    home().join("update")
}

// ----------------------------------------------------------------- release
fn latest(repository: &str, file: &str) -> Result<Release> {
    let answer = get(&format!("https://api.github.com/repos/{repository}/releases/latest"), ANSWER_LIMIT, |_| ())?;
    read_release(&answer, repository, file)
}

fn read_release(answer: &[u8], repository: &str, file: &str) -> Result<Release> {
    let answer: serde_json::Value = serde_json::from_slice(answer).context("GitHub sent an answer that RustCam cannot read")?;
    let version = answer["tag_name"].as_str().context("The newest release has no version")?.trim_start_matches('v').to_owned();
    let assets = answer["assets"].as_array().map_or(&[] as &[_], Vec::as_slice);
    let asset = assets.iter().find(|asset| asset["name"] == file).with_context(|| format!("The newest release has no {file}"))?;
    let url = asset["browser_download_url"].as_str().unwrap_or_default().to_owned();
    ensure!(url.starts_with(&format!("https://github.com/{repository}/releases/download/")), "The newest release points to another place");
    // GitHub works it out itself when a file is uploaded.
    let sha256 = asset["digest"].as_str().and_then(|digest| digest.strip_prefix("sha256:")).context("The newest release has no checksum")?;
    Ok(Release { version, url, size: asset["size"].as_u64().unwrap_or(0) as usize, sha256: sha256.to_ascii_lowercase() })
}

/// The first three numbers in a version: "v1.2.3" is [1, 2, 3].
fn number(version: &str) -> [u64; 3] {
    let mut parts = version.split(|c: char| !c.is_ascii_digit()).filter_map(|part| part.parse().ok());
    std::array::from_fn(|_| parts.next().unwrap_or(0))
}

/// While the second value lives, no program can change the file that was checked.
fn download(release: &Release, progress: impl Fn(f32)) -> Result<(PathBuf, File)> {
    let content = get(&release.url, FILE_LIMIT, |bytes| progress((bytes as f32 / release.size.max(1) as f32).min(1.0)))?;
    let path = folder().join(FILE);
    let save = || {
        std::fs::create_dir_all(folder())?;
        std::fs::write(&path, content)?;
        let mut file = File::options().read(true).share_mode(FILE_SHARE_READ.0).open(&path)?;
        let mut saved = Vec::with_capacity(release.size);
        file.read_to_end(&mut saved)?;
        std::io::Result::Ok((file, saved))
    };
    let (file, saved) = save().context("The update cannot be saved")?;
    ensure!(sha256(&saved)? == release.sha256, "The download is damaged. Try again.");
    Ok((path, file))
}

fn sha256(content: &[u8]) -> Result<String> {
    let mut hash = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, content, &mut hash) }.ok()?;
    Ok(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

// -------------------------------------------------------------------- https
struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() {
            return Err(windows::core::Error::from_thread().into());
        }
        Ok(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Always encrypted; Windows checks the certificate, follows redirects and refuses one to plain http.
fn get(url: &str, limit: usize, progress: impl Fn(usize)) -> Result<Vec<u8>> {
    let (host, path) = url.strip_prefix("https://").and_then(|rest| rest.split_once('/')).context("not an https address")?;
    let (host, path) = (HSTRING::from(host), HSTRING::from(format!("/{path}")));
    let mut content = Vec::new();
    let sent = unsafe {
        let session = Handle::new(WinHttpOpen(w!("RustCam"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)?;
        let server = Handle::new(WinHttpConnect(session.0, &host, INTERNET_DEFAULT_HTTPS_PORT, 0))?;
        let nothing = PCWSTR::null();
        let request = Handle::new(WinHttpOpenRequest(server.0, w!("GET"), &path, nothing, nothing, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        let sent = WinHttpSendRequest(request.0, None, None, 0, 0, 0).and_then(|()| WinHttpReceiveResponse(request.0, null_mut()));
        if sent.is_ok() {
            let (mut status, mut size) = (0u32, 4u32);
            let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
            WinHttpQueryHeaders(request.0, what, nothing, Some((&raw mut status).cast()), &mut size, null_mut())?;
            match status {
                200 => {}
                404 => bail!("No version has been published yet."),
                403 | 429 => bail!("GitHub is busy. Try again in an hour."),
                other => bail!("GitHub answered with error {other}. Try again later."),
            }
        }
        sent.and_then(|()| {
            let mut block = vec![0u8; 64 << 10];
            loop {
                let mut got = 0;
                WinHttpReadData(request.0, block.as_mut_ptr().cast(), block.len() as u32, &mut got)?;
                if got == 0 || content.len() > limit {
                    return Ok(());
                }
                content.extend_from_slice(&block[..got as usize]);
                progress(content.len());
            }
        })
    };
    sent.context("GitHub cannot be reached. Check your internet connection")?;
    ensure!(content.len() <= limit, "The download is larger than it should be.");
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"tag_name":"v0.10.0","assets":[
        {"name":"notes.txt","browser_download_url":"x"},
        {"name":"rustcam.exe","size":8,"digest":"sha256:AB","browser_download_url":"https://github.com/a/b/releases/download/v0.10.0/rustcam.exe"}]}"#;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(number("v0.10.0") > number("0.9.12"));
        assert_eq!((number("1.2"), number("jq-1.8.1")), ([1, 2, 0], [1, 8, 1]));
    }

    #[test]
    fn the_right_file_of_a_release_is_found() {
        let release = read_release(ANSWER.as_bytes(), "a/b", FILE).unwrap();
        assert_eq!((release.version.as_str(), release.size, release.sha256.as_str()), ("0.10.0", 8, "ab"));
    }

    #[test]
    fn a_file_from_elsewhere_or_without_checksum_is_refused() {
        assert!(read_release(ANSWER.as_bytes(), "a/c", FILE).is_err());
        assert!(read_release(ANSWER.replace("digest", "x").as_bytes(), "a/b", FILE).is_err());
        assert!(read_release(b"{}", "a/b", FILE).is_err());
    }

    #[test]
    fn the_checksum_is_sha256() {
        assert_eq!(sha256(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    /// cargo test -p rustcam-panel --lib -- --ignored
    #[test]
    #[ignore = "downloads a small program from GitHub"]
    fn a_real_release_arrives_whole() {
        let release = latest("jqlang/jq", "jq-windows-amd64.exe").unwrap();
        let content = get(&release.url, FILE_LIMIT, |_| ()).unwrap();
        assert_eq!((content.len(), sha256(&content).unwrap()), (release.size, release.sha256.clone()));
        let missing = latest("jqlang/there-is-no-such-repository", FILE).unwrap_err().to_string();
        assert_eq!(missing, "No version has been published yet.");
    }
}
