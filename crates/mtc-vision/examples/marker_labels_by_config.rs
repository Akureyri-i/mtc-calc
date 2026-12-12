//! Development: how often marker labels read on the full map, per display configuration, as the
//! HUD reads them (other configurations resampled onto the reference container, the configuration's
//! icon scale). On every `step`-th frame the view cues call the full map: the markers found, how
//! many have a whole label ("A3"), a label whose letter is taken as cut ("?3"), or none; and the
//! frames with any marker whose label did not read in full, to look at. On minimap frames, how many
//! objective letters read (what the map is identified by).
//! With `--labels` also every marker read: where on the frame, its label, how it was placed.
//!   cargo run --release -p mtc-vision --example marker_labels_by_config -- [--labels] <step> <session> [<session> ...]
use std::collections::BTreeMap;

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, raw_dir};
use mtc_vision::FrameView;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::map::markers::MarkerReader;
use mtc_vision::map::{CueReader, MapTransform, MapView, ObjectiveReader};

#[derive(Default)]
struct Count {
    frames: u32,
    markers: u32,
    whole: u32,
    cut: u32,
    none: u32,
    examples: Vec<String>,
    mini_frames: u32,
    objectives: [u32; 5],
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let list = args.iter().position(|a| a == "--labels").map(|i| args.remove(i)).is_some();
    let step: usize = args[0].parse().expect("step");
    let mut by_config: BTreeMap<String, Count> = BTreeMap::new();
    for id in &args[1..] {
        let session = Session::open(raw_dir().join(id)).expect("session");
        for meta in session.frames.iter().step_by(step) {
            let g = &meta.geometry;
            let c = g.client_in_frame();
            let layout = UiLayout { width: c.width as u32, height: c.height as u32, dpi: g.dpi };
            let placement = Placement::new((c.x, c.y), layout);
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let frame = FrameView::rgb(&image.data, image.width, image.height);
            let key = format!("{}% {}x{} (icons {:.3})", g.dpi * 100 / 96, layout.width, layout.height, placement.map_icon_scale(MapView::Full));
            // For the list a frame whose cues show no view is read as the full map too (the hint row can
            // sit elsewhere, which the HUD finds over time).
            let seen = CueReader::for_placement(&placement).read(&frame, placement.origin).primary().or(list.then_some(MapView::Full));
            let Some(v) = seen.filter(|v| matches!(v, MapView::Full | MapView::Mini)) else { continue };
            let origin = placement.bottom_origin();
            let rect = v.frame_rect(origin);
            let (x, y, w, h) = placement.map_source(v, rect, (image.width, image.height));
            let remapped = (!layout.is_reference()).then(|| placement.map_remap(v, &frame.sub(x, y, w as u32, h as u32), rect));
            let view = remapped.as_ref().map_or(frame, |r| r.view());
            let k = placement.map_icon_scale(v);
            let count = by_config.entry(key).or_default();
            if v == MapView::Mini {
                let reader = ObjectiveReader::new();
                let t = MapTransform::fixed(v, origin);
                let k = mtc_vision::map::objectives::objective_icon_scale(&placement, v);
                let seen = if layout.is_reference() { reader.read_at(&view, &t, k) } else { reader.read_elsewhere(&view, &t, k) };
                if std::env::var_os("MTC_OBJ_LIST").is_some() {
                    println!("obj {id} {} {}", meta.file, seen.iter().map(|s| format!("{}@{:.0},{:.0}", s.letter, s.frame.0, s.frame.1)).collect::<Vec<_>>().join(" "));
                }
                count.mini_frames += 1;
                count.objectives[seen.len().min(4)] += 1;
                continue;
            }
            let found = MarkerReader::with_icon_scale(k).read(&view, &MapTransform::fixed(v, origin));
            if list {
                for s in &found {
                    let at = if layout.is_reference() { s.frame } else { placement.map_to_frame(v, s.frame) };
                    println!("label {id} {} {} {}x{} {:.1} {:.1} {} {}", meta.file, g.dpi * 100 / 96, layout.width, layout.height, at.0, at.1, s.label.as_deref().unwrap_or("-"), if s.from_label { "label" } else if s.complete { "diamond" } else { "incomplete" });
                }
            }
            count.frames += 1;
            let mut short = false;
            for s in &found {
                count.markers += 1;
                match s.label.as_deref() {
                    Some(l) if !l.starts_with('?') => count.whole += 1,
                    Some(_) => {
                        count.cut += 1;
                        short = true;
                    }
                    None => {
                        count.none += 1;
                        short = true;
                    }
                }
            }
            if short && count.examples.len() < 4 {
                count.examples.push(format!("{id}/{} {:?}", meta.file, found.iter().map(|s| s.label.clone()).collect::<Vec<_>>()));
            }
        }
    }
    for (key, c) in &by_config {
        println!("{key}: {} full-map frames, {} markers: {} labels whole, {} letter cut, {} none; {} minimap frames with 0/1/2/3/4+ objective letters read {:?}", c.frames, c.markers, c.whole, c.cut, c.none, c.mini_frames, c.objectives);
        for e in &c.examples {
            println!("    {e}");
        }
    }
}
