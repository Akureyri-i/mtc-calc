//! Development: the gunner's bar of a rocket whose charge is switched with R, frame by frame: the
//! loaded slot, the bags read under its R key box and the charge on the R card when it is open.
//! Reference configuration only (2560x1334 at 150 %). Seconds from the session's first frame.
//!   cargo run --release -p mtc-vision --example keyed_bar_scan -- <session> [<session> ...]
use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::bar::BarReader;
use mtc_vision::loading::{gunner_bar_bags, gunner_bar_highlight, gunner_bar_key_card, gunner_bar_keyed_bags};

fn main() {
    let bar = BarReader::new();
    for id in std::env::args().skip(1) {
        let session = Session::open(datasets_dir().join("raw").join(&id)).expect("session");
        let t0 = session.frames.first().map_or(0, |m| m.t_ms);
        let mut aim = AimReader::new();
        let mut label_x = None;
        for meta in &session.frames {
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let c = meta.geometry.client_in_frame();
            let origin = (c.x, c.y);
            match aim.read(&view, origin) {
                AimResult::Read(r) => label_x = Some(r.label_x),
                AimResult::Unreadable { label_x: x, .. } => label_x = Some(x),
                AimResult::Absent => {}
            }
            let t = (meta.t_ms - t0) as f64 / 1000.0;
            let Some(layout) = label_x.and_then(|x| bar.layout(&view, origin, x)) else {
                println!("{t:7.2} {} no bar", meta.file);
                continue;
            };
            let Some(slot) = gunner_bar_highlight(&view, origin, &layout) else {
                println!("{t:7.2} {} no lit slot", meta.file);
                continue;
            };
            let keyed = gunner_bar_keyed_bags(&view, origin, &layout, slot);
            let plain = gunner_bar_bags(&view, origin, &layout, slot);
            let card = gunner_bar_key_card(&view, origin, &layout, slot);
            println!("{t:7.2} {} slot {} keyed {:?} plain {plain} card {:?}", meta.file, slot + 1, keyed, card);
        }
    }
}
