use crate::cmd::{CommandSpec, Rect, Surface, TILE_SIZE, Value, bad, has_doc, has_selection, int_i32, selection_cmds};

/// Select menu: All, Deselect, Inverse and rectangular selections.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        // Select
        cmd!("select.all", "All", ["Select"], Some("Cmd+A"), "{}", has_doc, |s, _| {
            // With the active layer on an artboard (the board itself or a layer inside it), Select
            // All selects that board, as Photoshop does; otherwise the whole canvas (#10258).
            let d = s.active().ok_or(crate::EngineError::NoDocument)?;
            let doc = &d.doc;
            let board = d.active_layer.and_then(|id| doc.artboard_of(id)).and_then(|id| doc.layer(id)).and_then(|l| l.artboard()).map(|a| a.rect);
            // A board the canvas no longer reaches (cropped away) selects the canvas, never an
            // empty selection that would block painting.
            let board = board.map(|r| r.intersect(&doc.bounds())).filter(|r| !r.is_empty());
            // The whole canvas is the reference's "Select Canvas"; one board keeps "Select All" (#31841).
            let step = if board.is_some() { "Select All" } else { "Select Canvas" };
            s.edit(step, |doc, _| {
                let area = board.unwrap_or_else(|| doc.bounds());
                let mut m = Surface::new(photocraft_color::PixelFormat::GRAY8);
                m.fill_rect(area, &[1.0]);
                doc.selection = Some(m);
                Ok(())
            })?;
            Ok(Value::Null)
        }),
        cmd!("select.deselect", "Deselect", ["Select"], Some("Cmd+D"), "{}", has_selection, |s, _| {
            // Nothing selected: nothing to do and no history step, as in Photoshop (#6744).
            if s.active().is_none_or(|d| d.doc.selection.is_none()) {
                return Ok(Value::Null);
            }
            s.edit("Deselect", |doc, _| {
                doc.selection = None;
                Ok(())
            })?;
            Ok(Value::Null)
        }),
        cmd!("select.inverse", "Inverse", ["Select"], Some("Cmd+Shift+I"), "{}", has_selection, |s, _| {
            s.edit("Select Inverse", |doc, _| {
                let old = doc.selection.take().unwrap_or_else(|| Surface::new(photocraft_color::PixelFormat::GRAY8));
                let inverted = photocraft_algo::selection::inverse_surface(&old, doc.bounds());
                // Nothing left selected (the inverse of the whole canvas): leave no selection,
                // not an invisible empty one that keeps Deselect and Grow enabled (#31842).
                doc.selection = if has_on_canvas_pixels(&inverted, doc.bounds()) { Some(inverted) } else { None };
                Ok(())
            })?;
            Ok(Value::Null)
        }),
        cmd!(
            "select.fromMask",
            "Selection from Mask",
            [],
            None,
            r##"{"width":u32,"height":u32,"data":"base64 GRAY8, row-major, 255 = selected","mode":"replace|add|subtract|intersect"="replace"}"##,
            has_doc,
            |s, p| {
                use base64::Engine as _;
                let width = p.get("width").and_then(Value::as_u64).ok_or_else(|| bad("select.fromMask", "missing `width`"))? as u32;
                let height = p.get("height").and_then(Value::as_u64).ok_or_else(|| bad("select.fromMask", "missing `height`"))? as u32;
                let data = p.get("data").and_then(Value::as_str).ok_or_else(|| bad("select.fromMask", "missing `data`"))?;
                let mode = p.get("mode").and_then(Value::as_str).unwrap_or("replace").to_string();
                let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| bad("select.fromMask", format!("`data` is not base64: {e}")))?;
                apply_mask(s, width, height, &bytes, &mode)
            }
        ),
        cmd!(
            "select.objectAt",
            "Object Selection",
            [],
            None,
            r##"{"x":i32,"y":i32,"mode":"replace|add|subtract|intersect"="replace","crop":[x,y,width,height]?}"##,
            has_doc,
            |s, p| {
                let get = |k: &str| int_i32("select.objectAt", p, k).and_then(|v| v.ok_or_else(|| bad("select.objectAt", format!("missing `{k}`"))));
                let (x, y) = (get("x")?, get("y")?);
                let mode = p.get("mode").and_then(Value::as_str).unwrap_or("replace").to_string();
                let crop = match p.get("crop") {
                    None | Some(Value::Null) => None,
                    Some(Value::Array(v)) if v.len() == 4 => {
                        let mut out = [0i32; 4];
                        for (slot, value) in out.iter_mut().zip(v) {
                            *slot = value.as_i64().ok_or_else(|| bad("select.objectAt", "`crop` holds whole numbers"))? as i32;
                        }
                        Some(out)
                    }
                    Some(_) => return Err(bad("select.objectAt", "`crop` is [x, y, width, height]")),
                };
                let prompt = ObjectPrompt { click: Some((x, y)), boxed: None };
                let (width, height, mask) = object_mask(s, "select.objectAt", prompt, crop)?;
                apply_mask(s, width, height, &mask, &mode)
            }
        ),
        cmd!(
            "select.objectBox",
            "Object Selection from Box",
            [],
            None,
            r##"{"box":[x0,y0,x1,y1],"x":i32?,"y":i32?,"mode":"replace|add|subtract|intersect"="replace","crop":[x,y,width,height]?}"##,
            has_doc,
            |s, p| {
                // The box is the selection hint; an optional click adds a point inside it.
                let arr =
                    p.get("box").and_then(Value::as_array).filter(|v| v.len() == 4).ok_or_else(|| bad("select.objectBox", "`box` is [x0, y0, x1, y1]"))?;
                let mut boxed = [0i32; 4];
                for (slot, value) in boxed.iter_mut().zip(arr) {
                    *slot = value.as_i64().ok_or_else(|| bad("select.objectBox", "`box` holds whole numbers"))? as i32;
                }
                let click = match (int_i32("select.objectBox", p, "x")?, int_i32("select.objectBox", p, "y")?) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                };
                let mode = p.get("mode").and_then(Value::as_str).unwrap_or("replace").to_string();
                let crop = match p.get("crop") {
                    None | Some(Value::Null) => None,
                    Some(Value::Array(v)) if v.len() == 4 => {
                        let mut out = [0i32; 4];
                        for (slot, value) in out.iter_mut().zip(v) {
                            *slot = value.as_i64().ok_or_else(|| bad("select.objectBox", "`crop` holds whole numbers"))? as i32;
                        }
                        Some(out)
                    }
                    Some(_) => return Err(bad("select.objectBox", "`crop` is [x, y, width, height]")),
                };
                let prompt = ObjectPrompt { click, boxed: Some(boxed) };
                let (width, height, mask) = object_mask(s, "select.objectBox", prompt, crop)?;
                apply_mask(s, width, height, &mask, &mode)
            }
        ),
        cmd!(
            "select.rect",
            "Rectangular Selection",
            [],
            None,
            r##"{"x":i32,"y":i32,"width":u32,"height":u32,"mode":"replace|add|subtract|intersect"="replace","ellipse":bool=false,"line":"row|column"?,"antiAlias":bool=true,"feather":px=0}"##,
            has_doc,
            |s, p| {
                let get = |k: &str| int_i32("select.rect", p, k).and_then(|v| v.ok_or_else(|| bad("select.rect", format!("missing `{k}`"))));
                let r = Rect::from_xywh(get("x")?, get("y")?, get("width")?.max(0) as u32, get("height")?.max(0) as u32);
                let mode = p.get("mode").and_then(Value::as_str).unwrap_or("replace").to_string();
                let ellipse = p.get("ellipse").and_then(Value::as_bool).unwrap_or(false);
                // The History step is named after the tool: the Single Row / Single Column
                // Marquee send `line` (Photoshop).
                let step = match p.get("line").and_then(Value::as_str) {
                    Some("row") => "Single Row Marquee",
                    Some("column") => "Single Column Marquee",
                    Some(other) => return Err(bad("select.rect", format!("unknown `line` {other:?} (row|column)"))),
                    None if ellipse => "Elliptical Marquee",
                    None => "Rectangular Marquee",
                };
                // Options bar: anti-aliased ellipse edges (4x4 supersampled) and Feather (applied to the new shape only).
                let aa = p.get("antiAlias").and_then(Value::as_bool).unwrap_or(true);
                let feather = p.get("feather").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 1000.0) as f32;
                s.edit(step, |doc, _| {
                    let area = doc.bounds();
                    // A marquee dragged past the canvas stops at its edge (Photoshop); the ellipse
                    // keeps the dragged shape and is only cut there.
                    use photocraft_algo::selection as sel;
                    let shape = if ellipse {
                        sel::ellipse_surface(r, area, aa)
                    } else {
                        let mut s = Surface::new(photocraft_color::PixelFormat::GRAY8);
                        s.fill_rect(r.intersect(&area), &[1.0]);
                        s
                    };
                    if feather > 0.0 {
                        let window = selection_cmds::feather_window(r, area, feather);
                        let m = sel::feather(&sel::mask_from_surface(Some(&shape), window), window.width() as usize, window.height() as usize, feather);
                        doc.selection = selection_cmds::combine_band(doc.selection.as_ref(), &m, window, sel::SelectionMode::parse(&mode));
                        return Ok(());
                    }
                    let old = doc.selection.take();
                    let combined = match (mode.as_str(), old) {
                        ("add", Some(o)) => sel::combine_sparse(&o, &shape, area, |a, b| a.max(b)),
                        ("subtract", Some(o)) => sel::combine_sparse(&o, &shape, area, |a, b| a * (1.0 - b)),
                        ("intersect", Some(o)) => sel::combine_surfaces(&o, &shape, area, |a, b| a.min(b)),
                        // With no existing selection, neither operation can select new pixels.
                        ("subtract" | "intersect", None) => Surface::new(photocraft_color::PixelFormat::GRAY8),
                        _ => shape,
                    };
                    // Sparse Add/Subtract keeps untouched pixels outside the canvas. Only pixels
                    // inside the document count when deciding whether a selection remains.
                    doc.selection = has_on_canvas_pixels(&combined, area).then_some(combined);
                    Ok(())
                })?;
                // Automation reports the same outcomes as the gesture warnings without opening UI
                // (#18106 empty ellipse, #18125 empty intersect, #33061 empty line, #18107 nothing above 50 %). Every
                // other result keeps its `null` reply.
                // Only an ellipse and a single line (#33069) scan the mask for a level above 50 %: a rectangle's result never warns about it.
                // A feathered shape keeps the old selection's off-canvas pixels (`combine_band`); only
                // pixels inside the document count as a selection here too.
                let line = p.get("line").and_then(Value::as_str).is_some();
                let warns_empty = ellipse || line || mode == "intersect";
                let selection = s.active().map(|st| {
                    let bounds = st.doc.bounds();
                    let mask = st.doc.selection.as_ref().filter(|mask| !warns_empty || has_on_canvas_pixels(mask, bounds));
                    mask.map(|mask| (ellipse || p.get("line").is_some_and(Value::is_string)) && no_pixels_above_half(mask, bounds))
                });
                match selection {
                    Some(None) if warns_empty => Ok(serde_json::json!({"noPixels": true})),
                    Some(Some(true)) => Ok(serde_json::json!({"noPixelsAbove50Percent": true})),
                    _ => Ok(Value::Null),
                }
            }
        ),
    ]
}

/// Whether `mask` selects any pixel inside `canvas`: sparse Add/Subtract and a feathered shape keep
/// untouched pixels outside the canvas, and only pixels inside the document count as a selection.
fn has_on_canvas_pixels(mask: &Surface, canvas: Rect) -> bool {
    (mask.default_bytes().first().copied().unwrap_or(0) != 0 && {
        let canvas_tiles = u64::from(canvas.width().div_ceil(TILE_SIZE as u32)) * u64::from(canvas.height().div_ceil(TILE_SIZE as u32));
        let stored = mask.tiles().filter(|(coord, _)| !coord.rect().intersect(&canvas).is_empty()).count() as u64;
        stored < canvas_tiles
    }) || mask.tiles().any(|(coord, tile)| {
        let tile_rect = coord.rect();
        let overlap = tile_rect.intersect(&canvas);
        if overlap.is_empty() {
            return false;
        }
        let x0 = (overlap.x0 - tile_rect.x0) as usize;
        let x1 = (overlap.x1 - tile_rect.x0) as usize;
        (overlap.y0 - tile_rect.y0..overlap.y1 - tile_rect.y0).any(|y| {
            let row_start = y as usize * TILE_SIZE as usize;
            let start = row_start + x0;
            tile.bytes().get(start..row_start + x1).is_some_and(|row| row.iter().any(|&v| v != 0))
        })
    })
}

/// The final selection is nonempty but has no GRAY8 level at least 128 (#18107).
/// Called once after a marquee or lasso command (#34064) or a channel load (#18436), never while painting its preview. Selections produced
/// here are GRAY8 regardless of document depth; other mask formats keep their existing behavior.
pub(crate) fn no_pixels_above_half(mask: &Surface, canvas: Rect) -> bool {
    if mask.format() != photocraft_color::PixelFormat::GRAY8 || canvas.is_empty() {
        return false;
    }
    let default = mask.default_bytes().first().copied().unwrap_or(0);
    let has_missing_tiles = default > 0 && (mask.tiles().filter(|(coord, _)| !coord.rect().intersect(&canvas).is_empty()).count() as u64) < canvas.tile_count();
    if has_missing_tiles && default >= 128 {
        return false;
    }
    let mut nonempty = has_missing_tiles;
    for (coord, tile) in mask.tiles() {
        let bounds = coord.rect();
        let overlap = bounds.intersect(&canvas);
        if overlap.is_empty() {
            continue;
        }
        let (x0, x1) = ((overlap.x0 - bounds.x0) as usize, (overlap.x1 - bounds.x0) as usize);
        let bytes = tile.bytes();
        for y in overlap.y0 - bounds.y0..overlap.y1 - bounds.y0 {
            let row = y as usize * TILE_SIZE as usize;
            if let Some(values) = bytes.get(row + x0..row + x1) {
                if values.iter().any(|&value| value >= 128) {
                    return false;
                }
                nonempty |= values.iter().any(|&value| value > 0);
            }
        }
    }
    nonempty
}

#[cfg(test)]
#[path = "../../../select_inverse_empty_tests.rs"]
mod select_inverse_empty_tests;
#[cfg(test)]
#[path = "../../../select_inverse_history_name_tests.rs"]
mod select_inverse_history_name_tests;

/// Applies a GRAY8 mask of document size to the selection with `mode` (replace, add, subtract or intersect). Shared by
/// `select.fromMask` and `select.objectAt`.
pub(crate) fn apply_mask(s: &mut crate::Session, width: u32, height: u32, bytes: &[u8], mode: &str) -> crate::Result<Value> {
    if !matches!(mode, "replace" | "add" | "subtract" | "intersect") {
        return Err(bad("select.fromMask", format!("unknown `mode` {mode:?}")));
    }
    let expected = (width as usize).saturating_mul(height as usize);
    if bytes.len() != expected {
        return Err(bad("select.fromMask", format!("`data` holds {} bytes, expected {expected}", bytes.len())));
    }
    s.edit("Selection from Mask", |doc, _| {
        let area = doc.bounds();
        if area.width() != width || area.height() != height {
            return Err(bad("select.fromMask", format!("mask {width}x{height} does not match the document")));
        }
        use photocraft_algo::selection as sel;
        let shape = Surface::from_interleaved(photocraft_color::PixelFormat::GRAY8, area, bytes);
        let old = doc.selection.take();
        let combined = match (mode, old) {
            ("add", Some(o)) => sel::combine_sparse(&o, &shape, area, |a, b| a.max(b)),
            ("subtract", Some(o)) => sel::combine_sparse(&o, &shape, area, |a, b| a * (1.0 - b)),
            ("intersect", Some(o)) => sel::combine_surfaces(&o, &shape, area, |a, b| a.min(b)),
            ("subtract" | "intersect", None) => Surface::new(photocraft_color::PixelFormat::GRAY8),
            _ => shape,
        };
        doc.selection = has_on_canvas_pixels(&combined, area).then_some(combined);
        Ok(())
    })?;
    Ok(Value::Null)
}

/// The largest window the model encodes, in document pixels. A bigger view is cut down around the click.
const OBJECT_WINDOW_MAX: i32 = 2048;

/// The part of the document the model sees: `crop` (or the whole document) cut to [`OBJECT_WINDOW_MAX`] around the
/// click. A crop that misses the click, or lies outside the document, falls back to the whole document.
fn object_window(area: photocraft_geom::Rect, x: i32, y: i32, crop: Option<[i32; 4]>) -> photocraft_geom::Rect {
    use photocraft_geom::Rect;
    let requested = match crop {
        Some([cx, cy, cw, ch]) => Rect::from_xywh(cx, cy, cw.max(0) as u32, ch.max(0) as u32).intersect(&area),
        None => area,
    };
    let requested = if requested.contains(x, y) { requested } else { area };
    let (x0, w) = window_axis(requested.x0, requested.width() as i32, x, OBJECT_WINDOW_MAX);
    let (y0, h) = window_axis(requested.y0, requested.height() as i32, y, OBJECT_WINDOW_MAX);
    Rect::from_xywh(x0, y0, w as u32, h as u32)
}

/// One axis of [`object_window`]: `len` at `start`, or at most `max` long, placed around `point`.
fn window_axis(start: i32, len: i32, point: i32, max: i32) -> (i32, i32) {
    if len <= max {
        return (start, len);
    }
    ((point - max / 2).clamp(start, start + len - max), max)
}

/// The object under the document point (x, y) as a GRAY8 mask of document size, from the local SAM model. The model
/// sees [`object_window`] at full resolution. It loads on first use, and the encoder runs again only when the window's
/// pixels have changed since the last call.
/// What the object model is asked to select: a click point, a box, or both.
#[derive(Clone, Copy)]
struct ObjectPrompt {
    click: Option<(i32, i32)>,
    boxed: Option<[i32; 4]>,
}

/// The SAM model, loaded once per process and shared by clicks, hover and drag previews.
fn shared_model(cmd: &str) -> crate::Result<std::sync::Arc<photocraft_ml::sam::SamModel>> {
    static MODEL: std::sync::OnceLock<std::result::Result<std::sync::Arc<photocraft_ml::sam::SamModel>, String>> = std::sync::OnceLock::new();
    MODEL
        .get_or_init(|| {
            let (encoder, decoder) = photocraft_ml::locate::sam_models().ok_or_else(|| "the SAM model files were not found".to_string())?;
            photocraft_ml::sam::SamModel::load(&encoder, &decoder).map(std::sync::Arc::new).map_err(|e| e.to_string())
        })
        .clone()
        .map_err(|e| bad(cmd, e))
}

/// The preview's own model session and the analysis window it last used. The window is kept while
/// the pointer stays inside it, so moving the pointer inside one window runs only the decoder.
struct PreviewState {
    sam: photocraft_ml::session::SamSession,
    window: Option<photocraft_geom::Rect>,
    /// The candidate objects found for `window`, kept while the pointer stays in that window.
    candidates: Option<(photocraft_geom::Rect, Vec<photocraft_algo::selection::Region>)>,
}

static PREVIEW: std::sync::Mutex<Option<PreviewState>> = std::sync::Mutex::new(None);

/// One model analysis: the window it ran on and the mask of that window (255 selected).
struct Analysis {
    window: photocraft_geom::Rect,
    mask: image::GrayImage,
}

/// Runs the object model for `prompt` on the window around it. `sticky` is a window from an earlier
/// call; it is reused when it still holds the prompt, so the encoder does not run again.
fn analyse(
    cmd: &str,
    doc: &photocraft_doc::Document,
    sam: &mut photocraft_ml::session::SamSession,
    prompt: ObjectPrompt,
    crop: Option<[i32; 4]>,
    sticky: Option<photocraft_geom::Rect>,
    prefer_part: bool,
) -> crate::Result<Analysis> {
    use std::hash::{Hash, Hasher};
    let area = doc.bounds();
    // The analysis window is centred on the click, or on the middle of the box without a click.
    let (ax, ay) = match (prompt.click, prompt.boxed) {
        (Some(p), _) => p,
        (None, Some([x0, y0, x1, y1])) => ((x0 + x1) / 2, (y0 + y1) / 2),
        (None, None) => return Err(bad(cmd, "a point or a box is needed")),
    };
    if !area.contains(ax, ay) {
        return Err(bad(cmd, format!("point {ax},{ay} is outside the document")));
    }
    if let Some([x0, y0, x1, y1]) = prompt.boxed
        && !(x0 < x1 && y0 < y1)
    {
        return Err(bad(cmd, "the box has no area"));
    }
    let fits = |w: photocraft_geom::Rect| match prompt.boxed {
        Some([x0, y0, x1, y1]) => x0 >= w.x0 && y0 >= w.y0 && x1 <= w.x1 && y1 <= w.y1,
        None => true,
    };
    let window = match sticky {
        Some(w) if w.contains(ax, ay) && fits(w) => w,
        _ => object_window(area, ax, ay, crop),
    };
    if !fits(window) {
        return Err(bad(cmd, "the box is larger than the area the model analyses; zoom in and draw a smaller box"));
    }
    let bbox = prompt.boxed.map(|[x0, y0, x1, y1]| photocraft_ml::sam::PromptBox {
        x0: (x0 - window.x0) as f32,
        y0: (y0 - window.y0) as f32,
        x1: (x1 - window.x0) as f32,
        y1: (y1 - window.y0) as f32,
    });
    let points: Vec<photocraft_ml::sam::Point> =
        prompt.click.map(|(x, y)| photocraft_ml::sam::Point { x: (x - window.x0) as f32, y: (y - window.y0) as f32, positive: true }).into_iter().collect();
    let (ww, wh) = (window.width(), window.height());
    // Flattened on white so that transparent pixels do not read as black to the model.
    let flat = photocraft_compose::composite_to_surface(doc, window, photocraft_color::PixelFormat::RGBA8, Some([1.0; 3]));
    let rgba = flat.to_interleaved(window);
    let rgb: Vec<u8> = rgba.as_chunks::<4>().0.iter().flat_map(|px| [px[0], px[1], px[2]]).collect();
    let image = image::RgbImage::from_raw(ww, wh, rgb).ok_or_else(|| bad(cmd, "the flattened image has an unexpected size"))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (window.x0, window.y0, window.x1, window.y1).hash(&mut hasher);
    rgba.hash(&mut hasher);
    sam.prepare(hasher.finish(), &image).map_err(|e| bad(cmd, e.to_string()))?;
    let mask = if prefer_part {
        // A preview takes the smallest of the decoder's masks that is nearly as good as the best one.
        match sam.predict_all_with_box(&points, bbox) {
            Some(result) => smallest_good_mask(result.map_err(|e| bad(cmd, e.to_string()))?),
            None => None,
        }
    } else {
        match sam.predict_with_box(&points, bbox) {
            Some(result) => Some(result.map_err(|e| bad(cmd, e.to_string()))?.0),
            None => None,
        }
    }
    .ok_or_else(|| bad(cmd, "the object model returned no mask"))?;
    if mask.width() != ww || mask.height() != wh {
        return Err(bad(cmd, "the object mask does not match its window"));
    }
    Ok(Analysis { window, mask })
}

fn object_mask(s: &mut crate::Session, cmd: &str, prompt: ObjectPrompt, crop: Option<[i32; 4]>) -> crate::Result<(u32, u32, Vec<u8>)> {
    let doc = s.active().ok_or_else(|| bad(cmd, "no document open"))?.doc.clone();
    let area = doc.bounds();
    let (width, height) = (area.width(), area.height());
    if s.object_select.is_none() {
        s.object_select = Some(photocraft_ml::session::SamSession::new(shared_model(cmd)?));
    }
    let sam = s.object_select.as_mut().ok_or_else(|| bad(cmd, "the object model is not loaded"))?;
    let Analysis { window, mask } = analyse(cmd, &doc, sam, prompt, crop, None, false)?;
    let ww = window.width();
    // Copy the window's rows into a mask of document size; everything outside the window stays unselected.
    let mut full = vec![0u8; (width as usize) * (height as usize)];
    let (left, top) = ((window.x0 - area.x0) as usize, (window.y0 - area.y0) as usize);
    for (row, src) in mask.as_raw().chunks_exact(ww as usize).enumerate() {
        let start = (top + row) * width as usize + left;
        full[start..start + src.len()].copy_from_slice(src);
    }
    Ok((width, height, full))
}

/// The smallest mask whose predicted quality is at least 0.8 of the best one; `None` for no masks.
fn smallest_good_mask(masks: Vec<(image::GrayImage, f32)>) -> Option<image::GrayImage> {
    let best = masks.iter().map(|(_, iou)| *iou).fold(f32::MIN, f32::max);
    masks.into_iter().filter(|(_, iou)| *iou >= best * 0.8).min_by_key(|(mask, _)| mask.as_raw().iter().filter(|&&v| v != 0).count()).map(|(mask, _)| mask)
}

/// The bounding box of the selected pixels of `analysis`, in document pixels, with their coverage
/// as a mask of that box. `None` when nothing is selected. This is the shape the hover and drag
/// previews draw, so they reuse the object finder's overlay.
fn region_of(analysis: &Analysis) -> Option<photocraft_algo::selection::Region> {
    let (w, h) = analysis.mask.dimensions();
    let raw = analysis.mask.as_raw();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
    for (y, row) in raw.chunks_exact(w as usize).enumerate() {
        for (x, &v) in row.iter().enumerate() {
            if v != 0 {
                x0 = x0.min(x as u32);
                y0 = y0.min(y as u32);
                x1 = x1.max(x as u32 + 1);
                y1 = y1.max(y as u32 + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut mask = Vec::with_capacity(((x1 - x0) * (y1 - y0)) as usize);
    for y in y0..y1 {
        let start = (y * w + x0) as usize;
        mask.extend_from_slice(&raw[start..start + (x1 - x0) as usize]);
    }
    let bbox = photocraft_geom::Rect::from_xywh(analysis.window.x0 + x0 as i32, analysis.window.y0 + y0 as i32, x1 - x0, y1 - y0);
    Some(photocraft_algo::selection::Region { bbox, mask })
}

/// The object Local AI finds at a click point or inside a box, for the previews. Runs on the caller's
/// thread with the shared preview session; `None` when the model is missing or finds nothing.
pub(crate) fn object_region(doc: &photocraft_doc::Document, click: Option<(i32, i32)>, boxed: Option<[i32; 4]>) -> Option<photocraft_algo::selection::Region> {
    let mut guard = PREVIEW.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        let model = shared_model("object preview").ok()?;
        *guard = Some(PreviewState { sam: photocraft_ml::session::SamSession::new(model), window: None, candidates: None });
    }
    let state = guard.as_mut()?;
    let analysis = analyse("object preview", doc, &mut state.sam, ObjectPrompt { click, boxed }, None, state.window, true).ok()?;
    state.window = Some(analysis.window);
    region_of(&analysis)
}

/// Grid points per side that the candidate search asks the model about, over the analysis window.
const CANDIDATE_GRID: u32 = 8;
/// Most candidates kept for one window.
const CANDIDATE_MAX: usize = 24;
/// Side of the square the candidates are compared on, so duplicates are found at low cost.
const CANDIDATE_COMPARE: usize = 128;

/// The objects the model finds around `at`, for the hover's candidate overlay: one decoder run per
/// point of a grid over the analysis window, with tiny masks, masks covering nearly the whole window
/// and duplicates left out. Cached per window, so a pointer that stays in the window costs nothing.
pub(crate) fn object_candidates(doc: &photocraft_doc::Document, at: (i32, i32)) -> Vec<photocraft_algo::selection::Region> {
    let mut guard = PREVIEW.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        let Ok(model) = shared_model("object preview") else { return Vec::new() };
        *guard = Some(PreviewState { sam: photocraft_ml::session::SamSession::new(model), window: None, candidates: None });
    }
    let Some(state) = guard.as_mut() else { return Vec::new() };
    let Ok(analysis) = analyse("object preview", doc, &mut state.sam, ObjectPrompt { click: Some(at), boxed: None }, None, state.window, false) else {
        return Vec::new();
    };
    state.window = Some(analysis.window);
    if let Some((window, list)) = &state.candidates
        && *window == analysis.window
    {
        return list.clone();
    }
    let window = analysis.window;
    let (ww, wh) = (window.width() as f32, window.height() as f32);
    let total = u64::from(window.width()) * u64::from(window.height());
    let mut kept: Vec<(Vec<bool>, photocraft_algo::selection::Region)> = Vec::new();
    let n = CANDIDATE_GRID;
    for (gy, gx) in (0..n).flat_map(|gy| (0..n).map(move |gx| (gy, gx))) {
        if kept.len() >= CANDIDATE_MAX {
            break;
        }
        let point = photocraft_ml::sam::Point { x: (gx as f32 + 0.5) / n as f32 * ww, y: (gy as f32 + 0.5) / n as f32 * wh, positive: true };
        let Some(Ok(masks)) = state.sam.predict_all(&[point]) else { continue };
        // The decoder's three masks for one point: a part, a larger part and the whole object.
        for (mask, _) in masks {
            if kept.len() >= CANDIDATE_MAX {
                break;
            }
            let area = mask.as_raw().iter().filter(|&&v| v != 0).count() as u64;
            // Tiny pieces (under 0.5 %) and masks that cover the whole window (over 90 %) are not objects here.
            if area * 200 < total || area * 10 > total * 9 {
                continue;
            }
            let small = compare_form(&mask);
            if kept.iter().any(|(other, _)| same_form(other, &small)) {
                continue;
            }
            if let Some(region) = region_of(&Analysis { window, mask }) {
                kept.push((small, region));
            }
        }
    }
    let list: Vec<photocraft_algo::selection::Region> = kept.into_iter().map(|(_, r)| r).collect();
    state.candidates = Some((window, list.clone()));
    list
}

/// A mask reduced to a `CANDIDATE_COMPARE` square of yes/no cells, nearest sample.
fn compare_form(mask: &image::GrayImage) -> Vec<bool> {
    let (w, h) = mask.dimensions();
    let side = CANDIDATE_COMPARE as u32;
    (0..side * side)
        .map(|i| {
            let (x, y) = (i % side, i / side);
            mask.get_pixel((x * w / side).min(w - 1), (y * h / side).min(h - 1))[0] != 0
        })
        .collect()
}

/// Whether two reduced masks overlap closely enough to be the same object (intersection over union above 0.85).
fn same_form(a: &[bool], b: &[bool]) -> bool {
    let (mut inter, mut union) = (0u32, 0u32);
    for (&x, &y) in a.iter().zip(b) {
        inter += u32::from(x && y);
        union += u32::from(x || y);
    }
    union > 0 && f64::from(inter) / f64::from(union) > 0.85
}

#[cfg(test)]
mod object_region_tests {
    use super::{Analysis, compare_form, region_of, same_form};
    use photocraft_geom::Rect;

    #[test]
    fn the_same_shape_is_a_duplicate_and_a_different_one_is_not() {
        let square = image::GrayImage::from_fn(64, 64, |x, y| image::Luma([if x < 32 && y < 32 { 255 } else { 0 }]));
        let shifted = image::GrayImage::from_fn(64, 64, |x, y| image::Luma([if x >= 32 && y >= 32 { 255 } else { 0 }]));
        assert!(same_form(&compare_form(&square), &compare_form(&square)));
        assert!(!same_form(&compare_form(&square), &compare_form(&shifted)));
    }

    #[test]
    fn the_region_is_the_box_of_the_selected_pixels_in_document_space() {
        let mut mask = image::GrayImage::new(10, 8);
        for y in 3..6 {
            for x in 2..5 {
                mask.put_pixel(x, y, image::Luma([255]));
            }
        }
        let region = region_of(&Analysis { window: Rect::from_xywh(100, 200, 10, 8), mask }).expect("a selected area");
        assert_eq!((region.bbox.x0, region.bbox.y0), (102, 203), "offset by the window");
        assert_eq!((region.bbox.width(), region.bbox.height()), (3, 3));
        assert!(region.mask.iter().all(|&v| v == 255) && region.mask.len() == 9);
    }

    #[test]
    fn an_empty_mask_has_no_region() {
        let mask = image::GrayImage::new(6, 6);
        assert!(region_of(&Analysis { window: Rect::from_xywh(0, 0, 6, 6), mask }).is_none());
    }
}

#[cfg(test)]
mod object_window_tests {
    use super::{object_window, window_axis};
    use photocraft_geom::Rect;

    #[test]
    fn a_crop_inside_the_document_is_the_window() {
        let area = Rect::from_xywh(0, 0, 4000, 3000);
        let w = object_window(area, 1000, 1000, Some([900, 900, 200, 200]));
        assert_eq!((w.x0, w.y0, w.x1, w.y1), (900, 900, 1100, 1100), "the visible crop is the window when it is small");
    }

    #[test]
    fn a_large_crop_is_cut_around_the_click() {
        let area = Rect::from_xywh(0, 0, 6000, 6000);
        let w = object_window(area, 3000, 3000, None);
        assert!(w.width() as i32 <= super::OBJECT_WINDOW_MAX && w.height() as i32 <= super::OBJECT_WINDOW_MAX);
        assert!(w.x0 <= 3000 && 3000 < w.x1, "the click stays inside the window");
    }

    #[test]
    fn a_crop_that_misses_the_click_falls_back_to_the_document() {
        let area = Rect::from_xywh(0, 0, 800, 600);
        let w = object_window(area, 700, 500, Some([0, 0, 100, 100]));
        assert_eq!(w, area, "a crop that does not contain the click is not used");
    }

    #[test]
    fn a_window_never_leaves_the_document() {
        let (start, len) = window_axis(0, 6000, 5990, 2048);
        assert!(start >= 0 && start + len <= 6000, "the window stays on the document");
    }
}
