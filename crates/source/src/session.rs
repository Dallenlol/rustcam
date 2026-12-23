//! [INPUT]: depends on Feed from feed.rs for pictures; depends on the stream's sample allocator and event queue; depends on guarded, pin_module, post and Shared from lib.rs
//! [OUTPUT]: provides Session: takes sample requests and answers each with an MEMediaSample event, at once for a fresh picture and on a timer for a repeated one
//! [POS]: the two threads of a running stream and their pacing; stream.rs creates a Session on start and drops it on stop
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::feed::Feed;
use crate::{guarded, pin_module, post, Shared};
use rustcam_proto::{OUT_BYTES, OUT_FPS, OUT_WIDTH};
use std::os::windows::io::AsRawHandle;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{Error, IUnknown, Interface, Result, GUID};
use windows::Win32::Foundation::{E_UNEXPECTED, HANDLE, S_OK};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::IO::CancelSynchronousIo;

const FRAME: Duration = Duration::from_nanos(1_000_000_000 / OUT_FPS as u64);
const FRAME_100NS: i64 = 10_000_000 / OUT_FPS as i64;

type Token = Shared<Option<IUnknown>>;

// ------------------------------------------------------------------- pacing
/// Shortest time between two fresh pictures. It caps a fast camera at 40 pictures a second and
/// leaves a 30 fps camera a quarter frame of jitter. A cap at exactly 30 would delay a camera
/// whose clock runs a little fast.
const GAP: Duration = Duration::from_nanos(FRAME.as_nanos() as u64 * 3 / 4);
/// How much later than one frame a picture can be before the last one is repeated. With it, a
/// 24 fps camera streams without repeats.
const GRACE: Duration = Duration::from_nanos(FRAME.as_nanos() as u64 / 2);

/// Decides when the app is asked for a picture and when the last picture is repeated. Both
/// times count from the sample that was just sent, so a late picture delays no later one.
struct Pace {
    ask_at: Instant,
    repeat_at: Instant,
    last_stamp: i64,
}

impl Pace {
    fn new(now: Instant) -> Self {
        Self { ask_at: now, repeat_at: now, last_stamp: 0 }
    }

    fn until_ask(&self, now: Instant) -> Duration {
        self.ask_at.saturating_duration_since(now)
    }

    /// How long to wait for a fresh picture. Never zero: after a pause of the reader the app
    /// needs a moment to hand over its newest picture.
    fn patience(&self, now: Instant) -> Duration {
        self.repeat_at.saturating_duration_since(now).max(GRACE)
    }

    fn sent(&mut self, now: Instant, fresh: bool) {
        if fresh {
            self.ask_at = now + GAP;
            self.repeat_at = now + FRAME + GRACE;
        } else {
            // From the planned time, so that a timer that wakes late does not lower the rate.
            self.repeat_at = (self.repeat_at + FRAME).max(now);
        }
    }

    /// Sample times rise strictly, whatever the clock says.
    fn stamp(&mut self, clock: i64) -> i64 {
        self.last_stamp = clock.max(self.last_stamp + 1);
        self.last_stamp
    }
}

// ------------------------------------------------------------------ threads
/// A running stream. Dropping it returns at once; the threads end on their own.
pub struct Session {
    requests: Sender<Token>,
    feed: Arc<Feed>,
}

impl Session {
    pub fn start(allocator: IMFVideoSampleAllocator, events: IMFMediaEventQueue, pipe: String) -> Result<Self> {
        pin_module()?;
        let (requests, incoming) = channel();
        let feed = Arc::new(Feed::new());
        let worker = Worker { requests: incoming, allocator: Shared(allocator), events: Shared(events), feed: feed.clone(), pipe };
        thread::Builder::new().name("rustcam-stream".into()).spawn(move || worker.run())?;
        Ok(Self { requests, feed })
    }

    pub fn request(&self, token: Option<IUnknown>) -> Result<()> {
        self.requests.send(Shared(token)).map_err(|_| E_UNEXPECTED.into())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.feed.stop();
    }
}

struct Worker {
    requests: Receiver<Token>,
    allocator: Shared<IMFVideoSampleAllocator>,
    events: Shared<IMFMediaEventQueue>,
    feed: Arc<Feed>,
    pipe: String,
}

impl Worker {
    fn run(self) {
        let (feed, pipe) = (self.feed.clone(), self.pipe.clone());
        let puller = match thread::Builder::new().name("rustcam-feed".into()).spawn(move || feed.pull(&pipe)) {
            Ok(puller) => puller,
            Err(error) => return self.fail(error.into()),
        };
        // Guarded, because the puller must end even if this thread panics.
        let _ = guarded(|| {
            self.serve();
            Ok(())
        });
        self.feed.stop();
        // A frozen app leaves the puller inside a pipe read with no timeout. The loop covers a
        // cancel that comes just before the read starts.
        while !puller.is_finished() {
            let _ = unsafe { CancelSynchronousIo(HANDLE(puller.as_raw_handle())) };
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Answers requests until the Session is dropped. Requests that still wait then are
    /// dropped, as a stop demands.
    fn serve(&self) {
        let mut pace = Pace::new(Instant::now());
        while let Ok(token) = self.requests.recv() {
            let answered = self.answer(&token, &mut pace);
            if self.feed.stopped() {
                return;
            }
            if let Err(error) = answered {
                self.fail(error);
                thread::sleep(FRAME); // A reader that asks again at once gets no faster stream of errors.
            }
        }
    }

    fn fail(&self, error: Error) {
        let _ = post(&self.events, MEError, error.code(), std::ptr::null());
    }

    /// The sample comes first: waiting for one after the picture would let the picture age.
    fn answer(&self, token: &Token, pace: &mut Pace) -> Result<()> {
        let sample = self.free_sample()?;
        thread::sleep(pace.until_ask(Instant::now()));
        let fresh = self.feed.wait_fresh(pace.patience(Instant::now()));
        pace.sent(Instant::now(), fresh);
        unsafe {
            self.fill(&sample.GetBufferByIndex(0)?)?;
            sample.SetSampleTime(pace.stamp(MFGetSystemTime()))?;
            sample.SetSampleDuration(FRAME_100NS)?;
            if let Some(token) = &token.0 {
                sample.SetUnknown(&MFSampleExtension_Token, token)?;
            }
            if self.feed.stopped() {
                return Ok(());
            }
            self.events.QueueEventParamUnk(MEMediaSample.0 as u32, &GUID::zeroed(), S_OK, &sample)
        }
    }

    /// While every sample is still with the reader, the request stays open until one returns.
    fn free_sample(&self) -> Result<IMFSample> {
        loop {
            match unsafe { self.allocator.AllocateSample() } {
                Err(error) if error.code() == MF_E_SAMPLEALLOCATOR_EMPTY && !self.feed.stopped() => thread::sleep(FRAME),
                other => return other,
            }
        }
    }

    /// Lock2DSize gives mapped memory for system memory and for D3D surfaces alike.
    fn fill(&self, buffer: &IMFMediaBuffer) -> Result<()> {
        let image: IMF2DBuffer2 = buffer.cast()?;
        let (mut top, mut pitch, mut start, mut length) = (std::ptr::null_mut(), 0, std::ptr::null_mut(), 0);
        unsafe {
            image.Lock2DSize(MF2DBuffer_LockFlags_Write, &mut top, &mut pitch, &mut start, &mut length)?;
            let room = (start as usize + length as usize).saturating_sub(top as usize);
            let filled: Result<()> = match nv12_span(pitch, room) {
                Some(span) => {
                    self.feed.copy_out(std::slice::from_raw_parts_mut(top, span), pitch as usize);
                    Ok(())
                }
                None => Err(MF_E_BUFFERTOOSMALL.into()),
            };
            image.Unlock2D()?;
            filled?;
            // Readers that use the plain IMFMediaBuffer view see an empty buffer without this.
            buffer.SetCurrentLength(image.GetContiguousLength()?)
        }
    }
}

/// Bytes from the first luma row to the end of the last chroma row, if the buffer holds them.
fn nv12_span(pitch: i32, room: usize) -> Option<usize> {
    let width = OUT_WIDTH as usize;
    let pitch = usize::try_from(pitch).ok().filter(|&pitch| pitch >= width)?;
    let span = pitch * (OUT_BYTES / width - 1) + width;
    (span <= room).then_some(span)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_buffers_that_hold_a_whole_picture_are_written() {
        assert_eq!(nv12_span(1920, OUT_BYTES), Some(OUT_BYTES));
        assert_eq!(nv12_span(2048, 2048 * 1620), Some(2048 * 1619 + 1920));
        assert_eq!(nv12_span(1920, OUT_BYTES - 1), None);
        assert_eq!(nv12_span(1280, OUT_BYTES), None);
        assert_eq!(nv12_span(-1920, OUT_BYTES), None);
    }

    // -------------------------------------------------------------- pacing
    struct Sent {
        at: Duration,
        /// Index of the picture and its age when it was sent; None for a repeat.
        fresh: Option<(usize, Duration)>,
    }

    /// Plays a worker on a fake clock whose reader requests the next sample at once.
    /// `pictures` are the times at which the app finishes each picture.
    fn play(pictures: &[Duration], end: Duration) -> Vec<Sent> {
        let zero = Instant::now();
        let mut pace = Pace::new(zero);
        let (mut now, mut next, mut sent) = (Duration::ZERO, 0, Vec::new());
        while now < end {
            now += pace.until_ask(zero + now);
            let give_up = now + pace.patience(zero + now);
            let ready = pictures.partition_point(|&at| at <= now);
            let fresh = if ready > next {
                Some(ready - 1)
            } else {
                (next < pictures.len() && pictures[next] <= give_up).then_some(next)
            };
            now = fresh.map_or(give_up, |index| now.max(pictures[index]));
            next = fresh.map_or(next, |index| index + 1);
            pace.sent(zero + now, fresh.is_some());
            sent.push(Sent { at: now, fresh: fresh.map(|index| (index, now - pictures[index])) });
        }
        sent
    }

    fn camera(period_us: u64, count: u64) -> Vec<Duration> {
        (0..count).map(|index| Duration::from_micros(index * period_us)).collect()
    }

    #[test]
    fn a_late_picture_delays_no_later_one() {
        let mut pictures = camera(33_333, 60);
        pictures[20] += Duration::from_millis(15);
        let sent = play(&pictures, pictures[59]);
        assert_eq!(sent.len(), 60, "every picture once and no repeats");
        for (index, sample) in sent.iter().enumerate() {
            let (picture, age) = sample.fresh.unwrap();
            assert_eq!(picture, index);
            // Picture 21 follows picture 20 by only 18 ms.
            assert!(if index == 21 { age < FRAME / 4 } else { age.is_zero() }, "picture {index} waited {age:?}");
        }
    }

    #[test]
    fn cameras_from_24_to_30_and_a_bit_fps_are_never_delayed_or_repeated() {
        for period_us in [41_667, 33_367, 33_333, 32_800] {
            let pictures = camera(period_us, 300);
            let sent = play(&pictures, pictures[299]);
            assert_eq!(sent.len(), 300);
            assert!(sent.iter().all(|sample| sample.fresh.is_some_and(|(_, age)| age.is_zero())), "{period_us} us");
        }
    }

    #[test]
    fn a_fast_camera_is_capped() {
        let sent = play(&camera(4_000, 500), Duration::from_secs(2));
        assert!(sent.windows(2).all(|pair| pair[1].at - pair[0].at >= GAP));
    }

    #[test]
    fn without_pictures_the_last_one_repeats_at_30_fps() {
        let sent = play(&[], Duration::from_secs(2));
        assert!((59..=62).contains(&sent.len()), "{} samples in two seconds", sent.len());
        assert!(sent.iter().all(|sample| sample.fresh.is_none()));
    }

    #[test]
    fn a_picture_after_a_gap_goes_out_at_once() {
        let back = Duration::from_millis(1_005);
        let sent = play(&[Duration::ZERO, back], Duration::from_millis(1_100));
        let sample = sent.iter().find(|sample| sample.fresh.is_some_and(|(index, _)| index == 1)).unwrap();
        assert_eq!(sample.at, back);
    }

    #[test]
    fn a_reader_that_paused_gets_no_burst() {
        let zero = Instant::now();
        let mut pace = Pace::new(zero);
        pace.sent(zero, false);
        let back = zero + Duration::from_secs(5);
        let mut now = back;
        for _ in 0..5 {
            now += pace.patience(now);
            pace.sent(now, false);
        }
        assert!(now - back > FRAME * 3, "five repeats took {:?}", now - back);
    }

    #[test]
    fn stamps_rise_when_the_clock_does_not() {
        let mut pace = Pace::new(Instant::now());
        assert_eq!([100, 100, 90, 200].map(|clock| pace.stamp(clock)), [100, 101, 102, 200]);
    }
}
