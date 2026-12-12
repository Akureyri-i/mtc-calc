//! Interface states no recording shows, on composite test frames laid over recorded ones
//! (`tools/vision/make_seat_composites.py`; on the development machine only).

use mtc_dataset::image::RgbImage;
use mtc_vision::FrameView;
use mtc_vision::game_ui::SeatColumn;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::loading::{read_weapon_label, read_weapon_label_among};
use mtc_vision::seats::{SeatKind, SeatReader};
use mtc_vision::text::TextReader;

/// The composite `name`, `None` where it is not.
fn frame(name: &str) -> Option<RgbImage> {
    let path = mtc_dataset::raw_dir().parent()?.join("dump/ui/frames").join(format!("{name}.png"));
    if !path.is_file() {
        eprintln!("skipped: {name} is not on this machine");
        return None;
    }
    Some(RgbImage::load_png(&path).expect("composite frame"))
}

fn seats(image: &RgbImage) -> Vec<(SeatKind, bool)> {
    let view = FrameView::rgb(&image.data, image.width, image.height);
    let menu = SeatReader::new().read(&view, &Placement::new((0, 34), UiLayout::REFERENCE), &SeatColumn::ALL);
    menu.map_or_else(Vec::new, |m| m.rows.iter().map(|r| (r.kind, r.taken)).collect())
}

/// Occupants at 2, 5 and 30 % health and one knocked out still take their seats.
#[test]
fn seats_of_dying_crew_are_taken() {
    use SeatKind::*;
    for ground in ["sand", "grass", "snow", "thermal"] {
        let Some(image) = frame(&format!("seats-dying-{ground}")) else { return };
        assert_eq!(seats(&image), [(Driver, true), (Gunner, true), (Commander, true), (Loader, true), (Passenger, false)], "{ground}");
    }
}

#[test]
fn the_rarer_seat_icons_are_told() {
    use SeatKind::*;
    for ground in ["sand", "grass", "snow", "thermal"] {
        let Some(image) = frame(&format!("seats-kinds-{ground}")) else { return };
        let want = [(Driver, false), (Gunner, false), (Commander, false), (Loader, false), (BowGunner, true), (AaGunner, true), (BowGunner, false), (AaGunner, false)];
        assert_eq!(seats(&image), want, "{ground}");
    }
}

/// The loader's name bar saying the ready rack is empty (red) names no weapon, where the frame it
/// was laid over names its weapon.
#[test]
fn an_empty_ready_rack_is_no_weapon_name() {
    let Some(image) = frame("frame-rack-empty") else { return };
    let view = FrameView::rgb(&image.data, image.width, image.height);
    let before = RgbImage::load_png(&mtc_dataset::raw_dir().join("20261123-190533/frames/000140049.png")).expect("recorded frame");
    let root = mtc_dataset::datasets_dir().parent().expect("repository").join("reference/wiki/production-1.0.0/20261117/shells.json");
    let labels = mtc_ammo::AmmoData::from_json(&std::fs::read_to_string(root).expect("ammo data snapshot")).expect("parse").label_texts();
    let (reader, origin) = (TextReader::new(), (0, 34));
    assert_eq!(read_weapon_label_among(&view, origin, &reader, &labels), None);
    assert_eq!(read_weapon_label(&view, origin, &reader), None);
    let before = FrameView::rgb(&before.data, before.width, before.height);
    assert_eq!(read_weapon_label_among(&before, origin, &reader, &labels).as_deref(), Some("155 mm M185"));
}


/// The same countdown bar moving ammo between racks is told by its X key from a loading, and from
/// the quick-reload window's E (`tools/vision/make_loadbar_composites.py`).
#[test]
fn moving_ammo_is_told_from_a_loading() {
    use mtc_vision::loading::{COUNTDOWN_BOX, CountdownKey, countdown_key, countdown_shown_in};
    for ground in ["sand", "grass", "snow"] {
        for (bar, key) in [("moving-0.05", Some(CountdownKey::Move)), ("moving-0.45", Some(CountdownKey::Move)), ("moving-0.95", Some(CountdownKey::Move)), ("loading-0.45", None), ("quick-0.30", Some(CountdownKey::QuickReload))] {
            let Some(image) = frame(&format!("loadbar-{bar}-{ground}")) else { return };
            let view = FrameView::rgb(&image.data, image.width, image.height);
            assert!(countdown_shown_in(&view, (0, 34), &COUNTDOWN_BOX), "{bar} on {ground}: the bar");
            assert_eq!(countdown_key(&view, (0, 34), &COUNTDOWN_BOX), key, "{bar} on {ground}");
        }
    }
}
