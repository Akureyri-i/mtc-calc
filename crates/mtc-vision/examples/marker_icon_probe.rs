//! Development: what the marker reader and the target book make of V1 frames with icons that are not
//! markers laid over them (vehicle icons, death marks and pings in the squad's green), or with
//! markers whose labels are known.
//!   cargo run --release -p mtc-vision --example marker_icon_probe <list-file> [icon scale]
//! The list has a frame a line (2560×1368, the full map unzoomed), a tab and the map's id. Each
//! frame is read once and given to a fresh target book six times, 100 ms apart, as a map standing
//! still. Prints: file  label  x  y  how (diamond / incomplete / label), and "target" lines for what
//! the book took.
//! In place of the map's id a configuration, `dpi,width,height,client x,client y` (a frame of
//! another display configuration, the full map unzoomed there): the view is resampled onto the
//! reference container as the HUD does and read at that configuration's icon scale; positions are
//! printed on the frame itself. A third column, `black.png,white.png,k`, gives a reference sheet of
//! labels rendered at that configuration's text size (`sheet_labels`): the reader learns its
//! templates from them first.
use mtc_dataset::image::RgbImage;
use mtc_vision::FrameView;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::map::markers::{DrawnLabel, MarkerReader};
use mtc_vision::map::targets::{MapFrame, TargetBook};
use mtc_vision::map::{MapTransform, MapView};

const ORIGIN: (i32, i32) = (0, 34);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let list = std::fs::read_to_string(&args[1]).expect("list");
    let scale = args.get(2).map_or(1.0, |v| v.parse().expect("icon scale"));
    let t = MapTransform::fixed(MapView::Full, ORIGIN);
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let mut columns = line.split('\t');
        let (path, map, sheet) = (columns.next().unwrap_or(""), columns.next().unwrap_or(""), columns.next());
        let image = RgbImage::load_png(std::path::Path::new(path.trim())).expect("frame");
        let frame = FrameView::rgb(&image.data, image.width, image.height);
        let config: Vec<i64> = map.split(',').filter_map(|v| v.trim().parse().ok()).collect();
        let (placement, remapped) = if let [dpi, w, h, x, y] = config[..] {
            let placement = Placement::new((x as i32, y as i32), UiLayout { width: w as u32, height: h as u32, dpi: dpi as u32 });
            let rect = MapView::Full.frame_rect(Placement::VIRTUAL_ORIGIN);
            let (sx, sy, sw, sh) = placement.map_source(MapView::Full, rect, (image.width, image.height));
            let remapped = placement.map_remap(MapView::Full, &frame.sub(sx, sy, sw as u32, sh as u32), rect);
            (Some(placement), Some(remapped))
        } else {
            (None, None)
        };
        let view = remapped.as_ref().map_or(frame, |r| r.view());
        let mut reader = MarkerReader::with_icon_scale(placement.as_ref().map_or(scale, |p| p.map_icon_scale(MapView::Full)));
        if let (Some(p), Some(sheet)) = (&placement, sheet) {
            let learned = reader.learn_labels(p, &sheet_labels(sheet));
            eprintln!("{path}: {learned} templates learned");
        }
        let objectives = if placement.is_some() { &[][..] } else { mtc_maps::objectives(map.trim()) };
        let icons: Vec<(f64, f64)> = objectives.iter().map(|o| t.to_frame(o.u, o.v)).collect();
        let found = reader.read_among(&view, &t, &icons);
        // On the frame itself: the reference container back onto this configuration's.
        let on_frame = |p: (f64, f64)| {
            placement.as_ref().map_or(p, |pl| {
                let (vx, vy) = Placement::VIRTUAL_ORIGIN;
                let (fx, fy) = pl.map_similarity(MapView::Full).to_client((p.0 - f64::from(vx), p.1 - f64::from(vy)));
                (fx + f64::from(pl.origin.0), fy + f64::from(pl.origin.1))
            })
        };
        for m in &found {
            let how = if m.from_label { "label" } else if m.complete { "diamond" } else { "incomplete" };
            let (x, y) = on_frame(m.frame);
            println!("{path}\t{}\t{x:.1}\t{y:.1}\t{how}", m.label.as_deref().unwrap_or("-"));
        }
        let mut book = TargetBook::default();
        book.set_objectives(objectives.iter().map(|o| (o.u, o.v)).collect());
        // An empty map before, so that what shows counts as just placed.
        for k in 0..7u64 {
            let markers: &[_] = if k == 0 { &[] } else { &found };
            book.observe(&MapFrame { t_ms: 1000 + 100 * k, transform: t, markers, remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: ORIGIN, spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        }
        for target in book.targets() {
            let (x, y) = on_frame(t.to_frame(target.map.0, target.map.1));
            println!("{path}\t{}\t{x:.1}\t{y:.1}\ttarget", target.label);
        }
    }
}

/// The labels rendered on a reference sheet (`black.png,white.png,k`: the same page on black and on white,
/// `k` px per unit): cells of 150 x 120 px, ten to a row, in the order of `SHEET`, the marked point
/// at (16, 34) units in its cell. D0 never shows in the game and is left out.
fn sheet_labels(sheet: &str) -> Vec<DrawnLabel> {
    const SHEET: &str = "A10 B23 C45 D67 E89 F10 G23 H45 I67 J89 K10 A1 B2 C3 D4 E5 F6 G7 H8 I9 J1 K2 G1 H3 I1 J7 K4 A46 B57 C68 D79 E80 F91 G10 H21 I32 J43 K54 A100 K111 G44 J4 I4 D0 A77 A88 A99 A66 A55 A33 A22";
    let parts: Vec<&str> = sheet.split(',').collect();
    let (black, white) = (RgbImage::load_png(std::path::Path::new(parts[0])).expect("sheet"), RgbImage::load_png(std::path::Path::new(parts[1])).expect("sheet"));
    let k: f64 = parts[2].parse().expect("sheet scale");
    let (dy, w, h) = ((8.0 * k) as usize, (60.0 * k).min(147.0) as usize, (44.0 * k) as usize);
    SHEET
        .split(' ')
        .enumerate()
        .filter(|(_, text)| *text != "D0")
        .map(|(i, text)| {
            let (x0, y0) = ((i % 10) * 150, (i / 10) * 120 + dy);
            // Opacity from the two backgrounds; colour from the one on black.
            let rgba = (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .map(|(x, y)| {
                    let at = ((y0 + y) * black.width as usize + x0 + x) * 3;
                    let diff: f32 = (0..3).map(|c| f32::from(white.data[at + c]) - f32::from(black.data[at + c])).sum::<f32>() / 3.0;
                    let a = (1.0 - diff / 255.0).clamp(0.0, 1.0);
                    let c = |i: usize| if a > 1e-3 { (f32::from(black.data[at + i]) / a).min(255.0) } else { 0.0 };
                    [c(0), c(1), c(2), a]
                })
                .collect();
            DrawnLabel { text: text.to_owned(), width: w, height: h, rgba, point: (16.0 * k, 34.0 * k - dy as f64) }
        })
        .collect()
}
