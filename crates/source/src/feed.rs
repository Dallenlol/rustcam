//! [INPUT]: depends on FrameClient and the picture size from rustcam_proto; depends on lock from lib.rs
//! [OUTPUT]: provides Feed: the newest picture, whether a sample carried it already, and the loop that pulls pictures from the app on demand
//! [POS]: the only user of the frame pipe in this crate; session.rs runs it for the time one stream runs
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::lock;
use rustcam_proto::pipe::FrameClient;
use rustcam_proto::{OUT_BYTES, OUT_HEIGHT, OUT_WIDTH};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

/// Pause between two attempts to reach the app.
const RECONNECT: Duration = Duration::from_secs(1);
const LUMA_BYTES: usize = (OUT_WIDTH * OUT_HEIGHT) as usize;

pub struct Feed {
    slot: Mutex<Slot>,
    changed: Condvar,
}

struct Slot {
    /// Tightly packed NV12, always OUT_BYTES long.
    picture: Vec<u8>,
    /// No sample has carried this picture yet.
    fresh: bool,
    /// The worker waits for a picture that nobody has asked the app for.
    wanted: bool,
    stopped: bool,
}

impl Feed {
    pub fn new() -> Self {
        Self { slot: Mutex::new(Slot { picture: black(), fresh: false, wanted: false, stopped: false }), changed: Condvar::new() }
    }

    /// Pulls pictures until `stop`, one for each time the worker wants one: a reader that
    /// requests no samples moves no pictures. Asking for pictures is what switches the real camera on.
    pub fn pull(&self, pipe: &str) {
        let mut buffer = Vec::new();
        while !self.stopped() {
            if let Ok(mut app) = FrameClient::connect(pipe) {
                while self.wait_wanted() {
                    match app.next(&mut buffer) {
                        Ok(Some((OUT_WIDTH, OUT_HEIGHT, _))) => self.publish(&mut buffer),
                        Ok(None) => {}
                        Ok(Some(_)) | Err(_) => break,
                    }
                }
            }
            let _ = self.changed.wait_timeout_while(lock(&self.slot), RECONNECT, |slot| !slot.stopped);
        }
    }

    /// Sleeps until the worker wants a picture, and takes that wish. False means stopped.
    fn wait_wanted(&self) -> bool {
        let idle = |slot: &mut Slot| !slot.wanted && !slot.stopped;
        let mut slot = self.changed.wait_while(lock(&self.slot), idle).unwrap_or_else(PoisonError::into_inner);
        slot.wanted = false;
        !slot.stopped
    }

    /// Swaps instead of copying: `buffer` leaves with the previous picture's memory.
    fn publish(&self, buffer: &mut Vec<u8>) {
        let mut slot = lock(&self.slot);
        std::mem::swap(&mut slot.picture, buffer);
        slot.fresh = true;
        slot.wanted = false;
        self.changed.notify_all();
    }

    /// Wants a picture that no sample has carried yet and waits up to `patience` for it.
    /// Returns whether there is one.
    pub fn wait_fresh(&self, patience: Duration) -> bool {
        let mut slot = lock(&self.slot);
        if !slot.fresh {
            slot.wanted = true;
            self.changed.notify_all();
        }
        let waiting = |slot: &mut Slot| !slot.fresh && !slot.stopped;
        let (slot, _) = self.changed.wait_timeout_while(slot, patience, waiting).unwrap_or_else(PoisonError::into_inner);
        slot.fresh
    }

    /// Copies the newest picture into an NV12 image whose rows are `pitch` bytes apart.
    pub fn copy_out(&self, image: &mut [u8], pitch: usize) {
        let mut slot = lock(&self.slot);
        slot.fresh = false;
        copy_rows(&slot.picture, image, pitch);
    }

    pub fn stop(&self) {
        lock(&self.slot).stopped = true;
        self.changed.notify_all();
    }

    pub fn stopped(&self) -> bool {
        lock(&self.slot).stopped
    }
}

/// Limited-range black: Y 16, UV 128.
fn black() -> Vec<u8> {
    let mut picture = vec![16; OUT_BYTES];
    picture[LUMA_BYTES..].fill(128);
    picture
}

fn copy_rows(picture: &[u8], image: &mut [u8], pitch: usize) {
    let width = OUT_WIDTH as usize;
    for (from, to) in picture.chunks_exact(width).zip(image.chunks_mut(pitch)) {
        to[..width].copy_from_slice(from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn copies_luma_and_chroma_rows_at_the_destination_pitch() {
        let width = OUT_WIDTH as usize;
        let rows = OUT_BYTES / width;
        let pitch = width + 128;
        let mut image = vec![7; pitch * (rows - 1) + width];
        Feed::new().copy_out(&mut image, pitch);
        for (index, row) in image.chunks(pitch).enumerate() {
            let value = if index < OUT_HEIGHT as usize { 16 } else { 128 };
            assert!(row[..width].iter().all(|&b| b == value), "row {index}");
            assert!(row[width..].iter().all(|&b| b == 7), "padding of row {index}");
        }
    }

    #[test]
    fn a_picture_is_new_once_and_then_repeats() {
        let feed = Feed::new();
        assert!(!feed.wait_fresh(Duration::ZERO));
        feed.publish(&mut vec![9; OUT_BYTES]);
        assert!(feed.wait_fresh(Duration::ZERO));
        for _ in 0..2 {
            let mut image = vec![0; OUT_BYTES];
            feed.copy_out(&mut image, OUT_WIDTH as usize);
            assert!(image.iter().all(|&b| b == 9));
            assert!(!feed.wait_fresh(Duration::ZERO));
        }
    }

    #[test]
    fn the_app_is_asked_only_while_a_picture_is_wanted() {
        let feed = Feed::new();
        assert!(!lock(&feed.slot).wanted);
        feed.wait_fresh(Duration::ZERO);
        assert!(feed.wait_wanted());
        assert!(!lock(&feed.slot).wanted, "one wish is one question");
        feed.wait_fresh(Duration::ZERO);
        feed.publish(&mut vec![9; OUT_BYTES]);
        assert!(!lock(&feed.slot).wanted, "a picture fulfils the wish");
        feed.wait_fresh(Duration::ZERO);
        assert!(!lock(&feed.slot).wanted, "a picture that waits is used first");
    }

    #[test]
    fn stop_ends_both_waits() {
        let feed = Arc::new(Feed::new());
        let (worker, puller) = (feed.clone(), feed.clone());
        let started = Instant::now();
        let worker = std::thread::spawn(move || worker.wait_fresh(Duration::from_secs(20)));
        let puller = std::thread::spawn(move || while puller.wait_wanted() {});
        feed.stop();
        assert!(!worker.join().unwrap());
        puller.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
