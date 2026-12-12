//! Development: the gunner's ammo bar over recordings at any display configuration, one line per
//! frame with a readout: session, file, configuration, the readout label's centre in the reference
//! geometry and how far it is from a centred bar's of the nearest cell count, and the layout read.
//!   cargo run --release -p mtc-vision --example bar_scan -- <session> [<session>...] [--every N]
use std::collections::HashMap;

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, raw_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::bar::BarReader;
use mtc_vision::layout::{Placement, UiLayout, picture_shift, shift_probes};
use mtc_vision::loading::gunner_bar_highlight;
use mtc_vision::text::TextReader;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let at = args.iter().position(|a| a == "--every");
    let every: usize = at.and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(1);
    for id in args.iter().enumerate().filter(|(i, _)| at.is_none_or(|a| *i != a && *i != a + 1)).map(|(_, a)| a) {
        let session = Session::open(raw_dir().join(id)).expect("session");
        let mut frames: Vec<_> = session.frames.iter().collect();
        frames.sort_by_key(|m| m.t_ms);
        let mut readers: HashMap<UiLayout, (AimReader, BarReader)> = HashMap::new();
        for meta in frames.into_iter().step_by(every) {
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let size = (image.width, image.height);
            let c = meta.geometry.client_in_frame();
            let layout = UiLayout { width: c.width as u32, height: c.height as u32, dpi: meta.geometry.dpi };
            let shift = if image.width as i32 > c.width {
                let [(bx, by, bw, bh), (rx, ry, rw, rh)] = shift_probes(size);
                picture_shift(&view.sub(bx, by, bw, bh), &view.sub(rx, ry, rw, rh)).unwrap_or((0, 0))
            } else {
                (0, 0)
            };
            let placement = Placement::new((c.x - shift.0, c.y - shift.1), layout);
            let origin = placement.bottom_origin();
            let (lx, ly, lw, lh) = mtc_vision::loading::LOADING_REGION;
            let whole = AimReader::whole_region(origin);
            let (x0, y0) = (whole.0.min(origin.0 + lx), whole.1.min(origin.1 + ly));
            let (x1, y1) = ((whole.0 + whole.2).max(origin.0 + lx + lw), (whole.1 + whole.3).max(origin.1 + ly + lh));
            let rect = (x0, y0, x1 - x0, y1 - y0);
            let remapped = (!placement.is_reference()).then(|| {
                let (x, y, w, h) = placement.bottom_source(rect, size);
                placement.bottom_remap(&view.sub(x, y, w as u32, h as u32), rect)
            });
            let view = remapped.as_ref().map_or(view, |r| r.view());
            let (aim, bar) = readers.entry(layout).or_insert_with(|| {
                let mut r = AimReader::with_scale(layout.readout_text());
                r.set_shadow_offsets(layout.readout_shadow());
                (r, BarReader::with_text(&TextReader::for_layout(&layout, 1.0)))
            });
            let anchor = match aim.read(&view, origin) {
                AimResult::Read(r) => r.anchor_x,
                AimResult::Unreadable { anchor_x, .. } => anchor_x,
                AimResult::Absent => continue,
            };
            let x = f64::from(anchor - origin.0);
            // A centred bar of n cells: the readout's centre.
            let centre = |n: f64| 1280.0 - ((69.0 * n - 4.0) / 2.0 + 48.0) * 1.595_556;
            let n = (1..=9).map(f64::from).min_by(|a, b| (centre(*a) - x).abs().total_cmp(&(centre(*b) - x).abs())).unwrap_or(0.0);
            let read = bar.layout(&view, origin, anchor).map_or("-".to_owned(), |l| {
                let lit = gunner_bar_highlight(&view, origin, &l).map_or("none lit".to_owned(), |i| format!("{} lit", i + 1));
                format!("{} of {} cells from {} {lit}", l.shell_slots, l.cells, l.first_cell_x - origin.0)
            });
            let headers: Vec<String> = bar.headers(&view, origin, anchor).iter().map(|(c, s, next)| format!("{c}{s:.2}/{next:.2}")).collect();
            println!("{id},{},{}%,{}x{},{x},{n},{:+.1},{read},{}", meta.file, layout.dpi * 100 / 96, layout.width, layout.height, x - centre(n), headers.join(" "));
        }
    }
}
