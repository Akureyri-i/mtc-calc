//! Development: what a V1 registration costs and reads when the canvas prior is right, as it is
//! live while the wheel and drags are seen. On every labelled full-map frame (zoom and origin
//! known) the labelled view, moved by a few px, is the prior; each frame is registered once with
//! the registrar holding the same view from before, as on a picture that only changed behind the
//! map. Prints per map and zoom band: frames, right, wrong, none, mean and p95 ms.
//! With `tracked` the prior is one the input has followed (`register_tracked`).
//!   cargo run --release -p mtc-vision --example v1_prior_cost [prior offset px] [tracked]
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use mtc_dataset::eval::labelled_frames;
use mtc_dataset::labels::MapView as LabelView;
use mtc_vision::FrameView;
use mtc_vision::map::canvas::difference_px;
use mtc_vision::map::zoom::{Method, Registration, V1Registrar};
use mtc_vision::map::{MapReference, MapTransform, MapView};

fn main() {
    let off: f64 = std::env::args().nth(1).map_or(1.5, |a| a.parse().expect("px"));
    let tracked = std::env::args().any(|a| a == "tracked");
    let mut registrars: HashMap<String, V1Registrar> = HashMap::new();
    let mut rows: BTreeMap<(String, &str), (u32, u32, u32, u32, Vec<f64>, Vec<f64>)> = BTreeMap::new();
    let mut methods: BTreeMap<String, u32> = BTreeMap::new();
    for frame in labelled_frames().expect("dataset") {
        let Some(map) = &frame.label.map else { continue };
        let (LabelView::V1, Some(zoom), origin) = (map.view, map.zoom, map.origin) else { continue };
        let Some(origin) = origin.or((zoom < 1.1).then_some((0.0, 0.0))) else { continue };
        let registrar = registrars.entry(map.id.clone()).or_insert_with(|| {
            let info = mtc_maps::by_id(&map.id).expect("map");
            let img = mtc_maps::load_reference(info).expect("reference");
            V1Registrar::new(&MapReference::from_rgba(&info.id, info.size_m(), img.width, img.height, &img.data), info.grid_cell_m)
        });
        let image = frame.image().expect("frame");
        let view = FrameView::rgb(&image.data, image.width, image.height);
        let o = frame.meta.geometry.client_in_frame();
        let client = (o.x, o.y);
        let truth = MapTransform::zoomed(MapView::Full, client, zoom, origin);
        let d = if zoom < 1.1 { 0.0 } else { off / truth.scale() };
        let prior = MapTransform { origin: (origin.0 + d, origin.1 - d), ..truth };
        let cursor = frame.meta.cursor.map(|(x, y)| (f64::from(x) + 0.5, f64::from(y) + 0.5));
        registrar.set_last(Some(Registration { transform: truth, method: Method::GridLabels, score: 1.0, grid: None }));
        let started = Instant::now();
        let r = if tracked { registrar.register_tracked(&view, client, cursor, prior) } else { registrar.register_with_prior(&view, client, cursor, Some(prior)) };
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let band = if zoom < 1.1 { "1x" } else if zoom < 2.0 { "1.2-1.8x" } else if zoom < 3.5 { "2-3.4x" } else { "3.6-5x" };
        let e = rows.entry((map.id.clone(), band)).or_default();
        e.0 += 1;
        match r {
            Some(r) if (r.transform.zoom - zoom).abs() < 1e-6 => {
                let miss = difference_px(&r.transform, &truth);
                if miss <= 2.0 { e.1 += 1 } else { e.2 += 1 }
                e.5.push(miss);
            }
            Some(_) => e.2 += 1,
            None => e.3 += 1,
        }
        *methods.entry(format!("{band} {}", r.map_or("none".to_owned(), |r| format!("{:?}", r.method)))).or_default() += 1;
        e.4.push(ms);
    }
    let mut all: BTreeMap<&str, (u32, u32, u32, u32, Vec<f64>, Vec<f64>)> = BTreeMap::new();
    for ((map, band), (n, right, wrong, none, ms, miss)) in &rows {
        let a = all.entry(band).or_default();
        a.0 += n;
        a.1 += right;
        a.2 += wrong;
        a.3 += none;
        a.4.extend(ms);
        a.5.extend(miss);
        print_row(map, band, (*n, *right, *wrong, *none), ms, miss);
    }
    for (band, (n, right, wrong, none, ms, miss)) in &all {
        print_row("ALL", band, (*n, *right, *wrong, *none), ms, miss);
    }
    println!("{methods:?}");
}

fn print_row(map: &str, band: &str, (n, right, wrong, none): (u32, u32, u32, u32), ms: &[f64], miss: &[f64]) {
    let q = |v: &[f64], p: f64| {
        let mut v = v.to_vec();
        v.sort_by(f64::total_cmp);
        v.get(((v.len() as f64 - 1.0) * p).round() as usize).copied().unwrap_or(f64::NAN)
    };
    println!("{map:24} {band:9} n {n:4} right {right:4} wrong {wrong:3} none {none:3}  ms mean {:6.1} p50 {:6.1} p95 {:6.1} max {:7.1}  miss px p50 {:.2} p95 {:.2}", ms.iter().sum::<f64>() / ms.len() as f64, q(ms, 0.5), q(ms, 0.95), q(ms, 1.0), q(miss, 0.5), q(miss, 0.95));
}
