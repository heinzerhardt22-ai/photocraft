//! Keeps the encoder result for the current image, so each point prompt only runs the decoder.

use crate::Result;
use crate::sam::{Embedding, Point, PromptBox, SamModel};
use image::{GrayImage, RgbImage};
use std::sync::Arc;

/// A SAM model plus the embedding of the image it was last run on.
///
/// Encoding is the slow step. [`prepare`](Self::prepare) runs it only when the image key changes,
/// so hover and click prompts on the same image cost one decoder run each.
pub struct SamSession {
    model: Arc<SamModel>,
    cached: Option<(u64, Embedding)>,
    encodes: usize,
}

impl SamSession {
    /// Wraps a loaded model. The session starts with no image.
    pub fn new(model: Arc<SamModel>) -> Self {
        Self { model, cached: None, encodes: 0 }
    }

    /// Makes `image` the current image. `key` identifies it (for example a content hash or a
    /// document id with its revision); the encoder runs only when the key differs from the cached one.
    pub fn prepare(&mut self, key: u64, image: &RgbImage) -> Result<()> {
        if self.cached.as_ref().is_some_and(|(k, _)| *k == key) {
            return Ok(());
        }
        // Drop the old embedding before encoding, so two large embeddings are never held at once.
        self.cached = None;
        let embedding = self.model.encode(image)?;
        self.encodes += 1;
        self.cached = Some((key, embedding));
        Ok(())
    }

    /// Runs the decoder on the prepared image. Returns `None` when no image is prepared.
    pub fn predict(&self, points: &[Point]) -> Option<Result<(GrayImage, f32)>> {
        self.predict_with_box(points, None)
    }

    /// Like [`predict`](Self::predict), with an optional box in the same pixel coordinates.
    pub fn predict_with_box(&self, points: &[Point], bbox: Option<PromptBox>) -> Option<Result<(GrayImage, f32)>> {
        let (_, emb) = self.cached.as_ref()?;
        Some(self.model.segment_with_box(emb, points, bbox))
    }

    /// Like [`predict`](Self::predict), but returns every mask the decoder makes (see `segment_all_with_box`).
    pub fn predict_all(&self, points: &[Point]) -> Option<Result<Vec<(GrayImage, f32)>>> {
        self.predict_all_with_box(points, None)
    }

    /// Like [`predict_all`](Self::predict_all), with an optional box in the same pixel coordinates.
    pub fn predict_all_with_box(&self, points: &[Point], bbox: Option<PromptBox>) -> Option<Result<Vec<(GrayImage, f32)>>> {
        let (_, emb) = self.cached.as_ref()?;
        Some(self.model.segment_all_with_box(emb, points, bbox))
    }

    /// How many times the encoder has run in this session. Used by the tests.
    pub fn encode_count(&self) -> usize {
        self.encodes
    }
}
