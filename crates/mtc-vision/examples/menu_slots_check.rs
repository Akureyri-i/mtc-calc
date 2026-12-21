//! Development: the gunner's loading menu's card count against the shell slots of the bar on the
//! same frame, over every recorded frame: whether a bar's slot count can stand for its menu's.
//! Where they differ, the menu checked against the bar's count (`checked_menu`), with each card's
//! line shares; where they agree on at most two cards, whether the check without the count drops
//! it. `MTC_SESSIONS`: only these sessions (comma-separated ids).
//!   cargo run --release -p mtc-vision --example menu_slots_check
use std::collections::BTreeMap;

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, raw_dir, sessions};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::bar::BarReader;
use mtc_vision::loading::{MenuSeat, checked_menu, menu_line_shares, read_menu};

fn main() {
    let mut aim = AimReader::new();
    let bar = BarReader::new();
    // (cards, shell slots, cells) -> frames
    let mut pairs: BTreeMap<(usize, usize, usize), usize> = BTreeMap::new();
    let mut no_bar = 0;
    // Menus read with their bar's count, of at most two cards: (read, dropped with the count unknown).
    let (mut narrow, mut two_more) = (0, 0);
    let only = std::env::var("MTC_SESSIONS").ok();
    for info in sessions().expect("sessions") {
        let id = info.info.id.clone();
        if only.as_deref().is_some_and(|o| !o.split(',').any(|s| s == id)) {
            continue;
        }
        let Ok(session) = Session::open(raw_dir().join(&id)) else { continue };
        let mut shown: BTreeMap<(usize, usize, usize), usize> = BTreeMap::new();
        for meta in &session.frames {
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let o = meta.geometry.client_in_frame();
            let origin = (o.x, o.y);
            let Some(menu) = read_menu(&view, origin).filter(|m| m.seat == MenuSeat::Gunner) else { continue };
            let label_x = match aim.read(&view, origin) {
                AimResult::Read(r) => Some(r.anchor_x),
                AimResult::Unreadable { anchor_x, .. } => Some(anchor_x),
                AimResult::Absent => None,
            };
            let Some(layout) = label_x.and_then(|x| bar.layout(&view, origin, x)) else {
                no_bar += 1;
                continue;
            };
            let key = (menu.cards.len(), layout.shell_slots, layout.cells);
            *pairs.entry(key).or_default() += 1;
            *shown.entry(key).or_default() += 1;
            if menu.cards.len() == layout.shell_slots && menu.cards.len() + 2 <= 4 {
                narrow += 1;
                if checked_menu(&view, origin, Some(menu.clone()), None).is_none() {
                    two_more += 1;
                    println!("TWO MORE {id},{},cards {}", meta.file, menu.cards.len());
                }
            }
            if menu.cards.len() != layout.shell_slots {
                let again = checked_menu(&view, origin, Some(menu.clone()), Some(layout.shell_slots)).map(|m| m.cards.iter().map(|c| c.charge).collect::<Vec<_>>());
                let shares: Vec<String> = menu_line_shares(&view, origin, menu.shift, layout.shell_slots).iter().map(|s| format!("{:.2}/{:.2} {:.2}/{:.2}", s[0], s[1], s[2], s[3])).collect();
                println!("DIFFER {id},{},cards {},slots {} of {} -> {again:?} [{}]", meta.file, menu.cards.len(), layout.shell_slots, layout.cells, shares.join(", "));
            }
        }
        if !shown.is_empty() {
            println!("{id}: {shown:?}");
        }
    }
    println!("all (cards, shell slots, cells): {pairs:?}");
    println!("menu frames without a bar read: {no_bar}");
    println!("menus of at most two cards as many as the bar's slots: {narrow}, dropped with the count unknown: {two_more}");
}
