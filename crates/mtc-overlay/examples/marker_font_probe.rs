//! Development probe: evaluates DirectWrite-rendered Titillium Web SemiBold marker label templates
//! on synthetic ground-truth frames (`list.txt` + `truth.json`).
//!
//!   cargo run --release -p mtc-overlay --example marker_font_probe -- <list.txt> <truth.json> [mode]
//!
//! `mode`: `none` (reference templates), `game` (exact game text size, default), `synth` (the
//! reference sheet text size pasted in the synthetic set).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use mtc_dataset::image::RgbImage;
use mtc_overlay::render_marker_labels;
use mtc_vision::FrameView;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::map::markers::{DrawnLabel, MarkerReader};
use mtc_vision::map::{MapTransform, MapView};

const ORIGIN: (i32, i32) = (0, 34);

fn game_px(layout: UiLayout) -> f32 {
    ((16.0 * layout.game().map_scale()).floor() * layout.d()).floor() as f32
}

fn synth_px(layout: UiLayout) -> f32 {
    match (layout.dpi, layout.width, layout.height) {
        (96, 1280, 720) => 15.0,
        (96, 1920, 1080) => 16.5,
        (96, 2560, 1369) => 18.0,
        (96, 2560, 1440) => 19.5,
        (120, 1920, 1080) => 18.0,
        (120, 2560, 1440) => 21.0,
        (144, 2560, 1440) => 24.0,
        (168, 2560, 1316) => 24.0,
        (192, 2560, 1299) => 27.0,
        _ => game_px(layout),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let list_path = &args[1];
    let truth_path = &args[2];
    let mode = args.get(3).map_or("game", String::as_str);

    let list = std::fs::read_to_string(list_path).expect("list");
    let truth_json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(truth_path).expect("truth")).expect("json");
    let truth_map = truth_json.as_object().expect("truth object");
    let t = MapTransform::fixed(MapView::Full, ORIGIN);

    let mut readers: BTreeMap<(u32, u32, u32, i32, i32), MarkerReader> = BTreeMap::new();
    let mut render_ms = Vec::new();
    let mut learn_ms = Vec::new();
    let mut learned_counts = Vec::new();
    let mut stats: BTreeMap<String, [usize; 7]> = BTreeMap::new();
    let mut wrong_examples: BTreeMap<String, usize> = BTreeMap::new();

    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let mut cols = line.split('\t');
        let path = cols.next().unwrap_or("").trim();
        let cfg_str = cols.next().unwrap_or("").trim();
        let nums: Vec<i64> = cfg_str.split(',').filter_map(|v| v.trim().parse().ok()).collect();
        let [dpi, w, h, ox, oy] = nums[..] else { continue };
        let layout = UiLayout { width: w as u32, height: h as u32, dpi: dpi as u32 };
        let placement = Placement::new((ox as i32, oy as i32), layout);
        let key = (dpi as u32, w as u32, h as u32, ox as i32, oy as i32);

        let reader = readers.entry(key).or_insert_with(|| {
            let mut r = MarkerReader::with_icon_scale(placement.map_icon_scale(MapView::Full));
            if mode != "none" {
                let unit_px = layout.game().map_scale() * layout.d();
                let tpx = if mode == "synth" { synth_px(layout) } else { game_px(layout) };
                let t0 = Instant::now();
                let drawn = render_marker_labels(tpx, unit_px).expect("render marker labels");
                let r_ms = t0.elapsed().as_secs_f64() * 1000.0;
                let labels: Vec<DrawnLabel> = drawn
                    .into_iter()
                    .map(|d| DrawnLabel { text: d.text, width: d.width, height: d.height, rgba: d.rgba, point: d.point })
                    .collect();
                let t1 = Instant::now();
                let n = r.learn_labels(&placement, &labels);
                let l_ms = t1.elapsed().as_secs_f64() * 1000.0;
                render_ms.push(r_ms);
                learn_ms.push(l_ms);
                learned_counts.push((format!("{dpi}-{w}x{h}"), tpx, n, r_ms, l_ms));
            }
            r
        });

        let image = RgbImage::load_png(Path::new(path)).expect("frame");
        let frame = FrameView::rgb(&image.data, image.width, image.height);
        let rect = MapView::Full.frame_rect(Placement::VIRTUAL_ORIGIN);
        let (sx, sy, sw, sh) = placement.map_source(MapView::Full, rect, (image.width, image.height));
        let remapped = placement.map_remap(MapView::Full, &frame.sub(sx, sy, sw as u32, sh as u32), rect);
        let found = reader.read_among(&remapped.view(), &t, &[]);

        let (vx, vy) = Placement::VIRTUAL_ORIGIN;
        let sim = placement.map_similarity(MapView::Full);
        let preds: Vec<(String, f64, f64)> = found
            .iter()
            .map(|m| {
                let (fx, fy) = sim.to_client((m.frame.0 - f64::from(vx), m.frame.1 - f64::from(vy)));
                (m.label.clone().unwrap_or_else(|| "-".into()), fx + f64::from(placement.origin.0), fy + f64::from(placement.origin.1))
            })
            .collect();

        let cfg_name = format!("{dpi:3}-{w}x{h}");
        let st = stats.entry(cfg_name).or_default();
        if let Some(items) = truth_map.get(path).and_then(|v| v.as_array()) {
            for item in items {
                let lab = item[0].as_str().unwrap();
                if lab == "D0" {
                    continue;
                }
                let (gx, gy) = (item[1].as_f64().unwrap(), item[2].as_f64().unwrap());
                st[0] += 1;
                let best = preds
                    .iter()
                    .map(|(pl, px, py)| ((px - gx).hypot(py - gy), pl.as_str()))
                    .filter(|&(d, _)| d <= 15.0)
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                match best {
                    None => st[6] += 1,
                    Some((_, pl)) if pl == lab => st[1] += 1,
                    Some((_, "-")) => st[5] += 1,
                    Some((_, pl)) if pl.starts_with('?') => {
                        if &pl[1..] == &lab[1..] {
                            st[3] += 1;
                        } else {
                            st[4] += 1;
                        }
                    }
                    Some((_, pl)) => {
                        st[2] += 1;
                        *wrong_examples.entry(format!("{lab}->{pl}")).or_default() += 1;
                    }
                }
            }
        }
    }

    let mut tot = [0usize; 7];
    println!("mode={mode}");
    for (cfg, s) in &stats {
        for i in 0..7 {
            tot[i] += s[i];
        }
        println!("  {cfg:14}: right={:3}/{} ({:5.1}%)  wrong={:2}  ?_ok={:3}  ?_bad={:2}  dash={:2}  miss={:2}", s[1], s[0], 100.0 * s[1] as f64 / s[0] as f64, s[2], s[3], s[4], s[5], s[6]);
    }
    println!(
        "  TOTAL         : right={:4}/{} ({:5.1}%)  wrong={:3} ({:4.1}%)  ?_ok={:3}  ?_bad={:2}  dash={:2}  miss={:2}",
        tot[1],
        tot[0],
        100.0 * tot[1] as f64 / tot[0] as f64,
        tot[2],
        100.0 * tot[2] as f64 / tot[0] as f64,
        tot[3],
        tot[4],
        tot[5],
        tot[6]
    );
    if !learned_counts.is_empty() {
        let r_avg = render_ms.iter().sum::<f64>() / render_ms.len() as f64;
        let l_avg = learn_ms.iter().sum::<f64>() / learn_ms.len() as f64;
        println!("  timing (9 cfgs): render avg {r_avg:.1} ms, learn_labels avg {l_avg:.1} ms");
        for (c, px, n, rm, lm) in &learned_counts {
            println!("    {c:14} text_px={px:4.1} -> learned={n:2}  render={rm:4.1}ms  learn={lm:4.1}ms");
        }
    }
    let mut top: Vec<_> = wrong_examples.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1));
    println!("  top wrong: {:?}", &top[..top.len().min(12)]);
}
