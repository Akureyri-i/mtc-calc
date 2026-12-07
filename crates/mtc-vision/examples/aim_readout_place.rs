//! Development: where the angle readout sits on each frame of recordings, through the layout model
//! (the bottom group mapped to the reference geometry, the reader at `UiLayout::readout_text`).
//! One JSON line per frame read: the frame, its configuration, the client origin, the bottom
//! group's scale (client px per reference px), the readout's anchor x and its label and value line
//! rows in frame px, and the reading. For measuring the readout's drop shadow on raw frames.
//! A restored window's client origin is found from the pixels (its recorded geometry is off).
//!   cargo run --release -p mtc-vision --example aim_readout_place -- <session> [<session> ...]
use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::layout::{Placement, UiLayout, remap};

/// The client's top-left in the frame, from the pixels: below the title bar (rows the colour of
/// the first row), right of the border columns (the colour of the first column).
fn client_origin(img: &RgbImage, _size: (u32, u32)) -> (i32, i32) {
    let px = |x: u32, y: u32| {
        let i = ((y * img.width + x) * 3) as usize;
        [img.data[i], img.data[i + 1], img.data[i + 2]]
    };
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(p, q)| p.abs_diff(q) <= 6);
    // The title bar's colour, taken left of its buttons; a row is title while most of its samples
    // (the window title's text aside) have it.
    // A restored window has a 1 px border row above its title bar.
    let title = px(img.width / 2, 4);
    let is_title = |y: u32| (img.width / 4..img.width * 3 / 4).step_by(5).filter(|&x| near(px(x, y), title)).count() * 10 >= (img.width / 2 / 5) as usize * 9;
    let first = (0..8).find(|&y| is_title(y)).unwrap_or(0);
    let top = (first..img.height / 10).find(|&y| !is_title(y)).unwrap_or(0);
    let border = px(0, img.height / 2);
    let is_border = |x: u32| (top..img.height - 20).step_by(11).all(|y| near(px(x, y), border));
    let left = (0..8).find(|&x| !is_border(x)).unwrap_or(0);
    (left as i32, top as i32)
}

fn main() {
    let (ax, ay, aw, ah) = AimReader::new().wanted_region((0, 0));
    for id in std::env::args().skip(1) {
        let session = Session::open(datasets_dir().join("raw").join(&id)).expect("session");
        let mut readers: std::collections::BTreeMap<(u32, u32, u32), AimReader> = Default::default();
        for meta in &session.frames {
            let g = &meta.geometry;
            let (cw, ch) = (g.client.width as u32, g.client.height as u32);
            let layout = UiLayout { width: cw, height: ch, dpi: g.dpi };
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            // Maximised (no side border): the recorded client is right; restored: from the pixels.
            let origin = if image.width == cw {
                let c = g.client_in_frame();
                (c.x, c.y)
            } else {
                client_origin(&image, (cw, ch))
            };
            if !(0..20).contains(&(image.height as i32 - origin.1 - ch as i32)) || image.width as i32 - origin.0 < cw as i32 {
                continue;
            }
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let placement = Placement::new(origin, layout);
            let reader = readers.entry((g.dpi, cw, ch)).or_insert_with(|| {
                let mut reader = AimReader::with_scale(layout.readout_text());
                reader.set_shadow_offsets(layout.readout_shadow());
                reader
            });
            let result = if layout.is_reference() {
                reader.read(&view, origin)
            } else {
                let remapped = remap(&view, origin, &layout.bottom(), (ax, ay, aw, ah), Placement::VIRTUAL_ORIGIN);
                reader.read(&remapped.view(), Placement::VIRTUAL_ORIGIN)
            };
            let AimResult::Read(r) = result else { continue };
            let (anchor, rows) = placement.readout_rows(r.anchor_x);
            println!(
                "{{\"session\":\"{id}\",\"file\":\"{}\",\"dpi\":{},\"w\":{cw},\"h\":{ch},\"origin\":[{},{}],\"s\":{:.5},\"digits\":{:.5},\"anchor\":{anchor},\"rows\":[[{},{}],[{},{}]],\"elevation\":\"{}\",\"azimuth\":\"{}\",\"cost\":{}}}",
                meta.file,
                g.dpi,
                origin.0,
                origin.1,
                layout.bottom().s,
                layout.readout_text().digits.0,
                rows[0].0,
                rows[0].1,
                rows[1].0,
                rows[1].1,
                r.elevation_text,
                r.azimuth_text,
                r.cost
            );
        }
    }
}
