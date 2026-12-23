//! [INPUT]: depends on Shape and Crop from shape.rs
//! [OUTPUT]: provides Scaler
//! [POS]: turns an NV12 picture of any size into exactly the recording's size on the CPU; a plain copy when the sizes match
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::shape::{Crop, Shape};

/// Remembers its tables between pictures of the same size, so a running recording allocates nothing.
#[derive(Default)]
pub struct Scaler {
    plan: Option<Plan>,
}

struct Plan {
    source: (usize, usize),
    shape: Shape,
    crop: Crop,
    luma: Plane,
    chroma: Plane,
}

impl Scaler {
    /// Fills `to`, whose rows start `pitch` bytes apart, with the centre of `from`.
    /// `from` is tightly packed; both buffers hold the chroma rows right after the luma rows.
    pub fn draw(&mut self, from: &[u8], (width, height): (usize, usize), shape: Shape, to: &mut [u8], pitch: usize) {
        if self.plan.as_ref().is_none_or(|p| (p.source, p.shape) != ((width, height), shape)) {
            self.plan = Some(Plan::new((width, height), shape));
        }
        let Some(plan) = &mut self.plan else { return };
        let (across, down) = shape.size();
        let Crop { x, y, width: w, height: h } = plan.crop;
        let (luma, chroma) = from.split_at(width * height);
        let (luma, chroma) = (&luma[y * width + x..], &chroma[y / 2 * width + x..]);
        let (to_luma, to_chroma) = to.split_at_mut(pitch * down);
        if (w, h) == (across, down) {
            copy(luma, width, to_luma, pitch, across, down);
            copy(chroma, width, to_chroma, pitch, across, down / 2);
        } else {
            plan.luma.draw::<1>(luma, width, to_luma, pitch);
            plan.chroma.draw::<2>(chroma, width, to_chroma, pitch);
        }
    }
}

impl Plan {
    fn new(source: (usize, usize), shape: Shape) -> Self {
        let (across, down) = shape.size();
        let crop = shape.crop(source.0, source.1);
        Self {
            source,
            shape,
            crop,
            luma: Plane::new((crop.width, crop.height), (across, down), 1),
            chroma: Plane::new((crop.width / 2, crop.height / 2), (across / 2, down / 2), 2),
        }
    }
}

fn copy(from: &[u8], stride: usize, to: &mut [u8], pitch: usize, width: usize, rows: usize) {
    for row in 0..rows {
        to[row * pitch..][..width].copy_from_slice(&from[row * stride..][..width]);
    }
}

// ------------------------------------------------------------------- plane
/// The sample at `near` counts 256 - `weight`, the one after it counts `weight`.
#[derive(Clone, Copy)]
struct Tap {
    near: u32,
    weight: u16,
}

/// Bilinear scaling of one plane. A source row is stretched once and kept while output rows need it.
struct Plane {
    columns: Vec<Tap>,
    rows: Vec<Tap>,
    /// Two stretched source rows, values times 256, and which rows they are.
    lines: [Vec<u16>; 2],
    held: [usize; 2],
}

impl Plane {
    fn new(from: (usize, usize), to: (usize, usize), channels: usize) -> Self {
        let line = vec![0; to.0 * channels];
        Self { columns: taps(from.0, to.0), rows: taps(from.1, to.1), lines: [line.clone(), line], held: [usize::MAX; 2] }
    }

    fn draw<const N: usize>(&mut self, from: &[u8], stride: usize, to: &mut [u8], pitch: usize) {
        self.held = [usize::MAX; 2];
        for (row, tap) in self.rows.iter().enumerate() {
            let near = tap.near as usize;
            if self.held[1] == near {
                self.lines.swap(0, 1);
                self.held.swap(0, 1);
            }
            for (slot, wanted) in [near, near + 1].into_iter().enumerate() {
                if self.held[slot] != wanted {
                    stretch::<N>(&from[wanted * stride..], &self.columns, &mut self.lines[slot]);
                    self.held[slot] = wanted;
                }
            }
            let [above, below] = &self.lines;
            let low = tap.weight as u32;
            let line = &mut to[row * pitch..][..above.len()];
            for ((out, &a), &b) in line.iter_mut().zip(above).zip(below) {
                *out = ((a as u32 * (256 - low) + b as u32 * low + (1 << 15)) >> 16) as u8;
            }
        }
    }
}

fn stretch<const N: usize>(from: &[u8], columns: &[Tap], to: &mut [u16]) {
    for (pixel, tap) in to.chunks_exact_mut(N).zip(columns) {
        let pair = &from[tap.near as usize * N..][..2 * N];
        let right = tap.weight as u32;
        for c in 0..N {
            pixel[c] = (pair[c] as u32 * (256 - right) + pair[c + N] as u32 * right) as u16;
        }
    }
}

/// Where each of `to` samples lies between `from` samples, centre on centre. `near + 1` always exists.
fn taps(from: usize, to: usize) -> Vec<Tap> {
    let last = (from as i64 - 1) * 256;
    (0..to as i64)
        .map(|i| {
            let at = ((2 * i + 1) * from as i64 * 128 / to as i64 - 128).clamp(0, last);
            let near = (at / 256).min(from as i64 - 2);
            Tap { near: near as u32, weight: (at - near * 256) as u16 }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: usize, height: usize, luma: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        let mut nv12 = Vec::with_capacity(width * height * 3 / 2);
        for y in 0..height {
            nv12.extend((0..width).map(|x| luma(x, y)));
        }
        nv12.extend([90, 170].repeat(width * height / 4));
        nv12
    }

    fn draw(from: &[u8], size: (usize, usize), shape: Shape, pitch: usize) -> Vec<u8> {
        let (_, down) = shape.size();
        let mut to = vec![0; pitch * down * 3 / 2];
        Scaler::default().draw(from, size, shape, &mut to, pitch);
        to
    }

    #[test]
    fn the_same_size_is_copied_byte_for_byte() {
        let from = picture(1080, 1920, |x, y| (x * 7 + y * 3) as u8);
        assert!(draw(&from, (1080, 1920), Shape::Tall, 1080) == from);
        // A wider pitch only adds unused bytes at the end of each row.
        let wide = draw(&from, (1080, 1920), Shape::Tall, 1088);
        assert!(wide.chunks(1088).zip(from.chunks(1080)).all(|(a, b)| a[..1080] == *b));
    }

    #[test]
    fn tall_takes_the_centre_and_keeps_colour() {
        // White inside the centre crop, black outside: nothing black may leak in.
        let from = picture(1920, 1080, |x, _| if (656..1264).contains(&x) { 235 } else { 16 });
        let to = draw(&from, (1920, 1080), Shape::Tall, 1080);
        assert!(to[..1080 * 1920].iter().all(|&y| y == 235));
        assert!(to[1080 * 1920..].chunks(2).all(|uv| uv == [90, 170]));
    }

    #[test]
    fn half_size_averages_2x2_pixels() {
        let from = picture(3840, 2160, |x, y| if (x + y) % 2 == 0 { 40 } else { 200 });
        let to = draw(&from, (3840, 2160), Shape::Wide, 1920);
        assert!(to[..1920 * 1080].iter().all(|&y| y == 120));
    }

    #[test]
    fn a_ramp_stays_a_ramp() {
        let from = picture(1280, 720, |x, _| (x / 6) as u8);
        let to = draw(&from, (1280, 720), Shape::Wide, 1920);
        let row = &to[1920 * 500..][..1920];
        assert!(row.windows(2).all(|p| p[0] <= p[1] && p[1] - p[0] <= 1));
        assert_eq!((row[0], row[1919]), (0, (1279 / 6) as u8));
    }

    #[test]
    fn taps_never_reach_past_the_source() {
        for (from, to) in [(608, 1080), (1080, 1920), (1216, 1080), (3840, 1920), (2, 540)] {
            let taps = taps(from, to);
            assert_eq!(taps.len(), to);
            assert!(taps.iter().all(|t| t.near as usize + 1 < from && t.weight <= 256));
        }
    }
}
