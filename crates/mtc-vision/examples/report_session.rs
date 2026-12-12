//! Development: a problem report's screenshots put back where they were taken, as a recording the
//! HUD replays (`mtc-hud --replay`, the regression's sessions). The report's `places.json` gives
//! the frame, the client in it and every screenshot's rectangle. A report made before it existed is
//! placed from its summary (client size and display scaling, the client taken at the frame's
//! top-left) and `--rows N` (the rows the bottom group had been moved when the screenshots were
//! taken, its `bottom_shift`): the rectangles are worked out as that version took them, and each
//! picture must fit its rectangle (clipped only at the frame's bottom or right).
//!   cargo run --release -p mtc-vision --example report_session -- <report dir> <session id> [--rows N] [--seconds S]
use std::path::{Path, PathBuf};

use mtc_dataset::raw_dir;
use mtc_dataset::image::RgbImage;
use mtc_vision::aim::AimReader;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::map::CueReader;

/// Pixels a picture may differ from its rectangle by.
const SLACK: i32 = 2;

/// A screenshot and its rectangle (x, y, width, height) in the frame.
struct Shot {
    name: String,
    rect: (i32, i32, i32, i32),
}

struct Places {
    frame: (u32, u32),
    client: (i32, i32, u32, u32),
    dpi: u32,
    shots: Vec<Shot>,
}

fn from_places(dir: &Path) -> Option<Places> {
    let text = std::fs::read_to_string(dir.join("places.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).expect("places.json");
    let n = |v: &serde_json::Value| v.as_i64().expect("number");
    let frame = (n(&v["frame"][0]) as u32, n(&v["frame"][1]) as u32);
    let c = &v["client"];
    let client = (n(&c[0]) as i32, n(&c[1]) as i32, n(&c[2]) as u32, n(&c[3]) as u32);
    let shots = v["shots"]
        .as_object()
        .expect("shots")
        .iter()
        .map(|(name, r)| Shot { name: name.clone(), rect: (n(&r[0]) as i32, n(&r[1]) as i32, n(&r[2]) as i32, n(&r[3]) as i32) })
        .collect();
    Some(Places { frame, client, dpi: n(&v["dpi"]) as u32, shots })
}

/// An older report: the client and scaling from its summary, the rectangles as that version took
/// them with the bottom group moved `rows`.
fn inferred(dir: &Path, rows: i32) -> Places {
    let summary = std::fs::read_to_string(dir.join("report.txt")).expect("report.txt");
    let line = summary.lines().find(|l| l.starts_with("Window client ")).expect("client line");
    let size = line.trim_start_matches("Window client ").split(',').next().expect("size");
    let (w, h) = size.split_once('x').expect("WxH");
    let (w, h): (u32, u32) = (w.trim().parse().expect("width"), h.trim().parse().expect("height"));
    let pct: u32 = line.split("display scaling ").nth(1).and_then(|s| s.split('%').next()).and_then(|s| s.parse().ok()).expect("scaling");
    let layout = UiLayout { width: w, height: h, dpi: pct * 96 / 100 };
    let placement = Placement::new((0, 0), layout).bottom_moved((0, rows));
    let size = (w, h);
    let bottom = placement.bottom_origin();
    let (lx, ly, lw, lh) = mtc_vision::loading::LOADING_REGION;
    let mut shots = vec![
        Shot { name: "readout".into(), rect: placement.bottom_source(AimReader::whole_region(bottom), size) },
        Shot { name: "loading".into(), rect: placement.bottom_source((lx + bottom.0, ly + bottom.1, lw, lh), size) },
    ];
    // The reports' pictures of the corner: reports made before the menu was read column by column
    // hold the 900 x 468 px (reference) corner, cut at the frame's edges.
    let s = layout.hud_scale();
    let top = f64::from(h) - 468.0 * s;
    shots.push(Shot { name: "seats".into(), rect: (0, top.floor() as i32 - 1, (900.0 * s).ceil() as i32 + 1, h as i32 - top.floor() as i32 + 1) });
    let cues = CueReader::for_placement(&Placement::new((0, 0), layout));
    let [_, m_key, ..] = cues.regions((0, 0));
    shots.push(Shot { name: "map-hints".into(), rect: cues.ping_band((0, 0)) });
    shots.push(Shot { name: "m-key".into(), rect: m_key });
    Places { frame: size, client: (0, 0, w, h), dpi: layout.dpi, shots }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(&args[0]);
    let id = &args[1];
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(|v| v.parse::<f64>().expect("number"));
    let places = from_places(&dir).unwrap_or_else(|| inferred(&dir, flag("--rows").unwrap_or(0.0) as i32));
    let seconds = flag("--seconds").unwrap_or(12.0);
    let (fw, fh) = places.frame;
    let mut canvas = RgbImage::new(fw, fh);
    for shot in &places.shots {
        let path = dir.join(format!("{}.png", shot.name));
        let Ok(image) = RgbImage::load_png(&path) else {
            println!("{}: no picture", shot.name);
            continue;
        };
        // Placed from the summary, a rectangle can be a pixel or two off the one taken (the
        // client's place in the frame rounds them), or the picture shorter (cut at the frame's
        // bottom, which may lie below the client's); the picture goes at the rectangle's corner,
        // cut at the canvas's edges.
        let (x, y, w, h) = shot.rect;
        let fits = |p: u32, r: i32| (p as i32 - r).abs() <= SLACK;
        if !fits(image.width, w) || !(fits(image.height, h) || (image.height as i32) < h) {
            println!("{}: picture {}x{} does not fit the rectangle {:?}: left out", shot.name, image.width, image.height, shot.rect);
            continue;
        }
        let (x0, y0) = (x.max(0), y.max(0));
        let (cw, ch) = ((x0 + image.width as i32).min(fw as i32) - x0, (y0 + image.height as i32).min(fh as i32) - y0);
        for row in 0..ch as u32 {
            let src = (row * image.width * 3) as usize;
            let dst = (((y0 as u32 + row) * fw + x0 as u32) * 3) as usize;
            canvas.data[dst..dst + (cw * 3) as usize].copy_from_slice(&image.data[src..src + (cw * 3) as usize]);
        }
        println!("{}: at {:?}", shot.name, (x0, y0, cw, ch));
    }
    let out = raw_dir().join(id);
    std::fs::create_dir_all(out.join("frames")).expect("session folder");
    canvas.save_png(&out.join("frames").join("report.png")).expect("save");
    let (cx, cy, cw, ch) = places.client;
    let geometry = serde_json::json!({
        "frame": { "x": 0, "y": 0, "width": fw, "height": fh },
        "client": { "x": cx, "y": cy, "width": cw, "height": ch },
        "dpi": places.dpi,
    });
    let session = serde_json::json!({
        "id": id,
        "started_at": "2026-12-06T00:00:00+08:00",
        "recorder_version": format!("problem report {} put back together", dir.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()),
        "geometry": geometry,
    });
    std::fs::write(out.join("session.json"), serde_json::to_string_pretty(&session).expect("json") + "\n").expect("session.json");
    // The one picture, five times a second: what the HUD settles over several seconds settles.
    let frames = (seconds * 5.0) as u64;
    let lines: Vec<String> = (1..=frames)
        .map(|k| {
            serde_json::json!({
                "file": "frames/report.png",
                "t_ms": k * 200,
                "unix_ms": 0,
                "reason": "periodic",
                "mark": null,
                "width": fw,
                "height": fh,
                "geometry": geometry,
                "cursor": null,
                "roblox_foreground": true,
            })
            .to_string()
        })
        .collect();
    std::fs::write(out.join("frames.jsonl"), lines.join("\n") + "\n").expect("frames.jsonl");
    println!("{}: {frames} frames of one {fw}x{fh} picture", out.display());
}
