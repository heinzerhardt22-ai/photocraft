//! Local, offline machine-learning inference for PhotoCraft.
//!
//! Nothing here sends pixels anywhere: models are files on disk and run on the CPU through
//! ONNX Runtime. The first model is Segment Anything 2.1 (tiny), see [`sam`].

pub mod locate;
pub mod sam;
pub mod session;

/// Errors from model loading and inference.
#[derive(Debug, thiserror::Error)]
pub enum MlError {
    /// The runtime or a model file could not be loaded.
    #[error("model load failed: {0}")]
    Load(String),
    /// An inference call failed or returned an unexpected tensor.
    #[error("inference failed: {0}")]
    Inference(String),
    /// The caller passed data that cannot be processed, such as an empty image.
    #[error("invalid input: {0}")]
    InvalidInput(String),
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, MlError>;
