//! Development: on every recorded frame with a loading menu read, the shares of rows showing a
//! card's side line just left, just right and on both sides (`side_line_shares`) at each card's
//! middle and at each gap between two cards, as histograms of tenths per seat: how far apart a
//! card's middle and a gap stand. The highest at middles and the lowest at gaps are listed.
//!   cargo run --release -p mtc-vision --example menu_gap_shares
use std::collections::BTreeMap;

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, raw_dir, sessions};
use mtc_vision::FrameView;
use mtc_vision::loading::{menu_gap_shares, read_menu};

fn main() {
    // (seat, what, tenth) -> count; what: middle one side (the larger of left and right), middle
    // both, gap both.
    let mut hist: BTreeMap<(String, &str, u32), usize> = BTreeMap::new();
    let mut high_one: Vec<(f64, String)> = Vec::new();
    let mut high_both: Vec<(f64, String)> = Vec::new();
    let mut low_gap: Vec<(f64, String)> = Vec::new();
    let mut frames = 0;
    for info in sessions().expect("sessions") {
        let id = info.info.id.clone();
        let Ok(session) = Session::open(raw_dir().join(&id)) else { continue };
        for meta in &session.frames {
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let o = meta.geometry.client_in_frame();
            let origin = (o.x, o.y);
            let Some(menu) = read_menu(&view, origin) else { continue };
            frames += 1;
            let seat = format!("{:?}", menu.seat);
            let at = format!("{id},{},{seat},{}", meta.file, menu.cards.len());
            let (middles, gaps) = menu_gap_shares(&view, origin, menu.shift, menu.cards.len());
            for m in middles {
                let one = m[0].max(m[1]);
                *hist.entry((seat.clone(), "middle one side", (one * 10.0).floor() as u32)).or_default() += 1;
                *hist.entry((seat.clone(), "middle both", (m[2] * 10.0).floor() as u32)).or_default() += 1;
                high_one.push((one, at.clone()));
                high_both.push((m[2], at.clone()));
            }
            for g in gaps {
                *hist.entry((seat.clone(), "gap both", (g[2] * 10.0).floor() as u32)).or_default() += 1;
                low_gap.push((g[2], at.clone()));
            }
        }
    }
    println!("frames with a menu read: {frames}");
    for ((seat, what, tenth), n) in &hist {
        println!("{seat} {what} {:.1}-: {n}", f64::from(*tenth) / 10.0);
    }
    high_one.sort_by(|a, b| b.0.total_cmp(&a.0));
    high_both.sort_by(|a, b| b.0.total_cmp(&a.0));
    low_gap.sort_by(|a, b| a.0.total_cmp(&b.0));
    println!("highest middles, one side: {:?}", &high_one[..high_one.len().min(12)]);
    println!("highest middles, both sides: {:?}", &high_both[..high_both.len().min(8)]);
    println!("lowest gaps: {:?}", &low_gap[..low_gap.len().min(8)]);
}
