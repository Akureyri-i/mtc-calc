//! Development: the translated-label detector (`AimReader::foreign_labels`) over recordings, each
//! frame's bottom group mapped as the HUD maps it (the recorded client origin): per session the
//! frames where the English readout does not read, the highest elevation-label score and the
//! azimuth score with it, how many frames pass `<score>,<azimuth>` with the English label 0.15
//! lower there, how many the detector itself calls translated labels (`ForeignLabels::found`: its
//! own label scores and the value lines decoding under them), and the time a look takes.
//! `MTC_PER_FRAME` prints every unread frame, `MTC_PASSED` the frames that pass the scores.
//!   cargo run --release -p mtc-vision --example foreign_label_scan -- <score>,<azimuth> <session> [...]
use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::layout::{Placement, UiLayout, remap};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (min_score, min_az) = args[0].split_once(',').map(|(a, b)| (a.parse::<f32>().unwrap(), b.parse::<f32>().unwrap())).expect("score,azimuth");
    let per_frame = std::env::var_os("MTC_PER_FRAME").is_some();
    for id in &args[1..] {
        let Ok(session) = Session::open(datasets_dir().join("raw").join(id)) else { continue };
        let (mut unread, mut passed, mut passed_scores, mut top) = (0u32, 0u32, 0u32, (-1.0f32, -1.0f32, String::new()));
        let mut reader: Option<((u32, u32, u32), AimReader)> = None;
        let mut spent = std::time::Duration::ZERO;
        for meta in &session.frames {
            let g = &meta.geometry;
            let c = g.client_in_frame();
            let layout = UiLayout { width: c.width as u32, height: c.height as u32, dpi: g.dpi };
            let key = (g.dpi, layout.width, layout.height);
            if reader.as_ref().is_none_or(|(k, _)| *k != key) {
                let mut r = AimReader::with_scale(layout.readout_text());
                r.set_shadow_offsets(layout.readout_shadow());
                reader = Some((key, r));
            }
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let placement = Placement::new((c.x, c.y), layout);
            let origin = placement.bottom_origin();
            let rect = AimReader::whole_region(origin);
            let mapped = (!placement.is_reference()).then(|| {
                let (vx, vy) = Placement::VIRTUAL_ORIGIN;
                remap(&view, placement.origin, &layout.bottom(), (rect.0 - vx, rect.1 - vy, rect.2, rect.3), Placement::VIRTUAL_ORIGIN)
            });
            let v = mapped.as_ref().map_or(view, |r| r.view());
            let r = &mut reader.as_mut().expect("reader").1;
            if matches!(r.read(&v, origin), AimResult::Read(_)) {
                continue;
            }
            unread += 1;
            let started = std::time::Instant::now();
            let found = r.foreign_labels(&v, origin);
            spent += started.elapsed();
            let Some(f) = found else { continue };
            let scores = f.score >= min_score && f.azimuth >= min_az && f.score - f.english >= 0.15;
            if scores {
                passed_scores += 1;
                if std::env::var_os("MTC_PASSED").is_some() {
                    println!("  passed {id} {} score {:.2} azimuth {:.2} english {:.2} digits {}", meta.file, f.score, f.azimuth, f.english, f.digits);
                }
            }
            if f.found {
                passed += 1;
            }
            if f.score + f.azimuth > top.0 + top.1 {
                top = (f.score, f.azimuth, meta.file.clone());
            }
            if per_frame {
                println!("  {id} {} score {:.2} azimuth {:.2} english {:.2} digits {} centre {}", meta.file, f.score, f.azimuth, f.english, f.digits, f.centre);
            }
        }
        let mean_ms = spent.as_secs_f64() * 1000.0 / f64::from(unread.max(1));
        println!("{id}: {unread} unread frames, {passed_scores} pass the scores, {passed} found; best {:.2} / {:.2} at {}; {mean_ms:.2} ms a look", top.0, top.1, top.2);
    }
}
