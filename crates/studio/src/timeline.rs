//! [INPUT]: depends on SECOND from clock.rs
//! [OUTPUT]: provides SoundLine, Fit, PictureLine, stretch, CHANNELS, RATE
//! [POS]: keeps sound and pictures of one recording on the same time line; pure numbers, no Windows calls
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::clock::SECOND;

/// Sound is 16-bit stereo at 48 kHz from the microphone to the file. A frame is one sample per channel.
pub const RATE: i64 = 48_000;
pub const CHANNELS: usize = 2;

/// A larger distance than this is a hole or an overlap, not the difference between two clocks.
const JUMP: i64 = RATE * 30 / 1000;
/// Two clocks may be this far apart before the sound is bent back: 2 ms.
const SLACK: f64 = RATE as f64 * 0.002;
/// How many packets the measured distance is averaged over.
const CALM: f64 = 16.0;

pub fn frames_at(time: i64) -> i64 {
    time * RATE / SECOND
}

pub fn time_of(frames: i64) -> i64 {
    frames * SECOND / RATE
}

// ------------------------------------------------------------------- sound
/// Sound in a file has no gaps: its position is the number of frames before it. A microphone runs
/// on its own crystal, so counting alone drifts away from the pictures by up to a third of a
/// second per hour. This compares both and says how to correct each packet.
#[derive(Default)]
pub struct SoundLine {
    written: i64,
    /// Smoothed distance between where the sound belongs and where it would land, in frames.
    drift: f64,
}

/// What to do with one packet, in this order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fit {
    /// Silent frames before it.
    pub silence: usize,
    /// Frames to leave out at its start: from before the recording, or already covered by silence.
    pub skip: usize,
    /// Frames the rest has to fill. At most one more or one less than it has, which nobody hears.
    pub length: usize,
}

impl SoundLine {
    /// Frames in the file so far.
    pub fn written(&self) -> i64 {
        self.written
    }

    /// Places a packet that was heard at `at`, counted from the start of the file. None means that
    /// the device did not know, so it follows the one before it.
    pub fn fit(&mut self, at: Option<i64>, frames: usize) -> Fit {
        let off = at.map_or(0, |at| frames_at(at) - self.written);
        let mut fit = Fit { silence: 0, skip: 0, length: frames };
        if off.abs() > JUMP || (self.written == 0 && off != 0) {
            self.drift = 0.0;
            fit.silence = off.max(0) as usize;
            fit.skip = ((-off).max(0) as usize).min(frames);
            fit.length = frames - fit.skip;
        } else if at.is_some() {
            self.drift += (off as f64 - self.drift) / CALM;
            if self.drift.abs() > SLACK && frames > 2 {
                let bend = self.drift.signum();
                self.drift -= bend;
                fit.length = (frames as i64 + bend as i64) as usize;
            }
        }
        self.written += (fit.silence + fit.length) as i64;
        fit
    }

    /// Silent frames that bring the sound up to `time`.
    pub fn pad_to(&mut self, time: i64) -> usize {
        let missing = (frames_at(time) - self.written).max(0);
        self.written += missing;
        missing as usize
    }
}

/// Appends `from` to `to`, resampled to `length` frames.
pub fn stretch(from: &[i16], length: usize, to: &mut Vec<i16>) {
    let frames = from.len() / CHANNELS;
    if frames == length || frames < 2 || length < 2 {
        return to.extend_from_slice(from);
    }
    for i in 0..length {
        let at = i * (frames - 1);
        let (near, part) = (at / (length - 1), (at % (length - 1)) as i64);
        let next = (near + 1).min(frames - 1);
        for c in 0..CHANNELS {
            let (a, b) = (from[near * CHANNELS + c] as i64, from[next * CHANNELS + c] as i64);
            to.push((a + (b - a) * part / (length as i64 - 1)) as i16);
        }
    }
}

// ---------------------------------------------------------------- pictures
/// Pictures keep the moment they were taken; a file only demands that time goes forward.
#[derive(Default)]
pub struct PictureLine {
    last: Option<i64>,
}

impl PictureLine {
    /// Two pictures closer than this cannot both be shown.
    const CLOSEST: i64 = SECOND / 500;

    /// Whether a picture may be shown from `at` on. Remembers it if so.
    pub fn accept(&mut self, at: i64) -> bool {
        let fits = self.last.map_or(at >= 0, |last| at >= last + Self::CLOSEST);
        if fits {
            self.last = Some(at);
        }
        fits
    }

    pub fn last(&self) -> Option<i64> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKET: usize = 480;
    const MS: i64 = SECOND / 1000;

    #[test]
    fn sound_from_before_the_start_is_cut_to_the_frame() {
        let mut line = SoundLine::default();
        assert_eq!(line.fit(Some(-25 * MS), PACKET), Fit { silence: 0, skip: PACKET, length: 0 });
        assert_eq!(line.fit(Some(-4 * MS), PACKET), Fit { silence: 0, skip: 192, length: 288 });
        assert_eq!(line.fit(Some(6 * MS), PACKET), Fit { silence: 0, skip: 0, length: PACKET });
        assert_eq!(line.written(), 768);
    }

    #[test]
    fn a_late_start_and_a_hole_become_silence() {
        let mut line = SoundLine::default();
        assert_eq!(line.fit(Some(20 * MS), PACKET).silence, 960);
        assert_eq!(line.fit(Some(30 * MS), PACKET).silence, 0);
        // The microphone was unplugged for a second.
        assert_eq!(line.fit(Some(1040 * MS), PACKET).silence, 48_000);
        assert_eq!(time_of(line.written()), 1050 * MS);
    }

    #[test]
    fn silence_that_was_already_written_is_not_followed_by_the_same_time_again() {
        let mut line = SoundLine::default();
        line.fit(Some(0), PACKET);
        assert_eq!(line.pad_to(500 * MS), 24_000 - PACKET);
        let fit = line.fit(Some(465 * MS), 4800);
        assert_eq!(fit, Fit { silence: 0, skip: 1680, length: 3120 });
        assert_eq!(line.pad_to(500 * MS), 0);
    }

    #[test]
    fn an_hour_with_a_fast_or_slow_crystal_stays_within_5_ms() {
        for crystal in [0.9997, 1.0, 1.0003] {
            let mut line = SoundLine::default();
            for i in 0..360_000i64 {
                let at = (i as f64 * 10.0 * MS as f64 * crystal) as i64;
                // Real packet stamps jitter.
                let fit = line.fit(Some(at + (i % 7 - 3) * MS / 10), PACKET);
                assert!((fit.skip + fit.length).abs_diff(PACKET) <= 1, "packet {i}: {fit:?}");
                assert!(fit.silence == 0 && (i == 0 || fit.skip == 0), "packet {i}: {fit:?}");
                let off = time_of(line.written()) - (at + 10 * MS);
                assert!(off.abs() < 5 * MS, "{} ms off at packet {i}, crystal {crystal}", off / MS);
            }
        }
    }

    #[test]
    fn a_packet_without_a_time_follows_the_one_before() {
        let mut line = SoundLine::default();
        line.fit(Some(0), PACKET);
        assert_eq!(line.fit(None, PACKET), Fit { silence: 0, skip: 0, length: PACKET });
    }

    #[test]
    fn stretching_keeps_both_ends_and_the_channels_apart() {
        let from: Vec<i16> = (0..PACKET as i16).flat_map(|i| [i * 10, -i * 10]).collect();
        for length in [PACKET - 1, PACKET, PACKET + 1] {
            let mut to = Vec::new();
            stretch(&from, length, &mut to);
            assert_eq!(to.len(), length * CHANNELS);
            assert_eq!((to[0], to[1]), (0, 0));
            assert_eq!(to[to.len() - 2..], [4790, -4790]);
            assert!(to.chunks(2).all(|f| f[0] == -f[1]));
            assert!(to.chunks(2).zip(to.chunks(2).skip(1)).all(|(a, b)| (0..=11).contains(&(b[0] - a[0]))));
        }
    }

    #[test]
    fn picture_times_only_go_forward() {
        let mut line = PictureLine::default();
        assert!(!line.accept(-1));
        assert!(line.accept(0));
        assert!(!line.accept(0) && !line.accept(MS));
        // A camera that sends 24, 30 or 60 pictures a second is taken as it comes.
        assert!([17, 50, 92, 125].iter().all(|at| line.accept(at * MS)));
        assert!(!line.accept(100 * MS));
        assert_eq!(line.last(), Some(125 * MS));
    }
}
