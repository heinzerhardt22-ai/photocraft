//! `select.fromMask`: a mask in document size becomes the selection, with the usual modes.

use base64::Engine as _;
use serde_json::json;

/// A 64×48 document, as the other engine tests use.
fn session_64x48() -> crate::Session {
    let mut s = crate::session();
    s.execute("file.new", json!({"width": 64, "height": 48})).unwrap();
    s
}

/// Base64 of a GRAY8 mask: `selected(x, y)` decides 255 or 0 for each pixel.
fn mask_data(w: u32, h: u32, selected: impl Fn(u32, u32) -> bool) -> String {
    let bytes: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| if selected(x, y) { 255 } else { 0 }).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The selection's value at a pixel, in 0..=1, or `None` without a selection.
fn selected_at(s: &crate::Session, x: i32, y: i32) -> Option<f32> {
    s.active().unwrap().doc.selection.as_ref().map(|m| m.pixel(x, y)[0])
}

#[test]
fn a_mask_in_document_size_becomes_the_selection() {
    let mut s = session_64x48();
    let data = mask_data(64, 48, |x, _| x < 32);
    s.execute("select.fromMask", json!({"width": 64, "height": 48, "data": data})).unwrap();
    assert_eq!(selected_at(&s, 10, 10), Some(1.0), "the left half is selected");
    assert_eq!(selected_at(&s, 50, 10), Some(0.0), "the right half is not");
}

#[test]
fn a_mask_that_selects_nothing_leaves_no_selection() {
    let mut s = session_64x48();
    let data = mask_data(64, 48, |_, _| false);
    s.execute("select.fromMask", json!({"width": 64, "height": 48, "data": data})).unwrap();
    assert!(s.active().unwrap().doc.selection.is_none(), "an empty mask does not block painting");
}

#[test]
fn bad_input_is_refused_and_changes_nothing() {
    let mut s = session_64x48();
    let before = s.active().unwrap().history.entries();
    let ok = mask_data(64, 48, |_, _| true);
    let cases = [
        json!({"width": 32, "height": 48, "data": mask_data(32, 48, |_, _| true)}),
        json!({"width": 64, "height": 48, "data": "not base64!!"}),
        json!({"width": 64, "height": 48, "data": base64::engine::general_purpose::STANDARD.encode([0u8; 10])}),
        json!({"width": 64, "height": 48, "data": ok, "mode": "invert"}),
    ];
    for params in cases {
        assert!(s.execute("select.fromMask", params).is_err());
        assert!(s.active().unwrap().doc.selection.is_none(), "a refused mask selects nothing");
        assert_eq!(s.active().unwrap().history.entries(), before, "a refused mask adds no history step");
    }
}

#[test]
fn add_mode_combines_with_the_existing_selection() {
    let mut s = session_64x48();
    s.execute("select.fromMask", json!({"width": 64, "height": 48, "data": mask_data(64, 48, |x, _| x < 32)})).unwrap();
    s.execute("select.fromMask", json!({"width": 64, "height": 48, "data": mask_data(64, 48, |x, _| x >= 32), "mode": "add"})).unwrap();
    assert_eq!(selected_at(&s, 10, 10), Some(1.0), "the first selection is kept");
    assert_eq!(selected_at(&s, 50, 10), Some(1.0), "the added half is selected");
}

/// `select.objectAt` refuses a point outside the document before it touches the model, so it needs no model files.
#[test]
fn an_object_point_outside_the_document_is_refused() {
    let mut s = session_64x48();
    let before = s.active().unwrap().history.entries();
    for (x, y) in [(-1, 5), (5, -1), (64, 5), (5, 48)] {
        assert!(s.execute("select.objectAt", json!({"x": x, "y": y})).is_err(), "({x}, {y}) is outside");
        assert!(s.active().unwrap().doc.selection.is_none(), "a refused point selects nothing");
        assert_eq!(s.active().unwrap().history.entries(), before, "a refused point adds no history step");
    }
}

/// `select.objectBox` refuses a box it cannot use before it touches the model, so it needs no model files.
#[test]
fn a_box_that_cannot_be_used_is_refused() {
    let mut s = session_64x48();
    let before = s.active().unwrap().history.entries();
    let refused = [
        json!({"box": [10, 10, 10, 30]}),      // no width
        json!({"box": [10, 10, 70, 30]}),      // reaches past the document
        json!({"box": [10, 10, 20]}),          // not four numbers
        json!({"box": [-5, 2, 20, 30]}),       // starts before the document
    ];
    for params in refused {
        assert!(s.execute("select.objectBox", params.clone()).is_err(), "{params} is refused");
        assert!(s.active().unwrap().doc.selection.is_none(), "a refused box selects nothing");
        assert_eq!(s.active().unwrap().history.entries(), before, "a refused box adds no history step");
    }
}
