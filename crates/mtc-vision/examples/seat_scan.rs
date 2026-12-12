//! The seat menu read on every frame of sessions, one line per frame with a menu in time order:
//! session, t_ms, configuration, column, unit, then each row top to bottom as
//! kind/taken/score/saturation; `-` when no menu is read.
//!   cargo run --release -p mtc-vision --example seat_scan -- <session> [<session>...] [--every N]
use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, raw_dir};
use mtc_vision::FrameView;
use mtc_vision::game_ui::SeatColumn;
use mtc_vision::layout::{Placement, UiLayout, picture_shift, shift_probes};
use mtc_vision::seats::SeatReader;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let at = args.iter().position(|a| a == "--every");
    let every: usize = at.and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(1);
    let sessions = args.iter().enumerate().filter(|(i, _)| at.is_none_or(|a| *i != a && *i != a + 1)).map(|(_, a)| a);
    for id in sessions {
        let session = Session::open(raw_dir().join(id)).expect("session");
        let reader = SeatReader::new();
        let mut frames: Vec<_> = session.frames.iter().collect();
        frames.sort_by_key(|m| m.t_ms);
        let mut spent = std::time::Duration::ZERO;
        let mut reads = 0u32;
        for meta in frames.into_iter().step_by(every) {
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let c = meta.geometry.client_in_frame();
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let layout = UiLayout { width: c.width as u32, height: c.height as u32, dpi: meta.geometry.dpi };
            let shift = if image.width as i32 > c.width {
                let [(bx, by, bw, bh), (rx, ry, rw, rh)] = shift_probes((image.width, image.height));
                picture_shift(&view.sub(bx, by, bw, bh), &view.sub(rx, ry, rw, rh)).unwrap_or((0, 0))
            } else {
                (0, 0)
            };
            let placement = Placement::new((c.x - shift.0, c.y - shift.1), layout);
            let t = std::time::Instant::now();
            let menu = reader.read(&view, &placement, &SeatColumn::ALL);
            spent += t.elapsed();
            reads += 1;
            let config = format!("{}%,{}x{}", layout.dpi * 100 / 96, layout.width, layout.height);
            let Some(menu) = menu else {
                println!("{id},{},{config},-", meta.t_ms);
                continue;
            };
            let rows: Vec<String> = menu
                .rows
                .iter()
                .map(|r| format!("{:?}/{}/{:.2}/{:.2}", r.kind, if r.taken { "taken" } else { "empty" }, r.score, mtc_vision::seats::seat_saturation(&view, r.center, menu.unit)))
                .collect();
            println!("{id},{},{config},{:?},{:.3},{}", meta.t_ms, menu.column, menu.unit, rows.join(" "));
        }
        eprintln!("{id}: {reads} reads, {:.2} ms each", spent.as_secs_f64() * 1000.0 / f64::from(reads.max(1)));
    }
}
