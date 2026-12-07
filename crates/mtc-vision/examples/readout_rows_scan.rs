//! Development: the angle readout read at its rule and looked for over the rows above and below it
//! (`AimReader::find_rows`) on every `step`-th frame of recordings, through the layout model. Prints
//! per session how many frames read at the rule, the rows `find_rows` found (count per row offset)
//! and its time per frame.
//!   cargo run --release -p mtc-vision --example readout_rows_scan -- <step> <session> [<session> ...]
use std::collections::BTreeMap;
use std::time::Instant;

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::layout::{Placement, UiLayout, remap};

fn main() {
    let mut args = std::env::args().skip(1);
    let step: usize = args.next().and_then(|s| s.parse().ok()).expect("step");
    for id in args {
        let session = Session::open(datasets_dir().join("raw").join(&id)).expect("session");
        let mut readers: BTreeMap<(u32, u32, u32), AimReader> = BTreeMap::new();
        let (mut frames, mut at_rule, mut ms, mut read_ms) = (0u32, 0u32, 0.0f64, 0.0f64);
        let mut rows: BTreeMap<i32, u32> = BTreeMap::new();
        let mut both: BTreeMap<String, u32> = BTreeMap::new();
        for meta in session.frames.iter().step_by(step) {
            let g = &meta.geometry;
            let (cw, ch) = (g.client.width as u32, g.client.height as u32);
            let layout = UiLayout { width: cw, height: ch, dpi: g.dpi };
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let c = g.client_in_frame();
            let origin = (c.x, c.y);
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let reader = readers.entry((g.dpi, cw, ch)).or_insert_with(|| {
                let fit: Vec<f32> = std::env::var("ROWS_FIT").ok().map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
                let mut reader = AimReader::with_scale(layout.readout_text().times(fit.first().copied().unwrap_or(1.0)));
                reader.set_shadow_offsets(layout.readout_shadow());
                reader.set_line_offset(fit.get(1).copied().unwrap_or(0.0) as i32);
                reader
            });
            let read_at = |reader: &mut AimReader, rect: (i32, i32, i32, i32), f: &mut dyn FnMut(&mut AimReader, &FrameView, (i32, i32))| {
                if layout.is_reference() {
                    f(reader, &view, origin);
                } else {
                    let remapped = remap(&view, origin, &layout.bottom(), (rect.0 - Placement::VIRTUAL_ORIGIN.0, rect.1 - Placement::VIRTUAL_ORIGIN.1, rect.2, rect.3), Placement::VIRTUAL_ORIGIN);
                    f(reader, &remapped.view(), Placement::VIRTUAL_ORIGIN);
                }
            };
            let bottom = if layout.is_reference() { origin } else { Placement::VIRTUAL_ORIGIN };
            if let Some(path) = std::env::var_os("ROWS_DUMP") {
                read_at(reader, AimReader::rows_region(bottom), &mut |_, v, _| {
                    let mut img = RgbImage::new(v.width, v.height);
                    for y in 0..v.height as i32 {
                        for x in 0..v.width as i32 {
                            let p = v.px(v.origin.0 + x, v.origin.1 + y);
                            let i = ((y as u32 * v.width + x as u32) * 3) as usize;
                            img.data[i..i + 3].copy_from_slice(&[p[0], p[1], p[2]]);
                        }
                    }
                    img.save_png(std::path::Path::new(&path)).expect("dump");
                    println!("dumped {}x{} at {:?}", v.width, v.height, v.origin);
                });
            }
            let mut normal = None;
            read_at(reader, AimReader::whole_region(bottom), &mut |r, v, o| normal = Some(r.read(v, o)));
            let t0 = Instant::now();
            let mut normal_again = None;
            read_at(reader, AimReader::whole_region(bottom), &mut |r, v, o| normal_again = Some(r.read(v, o)));
            read_ms += t0.elapsed().as_secs_f64() * 1000.0;
            let mut found = None;
            let t = Instant::now();
            read_at(reader, AimReader::rows_region(bottom), &mut |r, v, o| found = Some(r.find_rows(v, o)));
            ms += t.elapsed().as_secs_f64() * 1000.0;
            frames += 1;
            let normal = normal.expect("read");
            let read = matches!(normal, AimResult::Read(_));
            at_rule += u32::from(read);
            let found = found.expect("found");
            if let Some((s, r)) = &found {
                *rows.entry(*s).or_default() += 1;
                if let AimResult::Read(n) = &normal
                    && (n.elevation_text != r.elevation_text || n.azimuth_text != r.azimuth_text)
                {
                    println!("  {} differs: rule {} {} / rows {s:+} {} {}", meta.file, n.elevation_text, n.azimuth_text, r.elevation_text, r.azimuth_text);
                }
            }
            let key = format!("{}x{}@{} {}{}", cw, ch, g.dpi, if read { "rule" } else { "-" }, if found.is_some() { "+rows" } else { "" });
            *both.entry(key).or_default() += 1;
        }
        println!("{id}: {frames} frames, read at the rule {at_rule}; rows found {rows:?}; {both:?}; find_rows {:.1} ms per frame, a whole read {:.1} ms", ms / f64::from(frames.max(1)), read_ms / f64::from(frames.max(1)));
    }
}
