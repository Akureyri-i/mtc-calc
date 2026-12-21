//! The game's interface settings on synthetic frames (`synth`): the "Action bar color", and the
//! bar folded to its headers outside the full map ("Keep action bar expanded while loading" off,
//! or the bar's collapse button), and the weapon's box in a column right of the bar ("Weapon
//! selection layout" at Vertical).
//!
//! For each colour, on every display configuration and backdrop of the synthetic set (fast by
//! default, `MTC_SYNTH_FULL=1` for all): the colour is measured on the gunner's open bar the way the
//! HUD does (`measure_action_color`, read with the default colour), set (`ui_color::set`), and the
//! bar, its lit slot, the weapon box and name, the slot's icon, bags and count, and the loading
//! menu's charges are read with it. A colour too near grey is not measured and nothing is read
//! wrong. Pure scenery and a notice pill must give no colour and no weapon box.

mod synth;

use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::bar::{BarLayout, BarReader};
use mtc_vision::count::CountReader;
use mtc_vision::layout::{Placement, Screen, UiLayout};
use mtc_vision::loading::{
    CardCharge, Charge, FOLDED_SHIFTS, FULL_MAP_WEAPON_SHIFT, LOADING_REGION, MenuSeat, ShellIcons, gunner_bar_bags, gunner_bar_highlight,
    COLUMN_BOX_WIDEST, COLUMN_GAP, COLUMN_REACH, measure_action_color, read_loader_bar, read_menu, read_weapon_box_among_on_screen, read_weapon_column_among_on_screen,
    weapon_box, weapon_column_box, weapon_column_box_beside_any,
};
use mtc_vision::text::TextReader;
use mtc_vision::ui_color;

use synth::gunner::{GunnerScene, SlotSpec, draw_gunner_scene, draw_notice_pill};
use synth::loading_menu::{CardSpec, LoadingMenuScene, draw_loader_bar, draw_loading_menu};
use synth::{AMBER, SpriteBank, active_backdrops, active_configs, resize_backdrop};

fn loading_view(raw: FrameView<'_>, placement: Placement, layout: UiLayout, bo: (i32, i32)) -> Option<mtc_vision::layout::Remapped> {
    let lrect = (bo.0 + LOADING_REGION.0, bo.1 + LOADING_REGION.1, LOADING_REGION.2, LOADING_REGION.3);
    let (lsx, lsy, lsw, lsh) = placement.bottom_source(lrect, (layout.width, layout.height));
    (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(lsx, lsy, lsw as u32, lsh as u32), lrect))
}

/// The loading region widened right to `right` (client x), as the HUD reads it back while it looks
/// for the weapon's column.
fn wide_view(raw: FrameView<'_>, placement: Placement, layout: UiLayout, bo: (i32, i32), right: i32) -> Option<mtc_vision::layout::Remapped> {
    let w = LOADING_REGION.2.max(right - LOADING_REGION.0);
    let lrect = (bo.0 + LOADING_REGION.0, bo.1 + LOADING_REGION.1, w, LOADING_REGION.3);
    let (lsx, lsy, lsw, lsh) = placement.bottom_source(lrect, (layout.width, layout.height));
    (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(lsx, lsy, lsw as u32, lsh as u32), lrect))
}

fn read_aim(raw: FrameView<'_>, placement: Placement, layout: UiLayout, bo: (i32, i32)) -> AimResult {
    let mut aim = AimReader::with_scale(layout.readout_text());
    aim.set_shadow_offsets(layout.readout_shadow());
    let rect = AimReader::whole_region(bo);
    let (sx, sy, sw, sh) = placement.bottom_source(rect, (layout.width, layout.height));
    let rem = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(sx, sy, sw as u32, sh as u32), rect));
    let view = rem.as_ref().map_or(raw, |r| r.view());
    let mut res = AimResult::Absent;
    for _ in 0..4 {
        res = aim.read(&view, bo);
        if matches!(res, AimResult::Read(_)) {
            break;
        }
    }
    res
}

const COLOURS: [(&str, [f64; 3]); 10] = [
    ("amber", AMBER),
    ("blue", [0.0, 86.0, 247.0]),
    ("green", [60.0, 200.0, 80.0]),
    ("red", [225.0, 50.0, 50.0]),
    ("purple", [150.0, 80.0, 230.0]),
    ("cyan", [40.0, 200.0, 230.0]),
    ("pink", [255.0, 105.0, 180.0]),
    ("orange", [255.0, 120.0, 0.0]),
    ("grey", [200.0, 200.0, 200.0]),
    ("white", [255.0, 255.0, 255.0]),
];

#[derive(Default)]
struct Tally {
    scenes: usize,
    measured: usize,
    bar: usize,
    lit: usize,
    wbox: usize,
    wname: usize,
    icon: usize,
    bags: usize,
    count: usize,
    charges: usize,
    wrong: usize,
    fp: usize,
}

#[test]
fn action_bar_colours() {
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else {
        eprintln!("skipped: backdrops or reference icons not present");
        return;
    };
    let icons = ShellIcons::new();
    let weapons: Vec<String> = ["155 mm M284", "155 mm M185", "152.4 mm 2A64", "152 mm 2A33", "203mm 2A44", "155 mm L62"].map(String::from).to_vec();
    let kinds = ["TIME FUZE", "HE", "PROXIMITY FUZE", "SMOKE"];
    let slots = [
        SlotSpec { icon: "time-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "he", bags: 1, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "proximity-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "smoke-shell", bags: 2, keyed_r: false, count: 13, suffix: Some("/12") },
    ];
    let cards = [
        CardSpec { icon: "time-fuze", name: "M107 High...", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
        CardSpec { icon: "he", name: "M107", velocity_ms: 563, bags: 2, selected_charge: Some(1), count: 14 },
        CardSpec { icon: "proximity-fuze", name: "M107 High...", velocity_ms: 377, bags: 1, selected_charge: Some(0), count: 14 },
        CardSpec { icon: "smoke-shell", name: "M110", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
    ];
    let want_charges = [Charge::High, Charge::Medium, Charge::Low, Charge::High];
    let mut details = Vec::new();
    let mut tallies = Vec::new();

    // `MTC_SYNTH_COLOURS`: only these colours (comma-separated names), for a targeted rerun.
    let only = std::env::var("MTC_SYNTH_COLOURS").ok();
    for (name, primary) in COLOURS.into_iter().filter(|(n, _)| only.as_deref().is_none_or(|o| o.split(',').any(|x| x == *n))) {
        let rgb = primary.map(|c| c as u8);
        let usable = ui_color::usable(rgb);
        let mut t = Tally::default();
        for (ci, cfg) in active_configs().iter().enumerate() {
            let layout = cfg.layout;
            let placement = Placement::new((0, 0), layout);
            let bo = placement.bottom_origin();
            let text_reader = TextReader::for_layout(&layout, 1.0);
            let bar_reader = BarReader::with_text(&text_reader);
            let count_reader = CountReader::for_layout(&layout, 1.0);
            for (bi, bd) in backdrops.iter().enumerate() {
                t.scenes += 1;
                let weapon = weapons[(ci + bi) % weapons.len()].as_str();
                let sel = (ci + bi) % slots.len();
                let base = resize_backdrop(&bd.image, layout.width, layout.height);
                let mut buf = base.clone();
                let mut scene = GunnerScene::standard(weapon, "+14.55", "045.95", &slots, sel);
                scene.primary = primary;
                draw_gunner_scene(&mut buf, layout, sprites, &scene);
                let raw = FrameView::rgb(&buf, layout.width, layout.height);
                let screen = Screen { view: raw, placement };
                let lrem = loading_view(raw, placement, layout, bo);
                let lview = lrem.as_ref().map_or(raw, |r| r.view());
                let at = format!("{name} {} {}", cfg.name, bd.id());

                // Measured as the HUD does before it knows the colour.
                ui_color::set(None);
                let AimResult::Read(reading) = read_aim(raw, placement, layout, bo) else {
                    details.push(format!("AIM MISS {at}"));
                    continue;
                };
                let measured = BarReader::with_text(&text_reader).layout(&lview, bo, reading.anchor_x).and_then(|l| measure_action_color(&lview, bo, &l));
                match measured {
                    Some(m) if usable && (0..3).all(|k| (i32::from(m[k]) - primary[k] as i32).abs() <= 24) => t.measured += 1,
                    None if !usable => t.measured += 1,
                    other => {
                        if other.is_some() {
                            t.wrong += 1;
                        }
                        details.push(format!("COLOUR{} {at}: measured {other:?}", if other.is_some() { " WRONG" } else { "" }));
                    }
                }
                ui_color::set(measured);

                if let Some(bl) = bar_reader.layout(&lview, bo, reading.anchor_x) {
                    if (bl.cells, bl.shell_slots) == (5, 4) {
                        t.bar += 1;
                    } else {
                        t.wrong += 1;
                        details.push(format!("BAR WRONG {at}: {bl:?}"));
                    }
                    match gunner_bar_highlight(&lview, bo, &bl) {
                        Some(s) if s == sel => t.lit += 1,
                        Some(s) => {
                            t.wrong += 1;
                            details.push(format!("LIT WRONG {at}: {s} for {sel}"));
                        }
                        None => details.push(format!("LIT MISS {at}")),
                    }
                    let want = mtc_vision::loading::icon_kind(slots[sel].icon);
                    if icons.read_among(&lview, bo, &bl, sel, Some(&kinds)).map(|m| m.kind) == Some(want) {
                        t.icon += 1;
                    } else {
                        details.push(format!("ICON MISS {at}"));
                    }
                    let bags = gunner_bar_bags(&lview, bo, &bl, sel);
                    if bags == slots[sel].bags {
                        t.bags += 1;
                    } else {
                        details.push(format!("BAGS {at}: {bags}"));
                    }
                    match count_reader.read(&lview, bo, &bl, sel).map(|c| c.value) {
                        Some(13) => t.count += 1,
                        Some(v) => {
                            t.wrong += 1;
                            details.push(format!("COUNT WRONG {at}: {v}"));
                        }
                        None => details.push(format!("COUNT MISS {at}")),
                    }
                } else {
                    details.push(format!("BAR NONE {at}"));
                }
                if weapon_box(&lview, bo).is_some() {
                    t.wbox += 1;
                } else {
                    details.push(format!("WBOX MISS {at}"));
                }
                match read_weapon_box_among_on_screen(&lview, Some(&screen), bo, &text_reader, &weapons) {
                    Some(w) if w == weapon => t.wname += 1,
                    Some(w) => {
                        t.wrong += 1;
                        details.push(format!("WNAME WRONG {at}: {w}"));
                    }
                    None => details.push(format!("WNAME MISS {at}")),
                }

                // The loading menu in the colour.
                let mut mbuf = base.clone();
                draw_loading_menu(&mut mbuf, layout, sprites, &LoadingMenuScene { cards: &cards, shift_y: 0.0, hover_card: None, loader_weapon: None, primary });
                let mraw = FrameView::rgb(&mbuf, layout.width, layout.height);
                let mrem = loading_view(mraw, placement, layout, bo);
                let mview = mrem.as_ref().map_or(mraw, |r| r.view());
                let got: Vec<CardCharge> = mtc_vision::loading::checked_menu(&mview, bo, read_menu(&mview, bo), Some(4)).map(|m| m.cards.iter().map(|c| c.charge).collect()).unwrap_or_default();
                if got.len() == 4 && got.iter().zip(want_charges).all(|(&g, w)| g == CardCharge::Selected(w)) {
                    t.charges += 1;
                } else {
                    let bad = got.iter().zip(want_charges).any(|(&g, w)| matches!(g, CardCharge::Selected(c) if c != w));
                    if bad {
                        t.wrong += 1;
                    }
                    details.push(format!("CHARGES{} {at}: {got:?}", if bad { " WRONG" } else { "" }));
                }

                // With the colour set: no colour, weapon box or charge from scenery or a notice pill.
                let braw = FrameView::rgb(&base, layout.width, layout.height);
                let brem = loading_view(braw, placement, layout, bo);
                let bview = brem.as_ref().map_or(braw, |r| r.view());
                let dummy = BarLayout { cells: 5, shell_slots: 4, first_cell_x: bo.0 + 1007 };
                // The strip's colour as the HUD takes it for a folded bar: the action-bar colour itself.
                let (fb, fc, fm) = (weapon_box(&bview, bo).is_some(), measure_action_color(&bview, bo, &dummy).filter(|&c| ui_color::is_action_fill(c)), mtc_vision::loading::checked_menu(&bview, bo, read_menu(&bview, bo), None).is_some());
                if fb || fc.is_some() || fm {
                    t.fp += 1;
                    details.push(format!("FP SCENERY {at}: box {fb}, colour {fc:?}, menu {fm}"));
                }
                let mut nbuf = base.clone();
                draw_notice_pill(&mut nbuf, layout, "Squadmate Brienty pinged a vehicle");
                let nraw = FrameView::rgb(&nbuf, layout.width, layout.height);
                let nrem = loading_view(nraw, placement, layout, bo);
                let nview = nrem.as_ref().map_or(nraw, |r| r.view());
                if weapon_box(&nview, bo).is_some() {
                    t.fp += 1;
                    details.push(format!("FP NOTICE {at}"));
                }
            }
        }
        ui_color::set(None);
        tallies.push((name, usable, t));
    }

    println!("\n=== ACTION BAR COLOUR MATRIX ({} configs x {} backdrops) ===", active_configs().len(), backdrops.len());
    println!("  colour   usable  measured  bar   lit   wbox  wname icon  bags  count charges wrong fp");
    for (name, usable, t) in &tallies {
        println!(
            "  {name:<8} {usable:<6} {:>4}/{:<4} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>7} {:>5} {:>2}",
            t.measured, t.scenes, t.bar, t.lit, t.wbox, t.wname, t.icon, t.bags, t.count, t.charges, t.wrong, t.fp
        );
    }
    // Every wrong reading and false find, then the first misses.
    for d in details.iter().filter(|d| d.contains("WRONG") || d.starts_with("FP ")) {
        println!("    {d}");
    }
    for d in details.iter().filter(|d| !d.contains("WRONG") && !d.starts_with("FP ") && !d.starts_with("AIM MISS") && !d.starts_with("COUNT MISS")).take(40) {
        println!("    {d}");
    }
    assert!(tallies.iter().all(|(_, _, t)| t.wrong == 0 && t.fp == 0), "a reading or a colour came out wrong");
}

#[test]
fn folded_bar() {
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else {
        eprintln!("skipped: backdrops or reference icons not present");
        return;
    };
    let weapons: Vec<String> = ["155 mm M284", "155 mm M185", "152.4 mm 2A64", "152 mm 2A33", "203mm 2A44", "155 mm L62"].map(String::from).to_vec();
    let slots = [
        SlotSpec { icon: "time-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "he", bags: 1, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "proximity-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "smoke-shell", bags: 2, keyed_r: false, count: 13, suffix: Some("/12") },
    ];
    let cards = [
        CardSpec { icon: "time-fuze", name: "M107 High...", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
        CardSpec { icon: "he", name: "M107", velocity_ms: 563, bags: 2, selected_charge: Some(1), count: 14 },
        CardSpec { icon: "proximity-fuze", name: "M107 High...", velocity_ms: 377, bags: 1, selected_charge: Some(0), count: 14 },
        CardSpec { icon: "smoke-shell", name: "M110", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
    ];
    let want_charges = [Charge::High, Charge::Medium, Charge::Low, Charge::High];
    let (mut scenes, mut open_none, mut bar, mut lit, mut wname, mut colour, mut menu_ok, mut wrong, mut false_lit) = (0, 0, 0, 0, 0, 0, 0, 0, 0);
    let mut details = Vec::new();
    for (name, primary) in [("amber", AMBER), ("blue", [0.0, 86.0, 247.0])] {
        for (ci, cfg) in active_configs().iter().enumerate() {
            let layout = cfg.layout;
            let placement = Placement::new((0, 0), layout);
            let bo = placement.bottom_origin();
            let folded_origin = (bo.0, bo.1 + FOLDED_SHIFTS[0]);
            let text_reader = TextReader::for_layout(&layout, 1.0);
            for (bi, bd) in backdrops.iter().enumerate() {
                scenes += 1;
                let weapon = weapons[(ci + bi) % weapons.len()].as_str();
                let sel = (ci + bi) % slots.len();
                let base = resize_backdrop(&bd.image, layout.width, layout.height);
                let at = format!("{name} {} {}", cfg.name, bd.id());
                ui_color::set(None);

                // Folded: the headers, the weapon box and the menu that much lower, the readout where it was.
                let mut buf = base.clone();
                let mut scene = GunnerScene::standard(weapon, "+14.55", "045.95", &slots, sel);
                scene.collapsed_under_map = true;
                scene.primary = primary;
                draw_gunner_scene(&mut buf, layout, sprites, &scene);
                let raw = FrameView::rgb(&buf, layout.width, layout.height);
                let screen = Screen { view: raw, placement };
                let lrem = loading_view(raw, placement, layout, bo);
                let lview = lrem.as_ref().map_or(raw, |r| r.view());
                let AimResult::Read(reading) = read_aim(raw, placement, layout, bo) else {
                    details.push(format!("AIM MISS {at}"));
                    continue;
                };
                // As the HUD tells a folded bar: no open bar, and the weapon box lower or a coloured cell in the strip.
                let lowered = (bo.0, bo.1 + FULL_MAP_WEAPON_SHIFT);
                let unread = mtc_vision::bar::unread_layout(bo, reading.anchor_x);
                let open = BarReader::with_text(&text_reader).layout(&lview, bo, reading.anchor_x);
                let measured = unread.and_then(|l| measure_action_color(&lview, folded_origin, &l));
                // As the HUD has it by then: the colour measured on the open bar.
                ui_color::set((name != "amber").then(|| primary.map(|c| c as u8)));
                let told = open.is_none() && unread.is_some() && weapon_box(&lview, bo).is_none() && (weapon_box(&lview, lowered).is_some() || measured.is_some_and(ui_color::is_action_fill));
                if told {
                    open_none += 1;
                } else {
                    details.push(format!("NOT TOLD FOLDED {at}: open {open:?}"));
                }
                if measured.is_some_and(|m| (0..3).all(|k| (i32::from(m[k]) - primary[k] as i32).abs() <= 24)) {
                    colour += 1;
                } else {
                    details.push(format!("COLOUR {at}: {measured:?}"));
                }
                ui_color::set(measured);
                match unread {
                    Some(l) => {
                        bar += 1;
                        match mtc_vision::loading::gunner_strip_highlight(&lview, bo, &l) {
                            Some(Some(s)) if s == sel => lit += 1,
                            Some(Some(s)) => {
                                wrong += 1;
                                details.push(format!("LIT WRONG {at}: {s} for {sel}"));
                            }
                            other => details.push(format!("LIT MISS {at}: {other:?}")),
                        }
                    }
                    None => details.push(format!("CELLS NONE {at}")),
                }
                match read_weapon_box_among_on_screen(&lview, Some(&screen), (bo.0, bo.1 + FULL_MAP_WEAPON_SHIFT), &text_reader, &weapons) {
                    Some(w) if w == weapon => wname += 1,
                    Some(w) => {
                        wrong += 1;
                        details.push(format!("WNAME WRONG {at}: {w}"));
                    }
                    None => details.push(format!("WNAME MISS {at}")),
                }
                let mut mbuf = base.clone();
                draw_loading_menu(&mut mbuf, layout, sprites, &LoadingMenuScene { cards: &cards, shift_y: 65.0 * 1.595_556, hover_card: None, loader_weapon: None, primary });
                let mraw = FrameView::rgb(&mbuf, layout.width, layout.height);
                let mrem = loading_view(mraw, placement, layout, bo);
                let mview = mrem.as_ref().map_or(mraw, |r| r.view());
                if mtc_vision::loading::checked_menu(&mview, bo, read_menu(&mview, bo), None).is_some() {
                    wrong += 1;
                    details.push(format!("MENU AT THE OPEN BAR'S PLACES {at}"));
                }
                match mtc_vision::loading::checked_menu(&mview, bo, mtc_vision::loading::read_folded_menu(&mview, bo), None) {
                    Some(m) if m.seat == MenuSeat::Gunner && FOLDED_SHIFTS.contains(&m.shift) && m.cards.len() == 4 => {
                        let got: Vec<CardCharge> = m.cards.iter().map(|c| c.charge).collect();
                        if got.iter().zip(want_charges).all(|(&g, w)| g == CardCharge::Selected(w)) {
                            menu_ok += 1;
                        } else {
                            if got.iter().zip(want_charges).any(|(&g, w)| matches!(g, CardCharge::Selected(c) if c != w)) {
                                wrong += 1;
                            }
                            details.push(format!("MENU CHARGES {at}: {got:?}"));
                        }
                    }
                    other => details.push(format!("MENU {at}: {:?}", other.map(|m| (m.seat, m.shift, m.cards.len())))),
                }

                // An open bar is never told folded.
                ui_color::set(Some(primary.map(|c| c as u8)));
                let mut obuf = base.clone();
                let mut oscene = GunnerScene::standard(weapon, "+14.55", "045.95", &slots, sel);
                oscene.primary = primary;
                draw_gunner_scene(&mut obuf, layout, sprites, &oscene);
                let oraw = FrameView::rgb(&obuf, layout.width, layout.height);
                let orem = loading_view(oraw, placement, layout, bo);
                let oview = orem.as_ref().map_or(oraw, |r| r.view());
                let oopen = BarReader::with_text(&text_reader).layout(&oview, bo, reading.anchor_x);
                let ounread = mtc_vision::bar::unread_layout(bo, reading.anchor_x);
                if oopen.is_none()
                    && ounread.is_some_and(|l| weapon_box(&oview, bo).is_none() && (weapon_box(&oview, lowered).is_some() || measure_action_color(&oview, folded_origin, &l).is_some_and(ui_color::is_action_fill)))
                {
                    false_lit += 1;
                    details.push(format!("OPEN BAR TOLD FOLDED {at}"));
                }
            }
        }
    }
    ui_color::set(None);
    println!("\n=== FOLDED BAR ({} configs x {} backdrops x 2 colours = {scenes}) ===", active_configs().len(), backdrops.len());
    println!("  told folded {open_none}, cells {bar}, colour {colour}, lit {lit}, weapon name {wname}, menu charges {menu_ok}, wrong {wrong}, open bar told folded {false_lit}");
    // Every wrong reading, then the first misses.
    for d in details.iter().filter(|d| d.contains("WRONG") || d.starts_with("FP ") || d.contains("TOLD") || d.contains("ON THE NORMAL") || d.contains("ABOVE") || d.contains("OPEN BAR'S")) {
        println!("    {d}");
    }
    for d in details.iter().filter(|d| !d.starts_with("AIM MISS")).take(40) {
        println!("    {d}");
    }
    assert_eq!(wrong + false_lit, 0, "a folded bar read wrong");
}

#[test]
fn weapon_column() {
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else {
        eprintln!("skipped: backdrops or reference icons not present");
        return;
    };
    let weapons: Vec<String> = ["155 mm M284", "155 mm M185", "152.4 mm 2A64", "152 mm 2A33", "203mm 2A44", "155 mm L62", "12.7 mm M2HB", "7.62 mm PKT"].map(String::from).to_vec();
    let slots = [
        SlotSpec { icon: "time-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "he", bags: 1, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "proximity-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "smoke-shell", bags: 2, keyed_r: false, count: 13, suffix: Some("/12") },
    ];
    let (mut scenes, mut no_aim, mut bar_ok, mut lit, mut found, mut named, mut wrong, mut above, mut false_column) = (0, 0, 0, 0, 0, 0, 0, 0, 0);
    let mut found_any = 0;
    let mut details = Vec::new();
    for (name, primary) in [("amber", AMBER), ("blue", [0.0, 86.0, 247.0])] {
        for (ci, cfg) in active_configs().iter().enumerate() {
            let layout = cfg.layout;
            let placement = Placement::new((0, 0), layout);
            let bo = placement.bottom_origin();
            let text_reader = TextReader::for_layout(&layout, 1.0);
            for (bi, bd) in backdrops.iter().enumerate() {
                let base = resize_backdrop(&bd.image, layout.width, layout.height);
                for (vi, next) in [None, Some(6usize)].into_iter().enumerate() {
                    for folded in [false, true] {
                        scenes += 1;
                        let weapon = weapons[(ci + bi + vi) % 6].as_str();
                        let next = next.map(|k| weapons[k + (ci + bi) % 2].as_str());
                        let sel = (ci + bi + vi) % slots.len();
                        let at = format!("{name} {} {} {} {}", cfg.name, bd.id(), if next.is_some() { "two" } else { "one" }, if folded { "folded" } else { "open" });
                        ui_color::set((name != "amber").then(|| primary.map(|c| c as u8)));
                        let mut buf = base.clone();
                        let mut scene = GunnerScene::standard(weapon, "+14.55", "045.95", &slots, sel);
                        scene.primary = primary;
                        scene.weapon_column = true;
                        scene.next_weapon = next;
                        scene.collapsed_under_map = folded;
                        draw_gunner_scene(&mut buf, layout, sprites, &scene);
                        let raw = FrameView::rgb(&buf, layout.width, layout.height);
                        let screen = Screen { view: raw, placement };
                        let AimResult::Read(reading) = read_aim(raw, placement, layout, bo) else {
                            no_aim += 1;
                            details.push(format!("AIM MISS {at}"));
                            continue;
                        };
                        // The region as first read back, then widened to the column.
                        let lrem = loading_view(raw, placement, layout, bo);
                        let lview = lrem.as_ref().map_or(raw, |r| r.view());
                        let layout_read = if folded {
                            mtc_vision::bar::unread_layout(bo, reading.anchor_x)
                        } else {
                            BarReader::with_text(&text_reader).layout(&lview, bo, reading.anchor_x)
                        };
                        let Some(l) = layout_read else {
                            details.push(format!("BAR MISS {at}"));
                            continue;
                        };
                        if l.cells == slots.len() + 1 && l.shell_slots == if folded { 5 } else { 4 } {
                            bar_ok += 1;
                        } else {
                            wrong += 1;
                            details.push(format!("BAR WRONG {at}: {} of {}", l.shell_slots, l.cells));
                        }
                        let lit_now = if folded { mtc_vision::loading::gunner_strip_highlight(&lview, bo, &l).flatten() } else { gunner_bar_highlight(&lview, bo, &l) };
                        match lit_now {
                            Some(s) if s == sel => lit += 1,
                            Some(s) => {
                                wrong += 1;
                                details.push(format!("LIT WRONG {at}: {s}"));
                            }
                            None => details.push(format!("LIT MISS {at}")),
                        }
                        if weapon_box(&lview, bo).is_some() || weapon_box(&lview, (bo.0, bo.1 + FULL_MAP_WEAPON_SHIFT)).is_some() {
                            above += 1;
                            details.push(format!("BOX ABOVE THE BAR {at}"));
                        }
                        let bar_right = l.cell_x(l.cells - 1) + BarLayout::CELL_WIDTH;
                        let right = bar_right - bo.0 + COLUMN_GAP + COLUMN_BOX_WIDEST;
                        let wrem = wide_view(raw, placement, layout, bo, right);
                        let wview = wrem.as_ref().map_or(raw, |r| r.view());
                        if weapon_column_box(&wview, bo, bar_right).is_some() {
                            found += 1;
                        }
                        // With no readout to say where the bar ends, as at a tank gunner's seat.
                        let trem = wide_view(raw, placement, layout, bo, COLUMN_REACH);
                        found_any += usize::from(weapon_column_box_beside_any(&trem.as_ref().map_or(raw, |r| r.view()), bo));
                        match read_weapon_column_among_on_screen(&wview, Some(&screen), bo, bar_right, &text_reader, &weapons) {
                            Some(w) if w == weapon => named += 1,
                            Some(w) => {
                                wrong += 1;
                                details.push(format!("WNAME WRONG {at}: {w}"));
                            }
                            None => details.push(format!("WNAME MISS {at}")),
                        }

                        // The bar with its box above it: no column found.
                        if vi == 0 && !folded {
                            let mut obuf = base.clone();
                            let mut oscene = GunnerScene::standard(weapon, "+14.55", "045.95", &slots, sel);
                            oscene.primary = primary;
                            draw_gunner_scene(&mut obuf, layout, sprites, &oscene);
                            let oraw = FrameView::rgb(&obuf, layout.width, layout.height);
                            let orem = wide_view(oraw, placement, layout, bo, right);
                            let oview = orem.as_ref().map_or(oraw, |r| r.view());
                            if weapon_column_box(&oview, bo, bar_right).is_some() {
                                false_column += 1;
                                details.push(format!("COLUMN ON THE NORMAL BAR {at}"));
                            }
                        }
                    }
                }
            }
        }
    }
    ui_color::set(None);
    println!("\n=== WEAPON COLUMN ({} configs x {} backdrops x 2 colours x one/two weapons x open/folded = {scenes}) ===", active_configs().len(), backdrops.len());
    println!("  readout missed {no_aim}, bar {bar_ok}, lit {lit}, column box {found} (its place not known {found_any}), name {named}, wrong {wrong}, box above the bar {above}, column on the normal bar {false_column}");
    // Every wrong reading, then the first misses.
    for d in details.iter().filter(|d| d.contains("WRONG") || d.starts_with("FP ") || d.contains("TOLD") || d.contains("ON THE NORMAL") || d.contains("ABOVE") || d.contains("OPEN BAR'S")) {
        println!("    {d}");
    }
    for d in details.iter().filter(|d| !d.starts_with("AIM MISS")).take(40) {
        println!("    {d}");
    }
    assert_eq!(wrong + above + false_column, 0, "the column read wrong");
    assert!(found_any >= found, "{found_any} found without the bar's place, {found} with it");
}

/// Writes one scene of each setting (bottom of the screen, reference configuration) to the folder
/// in `MTC_SYNTH_DUMP`: the bar in blue, folded with the loading menu up, and the weapon column.
#[test]
#[ignore]
fn dump_examples() {
    let Ok(dir) = std::env::var("MTC_SYNTH_DUMP") else { return };
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else { return };
    let cfg = &active_configs()[0];
    let layout = cfg.layout;
    let slots = [
        SlotSpec { icon: "time-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "he", bags: 1, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "proximity-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "smoke-shell", bags: 2, keyed_r: false, count: 13, suffix: Some("/12") },
    ];
    let cards = [
        CardSpec { icon: "time-fuze", name: "M107 High...", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
        CardSpec { icon: "he", name: "M107", velocity_ms: 563, bags: 2, selected_charge: Some(1), count: 14 },
        CardSpec { icon: "proximity-fuze", name: "M107 High...", velocity_ms: 377, bags: 1, selected_charge: Some(0), count: 14 },
        CardSpec { icon: "smoke-shell", name: "M110", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
    ];
    let base = resize_backdrop(&backdrops[2].image, layout.width, layout.height);
    let blue = [0.0, 86.0, 247.0];
    let save = |name: &str, buf: &[u8]| {
        let mut img = mtc_dataset::image::RgbImage::new(layout.width, layout.height);
        img.data.copy_from_slice(buf);
        let top = layout.height * 3 / 4;
        img.crop(0, top, layout.width, layout.height - top).save_png(std::path::Path::new(&format!("{dir}/{name}.png"))).expect("save");
    };
    let mut buf = base.clone();
    let mut scene = GunnerScene::standard("155 mm M185", "+14.55", "045.95", &slots, 1);
    scene.primary = blue;
    draw_gunner_scene(&mut buf, layout, sprites, &scene);
    save("colour-blue", &buf);
    let mut buf = base.clone();
    let mut scene = GunnerScene::standard("155 mm M185", "+14.55", "045.95", &slots, 1);
    scene.collapsed_under_map = true;
    draw_gunner_scene(&mut buf, layout, sprites, &scene);
    draw_loading_menu(&mut buf, layout, sprites, &LoadingMenuScene { cards: &cards, shift_y: 65.0 * 1.595_556, hover_card: None, loader_weapon: None, primary: AMBER });
    save("folded", &buf);
    let mut buf = base.clone();
    let mut scene = GunnerScene::standard("155 mm M185", "+14.55", "045.95", &slots, 1);
    scene.weapon_column = true;
    scene.next_weapon = Some("12.7 mm M2HB");
    draw_gunner_scene(&mut buf, layout, sprites, &scene);
    save("column", &buf);
}

/// The loader's simplified bar with the action-bar colour set: the loaded slot found, none read on
/// a bar with nothing loaded, never another than the loaded one; the default colour's tests on a
/// blue frame find none (not another).
#[test]
fn loader_bar_colours() {
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else {
        eprintln!("skipped: backdrops or reference icons not present");
        return;
    };
    let icons = ["time-fuze", "he", "proximity-fuze", "smoke-shell"];
    let (mut scenes, mut found, mut empty_ok, mut wrong, mut unset_wrong) = (0, 0, 0, 0, 0);
    let mut unsure: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut found_by: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut details = Vec::new();
    let only = std::env::var("MTC_SYNTH_COLOURS").ok();
    for (name, primary) in COLOURS.iter().filter(|(n, _)| !matches!(*n, "grey" | "white") && only.as_deref().is_none_or(|o| o.split(',').any(|x| x == *n))) {
        for (ci, cfg) in active_configs().iter().enumerate() {
            let layout = cfg.layout;
            let placement = Placement::new((0, 0), layout);
            let bo = placement.bottom_origin();
            for (bi, bd) in backdrops.iter().enumerate() {
                scenes += 1;
                let n = 2 + (ci + bi) % 3;
                let loaded = (ci + bi) % n;
                let at = format!("{name} {} {}", cfg.name, bd.id());
                let base = resize_backdrop(&bd.image, layout.width, layout.height);
                let custom = (*name != "amber").then(|| primary.map(|c| c as u8));
                for with_loaded in [true, false] {
                    let mut buf = base.clone();
                    draw_loader_bar(&mut buf, layout, sprites, &icons[..n], with_loaded.then_some(loaded), *primary);
                    let raw = FrameView::rgb(&buf, layout.width, layout.height);
                    let rem = loading_view(raw, placement, layout, bo);
                    let view = rem.as_ref().map_or(raw, |r| r.view());
                    ui_color::set(custom);
                    match (with_loaded, read_loader_bar(&view, bo).map(|b| (b.slots, b.loaded))) {
                        (true, Some((s, Some(l)))) if s == n && l == loaded => {
                            found += 1;
                            *found_by.entry(name).or_default() += 1;
                        }
                        (false, Some((s, None))) if s == n => empty_ok += 1,
                        // A loaded slot named that is not the loaded one: read wrong.
                        (_, Some((s, Some(l)))) => {
                            wrong += 1;
                            details.push(format!("WRONG {at} loaded {with_loaded}: {s} of {n} slots, slot {l}"));
                        }
                        // Boxes whose lines are lost in the ground: fewer counted, or the loaded one
                        // not named where the bar may be wider.
                        (_, Some((s, None))) => {
                            *unsure.entry(name).or_default() += 1;
                            details.push(format!("UNNAMED {at} loaded {with_loaded}: {s} of {n} slots"));
                        }
                        (_, None) => details.push(format!("MISS {at} loaded {with_loaded}")),
                    }
                    // Not yet measured: the default tests.
                    if custom.is_some() {
                        ui_color::set(None);
                        if let Some(b) = read_loader_bar(&view, bo)
                            && b.loaded.is_some_and(|l| !with_loaded || l != loaded)
                        {
                            unset_wrong += 1;
                            details.push(format!("UNSET WRONG {at}: {:?}", b.loaded));
                        }
                    }
                }
            }
        }
    }
    ui_color::set(None);
    println!("\n=== LOADER BAR ({} colours x {} configs x {} backdrops = {scenes}) ===", COLOURS.len() - 2, active_configs().len(), backdrops.len());
    println!("  loaded slot {found}, nothing loaded {empty_ok}, wrong {wrong}, wrong before the colour is known {unset_wrong}, fewer counted or none named by colour {unsure:?}");
    println!("  loaded slot found by colour {found_by:?}");
    // Every wrong reading, then the first misses.
    for d in details.iter().filter(|d| d.contains("WRONG")) {
        println!("    {d}");
    }
    for d in details.iter().take(40) {
        println!("    {d}");
    }
    assert_eq!(wrong + unset_wrong, 0, "the loader's bar read wrong");
}
