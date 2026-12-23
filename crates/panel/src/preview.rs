//! [INPUT]: depends on FrameClient for finished NV12 pictures; depends on redraw from motion.rs and Sight from sight.rs
//! [OUTPUT]: provides Feed: the newest picture as an egui image, at about the size it is shown
//! [POS]: background reader of the frame pipe; asking for pictures is what turns the camera on, so it rests as soon as the window is hidden and closes soon after
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::motion::redraw;
use crate::sight::Sight;
use eframe::egui::{Color32, ColorImage, Context};
use rustcam_proto::pipe::{frame_pipe, FrameClient};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Shows every picture of a 30 fps camera and skips every second one at 60 fps.
const FRAME_TIME: Duration = Duration::from_millis(25);
/// Every second picture of a 30 fps camera while the user works in another app.
const GLANCE_TIME: Duration = Duration::from_millis(60);
const RETRY: Duration = Duration::from_millis(200);
/// How often a hidden window looks whether it is back.
const PEEK: Duration = Duration::from_millis(100);
/// Hidden longer than this, the window lets go of the camera. A quick look at another app does not restart it.
const LET_GO: Duration = Duration::from_secs(2);
/// A 1080p picture shrunk by more than this is smaller than the smallest preview.
const MAX_STEP: usize = 8;

pub struct Feed(Arc<Shared>);

struct Shared {
    image: Mutex<Option<Arc<ColorImage>>>,
    /// Width of the preview in physical pixels.
    width: AtomicUsize,
    /// The owner is gone: the reader ends and lets go of the camera.
    over: AtomicBool,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.0.over.store(true, Relaxed);
    }
}

impl Feed {
    pub fn start(ctx: Context, sight: Sight) -> Self {
        let shared = Arc::new(Shared {
            image: Mutex::new(None),
            width: AtomicUsize::new(480),
            over: AtomicBool::new(false),
        });
        let reader = shared.clone();
        std::thread::spawn(move || {
            while !reader.over.load(Relaxed) {
                if sight.visible() {
                    if let Ok(client) = FrameClient::connect(&frame_pipe()) {
                        reader.stream(client, &ctx, sight);
                    }
                }
                std::thread::sleep(RETRY);
            }
        });
        Self(shared)
    }

    pub fn set_width(&self, pixels: f32) {
        self.0.width.store(pixels as usize, Relaxed);
    }

    /// The newest picture, once.
    pub fn take(&self) -> Option<Arc<ColorImage>> {
        self.0.image.lock().unwrap().take()
    }
}

impl Shared {
    /// Returns when the pipe breaks or the window stays hidden; both close the pipe.
    fn stream(&self, mut client: FrameClient, ctx: &Context, sight: Sight) {
        let mut nv12 = Vec::new();
        let mut pool = Pool::default();
        let mut last_seen = Instant::now();
        while last_seen.elapsed() < LET_GO && !self.over.load(Relaxed) {
            if !sight.visible() {
                std::thread::sleep(PEEK);
                continue;
            }
            let started = Instant::now();
            last_seen = started;
            match client.next(&mut nv12) {
                Err(_) => return,
                Ok(None) => continue,
                Ok(Some((width, height, _))) => {
                    let (width, height) = (width as usize, height as usize);
                    // The largest whole step that still fills the preview.
                    let step = (width / self.width.load(Relaxed).max(1)).clamp(1, MAX_STEP);
                    let mut image = pool.take();
                    if !shrink(&nv12, width, height, step, Arc::make_mut(&mut image)) {
                        return;
                    }
                    pool.keep(&image);
                    *self.image.lock().unwrap() = Some(image);
                    redraw(ctx);
                }
            }
            let pace = if sight.in_use() { FRAME_TIME } else { GLANCE_TIME };
            std::thread::sleep(pace.saturating_sub(started.elapsed()));
        }
    }
}

/// Pictures at preview size, used again once the window has uploaded them. Holds at most
/// three: one in the slot, one that is being uploaded, one that is being made.
#[derive(Default)]
pub struct Pool(Vec<Arc<ColorImage>>);

impl Pool {
    /// Nobody else holds the picture this returns.
    pub fn take(&mut self) -> Arc<ColorImage> {
        match self.0.iter().position(|image| Arc::strong_count(image) == 1) {
            Some(free) => self.0.swap_remove(free),
            None => Arc::default(),
        }
    }

    /// Keeps the memory for later.
    pub fn keep(&mut self, image: &Arc<ColorImage>) {
        self.0.push(image.clone());
    }
}

/// Shrinks a tightly packed NV12 picture by `step` and converts it to RGB. Luma is averaged
/// (no shimmer on fine detail), chroma is picked. False if the size cannot be NV12.
/// The memory of `image` is reused when it already has the right size.
pub fn shrink(nv12: &[u8], width: usize, height: usize, step: usize, image: &mut ColorImage) -> bool {
    if width % 2 != 0 || height % 2 != 0 || width < step || height < step || nv12.len() != width * height * 3 / 2 {
        return false;
    }
    let size = [width / step, height / step];
    if image.resolution() != size {
        *image = ColorImage::filled(size, Color32::BLACK);
    }
    // One copy of the loop per step: with a known step the compiler unrolls it.
    let convert = match step {
        1 => convert::<1>,
        2 => convert::<2>,
        3 => convert::<3>,
        4 => convert::<4>,
        5 => convert::<5>,
        6 => convert::<6>,
        7 => convert::<7>,
        MAX_STEP => convert::<MAX_STEP>,
        _ => return false,
    };
    convert(nv12, width, height, image.pixels_mut());
    true
}

/// Adds up whole rows first, because the processor adds 8 neighbours in one instruction,
/// and only then the columns.
fn convert<const STEP: usize>(nv12: &[u8], width: usize, height: usize, pixels: &mut [Color32]) {
    let (luma, chroma) = nv12.split_at(width * height);
    let mut sums = vec![0u16; width];
    for (y, line) in pixels.chunks_exact_mut(width / STEP).enumerate() {
        sums.fill(0);
        for row in luma[y * STEP * width..][..STEP * width].chunks_exact(width) {
            for (sum, &l) in sums.iter_mut().zip(row) {
                *sum += l as u16;
            }
        }
        let uv = &chroma[(y * STEP + STEP / 2) / 2 * width..][..width];
        for (x, (pixel, column)) in line.iter_mut().zip(sums.chunks_exact(STEP)).enumerate() {
            let sum: u32 = column.iter().map(|&s| s as u32).sum();
            let pair = (x * STEP + STEP / 2) & !1;
            *pixel = rgb((sum / (STEP * STEP) as u32) as i32, uv[pair] as i32, uv[pair + 1] as i32);
        }
    }
}

/// BT.709 limited range, 8-bit fixed point.
fn rgb(y: i32, u: i32, v: i32) -> Color32 {
    let (y, u, v) = (298 * (y - 16) + 128, u - 128, v - 128);
    let byte = |c: i32| (c >> 8).clamp(0, 255) as u8;
    Color32::from_rgb(byte(y + 459 * v), byte(y - 55 * u - 136 * v), byte(y + 541 * u))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shrink(nv12: &[u8], width: usize, height: usize, step: usize) -> Option<ColorImage> {
        let mut image = ColorImage::default();
        super::shrink(nv12, width, height, step, &mut image).then_some(image)
    }

    #[test]
    fn limited_range_709_colours() {
        assert_eq!(rgb(16, 128, 128), Color32::from_rgb(0, 0, 0));
        assert_eq!(rgb(235, 128, 128), Color32::from_rgb(255, 255, 255));
        let red = rgb(63, 102, 240);
        assert!(red.r() >= 253 && red.g() <= 2 && red.b() <= 2, "{red:?}");
    }

    #[test]
    fn shrink_averages_luma_and_keeps_chroma_aligned() {
        // 4x4: left half black, right half white, no colour.
        let mut nv12 = [16u8, 16, 235, 235].repeat(4);
        nv12.extend([128; 8]);
        let image = shrink(&nv12, 4, 4, 2).unwrap();
        assert_eq!(image.resolution(), [2, 2]);
        assert_eq!(image.pixels(), [Color32::BLACK, Color32::WHITE, Color32::BLACK, Color32::WHITE]);
        let whole = shrink(&nv12, 4, 4, 4).unwrap();
        assert!((120..=135).contains(&whole.pixels()[0].r()));
        for step in 1..=4 {
            assert!(shrink(&nv12, 4, 4, step).is_some());
        }
        assert!(shrink(&nv12, 5, 4, 1).is_none());
        assert!(shrink(&nv12[1..], 4, 4, 1).is_none());
    }

    #[test]
    fn a_picture_is_reused_only_when_nobody_shows_it() {
        let mut pool = Pool::default();
        let shown = pool.take();
        pool.0.push(shown.clone());
        assert!(!Arc::ptr_eq(&pool.take(), &shown));
        let at = Arc::as_ptr(&shown);
        drop(shown);
        assert_eq!(Arc::as_ptr(&pool.take()), at);
    }

    #[test]
    fn every_step_gives_the_plain_average() {
        const SIDE: usize = 24;
        let mut nv12: Vec<u8> = (0..SIDE * SIDE).map(|i| (i * 37 % 220 + 16) as u8).collect();
        nv12.extend([128; SIDE * SIDE / 2]);
        for step in 1..=MAX_STEP {
            let image = shrink(&nv12, SIDE, SIDE, step).unwrap();
            let [width, height] = image.resolution();
            assert_eq!([width, height], [SIDE / step; 2]);
            for (i, pixel) in image.pixels().iter().enumerate() {
                let (left, top) = (i % width * step, i / width * step);
                let block = (top..top + step).flat_map(|y| (left..left + step).map(move |x| y * SIDE + x));
                let sum: usize = block.map(|at| nv12[at] as usize).sum();
                assert_eq!(*pixel, rgb((sum / (step * step)) as i32, 128, 128), "step {step}, pixel {i}");
            }
        }
        assert!(shrink(&nv12, SIDE, SIDE, MAX_STEP + 1).is_none());
    }
}
