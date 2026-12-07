//! Development: cuts the gunner bar's count digits out of recorded frames for building the digit
//! templates: each shell slot's count area (client x cell + 40 .. cell + 100, y 1290 .. 1316 at the
//! reference configuration), every `step`th frame, saved as `<session>_<frame>_s<slot><L if lit>.png`.
//! Reference configuration only (2560x1334 at 150 %).
//!   cargo run --release -p mtc-vision --example count_crops -- <out dir> <step> <session> [<session> ...]
use std::path::PathBuf;

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::bar::BarReader;
use mtc_vision::loading::gunner_bar_highlight;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("out dir"));
    let step: usize = args.next().expect("step").parse().expect("step");
    std::fs::create_dir_all(&out).expect("out dir");
    let bar = BarReader::new();
    for id in args {
        let Ok(session) = Session::open(datasets_dir().join("raw").join(&id)) else { continue };
        let mut aim = AimReader::new();
        let mut saved = 0;
        for meta in session.frames.iter().step_by(step) {
            let g = &meta.geometry;
            if g.dpi != 144 || g.client.width != 2560 || g.client.height != 1334 {
                continue;
            }
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let c = g.client_in_frame();
            let origin = (c.x, c.y);
            let label_x = match aim.read(&view, origin) {
                AimResult::Read(r) => r.label_x,
                AimResult::Unreadable { label_x, .. } => label_x,
                AimResult::Absent => continue,
            };
            let Some(layout) = bar.layout(&view, origin, label_x) else { continue };
            let lit = gunner_bar_highlight(&view, origin, &layout);
            for slot in 0..layout.shell_slots {
                let x = layout.cell_x(slot) + 40;
                let crop = image.crop(x as u32, (origin.1 + 1290) as u32, 60, 26);
                let stem = std::path::Path::new(&meta.file).file_stem().and_then(|s| s.to_str()).unwrap_or("frame").to_owned();
                let name = format!("{id}_{stem}_s{}{}.png", slot + 1, if lit == Some(slot) { "L" } else { "" });
                crop.save_png(&out.join(name)).expect("save");
                saved += 1;
            }
        }
        println!("{id}: {saved} crops");
    }
}
