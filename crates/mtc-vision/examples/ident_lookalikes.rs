//! Development: how the map thumbnails tell two lookalike maps apart on recordings (other
//! configurations resampled onto the reference containers, as the HUD does). On every `step`-th frame showing the minimap or the full map (the view cues), the
//! thumbnail scores of every map: which map scores best, and the score and rank of the two maps
//! named, with the margin between them; and whether the objectives seen agree with the first map's
//! table (`MapIdentifier::layout_counts`: matched and contradicting objectives, what holds it against the other's thumbnail).
//!   cargo run --release -p mtc-vision --example ident_lookalikes -- <map id> <other map id> <step> <session> [<session> ...]
use std::collections::BTreeMap;

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
use mtc_vision::FrameView;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::map::{CueReader, MapIdentifier, MapReference, MapTransform, MapView, Objective};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (a, b) = (&args[0], &args[1]);
    let step: usize = args[2].parse().expect("step");
    let maps = mtc_maps::all();
    let references: Vec<MapReference> = maps
        .iter()
        .map(|m| {
            let img = mtc_maps::load_reference(m).expect("reference");
            MapReference::from_rgba(&m.id, m.size_m(), img.width, img.height, &img.data)
        })
        .collect();
    let index = |id: &str| references.iter().position(|r| r.id == id).expect("map id");
    let (ia, ib) = (index(a), index(b));
    let mut identifier = MapIdentifier::new(&[]);
    for (m, r) in maps.iter().zip(&references) {
        let table: Vec<Objective> = mtc_maps::objectives(&m.id).iter().map(|o| Objective { letter: o.letter.chars().next().expect("letter"), u: o.u, v: o.v }).collect();
        identifier.push(r, &table);
    }
    for id in &args[3..] {
        let session = Session::open(datasets_dir().join("raw").join(id)).expect("session");
        let mut best: BTreeMap<String, u32> = BTreeMap::new();
        let mut margins: Vec<(f32, String)> = Vec::new();
        let mut agrees: BTreeMap<String, u32> = BTreeMap::new();
        for meta in session.frames.iter().step_by(step) {
            let g = &meta.geometry;
            let c = g.client_in_frame();
            let layout = UiLayout { width: c.width as u32, height: c.height as u32, dpi: g.dpi };
            let placement = Placement::new((c.x, c.y), layout);
            identifier.set_icon_scales(MapView::ALL.map(|v| placement.map_icon_scale(v)), !layout.is_reference());
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let frame_view = FrameView::rgb(&image.data, image.width, image.height);
            let shown = CueReader::for_placement(&placement).read(&frame_view, placement.origin).primary();
            let Some(v) = shown.filter(|v| matches!(v, MapView::Mini | MapView::Full)) else { continue };
            // Off the reference the view is resampled onto the reference container, as the HUD does.
            let origin = placement.bottom_origin();
            let rect = v.frame_rect(origin);
            let (x, y, w, h) = placement.map_source(v, rect, (image.width, image.height));
            let remapped = (!layout.is_reference()).then(|| placement.map_remap(v, &frame_view.sub(x, y, w as u32, h as u32), rect));
            let view = remapped.as_ref().map_or(frame_view, |r| r.view());
            let t = MapTransform::fixed(v, origin);
            let by_layout = identifier.identify_by_layout(&view, &t).map(|m| references[m.index].id.clone());
            *agrees.entry(format!("{:?} {:?} layout {:?}", v, identifier.layout_counts(&view, &t, ia), by_layout)).or_default() += 1;
            let Some(scores) = identifier.scores(&view, &t) else { continue };
            let mut order: Vec<usize> = (0..scores.len()).collect();
            order.sort_by(|&x, &y| scores[y].total_cmp(&scores[x]));
            *best.entry(format!("{:?} {}", v, references[order[0]].id)).or_default() += 1;
            let rank = |i: usize| order.iter().position(|&o| o == i).expect("ranked") + 1;
            margins.push((scores[ia] - scores[ib], format!("{} {:?}: {a} {:.3} (#{}) {b} {:.3} (#{})", meta.file, v, scores[ia], rank(ia), scores[ib], rank(ib))));
        }
        margins.sort_by(|x, y| x.0.total_cmp(&y.0));
        println!("{id}: best per view {best:?}; objectives seen against {a}'s table {agrees:?}; {} frames; {a} minus {b}, lowest first:", margins.len());
        for (_, line) in margins.iter().take(5) {
            println!("  {line}");
        }
    }
}
