//! Development: every loading card's name and velocity as compared whole on the screen
//! (`TextReader::match_drawn`), one line per card: where, the best two names and the best two
//! velocities with their scores.
//!   cargo run --release -p mtc-vision --example card_lines -- <session> [<session>...] [--every N]
use std::collections::HashMap;

use mtc_ammo::AmmoData;
use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, raw_dir};
use mtc_vision::FrameView;
use mtc_vision::layout::{Placement, UiLayout, picture_shift, shift_probes};
use mtc_vision::loading::{LOADING_REGION, MenuSeat, read_menu, read_weapon_label_among};
use mtc_vision::text::{Edge, TextReader, TextStyle};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let at = args.iter().position(|a| a == "--every");
    let every: usize = at.and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(1);
    let data = AmmoData::from_json(&std::fs::read_to_string("reference/wiki/production-1.0.0/20261117/shells.json").expect("ammo data snapshot")).expect("parse");
    let labels = data.label_texts();
    let offset = |name: &str, or: f64| std::env::var(name).map_or(or, |v| v.parse().expect("number"));
    let (name_x, name_y, value_x, value_y) = (offset("NX", -59.0), offset("NY", 1024.0), offset("VX", 59.0), offset("VY", 1078.0));
    for id in args.iter().enumerate().filter(|(i, _)| at.is_none_or(|a| *i != a && *i != a + 1)).map(|(_, a)| a) {
        let session = Session::open(raw_dir().join(id)).expect("session");
        let mut frames: Vec<_> = session.frames.iter().collect();
        frames.sort_by_key(|m| m.t_ms);
        let mut readers: HashMap<UiLayout, TextReader> = HashMap::new();
        for meta in frames.into_iter().step_by(every) {
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let screen = FrameView::rgb(&image.data, image.width, image.height);
            let size = (image.width, image.height);
            let c = meta.geometry.client_in_frame();
            let layout = UiLayout { width: c.width as u32, height: c.height as u32, dpi: meta.geometry.dpi };
            let shift = if image.width as i32 > c.width {
                let [(bx, by, bw, bh), (rx, ry, rw, rh)] = shift_probes(size);
                picture_shift(&screen.sub(bx, by, bw, bh), &screen.sub(rx, ry, rw, rh)).unwrap_or((0, 0))
            } else {
                (0, 0)
            };
            let placement = Placement::new((c.x - shift.0, c.y - shift.1), layout);
            let origin = placement.bottom_origin();
            let (lx, ly, lw, lh) = LOADING_REGION;
            let rect = (origin.0 + lx, origin.1 + ly, lw, lh);
            let remapped = (!placement.is_reference()).then(|| {
                let (x, y, w, h) = placement.bottom_source(rect, size);
                placement.bottom_remap(&screen.sub(x, y, w as u32, h as u32), rect)
            });
            let view = remapped.as_ref().map_or(screen, |r| r.view());
            let Some(menu) = read_menu(&view, origin).filter(|m| m.seat == MenuSeat::Gunner) else { continue };
            let reader = readers.entry(layout).or_insert_with(|| TextReader::for_layout(&layout, 1.0));
            let Some(label) = read_weapon_label_among(&view, origin, reader, &labels) else { continue };
            let weapons = data.label_weapons(&label);
            let velocities = data.card_velocities(&weapons);
            let lines: Vec<String> = velocities.iter().map(|v| format!("{v} m/s")).collect();
            for (i, card) in menu.cards.iter().enumerate() {
                let place = |x: f64, y: f64| placement.bottom_to_frame((card.centre_x + x, f64::from(origin.1) + y));
                let started = std::time::Instant::now();
                let (vx, vy) = place(value_x, value_y);
                let v = reader.match_drawn(&screen, TextStyle::Value, Edge::Right(vx), vy, (place(-20.0, 0.0).0, vx + 3.0), &lines);
                let t1 = started.elapsed().as_micros();
                let names = data.card_texts(&weapons, v.first().map(|&(i, _)| velocities[i]));
                let (nx, ny) = place(name_x, name_y);
                let started = std::time::Instant::now();
                let n = reader.match_drawn(&screen, TextStyle::Name, Edge::Left(nx), ny, (nx - 3.0, place(66.0, 0.0).0), &names);
                let two = |m: &[(usize, f32)], t: &[String]| m.iter().take(2).map(|&(i, s)| format!("{} {s:.3}", t[i])).collect::<Vec<_>>().join(" | ");
                println!("{id},{},{}%,{}x{},#{},{label},{},{},{t1} us,{} us of {} names", meta.file, layout.dpi * 100 / 96, layout.width, layout.height, i + 1, two(&v, &lines), two(&n, &names), started.elapsed().as_micros(), names.len());
            }
        }
    }
}
