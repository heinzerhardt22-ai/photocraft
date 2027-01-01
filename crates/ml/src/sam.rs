//! Segment Anything 2.1 (tiny) with point prompts: one encoder run per image, then one cheap
//! decoder run per prompt. Model files are loaded from disk; nothing is downloaded here.

use crate::{MlError, Result};
use image::{GrayImage, RgbImage, imageops::FilterType};
use ort::{environment::Environment, inputs, session::Session, value::Tensor};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// Side length of the square encoder input.
pub const SAM_INPUT: u32 = 1024;
/// Side length of the low-resolution mask the decoder returns.
pub const SAM_LOW_RES: usize = 256;

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// One prompt point in original image pixels. Positive points select, negative points exclude.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub positive: bool,
}

/// A rectangle in original image pixels, used as a box prompt. Corners are `(x0, y0)` and `(x1, y1)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PromptBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// Builds the decoder's point coordinates and labels, scaled to the model input. A box comes
/// first as its two corners (labels 2 and 3), then the points (1 positive, 0 negative).
fn prompt_arrays(points: &[Point], bbox: Option<PromptBox>, scale: f32) -> Result<(Vec<f32>, Vec<f32>)> {
    if points.is_empty() && bbox.is_none() {
        return Err(MlError::InvalidInput("a point or a box is needed".into()));
    }
    let mut coords = Vec::with_capacity((points.len() + 2) * 2);
    let mut labels = Vec::with_capacity(points.len() + 2);
    if let Some(b) = bbox {
        if !(b.x1 > b.x0 && b.y1 > b.y0) {
            return Err(MlError::InvalidInput("the box has no area".into()));
        }
        coords.extend([b.x0 * scale, b.y0 * scale, b.x1 * scale, b.y1 * scale]);
        labels.extend([2.0f32, 3.0]);
    }
    for p in points {
        coords.extend([p.x * scale, p.y * scale]);
        labels.push(if p.positive { 1.0f32 } else { 0.0 });
    }
    Ok((coords, labels))
}

/// A dense tensor: shape and row-major data.
#[derive(Debug, Clone)]
struct Dense {
    shape: Vec<i64>,
    data: Vec<f32>,
}

/// Encoder output for one image. Reused for every decoder call on that image.
#[derive(Debug, Clone)]
pub struct Embedding {
    width: u32,
    height: u32,
    scale: f32,
    valid_w: u32,
    valid_h: u32,
    high_res_0: Dense,
    high_res_1: Dense,
    image_embed: Dense,
}

impl Embedding {
    /// Size of the image this embedding belongs to.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

/// Encoder and decoder sessions of SAM 2.1 tiny.
pub struct SamModel {
    encoder: Mutex<Session>,
    decoder: Mutex<Session>,
}

/// The process-wide ONNX Runtime environment, created on first use. The runtime library is
/// taken from the first place [`crate::locate`] finds it; without one, the loader's default
/// search applies.
fn environment() -> Result<&'static Environment> {
    static ENV: OnceLock<std::result::Result<Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| {
        let builder = match crate::locate::runtime_library() {
            Some(path) => ort::init_from(&path).map_err(|e| e.to_string())?,
            None => ort::init(),
        };
        builder.build().map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(|e| MlError::Load(format!("ONNX Runtime: {e}")))
}

fn build_session(path: &Path) -> Result<Session> {
    let builder = Session::builder(environment()?).map_err(|e| MlError::Load(format!("session builder: {e}")))?;
    let mut builder = builder.with_execution_providers([ort::ep::CPU::default().build()]).map_err(|e| MlError::Load(format!("CPU provider: {e}")))?;
    builder.commit_from_file(path).map_err(|e| MlError::Load(format!("{}: {e}", path.display())))
}

/// Resizes the longest side to [`SAM_INPUT`], pads bottom-right and normalises like the
/// reference export. Returns the NCHW data, the scale factor and the size of the valid region.
fn preprocess(image: &RgbImage) -> (Vec<f32>, f32, u32, u32) {
    let (w, h) = image.dimensions();
    let scale = SAM_INPUT as f32 / w.max(h) as f32;
    let nw = ((w as f32 * scale).round() as u32).clamp(1, SAM_INPUT);
    let nh = ((h as f32 * scale).round() as u32).clamp(1, SAM_INPUT);
    let resized = image::imageops::resize(image, nw, nh, FilterType::Triangle);

    let side = SAM_INPUT as usize;
    let plane = side * side;
    let mut data = vec![0.0f32; 3 * plane];
    // Padding is zero in [0, 1] space, which is (0 - mean) / std after normalisation.
    for c in 0..3 {
        let pad = (0.0 - MEAN[c]) / STD[c];
        data[c * plane..(c + 1) * plane].fill(pad);
    }
    for (x, y, px) in resized.enumerate_pixels() {
        let offset = y as usize * side + x as usize;
        for c in 0..3 {
            let v = f32::from(px[c]) / 255.0;
            data[c * plane + offset] = (v - MEAN[c]) / STD[c];
        }
    }
    (data, scale, nw, nh)
}

/// Bilinear resize of a row-major `f32` plane, with pixel centres aligned.
fn resize_plane(src: &[f32], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; dw * dh];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < sw * sh {
        return out;
    }
    let fx = sw as f32 / dw as f32;
    let fy = sh as f32 / dh as f32;
    for dy in 0..dh {
        let sy = ((dy as f32 + 0.5) * fy - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = sy - y0 as f32;
        for dx in 0..dw {
            let sx = ((dx as f32 + 0.5) * fx - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = sx - x0 as f32;
            let top = src[y0 * sw + x0] * (1.0 - tx) + src[y0 * sw + x1] * tx;
            let bottom = src[y1 * sw + x0] * (1.0 - tx) + src[y1 * sw + x1] * tx;
            out[dy * dw + dx] = top * (1.0 - ty) + bottom * ty;
        }
    }
    out
}

/// Turns 256×256 decoder logits into a binary mask at the size of the original image.
fn logits_to_mask(logits: &[f32], emb: &Embedding) -> GrayImage {
    let (w, h) = (emb.width as usize, emb.height as usize);
    let side = SAM_INPUT as usize;
    let full = resize_plane(logits, SAM_LOW_RES, SAM_LOW_RES, side, side);
    let (vw, vh) = (emb.valid_w as usize, emb.valid_h as usize);
    let mut cropped = vec![0.0f32; vw * vh];
    for y in 0..vh {
        cropped[y * vw..(y + 1) * vw].copy_from_slice(&full[y * side..y * side + vw]);
    }
    let resized = resize_plane(&cropped, vw, vh, w, h);
    let raw: Vec<u8> = resized.iter().map(|&v| if v > 0.0 { 255 } else { 0 }).collect();
    // The buffer has exactly `w * h` bytes by construction.
    GrayImage::from_raw(w as u32, h as u32, raw).unwrap_or_else(|| GrayImage::new(w as u32, h as u32))
}

/// Reads a named f32 output of a session run.
fn read_output(outputs: &ort::session::SessionOutputs<'_>, name: &str) -> Result<Dense> {
    let (shape, data) = outputs[name].try_extract_tensor::<f32>().map_err(|e| MlError::Inference(format!("output '{name}' is not f32: {e}")))?;
    Ok(Dense { shape: shape.iter().copied().collect(), data: data.to_vec() })
}

impl SamModel {
    /// Loads the encoder and decoder files on the CPU.
    pub fn load(encoder: &Path, decoder: &Path) -> Result<Self> {
        Ok(Self { encoder: Mutex::new(build_session(encoder)?), decoder: Mutex::new(build_session(decoder)?) })
    }

    /// Runs the encoder once for an image. This is the expensive step; keep the result.
    pub fn encode(&self, image: &RgbImage) -> Result<Embedding> {
        if image.width() == 0 || image.height() == 0 {
            return Err(MlError::InvalidInput("image is empty".into()));
        }
        let (data, scale, valid_w, valid_h) = preprocess(image);
        let shape = vec![1, 3, i64::from(SAM_INPUT), i64::from(SAM_INPUT)];
        let tensor = Tensor::from_array((shape, data)).map_err(|e| MlError::Inference(format!("encoder input: {e}")))?;
        let mut encoder = self.encoder.lock().unwrap_or_else(|e| e.into_inner());
        let outputs = encoder.run(inputs![tensor]).map_err(|e| MlError::Inference(format!("encoder: {e}")))?;
        Ok(Embedding {
            width: image.width(),
            height: image.height(),
            scale,
            valid_w,
            valid_h,
            high_res_0: read_output(&outputs, "high_res_feats_0")?,
            high_res_1: read_output(&outputs, "high_res_feats_1")?,
            image_embed: read_output(&outputs, "image_embed")?,
        })
    }

    /// Runs the decoder for a set of points on an embedded image. Returns the mask with the
    /// best predicted IoU and that IoU.
    pub fn segment(&self, emb: &Embedding, points: &[Point]) -> Result<(GrayImage, f32)> {
        self.segment_with_box(emb, points, None)
    }

    /// Like [`segment`](Self::segment), with an optional box prompt in original image pixels.
    /// The box narrows the result to what lies inside it; points can still add or exclude parts.
    pub fn segment_with_box(&self, emb: &Embedding, points: &[Point], bbox: Option<PromptBox>) -> Result<(GrayImage, f32)> {
        self.segment_all_with_box(emb, points, bbox)?
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or_else(|| MlError::Inference("decoder returned no mask".into()))
    }

    /// Like [`segment_with_box`](Self::segment_with_box), but returns every mask the decoder makes for
    /// the prompt, each with its predicted IoU. SAM answers with three masks at different scales (a part,
    /// a larger part, the whole object); the best one is only one of them.
    pub fn segment_all_with_box(&self, emb: &Embedding, points: &[Point], bbox: Option<PromptBox>) -> Result<Vec<(GrayImage, f32)>> {
        let (coords, labels) = prompt_arrays(points, bbox, emb.scale)?;
        let n = labels.len();
        let low = SAM_LOW_RES as i64;
        let mask_input = (vec![1, 1, low, low], vec![0.0f32; SAM_LOW_RES * SAM_LOW_RES]);
        let has_mask = (vec![1i64], vec![0.0f32]);

        let tensor = |what: &str, shape: Vec<i64>, data: Vec<f32>| Tensor::from_array((shape, data)).map_err(|e| MlError::Inference(format!("{what}: {e}")));
        let mut decoder = self.decoder.lock().unwrap_or_else(|e| e.into_inner());
        let outputs = decoder
            .run(inputs![
                "image_embed" => tensor("image embedding", emb.image_embed.shape.clone(), emb.image_embed.data.clone())?,
                "high_res_feats_0" => tensor("features 0", emb.high_res_0.shape.clone(), emb.high_res_0.data.clone())?,
                "high_res_feats_1" => tensor("features 1", emb.high_res_1.shape.clone(), emb.high_res_1.data.clone())?,
                "point_coords" => tensor("points", vec![1, n as i64, 2], coords)?,
                "point_labels" => tensor("labels", vec![1, n as i64], labels)?,
                "mask_input" => tensor("mask input", mask_input.0, mask_input.1)?,
                "has_mask_input" => tensor("mask flag", has_mask.0, has_mask.1)?,
            ])
            .map_err(|e| MlError::Inference(format!("decoder: {e}")))?;

        let masks = read_output(&outputs, "masks")?;
        let ious = read_output(&outputs, "iou_predictions")?;
        let plane = SAM_LOW_RES * SAM_LOW_RES;
        (0..ious.data.len())
            .map(|i| {
                let logits = masks.data.get(i * plane..(i + 1) * plane).ok_or_else(|| MlError::Inference("decoder returned too few masks".into()))?;
                Ok((logits_to_mask(logits, emb), ious.data[i]))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preprocess_keeps_the_aspect_ratio_and_pads_the_rest() {
        // A 2×1 image: the longest side (width) becomes 1024, the height 512.
        let img = RgbImage::from_pixel(2, 1, image::Rgb([255, 255, 255]));
        let (data, scale, valid_w, valid_h) = preprocess(&img);
        assert_eq!(data.len(), 3 * 1024 * 1024);
        assert_eq!((valid_w, valid_h), (1024, 512));
        assert!(scale > 1.0, "a small image is enlarged to the model size");
        // Bottom half is padding: the zero value after normalisation, not 0.0.
        let pad_red = (0.0 - MEAN[0]) / STD[0];
        let bottom_left = 1023 * 1024;
        assert!((data[bottom_left] - pad_red).abs() < 1e-6);
        // Top-left is white: a value above the padding level.
        assert!(data[0] > pad_red);
    }

    #[test]
    fn point_scale_is_the_resize_factor() {
        let img = RgbImage::new(4000, 2000);
        let (_, scale, valid_w, valid_h) = preprocess(&img);
        assert!((scale - 1024.0 / 4000.0).abs() < 1e-6);
        assert_eq!((valid_w, valid_h), (1024, 512));
    }

    #[test]
    fn a_box_comes_first_as_two_corners_before_the_points() {
        let b = PromptBox { x0: 10.0, y0: 20.0, x1: 30.0, y1: 40.0 };
        let p = Point { x: 12.0, y: 22.0, positive: false };
        let (coords, labels) = prompt_arrays(&[p], Some(b), 0.5).expect("a box and a point");
        assert_eq!(labels, vec![2.0, 3.0, 0.0]);
        assert_eq!(&coords[..4], &[5.0, 10.0, 15.0, 20.0]);
        assert_eq!(&coords[4..], &[6.0, 11.0]);
    }

    #[test]
    fn a_box_without_area_and_no_prompt_are_refused() {
        let flat = PromptBox { x0: 5.0, y0: 5.0, x1: 5.0, y1: 9.0 };
        assert!(prompt_arrays(&[], Some(flat), 1.0).is_err());
        assert!(prompt_arrays(&[], None, 1.0).is_err());
    }

    #[test]
    fn resize_plane_keeps_a_constant_plane_constant() {
        let src = vec![0.75f32; 4 * 4];
        let out = resize_plane(&src, 4, 4, 9, 7);
        assert_eq!(out.len(), 9 * 7);
        assert!(out.iter().all(|v| (v - 0.75).abs() < 1e-6));
    }
}
