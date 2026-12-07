//! Development: the count under the gunner bar's lit slot, frame by frame (`count::CountReader`):
//! seconds from the session's first frame, the frame, the lit slot, the count and its score.
//! Reference configuration only (2560x1334 at 150 %).
//!   cargo run --release -p mtc-vision --example count_scan -- <session> [<session> ...]
use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::bar::BarReader;
use mtc_vision::count::CountReader;
use mtc_vision::loading::gunner_bar_highlight;

fn main() {
    let bar = BarReader::new();
    let counts = CountReader::new();
    for id in std::env::args().skip(1) {
        let Ok(session) = Session::open(datasets_dir().join("raw").join(&id)) else { continue };
        let t0 = session.frames.first().map_or(0, |m| m.t_ms);
        let mut aim = AimReader::new();
        for meta in &session.frames {
            let g = &meta.geometry;
            if g.dpi != 144 || g.client.width != 2560 || g.client.height != 1334 {
                continue;
            }
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let c = g.client_in_frame();
            let origin = (c.x, c.y);
            let t = (meta.t_ms - t0) as f64 / 1000.0;
            let label_x = match aim.read(&view, origin) {
                AimResult::Read(r) => r.label_x,
                AimResult::Unreadable { label_x, .. } => label_x,
                AimResult::Absent => continue,
            };
            let Some(layout) = bar.layout(&view, origin, label_x) else { continue };
            let Some(slot) = gunner_bar_highlight(&view, origin, &layout) else { continue };
            let started = std::time::Instant::now();
            let count = counts.read(&view, origin, &layout, slot);
            let us = started.elapsed().as_micros();
            match count {
                Some(n) => println!("{id} {t:8.2} {} slot {} count {} score {:.2} {us} us", meta.file, slot + 1, n.value, n.score),
                None => println!("{id} {t:8.2} {} slot {} count - {us} us", meta.file, slot + 1),
            }
        }
    }
}
