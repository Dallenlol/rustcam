//! [INPUT]: depends on WASAPI (shared mode, event driven) and the Windows list of recording devices; depends on timeline.rs for the sound format and base.rs
//! [OUTPUT]: provides Mic (never blocks its callers), MicChoice, MicInfo, Packet, Sound
//! [POS]: the microphone thread: level for the window, every sample for recorder.rs while a recording runs
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::base::{lock, take_text};
use crate::clock::SECOND;
use crate::timeline::{CHANNELS, RATE};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{Owned, Result, HSTRING};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{ERROR_NOT_FOUND, E_ACCESSDENIED};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// How much Windows keeps for us. The thread wakes up every 10 ms; the rest is for a busy PC.
const BUFFER: i64 = SECOND / 2;
const RETRY: Duration = Duration::from_millis(500);
/// How often the list of microphones is read again while the window is open.
const LIST_AGE: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MicInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MicChoice {
    /// The one Windows uses for recording.
    #[default]
    Automatic,
    /// `MicInfo::id`
    Device(String),
    Off,
}

#[derive(Clone, Copy)]
pub struct Packet {
    /// When its first frame was heard, on the clock from clock.rs. None when the device did not know.
    pub at: Option<i64>,
    pub frames: usize,
}

/// Packets and, one after the other, their samples.
#[derive(Default)]
pub struct Sound {
    pub packets: Vec<Packet>,
    pub samples: Vec<i16>,
}

impl Sound {
    pub fn clear(&mut self) {
        self.packets.clear();
        self.samples.clear();
    }
}

pub struct Mic {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Shared {
    order: Mutex<Order>,
    changed: Condvar,
    /// Some while a recording collects.
    sound: Mutex<Option<Sound>>,
    /// Loudest sample since the window last asked.
    peak: AtomicU32,
    view: Mutex<View>,
}

#[derive(Clone, Default, PartialEq)]
struct Order {
    choice: MicChoice,
    wanted: bool,
    quit: bool,
}

#[derive(Clone, Default)]
pub struct View {
    pub mics: Vec<MicInfo>,
    /// Why there is no sound although a microphone is chosen.
    pub problem: Option<&'static str>,
}

// ---------------------------------------------------- for the other threads
impl Mic {
    pub fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        Self { shared, thread: Some(std::thread::spawn(move || worker.run())) }
    }

    pub fn choose(&self, choice: MicChoice) {
        self.order(|order| order.choice = choice);
    }

    /// Windows shows a microphone sign while it is open, so a hidden window lets go of it.
    pub fn set_wanted(&self, wanted: bool) {
        self.order(|order| order.wanted = wanted);
    }

    fn order(&self, edit: impl FnOnce(&mut Order)) {
        let mut order = lock(&self.shared.order);
        let before = order.clone();
        edit(&mut order);
        if *order != before {
            self.shared.changed.notify_all();
        }
    }

    pub fn view(&self) -> View {
        lock(&self.shared.view).clone()
    }

    /// Loudest sample since the last call, 0.0..=1.0.
    pub fn peak(&self) -> f32 {
        self.shared.peak.swap(0, Relaxed) as f32 / 32768.0
    }

    /// From now on every packet is kept until `take`.
    pub fn collect(&self, on: bool) {
        *lock(&self.shared.sound) = on.then(Sound::default);
    }

    /// Exchanges what was collected for `empty`, whose memory is reused.
    pub fn take(&self, empty: &mut Sound) {
        empty.clear();
        if let Some(sound) = lock(&self.shared.sound).as_mut() {
            std::mem::swap(sound, empty);
        }
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.order(|order| order.quit = true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ------------------------------------------------------- microphone thread
impl Shared {
    fn run(&self) {
        // Fails only if the thread already has another COM mode; it is ours alone.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        loop {
            let order = lock(&self.order).clone();
            if order.quit {
                return;
            }
            let problem = if order.wanted {
                let end = self.devices().and_then(|devices| self.listen(&devices, &order));
                end.err().map(|error| explain(&error))
            } else {
                None
            };
            self.peak.store(0, Relaxed);
            let retry = problem.is_some();
            lock(&self.view).problem = problem;
            // A changed order is obeyed at once, a failed device is tried again soon.
            let guard = lock(&self.order);
            let same = |now: &mut Order| *now == order;
            if retry {
                drop(self.changed.wait_timeout_while(guard, RETRY, same));
            } else {
                drop(self.changed.wait_while(guard, same));
            }
        }
    }

    fn devices(&self) -> Result<IMMDeviceEnumerator> {
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
    }

    /// Ok when the order changed, Err when the microphone went away.
    fn listen(&self, devices: &IMMDeviceEnumerator, order: &Order) -> Result<()> {
        // The list comes first, so that a broken device can be replaced by hand.
        self.list(devices)?;
        let mut listed = Instant::now();
        let mut line = match &order.choice {
            MicChoice::Off => None,
            choice => Some(Line::open(devices, choice)?),
        };
        lock(&self.view).problem = None;
        loop {
            match &line {
                Some(line) => line.drain(|samples, packet| self.hear(samples, packet))?,
                None => std::thread::sleep(Duration::from_millis(100)),
            }
            if *lock(&self.order) != *order {
                return Ok(());
            }
            if listed.elapsed() > LIST_AGE {
                self.list(devices)?;
                listed = Instant::now();
                // Follows a new Windows default, for example a headset, but never in the middle of a recording.
                let moved = match (&order.choice, &line) {
                    (MicChoice::Automatic, Some(line)) => {
                        default_mic(devices).and_then(|mic| id_of(&mic)).is_ok_and(|id| id != line.id)
                    }
                    _ => false,
                };
                if moved && lock(&self.sound).is_none() {
                    line = Some(Line::open(devices, &order.choice)?);
                }
            }
        }
    }

    /// `samples` is None for a silent packet.
    fn hear(&self, samples: Option<&[i16]>, packet: Packet) {
        let loudest = samples.unwrap_or_default().iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        self.peak.fetch_max(loudest as u32, Relaxed);
        if let Some(sound) = lock(&self.sound).as_mut() {
            sound.packets.push(packet);
            match samples {
                Some(samples) => sound.samples.extend_from_slice(samples),
                None => sound.samples.resize(sound.samples.len() + packet.frames * CHANNELS, 0),
            }
        }
    }

    fn list(&self, devices: &IMMDeviceEnumerator) -> Result<()> {
        let mut mics = Vec::new();
        unsafe {
            let found = devices.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            for i in 0..found.GetCount()? {
                // One that disappears meanwhile is left out.
                let read = || -> Result<MicInfo> {
                    let mic = found.Item(i)?;
                    let name = mic.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                    Ok(MicInfo { id: id_of(&mic)?, name })
                };
                mics.extend(read());
            }
        }
        lock(&self.view).mics = mics;
        Ok(())
    }
}

fn default_mic(devices: &IMMDeviceEnumerator) -> Result<IMMDevice> {
    unsafe { devices.GetDefaultAudioEndpoint(eCapture, eConsole) }
}

fn id_of(mic: &IMMDevice) -> Result<String> {
    unsafe { Ok(take_text(mic.GetId()?).to_string_lossy()) }
}

fn explain(error: &windows::core::Error) -> &'static str {
    match error.code() {
        E_ACCESSDENIED => "Windows blocks the microphone. Allow it under Settings, Privacy, Microphone.",
        code if code == ERROR_NOT_FOUND.to_hresult() => "No microphone found.",
        AUDCLNT_E_DEVICE_IN_USE => "Another app uses this microphone alone.",
        _ => "The microphone does not answer.",
    }
}

// -------------------------------------------------------------------- line
/// An open microphone that delivers 48 kHz 16-bit stereo, whatever its own format is.
struct Line {
    id: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    ready: Owned<windows::Win32::Foundation::HANDLE>,
}

impl Line {
    fn open(devices: &IMMDeviceEnumerator, choice: &MicChoice) -> Result<Self> {
        let block = (CHANNELS * size_of::<i16>()) as u16;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * block as u32,
            nBlockAlign: block,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        unsafe {
            let mic = match choice {
                MicChoice::Device(id) => devices.GetDevice(&HSTRING::from(id.as_str()))?,
                MicChoice::Automatic | MicChoice::Off => default_mic(devices)?,
            };
            let client: IAudioClient = mic.Activate(CLSCTX_ALL, None)?;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
            let ready = Owned::new(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(*ready)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self { id: id_of(&mic)?, client, capture, ready })
        }
    }

    /// Waits up to 100 ms, then hands over everything that is there.
    fn drain(&self, mut hear: impl FnMut(Option<&[i16]>, Packet)) -> Result<()> {
        unsafe {
            WaitForSingleObject(*self.ready, 100);
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut at) = (null_mut(), 0, 0, 0);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))?;
                let has = |flag: _AUDCLNT_BUFFERFLAGS| flags & flag.0 as u32 != 0;
                let silent = has(AUDCLNT_BUFFERFLAGS_SILENT) || data.is_null();
                let packet = Packet { at: (!has(AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR)).then_some(at as i64), frames: frames as usize };
                hear((!silent).then(|| std::slice::from_raw_parts(data.cast::<i16>(), packet.frames * CHANNELS)), packet);
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(at: i64, frames: usize) -> Packet {
        Packet { at: Some(at), frames }
    }

    #[test]
    fn sound_is_kept_only_while_a_recording_collects() {
        let shared = Shared::default();
        shared.hear(Some(&[100, -200]), packet(1, 1));
        assert!(lock(&shared.sound).is_none());
        assert_eq!(shared.peak.load(Relaxed), 200, "the level works without a recording");

        *lock(&shared.sound) = Some(Sound::default());
        shared.hear(Some(&[1, 2, 3, i16::MIN]), packet(2, 2));
        shared.hear(None, packet(3, 2));
        let sound = lock(&shared.sound).take().unwrap();
        assert_eq!(sound.samples, [1, 2, 3, i16::MIN, 0, 0, 0, 0]);
        assert_eq!(sound.packets.iter().map(|p| p.frames).sum::<usize>() * CHANNELS, sound.samples.len());
        assert_eq!(shared.peak.load(Relaxed), 32768);
    }

    #[test]
    fn every_problem_has_words() {
        for code in [E_ACCESSDENIED, ERROR_NOT_FOUND.to_hresult(), AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_DEVICE_INVALIDATED] {
            assert!(explain(&code.into()).ends_with('.'));
        }
    }
}
