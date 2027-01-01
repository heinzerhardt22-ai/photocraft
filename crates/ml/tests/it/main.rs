//! Runs SAM 2.1 tiny on a synthetic image. Needs the model files and ONNX Runtime, so it is
//! ignored by default. Run with:
//! `SAM_ENCODER=… SAM_DECODER=… ORT_DYLIB_PATH=… cargo test -p photocraft-ml -- --ignored`

use image::{Rgb, RgbImage};
use photocraft_ml::sam::{Point, SamModel};
use std::path::PathBuf;

/// A bright disc on a dark background. Our own test image, no photograph.
fn disc_image() -> (RgbImage, (f32, f32), f32) {
    let (w, h) = (600u32, 400u32);
    let (cx, cy, r) = (300.0f32, 200.0f32, 120.0f32);
    let mut img = RgbImage::from_pixel(w, h, Rgb([20, 20, 20]));
    for (x, y, px) in img.enumerate_pixels_mut() {
        let (dx, dy) = (x as f32 - cx, y as f32 - cy);
        if dx * dx + dy * dy <= r * r {
            *px = Rgb([230, 230, 230]);
        }
    }
    (img, (cx, cy), r)
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from)
}

#[test]
#[ignore = "needs SAM model files and ORT_DYLIB_PATH"]
fn a_positive_point_selects_the_disc() {
    let (Some(enc), Some(dec)) = (env_path("SAM_ENCODER"), env_path("SAM_DECODER")) else {
        panic!("set SAM_ENCODER and SAM_DECODER to the model files");
    };
    let model = SamModel::load(&enc, &dec).expect("models load");
    let (img, (cx, cy), r) = disc_image();
    let emb = model.encode(&img).expect("encode");
    let (mask, iou) = model.segment(&emb, &[Point { x: cx, y: cy, positive: true }]).expect("segment");

    assert_eq!(mask.dimensions(), img.dimensions(), "mask matches the image size");
    assert_eq!(mask.get_pixel(cx as u32, cy as u32)[0], 255, "the centre is selected");
    assert_eq!(mask.get_pixel(5, 5)[0], 0, "the background is not selected");

    let disc_area = std::f32::consts::PI * r * r;
    let selected = mask.pixels().filter(|p| p[0] == 255).count() as f32;
    let inside_disc = mask
        .enumerate_pixels()
        .filter(|(x, y, p)| {
            p[0] == 255 && {
                let (dx, dy) = (*x as f32 - cx, *y as f32 - cy);
                dx * dx + dy * dy <= r * r
            }
        })
        .count() as f32;
    assert!(inside_disc / disc_area > 0.8, "most of the disc is covered");
    assert!(selected / disc_area < 1.5, "the mask does not spread far past the disc");
    assert!(iou.is_finite() && iou > 0.5, "the model reports a plausible IoU: {iou}");
}
