//! Development: the yellow X readers on single frames, with the objective icons of the map as the HUD
//! gives them. Arguments: session, file, map id and view (V1 unzoomed, V2 or V3), any number of
//! times; `MTC_IMPACT_DEBUG` prints each candidate and its fit.
//!   cargo run --release -p mtc-vision --example impact_frame <session> <file> <map> <view> …
use mtc_dataset::{Session, image::RgbImage, raw_dir};
use mtc_vision::FrameView;
use mtc_vision::map::impacts::{read_impact_under, read_impacts_among};
use mtc_vision::map::{MapTransform, MapView};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for a in args.chunks_exact(4) {
        let session = Session::open(raw_dir().join(&a[0])).expect("session");
        let meta = session.frames.iter().find(|m| m.file.contains(a[1].as_str())).expect("frame");
        let image = RgbImage::load_png(&session.frame_path(meta)).expect("png");
        let frame = FrameView::rgb(&image.data, image.width, image.height);
        let o = meta.geometry.client_in_frame();
        let view = match a[3].as_str() {
            "V1" => MapView::Full,
            "V2" => MapView::Scope,
            _ => MapView::Mini,
        };
        let t = MapTransform::fixed(view, (o.x, o.y));
        let icons: Vec<(f64, f64)> = mtc_maps::objectives(&a[2]).iter().map(|o| t.to_frame(o.u, o.v)).collect();
        println!("{} {}: {:?}", a[0], meta.file, read_impacts_among(&frame, &t, &icons));
        for &icon in &icons {
            if let Some(s) = read_impact_under(&frame, &t, icon, &icons) {
                println!("  under the icon at ({:.1}, {:.1}): {s:?}", icon.0, icon.1);
            }
        }
    }
}
