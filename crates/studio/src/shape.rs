//! [INPUT]: depends on OUT_WIDTH and OUT_HEIGHT from rustcam-proto
//! [OUTPUT]: provides Shape and Crop
//! [POS]: the only place that knows the two shapes of a recording and which part of a picture fills them
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use rustcam_proto::{OUT_HEIGHT, OUT_WIDTH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// 16:9
    Wide,
    /// 9:16
    Tall,
}

/// A part of an NV12 picture. All four numbers are even, because a chroma sample covers 2x2 pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Shape {
    /// Size of the recording in pixels.
    pub const fn size(self) -> (usize, usize) {
        match self {
            Shape::Wide => (OUT_WIDTH as usize, OUT_HEIGHT as usize),
            Shape::Tall => (OUT_HEIGHT as usize, OUT_WIDTH as usize),
        }
    }

    /// The largest centred part of a picture that has this shape.
    pub fn crop(self, width: usize, height: usize) -> Crop {
        let (across, down) = self.size();
        // Nearest even number to a * b / c, never more than there is.
        let even = |a: usize, b: usize, c: usize, most: usize| ((a * b + c) / (2 * c) * 2).clamp(2, most & !1);
        let (w, h) = if width * down > height * across {
            (even(height, across, down, width), height & !1)
        } else {
            (width & !1, even(width, down, across, height))
        };
        Crop { x: (width - w) / 2 & !1, y: (height - h) / 2 & !1, width: w, height: h }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crop(shape: Shape, width: usize, height: usize) -> [usize; 4] {
        let c = shape.crop(width, height);
        [c.x, c.y, c.width, c.height]
    }

    #[test]
    fn a_picture_that_already_has_the_shape_is_used_whole() {
        assert_eq!(crop(Shape::Wide, 1920, 1080), [0, 0, 1920, 1080]);
        assert_eq!(crop(Shape::Tall, 1080, 1920), [0, 0, 1080, 1920]);
        assert_eq!(crop(Shape::Wide, 1280, 720), [0, 0, 1280, 720]);
    }

    #[test]
    fn the_other_shape_comes_from_the_centre() {
        assert_eq!(crop(Shape::Tall, 1920, 1080), [656, 0, 608, 1080]);
        assert_eq!(crop(Shape::Tall, 3840, 2160), [1312, 0, 1216, 2160]);
        assert_eq!(crop(Shape::Wide, 1080, 1920), [0, 656, 1080, 608]);
    }

    #[test]
    fn every_crop_is_even_and_inside_the_picture() {
        for (width, height) in [(1920, 1080), (1000, 1000), (1366, 768), (642, 482), (1082, 1918), (64, 64)] {
            for shape in [Shape::Wide, Shape::Tall] {
                let c = shape.crop(width, height);
                assert!([c.x, c.y, c.width, c.height].iter().all(|v| v % 2 == 0), "{c:?}");
                assert!(c.x + c.width <= width && c.y + c.height <= height, "{c:?} in {width}x{height}");
            }
        }
    }
}
