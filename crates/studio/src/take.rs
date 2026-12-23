//! [INPUT]: depends on Writer from encode.rs, Scaler from scale.rs, SoundLine and PictureLine from timeline.rs, Picture from source.rs, Sound from mic.rs
//! [OUTPUT]: provides Take
//! [POS]: one recording from its first picture to the finished file; the only place where sound and pictures meet
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::clock::SECOND;
use crate::encode::Writer;
use crate::mic::Sound;
use crate::scale::Scaler;
use crate::shape::Shape;
use crate::source::Picture;
use crate::timeline::{stretch, time_of, PictureLine, SoundLine, CHANNELS};
use std::path::{Path, PathBuf};
use windows::core::Result;

/// A microphone that is this late is not coming; silence takes its place up to `COVERED` before now.
const MISSING: i64 = SECOND;
const COVERED: i64 = SECOND / 2;
/// A frozen picture is written again this often, so that both streams of the file keep growing.
const FREEZE: i64 = SECOND / 10;
/// How far behind now it is written. The next real picture is younger than this.
const FREEZE_BEHIND: i64 = SECOND / 4;
/// A packet stamp further from now than this is a fault of the driver.
const BELIEVABLE: i64 = 10 * SECOND;

pub struct Take {
    path: PathBuf,
    hardware: bool,
    writer: Writer,
    shape: Shape,
    scaler: Scaler,
    /// Sound is collected from here on, so no earlier picture may be the first.
    not_before: i64,
    /// Time of the first picture: zero in the file.
    start: Option<i64>,
    pictures: PictureLine,
    sound: SoundLine,
    /// Sound of one round, corrected. Kept for its memory.
    ready: Vec<i16>,
    /// Pictures that the encoder was too slow for.
    left_out: u32,
}

impl Take {
    pub fn begin(path: PathBuf, shape: Shape, hardware: bool, not_before: i64) -> Result<Self> {
        Ok(Self {
            writer: Writer::create(&path, shape, hardware)?,
            path,
            hardware,
            shape,
            scaler: Scaler::default(),
            not_before,
            start: None,
            pictures: PictureLine::default(),
            sound: SoundLine::default(),
            ready: Vec::new(),
            left_out: 0,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn shape(&self) -> Shape {
        self.shape
    }

    pub fn hardware(&self) -> bool {
        self.hardware
    }

    pub fn started(&self) -> bool {
        self.start.is_some()
    }

    pub fn left_out(&self) -> u32 {
        self.left_out
    }

    /// Shows `picture` from when it was taken `until` the next one.
    pub fn picture(&mut self, picture: &Picture, until: i64) -> Result<()> {
        let start = match self.start {
            Some(start) => start,
            None if picture.at < self.not_before => return Ok(()),
            None => *self.start.insert(picture.at),
        };
        self.show(picture, picture.at - start, until - picture.at)
    }

    /// While no pictures arrive, the last one stays.
    pub fn freeze(&mut self, picture: &Picture, now: i64) -> Result<()> {
        let (Some(start), Some(last)) = (self.start, self.pictures.last()) else { return Ok(()) };
        let at = now - start - FREEZE_BEHIND;
        if at < last + FREEZE {
            return Ok(());
        }
        self.show(picture, at, FREEZE)
    }

    fn show(&mut self, picture: &Picture, at: i64, duration: i64) -> Result<()> {
        if !self.pictures.accept(at) {
            return Ok(());
        }
        let Self { writer, scaler, shape, .. } = self;
        let size = (picture.width, picture.height);
        let taken = writer.picture(at, duration.clamp(SECOND / 1000, SECOND), |to, pitch| {
            scaler.draw(&picture.data, size, *shape, to, pitch);
        })?;
        self.left_out += !taken as u32;
        Ok(())
    }

    /// Writes everything the microphone delivered, bent to the pictures' clock.
    pub fn sound(&mut self, sound: &Sound, now: i64) -> Result<()> {
        let Some(start) = self.start else { return Ok(()) };
        let first = self.sound.written();
        self.ready.clear();
        let mut rest = sound.samples.as_slice();
        for packet in &sound.packets {
            let (samples, later) = rest.split_at(packet.frames * CHANNELS);
            rest = later;
            let at = packet.at.filter(|at| (now - at).abs() < BELIEVABLE);
            let fit = self.sound.fit(at.map(|at| at - start), packet.frames);
            self.silence(fit.silence);
            stretch(&samples[fit.skip * CHANNELS..], fit.length, &mut self.ready);
        }
        if now - start - time_of(self.sound.written()) > MISSING {
            let silence = self.sound.pad_to(now - start - COVERED);
            self.silence(silence);
        }
        self.writer.sound(first, &self.ready)
    }

    fn silence(&mut self, frames: usize) {
        self.ready.resize(self.ready.len() + frames * CHANNELS, 0);
    }

    /// Whether the sound reaches `end`.
    pub fn heard(&self, end: i64) -> bool {
        self.start.is_some_and(|start| time_of(self.sound.written()) >= end - start)
    }

    /// Fills the sound up to `end` and finishes the file. The file is finished even if the last sound is lost.
    pub fn end(mut self, end: i64) -> Result<()> {
        if let Some(start) = self.start {
            let first = self.sound.written();
            self.ready.clear();
            let silence = self.sound.pad_to(end - start);
            self.silence(silence);
            let _ = self.writer.sound(first, &self.ready);
        }
        self.writer.finish()
    }
}
