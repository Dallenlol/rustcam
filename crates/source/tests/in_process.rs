//! [INPUT]: depends on the DLL exports of rustcam_source as plain functions; depends on IMFSourceReader as the reader; depends on serve and answer_frames from rustcam_proto
//! [OUTPUT]: provides one test of the whole source: black without the app, then the age of the pictures of a stand-in app, then shutdown
//! [POS]: stands in for the camera service and for the app, with no registry entry and no admin rights
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use rustcam_proto::pipe::{answer_frames, camera_pipe, serve, Clients, Frame};
use rustcam_proto::{CAMERA_SECRET, OUT_BYTES, OUT_HEIGHT, OUT_WIDTH, SOURCE_CLSID};
use rustcam_source::{DllCanUnloadNow, DllGetClassObject};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{Interface, Result, GUID, HSTRING};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, S_FALSE, S_OK};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, IClassFactory, COINIT_MULTITHREADED};

const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const SAMPLES: usize = 15;
/// Samples read after the first picture of the stand-in app: four seconds, four late pictures.
const LIVE_SAMPLES: usize = 120;
const PERIOD: Duration = Duration::from_micros(33_333);
const LATE: Duration = Duration::from_millis(15);
/// Luma of the stand-in app's pictures; their first 8 bytes carry the picture's number.
const GREY: u8 = 200;

struct Seen {
    black_times: Vec<i64>,
    /// Number and age of each sample's picture when ReadSample returned it.
    pictures: Vec<(u64, Duration)>,
}

// One test, because the pipe name and DllCanUnloadNow belong to the whole process.
#[test]
fn streams_black_and_then_the_newest_pictures_of_the_app() {
    // ReadSample blocks, so a stalled stream shows up as this timeout and not as a hang.
    let (done, result) = channel();
    thread::spawn(move || done.send(unsafe { read_stream() }));
    let seen = result.recv_timeout(Duration::from_secs(20)).expect("the stream stalled or an assertion failed").unwrap();
    let times = seen.black_times;

    assert!(times.windows(2).all(|pair| pair[0] < pair[1]), "timestamps rise: {times:?}");
    let average_ms = (times[SAMPLES - 1] - times[0]) / 10_000 / (SAMPLES as i64 - 1);
    assert!((25..=60).contains(&average_ms), "average frame time is {average_ms} ms");

    let mut fresh = seen.pictures;
    assert!(fresh.windows(2).all(|pair| pair[0].0 <= pair[1].0), "pictures never go back");
    fresh.dedup_by_key(|picture| picture.0);
    let mut ages: Vec<Duration> = fresh.iter().map(|picture| picture.1).collect();
    ages.sort();
    let (median, p95) = (ages[ages.len() / 2], ages[ages.len() * 95 / 100]);
    println!("{} new pictures in {LIVE_SAMPLES} samples; age median {median:?}, 95% {p95:?}", fresh.len());
    assert!(fresh.len() >= LIVE_SAMPLES * 9 / 10, "only {} new pictures", fresh.len());
    assert!(median < Duration::from_millis(10), "one late picture delays all later ones: median age {median:?}");

    // Everything is released: a reference cycle would keep the DLL loaded in the service.
    let deadline = Instant::now() + Duration::from_secs(2);
    while DllCanUnloadNow() != S_OK {
        assert!(Instant::now() < deadline, "a COM object leaked");
        thread::sleep(Duration::from_millis(20));
    }
}

// ---------------------------------------------------------- stand-in app
#[derive(Default)]
struct App {
    newest: Mutex<(Option<Frame>, Vec<Instant>)>,
    fresh: Condvar,
}

impl App {
    /// Films until the test process ends.
    fn start() -> Arc<Self> {
        let app = Arc::new(Self::default());
        let (server, camera) = (app.clone(), app.clone());
        thread::spawn(move || {
            let served = serve(&camera_pipe(SECRET).unwrap(), Clients::CameraService, move |client| {
                let _ = answer_frames(client, |seen| server.wait_newer(seen));
            });
            panic!("the pipe is taken: {served:?}");
        });
        thread::spawn(move || camera.film());
        app
    }

    fn wait_newer(&self, seen: u64) -> Option<Frame> {
        let stale = |newest: &mut (Option<Frame>, Vec<Instant>)| newest.0.as_ref().is_none_or(|frame| frame.seq <= seen);
        let (newest, _) = self.fresh.wait_timeout_while(self.newest.lock().unwrap(), Duration::from_millis(200), stale).unwrap();
        newest.0.as_ref().filter(|frame| frame.seq > seen).cloned()
    }

    /// 30 pictures a second; one a second is late.
    fn film(&self) {
        let start = Instant::now();
        let mut picture = vec![GREY; OUT_BYTES];
        for seq in 1u64.. {
            let late = if seq % 30 == 0 { LATE } else { Duration::ZERO };
            thread::sleep((start + PERIOD * seq as u32 + late).saturating_duration_since(Instant::now()));
            picture[..8].copy_from_slice(&seq.to_le_bytes());
            let data = Arc::new(picture.clone());
            let mut newest = self.newest.lock().unwrap();
            newest.0 = Some(Frame { seq, pts_100ns: 0, width: OUT_WIDTH, height: OUT_HEIGHT, data });
            newest.1.push(Instant::now());
            self.fresh.notify_all();
        }
    }

    fn finished_at(&self, seq: u64) -> Instant {
        self.newest.lock().unwrap().1[seq as usize - 1]
    }
}

// ---------------------------------------------------------------- reader
unsafe fn class_object(clsid: u128, factory: &mut Option<IClassFactory>) -> windows::core::HRESULT {
    let object = factory as *mut Option<IClassFactory> as *mut *mut std::ffi::c_void;
    unsafe { DllGetClassObject(&GUID::from_u128(clsid), &IClassFactory::IID, object) }
}

unsafe fn read_stream() -> Result<Seen> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;

        let mut factory = None;
        assert_eq!(class_object(1, &mut factory), CLASS_E_CLASSNOTAVAILABLE);
        assert!(factory.is_none());
        class_object(SOURCE_CLSID, &mut factory).ok()?;
        let activator: IMFActivate = factory.expect("a class factory").CreateInstance(None)?;
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        assert!(activator.ActivateObject::<IMFMediaSource>().is_err(), "a camera without a secret gets no pictures");
        activator.SetString(&GUID::from_u128(CAMERA_SECRET), &HSTRING::from(SECRET))?;
        let source: IMFMediaSource = activator.ActivateObject()?;

        let reader = MFCreateSourceReaderFromMediaSource(&source, None)?;
        let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        reader.SetStreamSelection(video, true)?;
        assert!(reader.GetNativeMediaType(video, 1).is_err(), "there is exactly one format");
        let format = reader.GetCurrentMediaType(video)?;
        assert_eq!(format.GetGUID(&MF_MT_SUBTYPE)?, MFVideoFormat_NV12);
        assert_eq!(format.GetUINT64(&MF_MT_FRAME_SIZE)?, (OUT_WIDTH as u64) << 32 | OUT_HEIGHT as u64);
        assert_eq!(format.GetUINT32(&MF_MT_SAMPLE_SIZE)?, OUT_BYTES as u32);

        // The sample and its time in 100 ns units.
        let next_sample = || -> Result<(IMFSample, i64)> {
            loop {
                let (mut flags, mut time, mut sample) = (0, 0, None);
                reader.ReadSample(video, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
                assert_eq!(flags & MF_SOURCE_READERF_ERROR.0 as u32, 0, "the stream reported an error");
                // The reader can return without a sample while the stream starts.
                if let Some(sample) = sample {
                    return Ok((sample, time));
                }
            }
        };

        let mut black_times = Vec::new();
        while black_times.len() < SAMPLES {
            let (sample, time) = next_sample()?;
            black_times.push(time);
            with_picture(&sample, |luma, chroma| {
                assert!(luma.iter().all(|&y| y == 16));
                assert!(chroma.iter().all(|&uv| uv == 128));
            })?;
        }

        // The app starts under a running stream, as it does after a crash.
        let app = App::start();
        let mut pictures = Vec::new();
        let mut last_time = black_times[SAMPLES - 1];
        while pictures.len() < LIVE_SAMPLES {
            let (sample, time) = next_sample()?;
            let now = Instant::now();
            assert!(time > last_time, "timestamps rise: {last_time} then {time}");
            last_time = time;
            let seq = with_picture(&sample, |luma, _| (luma[8] == GREY).then(|| u64::from_le_bytes(luma[..8].try_into().unwrap())))?;
            if let Some(seq) = seq {
                pictures.push((seq, now.saturating_duration_since(app.finished_at(seq))));
            }
        }
        source.Shutdown()?;
        assert_eq!(source.CreatePresentationDescriptor().map(|_| ()).unwrap_err().code(), MF_E_SHUTDOWN);
        Ok(Seen { black_times, pictures })
    }
}

/// Gives `look` the luma and the chroma bytes.
unsafe fn with_picture<T>(sample: &IMFSample, look: impl FnOnce(&[u8], &[u8]) -> T) -> Result<T> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        assert_eq!(length as usize, OUT_BYTES);
        let (luma, chroma) = std::slice::from_raw_parts(data, OUT_BYTES).split_at((OUT_WIDTH * OUT_HEIGHT) as usize);
        let answer = look(luma, chroma);
        buffer.Unlock()?;
        Ok(answer)
    }
}
