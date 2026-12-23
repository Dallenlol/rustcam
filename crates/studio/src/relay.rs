//! [INPUT]: depends on PictureSource, Picture and Trouble from source.rs
//! [OUTPUT]: provides Relay
//! [POS]: between a source and its users: holds each picture until the next one shows that it was a view and how long it lasted
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::clock::SECOND;
use crate::source::{Arrival, Picture, PictureSource, Trouble};
use std::mem::swap;
use std::time::{Duration, Instant};

const ASK_AGAIN: Duration = Duration::from_millis(500);

/// When the camera is unplugged the engine sends one last picture, a message for video calls. It
/// looks like any other picture, but nothing follows it. So a picture counts only when the next
/// one arrives, or when the source says that all is well.
pub struct Relay {
    source: Box<dyn PictureSource>,
    /// Three buffers that change places; nothing is allocated once they have grown.
    incoming: Picture,
    held: Picture,
    shown: Picture,
    holding: bool,
    seen: bool,
    trouble: Option<Trouble>,
    asked: Option<Instant>,
}

impl Relay {
    pub fn new(source: Box<dyn PictureSource>) -> Self {
        Self {
            source,
            incoming: Picture::default(),
            held: Picture::default(),
            shown: Picture::default(),
            holding: false,
            seen: false,
            trouble: None,
            asked: None,
        }
    }

    /// Waits for the source, at most a few hundred ms. Some means that `shown` is new, and says when it ended.
    pub fn step(&mut self) -> Option<i64> {
        if let Arrival::Picture = self.source.next(&mut self.incoming) {
            let until = self.holding.then_some(self.incoming.at);
            if self.holding {
                self.trouble = None;
                self.show();
            }
            swap(&mut self.held, &mut self.incoming);
            self.holding = true;
            return until;
        }
        if !self.holding && self.asked.is_some_and(|at| at.elapsed() < ASK_AGAIN) {
            return None;
        }
        self.trouble = self.source.trouble();
        self.asked = Some(Instant::now());
        if self.trouble.as_ref().is_some_and(|t| t.lost) {
            self.holding = false;
        }
        self.release()
    }

    /// Shows the held picture without waiting for the next one.
    pub fn release(&mut self) -> Option<i64> {
        if !std::mem::take(&mut self.holding) {
            return None;
        }
        self.show();
        Some(self.shown.at + SECOND / 30)
    }

    fn show(&mut self) {
        swap(&mut self.shown, &mut self.held);
        self.seen = true;
    }

    /// The newest view.
    pub fn shown(&self) -> Option<&Picture> {
        self.seen.then_some(&self.shown)
    }

    /// Why pictures stay away. None while they flow.
    pub fn trouble(&self) -> Option<&Trouble> {
        self.trouble.as_ref()
    }

    pub fn rest(&mut self) {
        self.source.rest();
        self.holding = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays a script: Some is a picture taken then, None is silence. `lost` answers every question.
    struct Script {
        steps: std::vec::IntoIter<Option<i64>>,
        lost: bool,
    }

    impl PictureSource for Script {
        fn next(&mut self, picture: &mut Picture) -> Arrival {
            match self.steps.next().flatten() {
                Some(at) => {
                    picture.at = at;
                    Arrival::Picture
                }
                None => Arrival::Nothing,
            }
        }
        fn trouble(&mut self) -> Option<Trouble> {
            self.lost.then(|| Trouble { lost: true, words: "gone".into() })
        }
        fn rest(&mut self) {}
    }

    fn relay(steps: Vec<Option<i64>>, lost: bool) -> Relay {
        Relay::new(Box::new(Script { steps: steps.into_iter(), lost }))
    }

    #[test]
    fn each_picture_lasts_until_the_next_one() {
        let mut relay = relay(vec![Some(10), Some(43), Some(90)], false);
        assert_eq!(relay.step(), None);
        assert!(relay.shown().is_none());
        assert_eq!(relay.step(), Some(43));
        assert_eq!(relay.shown().unwrap().at, 10);
        assert_eq!(relay.step(), Some(90));
        assert_eq!(relay.shown().unwrap().at, 43);
    }

    #[test]
    fn the_message_picture_of_an_unplugged_camera_is_never_shown() {
        // 20 is the last view, 30 the message.
        let mut relay = relay(vec![Some(10), Some(20), Some(30), None], true);
        let shown: Vec<_> = (0..4).map(|_| relay.step()).collect();
        assert_eq!(shown, [None, Some(20), Some(30), None]);
        assert_eq!(relay.shown().unwrap().at, 20, "the recording freezes on the last view");
        assert!(relay.trouble().unwrap().lost);
    }

    #[test]
    fn a_slow_camera_loses_nothing() {
        let mut relay = relay(vec![Some(10), None, Some(5_000_000), Some(5_300_000)], false);
        assert_eq!(relay.step(), None);
        assert_eq!(relay.step(), Some(10 + SECOND / 30));
        assert_eq!(relay.shown().unwrap().at, 10);
        assert_eq!(relay.step(), None);
        assert_eq!(relay.step(), Some(5_300_000));
        assert!(relay.trouble().is_none());
    }
}
