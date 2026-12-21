//! Synthetic sessions for replaying the game's interface settings through the whole HUD
//! (`mtc-hud --replay`): written by the ignored test below into `$MTC_E2E_DIR/datasets/raw/`, one
//! per setting and display configuration, a frame every 200 ms.
//!
//! - `e2e-blue-*`: the bar in blue (0, 86, 247) for 8 s, then the loading menu over it with its
//!   charges selected in blue.
//! - `e2e-column-*`: the weapon's box in its column right of the bar, with a second weapon.
//! - `e2e-wide-name-*`: one shell and the range cell under a name row wider than both, which moves
//!   the readout off the places bars of whole cells have.
//! - `e2e-folded-*`: the open bar for 4 s, then the bar folded under the loading menu for 4 s.

mod synth;

use std::io::Write;
use std::path::Path;

use mtc_vision::layout::UiLayout;
use synth::gunner::{GunnerScene, SlotSpec, draw_gunner_scene};
use synth::loading_menu::{CardSpec, LoadingMenuScene, draw_loading_menu};
use synth::{AMBER, SpriteBank, active_backdrops, resize_backdrop};

const SLOTS: [SlotSpec<'static>; 4] = [
    SlotSpec { icon: "time-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
    SlotSpec { icon: "he", bags: 1, keyed_r: false, count: 13, suffix: Some("/12") },
    SlotSpec { icon: "proximity-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
    SlotSpec { icon: "smoke-shell", bags: 2, keyed_r: false, count: 13, suffix: Some("/12") },
];
const CARDS: [CardSpec<'static>; 4] = [
    CardSpec { icon: "time-fuze", name: "M107 High...", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
    CardSpec { icon: "he", name: "M107", velocity_ms: 563, bags: 2, selected_charge: Some(1), count: 14 },
    CardSpec { icon: "proximity-fuze", name: "M107 High...", velocity_ms: 377, bags: 1, selected_charge: Some(0), count: 14 },
    CardSpec { icon: "smoke-shell", name: "M110", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
];

fn write_session(root: &Path, name: &str, layout: UiLayout, frames: &[Vec<u8>]) {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("frames")).expect("session folder");
    let geometry = format!(
        "{{\"client\":{{\"height\":{h},\"width\":{w},\"x\":0,\"y\":0}},\"dpi\":{d},\"frame\":{{\"height\":{h},\"width\":{w},\"x\":0,\"y\":0}}}}",
        w = layout.width,
        h = layout.height,
        d = layout.dpi
    );
    std::fs::write(dir.join("session.json"), format!("{{\"geometry\":{geometry},\"id\":\"{name}\",\"recorder_version\":\"synthetic\",\"started_at\":\"2026-12-19T00:00:00+08:00\"}}\n")).expect("session.json");
    let mut list = std::fs::File::create(dir.join("frames.jsonl")).expect("frames.jsonl");
    for (i, buf) in frames.iter().enumerate() {
        let t = 200 * (i as u64 + 1);
        let file = format!("frames/{t:09}.png");
        let mut img = mtc_dataset::image::RgbImage::new(layout.width, layout.height);
        img.data.copy_from_slice(buf);
        img.save_png(&dir.join(&file)).expect("frame");
        writeln!(
            list,
            "{{\"cursor\":null,\"file\":\"{file}\",\"geometry\":{geometry},\"height\":{},\"mark\":null,\"reason\":\"periodic\",\"roblox_foreground\":true,\"t_ms\":{t},\"unix_ms\":0,\"width\":{}}}",
            layout.height, layout.width
        )
        .expect("frame line");
    }
}

#[test]
#[ignore]
fn write_e2e_sessions() {
    let Ok(out) = std::env::var("MTC_E2E_DIR") else { return };
    let root = Path::new(&out).join("datasets").join("raw");
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else { return };
    let blue = [0.0, 86.0, 247.0];
    for (tag, layout) in [("ref", UiLayout { width: 2560, height: 1334, dpi: 144 }), ("1080", UiLayout { width: 1920, height: 1080, dpi: 96 })] {
        let base = resize_backdrop(&backdrops[2].image, layout.width, layout.height);
        let gunner = |primary: [f64; 3], column: bool, folded: bool| {
            let mut buf = base.clone();
            let mut scene = GunnerScene::standard("155 mm M185", "+14.55", "045.95", &SLOTS, 1);
            scene.primary = primary;
            scene.weapon_column = column;
            scene.next_weapon = column.then_some("12.7 mm M2HB");
            scene.collapsed_under_map = folded;
            draw_gunner_scene(&mut buf, layout, sprites, &scene);
            buf
        };
        let with_menu = |mut buf: Vec<u8>, primary: [f64; 3], folded: bool| {
            let shift_y = if folded { 65.0 * 1.595_556 } else { 0.0 };
            draw_loading_menu(&mut buf, layout, sprites, &LoadingMenuScene { cards: &CARDS, shift_y, hover_card: None, loader_weapon: None, primary });
            buf
        };
        let mut frames = vec![gunner(blue, false, false); 40];
        frames.extend(std::iter::repeat_n(with_menu(gunner(blue, false, false), blue, false), 20));
        write_session(&root, &format!("e2e-blue-{tag}"), layout, &frames);
        let frames = vec![gunner(AMBER, true, false); 30];
        write_session(&root, &format!("e2e-column-{tag}"), layout, &frames);
        let mut buf = base.clone();
        let mut scene = GunnerScene::standard("150 mm Wgr.41 Spr rocket", "+14.55", "045.95", &SLOTS[1..2], 0);
        scene.name_row = Some(173.0);
        draw_gunner_scene(&mut buf, layout, sprites, &scene);
        write_session(&root, &format!("e2e-wide-name-{tag}"), layout, &vec![buf; 30]);
        let mut frames = vec![gunner(AMBER, false, false); 20];
        frames.extend(std::iter::repeat_n(with_menu(gunner(AMBER, false, true), AMBER, true), 20));
        write_session(&root, &format!("e2e-folded-{tag}"), layout, &frames);
    }
}

/// Writes the loader's bar on one backdrop (`MTC_SYNTH_BACKDROP`) at one configuration
/// (`MTC_SYNTH_CONFIG`, a full-matrix name) to `$MTC_E2E_DIR/loader-bar.png` as the readers see it,
/// with what `read_loader_bar` makes of it and the frame lines' shares at each box of 1–4.
#[test]
#[ignore]
fn loader_bar_probe() {
    let Ok(out) = std::env::var("MTC_E2E_DIR") else { return };
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else { return };
    let name = std::env::var("MTC_SYNTH_CONFIG").unwrap_or_else(|_| "2560x1334@150".into());
    let n: usize = std::env::var("MTC_PROBE_SLOTS").ok().and_then(|s| s.parse().ok()).unwrap_or(3);
    let loaded: usize = std::env::var("MTC_PROBE_LOADED").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let cfg = synth::FULL_CONFIGS.iter().find(|c| c.name == name).expect("config");
    let layout = cfg.layout;
    let placement = mtc_vision::layout::Placement::new((0, 0), layout);
    let bo = placement.bottom_origin();
    let base = resize_backdrop(&backdrops[0].image, layout.width, layout.height);
    let mut buf = base.clone();
    let icons = ["time-fuze", "he", "proximity-fuze", "smoke-shell"];
    synth::loading_menu::draw_loader_bar(&mut buf, layout, sprites, &icons[..n], Some(loaded), AMBER);
    let raw = mtc_vision::FrameView::rgb(&buf, layout.width, layout.height);
    let (lx, ly, lw, lh) = mtc_vision::loading::LOADING_REGION;
    let lrect = (bo.0 + lx, bo.1 + ly, lw, lh);
    let (sx, sy, sw, sh) = placement.bottom_source(lrect, (layout.width, layout.height));
    let rem = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(sx, sy, sw as u32, sh as u32), lrect));
    let view = rem.as_ref().map_or(raw, |r| r.view());
    println!("{} {name} {n} boxes, loaded {loaded}: {:?}", backdrops[0].id(), mtc_vision::loading::read_loader_bar(&view, bo));
    let mut img = mtc_dataset::image::RgbImage::new(lw as u32, 150);
    for y in 0..150 {
        for x in 0..lw {
            let p = view.px(bo.0 + lx + x, bo.1 + 1180 + y);
            let i = ((y * lw + x) * 3) as usize;
            img.data[i..i + 3].copy_from_slice(&p);
        }
    }
    img.save_png(&Path::new(&out).join("loader-bar.png")).expect("save");
    let mean = |p: [u8; 3]| (i32::from(p[0]) + i32::from(p[1]) + i32::from(p[2])) / 3;
    for m in 1..=4usize {
        for i in 0..m {
            let c = f64::from(bo.0) + 1279.5 + 110.0 * (i as f64 - (m as f64 - 1.0) / 2.0);
            let (x0, x1) = ((c - 53.0) as i32 + 6, (c + 53.0) as i32 - 6);
            let mut shares = Vec::new();
            for (row, inside) in [(bo.1 + 1222, 1), (bo.1 + 1281, -1)] {
                let best = (row - 1..=row + 1)
                    .map(|y| {
                        (x0..x1)
                            .filter(|&x| {
                                let v = mean(view.px(x, y));
                                let o = view.px(x, y - 2 * inside);
                                v > mean(view.px(x, y + 2 * inside)) + 12 && (v > mean(o) + 12 || o[0].min(o[1]).min(o[2]) >= 150 || mean(o) >= v)
                            })
                            .count()
                    })
                    .max()
                    .unwrap_or(0);
                shares.push(best as f64 / f64::from(x1 - x0));
            }
            let mid = (x0 + x1) / 2;
            println!("  {m} boxes, box {i}: top {:.2} bottom {:.2}  line px {:?} inside {:?} outside {:?}", shares[0], shares[1], view.px(mid, bo.1 + 1222), view.px(mid, bo.1 + 1224), view.px(mid, bo.1 + 1220));
        }
    }
}

/// The blue weapon box on one backdrop (`MTC_SYNTH_BACKDROP`) at 2560×1494 150 %: the box found,
/// the name read, and the pixels of the box's top line beyond its ends.
#[test]
#[ignore]
fn blue_box_probe() {
    let Ok(out) = std::env::var("MTC_E2E_DIR") else { return };
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else { return };
    let layout = UiLayout { width: 2560, height: 1494, dpi: 144 };
    let placement = mtc_vision::layout::Placement::new((0, 0), layout);
    let bo = placement.bottom_origin();
    let base = resize_backdrop(&backdrops[0].image, layout.width, layout.height);
    let mut buf = base.clone();
    let mut scene = GunnerScene::standard("155 mm M284", "+14.55", "045.95", &SLOTS, 1);
    scene.primary = [0.0, 86.0, 247.0];
    draw_gunner_scene(&mut buf, layout, sprites, &scene);
    let raw = mtc_vision::FrameView::rgb(&buf, layout.width, layout.height);
    let (lx, ly, lw, lh) = mtc_vision::loading::LOADING_REGION;
    let lrect = (bo.0 + lx, bo.1 + ly, lw, lh);
    let (sx, sy, sw, sh) = placement.bottom_source(lrect, (layout.width, layout.height));
    let rem = placement.bottom_remap(&raw.sub(sx, sy, sw as u32, sh as u32), lrect);
    let view = rem.view();
    mtc_vision::ui_color::set(Some([0, 86, 247]));
    let rect = mtc_vision::loading::weapon_box(&view, bo);
    println!("{} rect {rect:?}", backdrops[0].id());
    let reader = mtc_vision::text::TextReader::for_layout(&layout, 1.0);
    let screen = mtc_vision::layout::Screen { view: raw, placement };
    let names: Vec<String> = ["155 mm M284", "155 mm M185", "152.4 mm 2A64", "152 mm 2A33", "203mm 2A44", "155 mm L52"].map(String::from).to_vec();
    println!("read {:?}", mtc_vision::loading::read_weapon_box_among_on_screen(&view, Some(&screen), bo, &reader, &names));
    println!("read without the screen {:?}", mtc_vision::loading::read_weapon_box_among_on_screen(&view, None, bo, &reader, &names));
    if let Some(r) = rect {
        println!("glyphs {:?}", reader.read(&view, mtc_vision::text::TextStyle::Weapon, r, 90));
        println!("scores {:?}", reader.match_label(&view, mtc_vision::text::TextStyle::Weapon, r, 90, &names));
    }
    if let Some((x0, y0, x1, _)) = rect {
        let y = y0 - 3;
        for x in (x0 - 30..x0 + 10).chain(x1 - 10..x1 + 30) {
            print!("{x}:{:?} ", view.px(x, y));
        }
        println!();
    }
    let mut img = mtc_dataset::image::RgbImage::new(layout.width, layout.height);
    img.data.copy_from_slice(&buf);
    img.crop(900, 1180, 760, 314).save_png(&Path::new(&out).join("blue-box.png")).expect("save");
}

/// The four-card menu on one backdrop (`MTC_SYNTH_BACKDROP`) at one configuration
/// (`MTC_SYNTH_CONFIG`, a full-matrix name): what `read_menu` makes of it, and the loading region
/// as the readers see it in `$MTC_E2E_DIR/menu.png`.
#[test]
#[ignore]
fn menu_probe() {
    let Ok(out) = std::env::var("MTC_E2E_DIR") else { return };
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else { return };
    let name = std::env::var("MTC_SYNTH_CONFIG").unwrap_or_else(|_| "2560x1334@150".into());
    let cfg = synth::FULL_CONFIGS.iter().find(|c| c.name == name).expect("config");
    let layout = cfg.layout;
    let placement = mtc_vision::layout::Placement::new((0, 0), layout);
    let bo = placement.bottom_origin();
    let base = resize_backdrop(&backdrops[0].image, layout.width, layout.height);
    let mut buf = base.clone();
    // `MTC_PROBE_LOADER`: the loader seat's two-card menu with its weapon strip instead.
    let loader = std::env::var_os("MTC_PROBE_LOADER").is_some();
    let cards: usize = std::env::var("MTC_PROBE_CARDS").ok().and_then(|s| s.parse().ok()).unwrap_or(if loader { 2 } else { 4 });
    let scene = if loader {
        LoadingMenuScene { cards: &CARDS[..cards], shift_y: f64::from(mtc_vision::loading::LOADER_SHIFT), hover_card: None, loader_weapon: Some(("155 mm M284", false)), primary: AMBER }
    } else {
        LoadingMenuScene { cards: &CARDS[..cards], shift_y: 0.0, hover_card: None, loader_weapon: None, primary: AMBER }
    };
    draw_loading_menu(&mut buf, layout, sprites, &scene);
    let raw = mtc_vision::FrameView::rgb(&buf, layout.width, layout.height);
    let (lx, ly, lw, lh) = mtc_vision::loading::LOADING_REGION;
    let lrect = (bo.0 + lx, bo.1 + ly, lw, lh);
    let (sx, sy, sw, sh) = placement.bottom_source(lrect, (layout.width, layout.height));
    let rem = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(sx, sy, sw as u32, sh as u32), lrect));
    let view = rem.as_ref().map_or(raw, |r| r.view());
    let menu = mtc_vision::loading::read_menu(&view, bo);
    println!("{} {name} bo {bo:?}: {:?}", backdrops[0].id(), menu.as_ref().map(|m| (m.seat, m.shift, m.cards.len())));
    println!("  checked without a count: {:?}", mtc_vision::loading::checked_menu(&view, bo, menu.clone(), None).map(|m| m.cards.len()));
    for (place, shift) in [("gunner", 0), ("loader", mtc_vision::loading::LOADER_SHIFT)] {
        for slots in 1..=4 {
            let shares: Vec<String> = mtc_vision::loading::menu_line_shares(&view, bo, shift, slots).iter().map(|s| format!("{:.2}/{:.2} ({:.2}/{:.2})", s[0], s[1], s[2], s[3])).collect();
            let (middles, gaps) = mtc_vision::loading::menu_gap_shares(&view, bo, shift, slots);
            println!("  {place} {slots}: {}; side lines at middles {middles:.2?}, at gaps {gaps:.2?}", shares.join(", "));
        }
    }
    let mut img = mtc_dataset::image::RgbImage::new(lw as u32, lh as u32);
    for y in 0..lh {
        for x in 0..lw {
            let p = view.px(bo.0 + lx + x, bo.1 + ly + y);
            let i = ((y * lw + x) * 3) as usize;
            img.data[i..i + 3].copy_from_slice(&p);
        }
    }
    img.save_png(&Path::new(&out).join("menu.png")).expect("save");
    let mean = |p: [u8; 3]| (i32::from(p[0]) + i32::from(p[1]) + i32::from(p[2])) / 3;
    for i in 0..4 {
        let c = f64::from(bo.0) + mtc_vision::loading::card_centre(i, 4);
        let (x0, x1) = ((c - 70.75) as i32 + 6, (c + 70.75) as i32 - 6);
        for (row, inside) in [(bo.1 + 873, 1), (bo.1 + 899, -1)] {
            for y in row - 1..=row + 1 {
                let mut lit = 0;
                let mut fails = [0; 3];
                for x in x0..x1 {
                    let v = mean(view.px(x, y));
                    let ins = mean(view.px(x, y + 2 * inside));
                    let o = view.px(x, y - 2 * inside);
                    let bright = o[0].min(o[1]).min(o[2]) >= 150;
                    let a = v > ins + 12;
                    let b2 = v > mean(o) + 12 || bright || mean(o) >= v;
                    if a && b2 { lit += 1 } else if !a { fails[0] += 1 } else { fails[1] += 1 }
                }
                let mid = (x0 + x1) / 2;
                println!("card {i} y {y}: lit {lit}/{} not-above-inside {} not-above-outside {}  mid px {:?} in {:?} out {:?}", x1 - x0, fails[0], fails[1], view.px(mid, y), view.px(mid, y + 2 * inside), view.px(mid, y - 2 * inside));
            }
        }
    }
}
