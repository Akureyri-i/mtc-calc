//! What a seat menu read costs on recorded frames, looked for in every column and in the one it is
//! in (what the HUD does while it stays there). Each frame's region is copied out as BGRA, as the
//! live read-back hands it over.
//!
//! `cargo run --release -p mtc-vision --example seat_cost -- <session> [<session>...] [--every N]`

use std::time::Instant;

use mtc_vision::game_ui::SeatColumn;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::seats::{SeatMenu, SeatReader};
use mtc_vision::{FrameView, PixelFormat};

/// Reads the menu in `columns` from a copy of their region: the menu and how long it took (ms).
fn read(reader: &SeatReader, image: &mtc_dataset::image::RgbImage, placement: &Placement, columns: &[SeatColumn]) -> (Option<SeatMenu>, f64) {
    let (x0, y0, w, h) = SeatReader::region(placement, columns, (image.width, image.height));
    let mut data = Vec::with_capacity((w * h) as usize * 4);
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            let i = (y as usize * image.width as usize + x as usize) * 3;
            data.extend_from_slice(&[image.data[i + 2], image.data[i + 1], image.data[i], 255]);
        }
    }
    let view = FrameView { data: &data, format: PixelFormat::Bgra, origin: (x0, y0), width: w as u32, height: h as u32, stride: w as usize * 4 };
    let t = Instant::now();
    let menu = reader.read(&view, placement, columns);
    (menu, t.elapsed().as_secs_f64() * 1000.0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let at = args.iter().position(|a| a == "--every");
    let every: usize = at.and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(1);
    for id in args.iter().enumerate().filter(|(i, _)| at.is_none_or(|a| *i != a && *i != a + 1)).map(|(_, a)| a) {
        let session = mtc_dataset::Session::open(mtc_dataset::raw_dir().join(id)).expect("session");
        let mut frames: Vec<_> = session.frames.iter().collect();
        frames.sort_by_key(|m| m.t_ms);
        let reader = SeatReader::new();
        let (mut all, mut none, mut one) = (Vec::new(), Vec::new(), Vec::new());
        for meta in frames.into_iter().step_by(every) {
            let image = mtc_dataset::image::RgbImage::load_png(&session.frame_path(meta)).expect("frame");
            let c = meta.geometry.client_in_frame();
            let placement = Placement::new((c.x, c.y), UiLayout { width: c.width as u32, height: c.height as u32, dpi: meta.geometry.dpi });
            let (menu, ms) = read(&reader, &image, &placement, &SeatColumn::ALL);
            match menu {
                Some(m) => {
                    all.push(ms);
                    one.push(read(&reader, &image, &placement, &[m.column]).1);
                }
                None => none.push(ms),
            }
        }
        println!("{id}: every column {}; none shown {}; its own column {}", summary(all), summary(none), summary(one));
    }
}

fn summary(mut v: Vec<f64>) -> String {
    if v.is_empty() {
        return "-".into();
    }
    v.sort_by(f64::total_cmp);
    format!("{} reads, median {:.2} ms, p90 {:.2} ms", v.len(), v[v.len() / 2], v[v.len() * 9 / 10])
}
