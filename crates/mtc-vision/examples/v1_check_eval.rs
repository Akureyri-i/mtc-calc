//! Development: the check of V1 around the view the input led to (`V1Registrar::check_prior`),
//! with right and wrong priors, on full-map frames whose view is known: the labelled frames, or
//! with a session and map every frame the whole search reads from grid labels or at 1×.
//! Counts for each kind of prior: confirmed at the true view, confirmed at another view (must be
//! none), not settled; and the time of a check.
//!   cargo run --release -p mtc-vision --example v1_check_eval [<session-id> <map-id>]
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use mtc_dataset::eval::labelled_frames;
use mtc_dataset::image::RgbImage;
use mtc_dataset::labels::MapView as LabelView;
use mtc_dataset::{Session, raw_dir};
use mtc_vision::FrameView;
use mtc_vision::map::canvas::{clamp_origin, difference_px};
use mtc_vision::map::zoom::{Method, V1Registrar};
use mtc_vision::map::{CueReader, MapReference, MapTransform, MapView};

fn registrar(map: &str) -> V1Registrar {
    let info = mtc_maps::by_id(map).expect("map");
    let img = mtc_maps::load_reference(info).expect("reference");
    V1Registrar::new(&MapReference::from_rgba(&info.id, info.size_m(), img.width, img.height, &img.data), info.grid_cell_m)
}

#[derive(Default)]
struct Tally {
    right: u32,
    wrong: u32,
    none: u32,
    ms: Vec<f64>,
    examples: Vec<String>,
}

/// Every prior tried on a frame showing `truth`: its kind and the view.
fn priors(truth: &MapTransform, cell: f64, cursor: (f64, f64)) -> Vec<(&'static str, MapTransform)> {
    let s = truth.scale();
    let moved = |dx: f64, dy: f64| MapTransform { origin: clamp_origin((truth.origin.0 + dx / s, truth.origin.1 + dy / s), truth.zoom), ..*truth };
    let mut out = Vec::new();
    if truth.zoom < 1.1 {
        // A reset the HUD did not see: the canvas still zoomed, anywhere.
        for zoom in [1.2, 1.4, 1.6, 2.0, 2.4, 3.0, 4.0, 5.0] {
            for (u, v) in [(0.0, 0.0), (0.31, 0.47), (0.5, 0.5), (0.83, 0.22), (1.0, 1.0)] {
                let max = 1.0 - 1.0 / zoom;
                out.push(("reset missed", MapTransform { zoom, origin: (u * max, v * max), ..*truth }));
            }
        }
        return out;
    }
    out.push(("right", *truth));
    for (dx, dy) in [(1.5, -1.5), (-3.0, 2.0), (4.0, 4.0)] {
        out.push(("right within 4 px", moved(dx, dy)));
    }
    let c = cell * s;
    for (i, j) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (1.0, 1.0), (2.0, 0.0), (0.0, -3.0), (5.0, 0.0)] {
        let p = moved(i * c, j * c);
        if difference_px(&p, truth) > 8.0 {
            out.push(("whole cells off", p));
        }
    }
    for (dx, dy) in [(12.0, 0.0), (0.0, 25.0), (-40.0, 40.0), (90.0, -30.0)] {
        let p = moved(dx, dy);
        if difference_px(&p, truth) > 8.0 {
            out.push(("pan missed", p));
        }
    }
    for d in [-2i32, -1, 1, 2] {
        let zoom = truth.zoom + 0.2 * f64::from(d);
        if (1.1..5.05).contains(&zoom) {
            let m = truth.to_map(cursor.0, cursor.1);
            let s = truth.size * zoom;
            let zoom = (zoom * 5.0).round() / 5.0;
            let origin = clamp_origin((m.0 - (cursor.0 - truth.left) / s, m.1 - (cursor.1 - truth.top) / s), zoom);
            out.push((if d.abs() == 1 { "a notch missed" } else { "two notches missed" }, MapTransform { zoom, origin, ..*truth }));
        }
    }
    out
}

fn run(name: &str, registrar: &V1Registrar, view: &FrameView, client: (i32, i32), truth: &MapTransform, cell: f64, cursor: (f64, f64), tallies: &mut BTreeMap<(&'static str, String), Tally>) {
    let band = if truth.zoom < 1.1 { "1x" } else if truth.zoom < 2.0 { "1.2-1.8x" } else if truth.zoom < 3.5 { "2-3.4x" } else { "3.6-5x" };
    for (kind, prior) in priors(truth, cell, cursor) {
        let started = Instant::now();
        let r = registrar.check_prior(view, client, &prior);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let t = tallies.entry((kind, band.to_owned())).or_default();
        t.ms.push(ms);
        match r {
            Some(r) if (r.transform.zoom - truth.zoom).abs() < 1e-6 && difference_px(&r.transform, truth) <= 2.0 => t.right += 1,
            Some(r) => {
                t.wrong += 1;
                if t.examples.len() < 4 {
                    t.examples.push(format!("{name}: true {:.1}x ({:.4},{:.4}), prior {:.1}x ({:.4},{:.4}), confirmed {:?} {:.3}", truth.zoom, truth.origin.0, truth.origin.1, prior.zoom, prior.origin.0, prior.origin.1, r.method, r.score));
                }
            }
            None => {
                t.none += 1;
                if kind == "right" && std::env::var_os("MTC_LIST").is_some() {
                    println!("not settled: {name} {:.1}x ({:.4},{:.4})", truth.zoom, truth.origin.0, truth.origin.1);
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut tallies = BTreeMap::new();
    let (mut frames, mut unknown) = (0u32, 0u32);
    if let [session, map] = args.as_slice() {
        let session = Session::open(raw_dir().join(session)).expect("session");
        let info = mtc_maps::by_id(map).expect("map");
        let (mut whole, check) = (registrar(map), registrar(map));
        let cues = CueReader::new();
        let mut metas: Vec<_> = session.frames.iter().collect();
        metas.sort_by_key(|m| m.t_ms);
        for meta in metas {
            let image = RgbImage::load_png(&session.frame_path(meta)).expect("frame");
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let o = meta.geometry.client_in_frame();
            if !cues.read(&view, (o.x, o.y)).shows(MapView::Full) {
                continue;
            }
            let cursor = meta.cursor.map(|(x, y)| (f64::from(x) + 0.5, f64::from(y) + 0.5));
            let r = whole.register(&view, (o.x, o.y), cursor);
            let known = r.filter(|r| r.method == Method::GridLabels || r.transform.zoom < 1.1);
            let Some(r) = known else {
                unknown += 1;
                continue;
            };
            frames += 1;
            let t = r.transform;
            let cursor = cursor.filter(|c| t.contains_frame(c.0, c.1)).unwrap_or((t.left + t.size / 2.0, t.top + t.size / 2.0));
            run(&meta.file, &check, &view, (o.x, o.y), &t, info.grid_cell_m.unwrap_or(100.0) / info.size_m(), cursor, &mut tallies);
        }
    } else {
        let mut registrars: HashMap<String, V1Registrar> = HashMap::new();
        for frame in labelled_frames().expect("dataset") {
            let Some(map) = &frame.label.map else { continue };
            let (LabelView::V1, Some(zoom)) = (map.view, map.zoom) else { continue };
            let Some(origin) = map.origin.or((zoom < 1.1).then_some((0.0, 0.0))) else { continue };
            let info = mtc_maps::by_id(&map.id).expect("map");
            let registrar = registrars.entry(map.id.clone()).or_insert_with(|| registrar(&map.id));
            let image = frame.image().expect("frame");
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let o = frame.meta.geometry.client_in_frame();
            let t = MapTransform::zoomed(MapView::Full, (o.x, o.y), zoom, origin);
            let cursor = frame.meta.cursor.map(|(x, y)| (f64::from(x) + 0.5, f64::from(y) + 0.5)).filter(|c| t.contains_frame(c.0, c.1)).unwrap_or((t.left + t.size / 2.0, t.top + t.size / 2.0));
            frames += 1;
            run(&format!("{} {}", map.id, frame.id()), registrar, &view, (o.x, o.y), &t, info.grid_cell_m.unwrap_or(100.0) / info.size_m(), cursor, &mut tallies);
        }
    }
    println!("{frames} frames with a known view, {unknown} without");
    for ((kind, band), t) in &mut tallies {
        t.ms.sort_by(f64::total_cmp);
        let n = t.ms.len();
        println!("{kind:20} {band:9} n {n:5}  at the true view {:5}  elsewhere {:3}  not settled {:5}  ms mean {:5.2} p95 {:5.2}", t.right, t.wrong, t.none, t.ms.iter().sum::<f64>() / n as f64, t.ms[(n - 1) * 95 / 100]);
        for e in &t.examples {
            println!("      {e}");
        }
    }
}
