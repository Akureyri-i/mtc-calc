//! Development: a copy of a recording keeping only what the HUD reads. Each frame keeps the
//! regions the HUD reads back, as this configuration places them: the loading UI's region (cards,
//! countdown, both bars, weapon labels), the angle readout's search area, the seat menu's corner,
//! the minimap's container, the view cues' regions and, when the frame shows the full map or the
//! scope, that view's container and the band under it; the rest is painted black, so the frame
//! keeps its size and coordinates. Labelled frames (`datasets/labels/<session>.jsonl`) and frames
//! that do not decode are copied as they are. Written to `datasets/raw/<session>-slim` (frames as PNG, the
//! recorder's fast compression), the session's other files copied; prints the sizes.
//!   cargo run --release -p mtc-vision --example slim_session -- <session> [<session> ...]
//! `MTC_SLIM_KEEP_EVERY=n` keeps only every n-th continuous frame (others all kept).
use std::fs;
use std::io::{BufWriter, Write};

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::AimReader;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::loading::LOADING_REGION;
use mtc_vision::seats::SeatReader;
use mtc_vision::map::cues::CueReader;
use mtc_vision::map::geometry::MapView;

/// Margin kept round a map container and the bottom group's regions (client px).
const BAND_MARGIN: i32 = 8;
/// Margin kept round a map container (client px).
const MARGIN: f64 = 40.0;

/// The client's top-left in the frame, from the pixels (a restored window's recorded geometry is
/// off): below the title bar, right of the border columns.
fn client_origin(img: &RgbImage) -> (i32, i32) {
    let px = |x: u32, y: u32| {
        let i = ((y * img.width + x) * 3) as usize;
        [img.data[i], img.data[i + 1], img.data[i + 2]]
    };
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(p, q)| p.abs_diff(q) <= 6);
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
    let keep_every: usize = std::env::var("MTC_SLIM_KEEP_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    for id in std::env::args().skip(1) {
        let src = datasets_dir().join("raw").join(&id);
        let session = Session::open(&src).expect("session");
        let out_id = if keep_every > 1 { format!("{id}-slim{keep_every}") } else { format!("{id}-slim") };
        let dst = datasets_dir().join("raw").join(&out_id);
        fs::create_dir_all(dst.join("frames")).expect("output");
        for entry in fs::read_dir(&src).expect("session dir").flatten() {
            let name = entry.file_name();
            if entry.path().is_file() && name != "frames.jsonl" && name != "session.json" {
                fs::copy(entry.path(), dst.join(&name)).expect("copy");
            }
        }
        let info = fs::read_to_string(src.join("session.json")).expect("session.json");
        fs::write(dst.join("session.json"), info.replacen(&format!("\"{id}\""), &format!("\"{out_id}\""), 1)).expect("session.json");
        let lines: Vec<String> = fs::read_to_string(src.join("frames.jsonl")).expect("frames.jsonl").lines().map(str::to_owned).collect();
        let mut index = BufWriter::new(fs::File::create(dst.join("frames.jsonl")).expect("frames.jsonl"));
        let (mut before, mut after, mut kept, mut continuous) = (0u64, 0u64, 0usize, 0usize);
        let mut views = [0usize; 3];
        let labelled: std::collections::HashSet<String> = fs::read_to_string(datasets_dir().join("labels").join(format!("{id}.jsonl")))
            .map(|text| {
                text.lines()
                    .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                    .filter_map(|v| v.get("file").and_then(|f| f.as_str()).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let mut copied = 0usize;
        for (meta, line) in session.frames.iter().zip(&lines) {
            let path = session.frame_path(meta);
            let size = fs::metadata(&path).map_or(0, |m| m.len());
            before += size;
            let copy_as_is = |dst: &std::path::Path| {
                let out = dst.join(&meta.file);
                fs::create_dir_all(out.parent().expect("frames dir")).expect("frames dir");
                fs::copy(&path, &out).expect("copy frame");
            };
            if meta.reason == mtc_dataset::SaveReason::Continuous {
                continuous += 1;
                if (continuous - 1) % keep_every != 0 {
                    continue;
                }
            }
            let image = match (labelled.contains(&meta.file), RgbImage::load_png(&path)) {
                (false, Ok(image)) => image,
                _ => {
                    if path.exists() {
                        copy_as_is(&dst);
                        after += size;
                        copied += 1;
                    }
                    kept += 1;
                    writeln!(index, "{line}").expect("frames.jsonl");
                    continue;
                }
            };
            let g = &meta.geometry;
            let (cw, ch) = (g.client.width as u32, g.client.height as u32);
            let layout = UiLayout { width: cw, height: ch, dpi: g.dpi };
            let origin = if image.width == cw {
                let c = g.client_in_frame();
                (c.x, c.y)
            } else {
                client_origin(&image)
            };
            let placement = Placement::new(origin, layout);
            let cues = CueReader::for_placement(&placement);
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let shown = cues.read(&view, origin).primary();
            // Rectangles kept, frame px (x0, y0, x1, y1).
            let mut keep: Vec<(f64, f64, f64, f64)> = Vec::new();
            let (ox, oy) = (f64::from(origin.0), f64::from(origin.1));
            let size = (image.width, image.height);
            let mut source = |r: (i32, i32, i32, i32)| {
                let (x, y, w, h) = r;
                keep.push((f64::from(x - BAND_MARGIN), f64::from(y - BAND_MARGIN), f64::from(x + w + BAND_MARGIN), f64::from(y + h + BAND_MARGIN)));
            };
            let bo = placement.bottom_origin();
            let (lx, ly, lw, lh) = LOADING_REGION;
            source(placement.bottom_source((lx + bo.0, ly + bo.1, lw, lh), size));
            source(placement.bottom_source(AimReader::new().wanted_region(bo), size));
            let client = (origin.0, origin.1, cw, ch);
            let (sx, sy, sw, sh) = SeatReader::region(placement.seats_client(client));
            source(placement.seats_source((sx, sy, sw as i32, sh as i32), size));
            let container = |v: MapView| {
                let (left, top, side) = layout.map_container(v);
                (ox + left - MARGIN, oy + top - MARGIN, ox + left + side + MARGIN, oy + top + side + MARGIN)
            };
            keep.push(container(MapView::Mini));
            for (x, y, w, h) in cues.regions(origin) {
                keep.push((f64::from(x), f64::from(y), f64::from(x + w), f64::from(y + h)));
            }
            match shown {
                Some(MapView::Full) => {
                    views[0] += 1;
                    keep.push(container(MapView::Full));
                    if let Some((x, y, w, h)) = cues.ping_band(origin) {
                        keep.push((f64::from(x), f64::from(y), f64::from(x + w), f64::from(y + h)));
                    }
                }
                Some(MapView::Scope) => {
                    views[1] += 1;
                    keep.push(container(MapView::Scope));
                }
                _ => views[2] += 1,
            }
            let mut slim = image.clone();
            let w = image.width as usize;
            for y in 0..image.height as usize {
                let row: Vec<(usize, usize)> = keep
                    .iter()
                    .filter(|r| (y as f64) >= r.1.floor() && (y as f64) < r.3.ceil())
                    .map(|r| (r.0.floor().max(0.0) as usize, (r.2.ceil().max(0.0) as usize).min(w)))
                    .collect();
                for x in 0..w {
                    if !row.iter().any(|&(a, z)| x >= a && x < z) {
                        let i = (y * w + x) * 3;
                        slim.data[i..i + 3].fill(0);
                    }
                }
            }
            let out = dst.join(&meta.file);
            fs::create_dir_all(out.parent().expect("frames dir")).expect("frames dir");
            slim.save_png(&out).expect("frame");
            after += fs::metadata(&out).map_or(0, |m| m.len());
            kept += 1;
            writeln!(index, "{line}").expect("frames.jsonl");
        }
        index.flush().expect("frames.jsonl");
        println!(
            "{id} -> {out_id}: {} frames -> {kept} ({copied} copied as they are); {:.2} GB -> {:.2} GB ({:.0} %); full map {} frames, scope {}, other {}",
            session.frames.len(),
            before as f64 / 1e9,
            after as f64 / 1e9,
            100.0 * after as f64 / before.max(1) as f64,
            views[0],
            views[1],
            views[2]
        );
    }
}
