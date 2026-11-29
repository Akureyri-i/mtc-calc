//! What the loading pipeline reads on every frame of a recording around shots: the menu, the
//! gunner's lit slot, the countdown and its progress, with the F and number-key presses the
//! recorder logged. For checking how the game shows a shot (fired at once, a reload keyed at once).
//!
//! `cargo run --release -p mtc-vision --example fire_timeline -- <session> [<from s> <to s>]`

use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::bar::BarReader;
use mtc_vision::loading::{COUNTDOWN_BOX, LOADING_REGION, countdown_progress_in, countdown_shown_in, gunner_bar_highlight, read_menu};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let id = args.first().expect("session id");
    let from = args.get(1).and_then(|v| v.parse::<f64>().ok()).map_or(0, |s| (s * 1000.0) as u64);
    let to = args.get(2).and_then(|v| v.parse::<f64>().ok()).map_or(u64::MAX, |s| (s * 1000.0) as u64);
    let session = mtc_dataset::Session::open(mtc_dataset::datasets_dir().join("raw").join(id)).expect("session");
    let mut metas: Vec<_> = session.frames.to_vec();
    metas.sort_by_key(|m| m.t_ms);
    let keys: Vec<(u64, char)> = session
        .keys()
        .into_iter()
        .filter(|(_, k)| k.down)
        .map(|(t, k)| (t, char::from_u32(u32::from(k.vk)).filter(char::is_ascii_alphanumeric).unwrap_or('?')))
        .collect();
    let mut aim = AimReader::new();
    let bar = BarReader::new();
    let mut label_x = None;
    let mut last_t = 0;
    for m in metas.iter().filter(|m| (from..=to).contains(&m.t_ms)) {
        let image = mtc_dataset::image::RgbImage::load_png(&session.frame_path(m)).expect("frame");
        let full = FrameView::rgb(&image.data, image.width, image.height);
        let o = m.geometry.client_in_frame();
        let origin = (o.x, o.y);
        let (rx, ry, rw, rh) = LOADING_REGION;
        let view = full.sub(origin.0 + rx, origin.1 + ry, rw as u32, rh as u32);
        label_x = match aim.read(&full, origin) {
            AimResult::Read(r) => Some(r.label_x),
            AimResult::Unreadable { label_x, .. } => Some(label_x),
            AimResult::Absent => label_x,
        };
        let menu = read_menu(&view, origin);
        let layout = label_x.and_then(|x| bar.layout(&view, origin, x));
        let lit = layout.as_ref().map(|l| gunner_bar_highlight(&view, origin, l));
        let shown = countdown_shown_in(&view, origin, &COUNTDOWN_BOX);
        let progress = countdown_progress_in(&view, origin, &COUNTDOWN_BOX);
        let pressed: String = keys.iter().filter(|(t, _)| *t > last_t && *t <= m.t_ms).map(|(t, c)| format!(" {c}@{t}")).collect();
        last_t = m.t_ms;
        println!(
            "{:7} menu {:7} lit {:8} countdown {:5} progress {:>5}{pressed}",
            m.t_ms,
            menu.as_ref().map_or("-".to_owned(), |m| format!("{:?}", m.seat)),
            match lit {
                Some(Some(s)) => format!("slot {}", s + 1),
                Some(None) => "dark".to_owned(),
                None => "no bar".to_owned(),
            },
            shown,
            progress.map_or("-".to_owned(), |p| format!("{p:.2}")),
        );
    }
}
