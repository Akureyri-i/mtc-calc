//! Development: the strength read off every labelled X over its fade, as CSV:
//! session,t_ms,view,x,y,strength,arms
//! With file names given, only those frames, and the Xs not found too.
//!   cargo run --release -p mtc-vision --example impact_fade [file …] > fade.csv
use mtc_dataset::eval::labelled_frames;
use mtc_vision::FrameView;
use mtc_vision::map::impacts::{read_impact_under, read_impacts_among};
use mtc_vision::map::{MapTransform, MapView};

fn main() {
    let only: Vec<String> = std::env::args().skip(1).collect();
    println!("session,t_ms,view,x,y,strength,arms");
    let mut frames: Vec<_> = labelled_frames().expect("dataset").into_iter().filter(|f| f.label.impacts.as_ref().is_some_and(|i| !i.is_empty())).filter(|f| only.is_empty() || only.iter().any(|o| f.meta.file.contains(o.as_str()))).collect();
    frames.sort_by(|a, b| (a.session.as_str(), a.meta.t_ms).cmp(&(b.session.as_str(), b.meta.t_ms)));
    for frame in &frames {
        let image = frame.image().expect("frame image");
        let view = FrameView::rgb(&image.data, image.width, image.height);
        let o = frame.meta.geometry.client_in_frame();
        for p in frame.label.impacts.iter().flatten().filter(|p| !p.covered) {
            let Some(t) = [MapView::Mini, MapView::Scope, MapView::Full].into_iter().map(|v| MapTransform::fixed(v, (o.x, o.y))).find(|c| c.contains_frame(p.x, p.y)) else { continue };
            let icons: Vec<(f64, f64)> = p.under.iter().map(|i| (i.x, i.y)).collect();
            let mut seen = read_impacts_among(&view, &t, &icons);
            if let Some(&icon) = icons.first() {
                seen.extend(read_impact_under(&view, &t, icon, &icons));
            }
            match seen.iter().find(|s| (s.frame.0 - p.x).hypot(s.frame.1 - p.y) <= 3.0) {
                Some(s) if only.is_empty() => println!("{},{},{:?},{:.1},{:.1},{:.4},{:.3}", frame.session, frame.meta.t_ms, t.view, p.x, p.y, s.alpha, s.arms),
                Some(s) => println!("{} {} {:?} ({:.1},{:.1}): off ({:+.2},{:+.2}), strength {:.3}, arms {:.2}", frame.session, frame.meta.file, t.view, p.x, p.y, s.frame.0 - p.x, s.frame.1 - p.y, s.alpha, s.arms),
                None if only.is_empty() => {}
                None => println!("{} {} {:?} ({:.1},{:.1}): not found, seen {seen:?}", frame.session, frame.meta.file, t.view, p.x, p.y),
            }
        }
    }
}
