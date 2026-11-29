//! Development: the Ping icon looked for along the whole band under the full map
//! (`CueReader::find_ping`), on loose screenshots of the client area alone or on every frame of
//! recorded sessions. One line per frame: file, client, dpi, the Ping score where the rules put it,
//! the best band score and its offset, the marker hints' best band scores and offsets, the time
//! the band search took (ms).
//!   cargo run --release -p mtc-vision --example cue_row -- png <dpi> <png> [...]
//!   cargo run --release -p mtc-vision --example cue_row -- session <id> [...]
use std::time::Instant;

use mtc_dataset::image::RgbImage;
use mtc_dataset::sessions;
use mtc_vision::FrameView;
use mtc_vision::layout::{UiLayout, picture_shift, shift_probes};
use mtc_vision::map::CueReader;

fn line(name: &str, layout: &UiLayout, view: &FrameView, origin: (i32, i32)) {
    let mut reader = CueReader::with_layout(layout);
    let views = std::slice::from_ref(view);
    let here = reader.read_views(views, origin).ping_score;
    let t = Instant::now();
    let found = reader.find_ping(views, origin);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    let (score, (dx, dy)) = found.unwrap_or((-1.0, (0, 0)));
    let hints = reader.hint_offsets(views, origin).map_or(String::from(",,,,,"), |[a, r]| format!("{:.3},{},{},{:.3},{},{}", a.0, a.1, a.2, r.0, r.1, r.2));
    // The marker hints' scores where they are read, with the row moved to where the band found
    // the icon when that was not at its rule.
    if score >= 0.7 {
        reader.set_hint_shift((dx, dy));
    }
    let (add, remove) = reader.hint_scores(views, origin);
    println!("{name},{}x{},{},{here:.3},{score:.3},{dx},{dy},{hints},{add:.3},{remove:.3},{ms:.1}", layout.width, layout.height, layout.dpi);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    println!("file,client,dpi,ping_here,band_score,band_dx,band_dy,add_score,add_dx,add_dy,remove_score,remove_dx,remove_dy,add_here,remove_here,ms");
    match args.first().map(String::as_str) {
        Some("png") => {
            let dpi: u32 = args[1].parse().expect("dpi");
            for path in &args[2..] {
                let image = RgbImage::load_png(std::path::Path::new(path)).expect("frame");
                let view = FrameView::rgb(&image.data, image.width, image.height);
                let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
                line(&name, &UiLayout { width: image.width, height: image.height, dpi }, &view, (0, 0));
            }
        }
        Some("session") => {
            let all = sessions().expect("sessions");
            for id in &args[1..] {
                let session = all.iter().find(|s| &s.info.id == id).expect("session");
                for meta in &session.frames {
                    let g = &meta.geometry;
                    let (cw, ch) = (g.client.width as u32, g.client.height as u32);
                    let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
                    let view = FrameView::rgb(&image.data, image.width, image.height);
                    let c = g.client_in_frame();
                    let shift = if image.width > cw {
                        let [(bx, by, bw, bh), (rx, ry, rw, rh)] = shift_probes((image.width, image.height));
                        picture_shift(&view.sub(bx, by, bw, bh), &view.sub(rx, ry, rw, rh)).unwrap_or((0, 0))
                    } else {
                        (0, 0)
                    };
                    line(&format!("{id}/{}", meta.file), &UiLayout { width: cw, height: ch, dpi: g.dpi }, &view, (c.x - shift.0, c.y - shift.1));
                }
            }
        }
        _ => panic!("png <dpi> <png>... | session <id>..."),
    }
}
