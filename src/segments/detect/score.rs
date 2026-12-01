//! The hook for a learned credits classifier (kownip/moss#8).
//!
//! A [`FrameScorer`] gives each end-window frame a credits score at extraction
//! time, from the [`STATS_W`]x[`STATS_H`] grey frame that is otherwise only
//! used for the dark share. The score is stored with the features
//! ([`super::Frame::score`]) together with the scorer's id
//! ([`super::Features::scorer`]), so the frames themselves are never kept.
//!
//! [`super::cards`] uses the scores in place of its luma, peak and dark-share
//! rule when every file of a season was scored by the same scorer; otherwise
//! the rule applies. A scorer that changes (a new model) gives a new id:
//! files read before keep their old scores until their features are read
//! again, and a season with mixed ids falls back to the rule.
//!
//! moss ships no scorer yet. A model (for example an ONNX file run with
//! `tract`) implements this trait and is passed to the extract task
//! (`segments::tasks::Config::scorer`) and to `segments-dev`.

use super::{STATS_H, STATS_W};

/// One grey frame as the scorer gets it: [`STATS_W`]x[`STATS_H`] bytes, row
/// by row, full range luma.
pub type StatsFrame = [u8; STATS_W * STATS_H];

/// Opens the credits model at `path` (`KOWNIP_SEGMENTS_CREDITS_MODEL`,
/// `segments-dev --scorer`). moss runs no model format yet (kownip/moss#8):
/// this checks that the file is there and then returns an error, and the
/// caller goes on without a model. The model work replaces the body.
pub fn load(path: &std::path::Path) -> Result<std::sync::Arc<dyn FrameScorer>, String> {
    if !path.is_file() {
        return Err(format!("credits model {}: no such file", path.display()));
    }
    Err(format!(
        "credits model {}: this build cannot run credits models yet",
        path.display()
    ))
}

/// Scores frames for "this is credits".
pub trait FrameScorer: Send + Sync + std::fmt::Debug {
    /// Names the model and its version, stored with every scored window
    /// (at most 255 bytes). Two scorers with the same id must give the same
    /// scores.
    fn id(&self) -> &str;

    /// One score per frame, in order: 0 = surely not credits, 255 = surely
    /// credits. `frames` are consecutive, [`super::FPS`] per second, so a
    /// model may look at neighbours. A result of another length is ignored
    /// (the window is stored unscored).
    fn score(&self, frames: &[StatsFrame]) -> Vec<u8>;
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// Scores a frame by its dark share: a stand-in model for tests.
    #[derive(Debug)]
    pub struct DarkScorer;

    impl FrameScorer for DarkScorer {
        fn id(&self) -> &str {
            "test-dark-v1"
        }

        fn score(&self, frames: &[StatsFrame]) -> Vec<u8> {
            frames
                .iter()
                .map(|f| {
                    let dark = f.iter().filter(|p| **p < super::super::DARK_LUMA).count();
                    (dark * 255 / f.len()) as u8
                })
                .collect()
        }
    }
}
