//! Finds the ONNX Runtime library and the model files without any setup by the user.
//!
//! Folders are searched in this order, the first match wins:
//! 1. `PHOTOCRAFT_ML_DIR`, for development and tests,
//! 2. the app bundle: `<exe>/../Resources/ml` (a macOS `.app`) and `<exe>/ml`,
//! 3. the user folder: `~/Library/Application Support/PhotoCraft/ml`.
//!
//! `ORT_DYLIB_PATH` is still honoured when it points at an existing runtime library.

use std::path::PathBuf;

/// File name of the ONNX Runtime library on this platform.
#[cfg(target_os = "macos")]
pub const RUNTIME_FILE: &str = "libonnxruntime.dylib";
/// File name of the ONNX Runtime library on this platform.
#[cfg(target_os = "windows")]
pub const RUNTIME_FILE: &str = "onnxruntime.dll";
/// File name of the ONNX Runtime library on this platform.
#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
pub const RUNTIME_FILE: &str = "libonnxruntime.so";

/// Name of the SAM 2.1 tiny encoder file.
pub const ENCODER_FILE: &str = "sam2_hiera_tiny_encoder.onnx";
/// Name of the SAM 2.1 tiny decoder file.
pub const DECODER_FILE: &str = "sam2_hiera_tiny_decoder.onnx";

/// The folders searched for runtime and models, in order. Folders that do not exist are kept,
/// so the list shows every place that was checked.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("PHOTOCRAFT_ML_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        dirs.push(exe_dir.join("../Resources/ml"));
        dirs.push(exe_dir.join("ml"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join("Library/Application Support/PhotoCraft/ml"));
    }
    dirs
}

/// The first existing file called `name` in the search folders.
pub fn find_file(name: &str) -> Option<PathBuf> {
    search_dirs().into_iter().map(|dir| dir.join(name)).find(|path| path.is_file())
}

/// The ONNX Runtime library, if one is found.
pub fn runtime_library() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from)
        && path.is_file()
    {
        return Some(path);
    }
    find_file(RUNTIME_FILE)
}

/// The encoder and decoder paths, when both are present.
pub fn sam_models() -> Option<(PathBuf, PathBuf)> {
    Some((find_file(ENCODER_FILE)?, find_file(DECODER_FILE)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_folder_is_always_searched() {
        let dirs = search_dirs();
        assert!(dirs.iter().any(|dir| dir.ends_with("PhotoCraft/ml")));
    }

    #[test]
    fn a_missing_file_is_not_found() {
        assert!(find_file("no-such-photocraft-file.onnx").is_none());
    }
}
