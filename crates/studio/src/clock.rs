//! [INPUT]: depends on QueryPerformanceCounter and MFGetSystemTime
//! [OUTPUT]: provides Clock, SECOND
//! [POS]: the one time line of a recording: microphone packets carry this clock, picture stamps are converted to it
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use windows::Win32::Media::MediaFoundation::MFGetSystemTime;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// One second in the 100 ns units that WASAPI, Media Foundation and this crate count in.
pub const SECOND: i64 = 10_000_000;

#[derive(Clone, Copy)]
pub struct Clock {
    frequency: i64,
    /// Media Foundation's system time minus this clock.
    media_offset: i64,
}

impl Clock {
    pub fn new() -> Self {
        let mut frequency = 0;
        // Neither performance counter call can fail since Windows XP.
        let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
        let mut clock = Self { frequency: frequency.max(1), media_offset: 0 };
        // Of a few readings, the one with the least time between its two ends is the most exact.
        let readings = (0..8).map(|_| {
            let before = clock.now();
            let media = unsafe { MFGetSystemTime() };
            let between = clock.now() - before;
            (between, media - before - between / 2)
        });
        let (_, media_offset) = readings.min().unwrap_or_default();
        clock.media_offset = media_offset;
        clock
    }

    /// The performance counter in 100 ns units, as WASAPI reports it with every packet.
    pub fn now(&self) -> i64 {
        let mut ticks = 0;
        let _ = unsafe { QueryPerformanceCounter(&mut ticks) };
        in_100ns(ticks, self.frequency)
    }

    /// The engine stamps pictures with MFGetSystemTime.
    pub fn from_media(&self, stamp: i64) -> i64 {
        stamp - self.media_offset
    }
}

fn in_100ns(ticks: i64, frequency: i64) -> i64 {
    (ticks as i128 * SECOND as i128 / frequency as i128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_counter_that_ran_for_years_does_not_overflow() {
        let ten_years = 10 * 365 * 24 * 3600;
        assert_eq!(in_100ns(3_000_000_000 * 60, 3_000_000_000), 60 * SECOND);
        assert_eq!(in_100ns(24_000_000 * ten_years, 24_000_000), ten_years * SECOND);
    }

    #[test]
    fn a_picture_stamped_now_is_now() {
        let clock = Clock::new();
        let stamped = clock.from_media(unsafe { MFGetSystemTime() });
        assert!((clock.now() - stamped).abs() < SECOND / 20);
    }
}
