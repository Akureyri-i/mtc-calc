//! Development: where a readout with labels in another language sits on a problem report rebuilt
//! as a session (`report_session`): the bottom group mapped as the HUD maps it, the English search
//! tried, then every label x along the strip decoded (`probe_lines`); the best place and a crop of
//! the label rows around it saved to look at and to cut templates from.
//!   cargo run --release -p mtc-vision --example foreign_labels -- <out dir> <session> [...]
use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::layout::{Placement, UiLayout, remap};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = std::path::Path::new(&args[0]);
    std::fs::create_dir_all(out).expect("out dir");
    for id in &args[1..] {
        let session = Session::open(datasets_dir().join("raw").join(id)).expect("session");
        let meta = &session.frames[0];
        let image = RgbImage::load_png(&session.frame_path(meta)).expect("frame");
        let view = FrameView::rgb(&image.data, image.width, image.height);
        let c = meta.geometry.client_in_frame();
        let layout = UiLayout { width: c.width as u32, height: c.height as u32, dpi: meta.geometry.dpi };
        let placement = Placement::new((c.x, c.y), layout);
        let origin = placement.bottom_origin();
        let rect = AimReader::whole_region(origin);
        let mapped = (!placement.is_reference()).then(|| {
            let (vx, vy) = Placement::VIRTUAL_ORIGIN;
            remap(&view, placement.origin, &layout.bottom(), (rect.0 - vx, rect.1 - vy, rect.2, rect.3), Placement::VIRTUAL_ORIGIN)
        });
        let v = mapped.as_ref().map_or(view, |r| r.view());
        let mut reader = AimReader::with_scale(layout.readout_text());
        reader.set_shadow_offsets(layout.readout_shadow());
        let english = (reader.read(&v, origin), reader.read(&v, origin));
        let mut best: Option<(u32, i32, i32, String, String)> = None;
        for dy in -3..=3 {
            for x in origin.0 + 396..origin.0 + 1604 {
                let y = origin.1 + 1221 + dy;
                if let Some((e, a, cost)) = reader.probe_lines(&v, origin, x, y)
                    && best.as_ref().is_none_or(|b| cost < b.0)
                {
                    best = Some((cost, x, y, e, a));
                }
            }
        }
        let shown = |r: &AimResult| match r {
            AimResult::Read(r) => format!("{} / {}", r.elevation_text, r.azimuth_text),
            AimResult::Unreadable { .. } => "unreadable".into(),
            AimResult::Absent => "absent".into(),
        };
        println!("{id}: English search {} then {}; best decode {:?}; scale {:?}", shown(&english.0), shown(&english.1), best, layout.readout_text());
        {
            let (x0, y0, w, h) = rect;
            let mut crop = RgbImage::new(w as u32, h as u32);
            for yy in 0..h {
                for xx in 0..w {
                    let p = if v.covers(x0 + xx, y0 + yy, 1, 1) { v.px(x0 + xx, y0 + yy) } else { [255, 0, 255] };
                    let i = ((yy * w + xx) * 3) as usize;
                    crop.data[i..i + 3].copy_from_slice(&p);
                }
            }
            crop.save_png(&out.join(format!("{id}-whole.png"))).expect("save");
            println!("  whole region {rect:?}, origin {origin:?}");
        }
        if let Some((_, x, y, _, _)) = best {
            let (cx, cy, w, h) = (x - 40, y - 12, 200, 80);
            let mut crop = RgbImage::new(w as u32, h as u32);
            for yy in 0..h {
                for xx in 0..w {
                    let p = if v.covers(cx + xx, cy + yy, 1, 1) { v.px(cx + xx, cy + yy) } else { [255, 0, 255] };
                    let i = ((yy * w + xx) * 3) as usize;
                    crop.data[i..i + 3].copy_from_slice(&p);
                }
            }
            crop.scale_nearest(4).save_png(&out.join(format!("{id}.png"))).expect("save");
        }
    }
}
