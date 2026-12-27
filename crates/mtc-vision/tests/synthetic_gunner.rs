//! Unified synthetic recognition test suite for the bottom gunner HUD and loading UI.
//!
//! Runs in fast daily mode by default (7 representative display configs x 14 curated backdrops
//! spanning all 12 active maps). Set `MTC_SYNTH_FULL=1` for the full release sweep (all 15
//! display configs x all 90 clean backdrops + overexposure stress).

mod synth;

use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::bar::{BarLayout, BarReader};
use mtc_vision::count::CountReader;
use mtc_vision::layout::{Placement, Screen, UiLayout};
use mtc_vision::loading::{
    COUNTDOWN_BOX, CardCharge, Charge, CountdownKey, LOADING_REGION, LOADER_SHIFT, MenuSeat,
    ShellIcons, countdown_key, countdown_progress, countdown_shown, gunner_bar_bags,
    gunner_bar_highlight, gunner_bar_keyed_bags, gunner_strip_highlight, read_card_texts_among,
    read_menu, read_weapon_box_among_on_screen, read_weapon_label_among, weapon_box,
};
use mtc_vision::text::TextReader;

use synth::gunner::{GunnerScene, SlotSpec, UnselectedStyle, draw_gunner_scene, draw_notice_pill};
use synth::loading_menu::{CardSpec, CountdownScene, LoadingMenuScene, draw_countdown, draw_loading_menu};
use synth::{
    SpriteBank, active_backdrops, active_configs, apply_overexpose, full_mode, resize_backdrop,
    solid_frame,
};

fn all_artillery_weapons() -> Vec<String> {
    [
        "155 mm M185",
        "155 mm M284",
        "152.4 mm 2A64",
        "152 mm 2A33",
        "227mm M269",
        "220mm TOS-1A",
        "165 mm L9A1",
        "122mm Grad",
        "155 mm L62",
        "203mm 2A44",
    ]
    .map(String::from)
    .to_vec()
}

fn loading_view(
    raw: FrameView<'_>,
    placement: Placement,
    layout: UiLayout,
    bo: (i32, i32),
) -> Option<mtc_vision::layout::Remapped> {
    let lrect = (bo.0 + LOADING_REGION.0, bo.1 + LOADING_REGION.1, LOADING_REGION.2, LOADING_REGION.3);
    let (lsx, lsy, lsw, lsh) = placement.bottom_source(lrect, (layout.width, layout.height));
    (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(lsx, lsy, lsw as u32, lsh as u32), lrect))
}

fn read_aim_frame(raw: FrameView<'_>, placement: Placement, layout: UiLayout, bo: (i32, i32)) -> AimResult {
    let mut aim = AimReader::with_scale(layout.readout_text());
    aim.set_shadow_offsets(layout.readout_shadow());
    let aim_rect = AimReader::whole_region(bo);
    let (asx, asy, asw, ash) = placement.bottom_source(aim_rect, (layout.width, layout.height));
    let aim_rem = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(asx, asy, asw as u32, ash as u32), aim_rect));
    let aim_view = aim_rem.as_ref().map_or(raw, |r| r.view());
    let mut res = AimResult::Absent;
    for _ in 0..4 {
        res = aim.read(&aim_view, bo);
        if matches!(res, AimResult::Read(_)) {
            break;
        }
    }
    res
}

fn foreign_labels_found(aim: &AimReader, raw: FrameView<'_>, placement: Placement, layout: UiLayout, bo: (i32, i32)) -> bool {
    let aim_rect = AimReader::whole_region(bo);
    let (asx, asy, asw, ash) = placement.bottom_source(aim_rect, (layout.width, layout.height));
    let aim_rem = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(asx, asy, asw as u32, ash as u32), aim_rect));
    let aim_view = aim_rem.as_ref().map_or(raw, |r| r.view());
    aim.foreign_labels(&aim_view, bo).is_some_and(|f| f.found)
}

/// Diagnoses bottom gunner HUD recognition across display scalings and all 12 real map backdrops:
/// angle readout, weapon box/name, ammo bar layout, highlight, shell icons, charge bags,
/// M270 R-key bags, remaining counts, collapsed V1 strip, and false-positive rejection.
#[test]
fn gunner_hud_matrix() {
    let backdrops = active_backdrops();
    if backdrops.is_empty() {
        eprintln!("skipped: datasets/backdrops not present");
        return;
    }
    let configs = active_configs();
    let Some(sprites) = SpriteBank::get() else {
        eprintln!("skipped: reference icons not present");
        return;
    };
    let weapons = all_artillery_weapons();
    let icons = ShellIcons::new();
    let m284_kinds = ["TIME FUZE", "HE", "PROXIMITY FUZE", "SMOKE"];

    let m284_slots = [
        SlotSpec { icon: "time-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "he", bags: 1, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "proximity-fuze", bags: 3, keyed_r: false, count: 13, suffix: Some("/12") },
        SlotSpec { icon: "smoke-shell", bags: 2, keyed_r: false, count: 13, suffix: Some("/12") },
    ];
    let m270_slots_2 = [
        SlotSpec { icon: "rocket", bags: 2, keyed_r: true, count: 12, suffix: None },
        SlotSpec { icon: "cluster", bags: 3, keyed_r: true, count: 11, suffix: None },
    ];
    let angle_pairs = [
        ("+14.55", "045.95"),
        ("-8.74", "359.92"),
        ("+41.70", "178.60"),
        ("+0.00", "000.00"),
        ("-1.11", "111.11"),
        ("-7.50", "114.20"),
    ];
    let weapon_cycle = [
        "155 mm M284",
        "155 mm M185",
        "152.4 mm 2A64",
        "152 mm 2A33",
        "227mm M269",
        "220mm TOS-1A",
        "165 mm L9A1",
        "122mm Grad",
        "155 mm L62",
        "203mm 2A44",
    ];

    let (mut aim_ok, mut aim_wrong, mut aim_tot) = (0usize, 0usize, 0usize);
    let (mut wbox_ok, mut wname_ok, mut bar_ok, mut hilite_ok) = (0usize, 0usize, 0usize, 0usize);
    let (mut icon_ok, mut bags_ok, mut rkey_ok, mut count_ok, mut count_wrong) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut strip_ok, mut strip_tot) = (0usize, 0usize);
    let (mut fp_aim, mut fp_wbox_scenery, mut fp_wbox_notice, mut fp_scoreboard, mut fp_count) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut fp_foreign_scenery, mut fp_foreign_english) = (0usize, 0usize);
    let mut neg_tot = 0usize;
    let mut details: Vec<String> = Vec::new();

    for (ci, cfg) in configs.iter().enumerate() {
        let layout = cfg.layout;
        let placement = Placement::new((0, 0), layout);
        let bo = placement.bottom_origin();
        let text_reader = TextReader::for_layout(&layout, 1.0);
        let bar_reader = BarReader::with_text(&text_reader);
        let count_reader = CountReader::for_layout(&layout, 1.0);
        let mut foreign_aim = AimReader::with_scale(layout.readout_text());
        foreign_aim.set_shadow_offsets(layout.readout_shadow());

        for (bi, bd) in backdrops.iter().enumerate() {
            let (elev, az) = angle_pairs[(ci + bi) % angle_pairs.len()];
            let weapon = weapon_cycle[(ci + bi) % weapon_cycle.len()];
            let sel = (ci + bi) % m284_slots.len();
            let hdr_amber = (ci + bi) % 4 == 0;
            let base = resize_backdrop(&bd.image, layout.width, layout.height);

            // 1. Positive standard gunner HUD frame.
            let mut buf = base.clone();
            let mut scene = GunnerScene::standard(weapon, elev, az, &m284_slots, sel);
            scene.hdr_amber = hdr_amber;
            draw_gunner_scene(&mut buf, layout, sprites, &scene);
            let raw = FrameView::rgb(&buf, layout.width, layout.height);
            let screen = Screen { view: raw, placement };

            aim_tot += 1;
            let anchor_x = match read_aim_frame(raw, placement, layout, bo) {
                AimResult::Read(r) => {
                    if r.elevation_text == elev && r.azimuth_text == az {
                        aim_ok += 1;
                    } else {
                        aim_wrong += 1;
                        details.push(format!("AIM WRONG {} {} want=({elev},{az}) got=({},{})", cfg.name, bd.id(), r.elevation_text, r.azimuth_text));
                    }
                    r.anchor_x
                }
                other => {
                    details.push(format!("AIM MISS  {} {} ({elev},{az}): {other:?}", cfg.name, bd.id()));
                    bo.0 + 934
                }
            };

            let lrem = loading_view(raw, placement, layout, bo);
            let lview = lrem.as_ref().map_or(raw, |r| r.view());

            if weapon_box(&lview, bo).is_some() {
                wbox_ok += 1;
            } else {
                details.push(format!("WBOX MISS {} {} {weapon} hdr={hdr_amber}", cfg.name, bd.id()));
            }
            let wgot = read_weapon_box_among_on_screen(&lview, Some(&screen), bo, &text_reader, &weapons);
            if wgot.as_deref() == Some(weapon) {
                wname_ok += 1;
            } else {
                details.push(format!("WNAME MISS {} {} want={weapon} got={wgot:?}", cfg.name, bd.id()));
            }

            if let Some(bl) = bar_reader.layout(&lview, bo, anchor_x) {
                if bl.cells == 5 && bl.shell_slots == 4 {
                    bar_ok += 1;
                } else {
                    details.push(format!("BAR WRONG {} {}: {bl:?}", cfg.name, bd.id()));
                }
                if gunner_bar_highlight(&lview, bo, &bl) == Some(sel) {
                    hilite_ok += 1;
                } else {
                    details.push(format!("HILITE MISS {} {} want={sel} got={:?}", cfg.name, bd.id(), gunner_bar_highlight(&lview, bo, &bl)));
                }
                let want_kind = mtc_vision::loading::icon_kind(m284_slots[sel].icon);
                let igot = icons.read_among(&lview, bo, &bl, sel, Some(&m284_kinds));
                if igot.as_ref().map(|m| m.kind) == Some(want_kind) {
                    icon_ok += 1;
                } else {
                    details.push(format!("ICON MISS {} {} slot={sel} want={want_kind} got={igot:?}", cfg.name, bd.id()));
                }
                let want_bags = m284_slots[sel].bags;
                let bgot = gunner_bar_bags(&lview, bo, &bl, sel);
                if bgot == want_bags {
                    bags_ok += 1;
                } else {
                    details.push(format!("BAGS MISS {} {} slot={sel} want={want_bags} got={bgot}", cfg.name, bd.id()));
                }
                let cgot = count_reader.read(&lview, bo, &bl, sel).map(|c| c.value);
                if cgot == Some(13) {
                    count_ok += 1;
                } else {
                    if cgot.is_some() {
                        count_wrong += 1;
                    }
                    details.push(format!("COUNT MISS {} {} slot={sel} got={cgot:?}", cfg.name, bd.id()));
                }
            } else {
                details.push(format!("BAR NONE  {} {}", cfg.name, bd.id()));
            }

            // 2. M270 R-key bags (cycles 1, 2, 3 bags under the R box across configs/backdrops).
            let r_bags = ((ci + bi) % 3) as u32 + 1;
            let r_slots = [
                SlotSpec { icon: "rocket", bags: r_bags, keyed_r: true, count: 12, suffix: None },
                m270_slots_2[1],
            ];
            let mut rbuf = base.clone();
            let mut rscene = GunnerScene::standard("227mm M269", "+31.51", "231.70", &r_slots, 0);
            rscene.unselected_style = UnselectedStyle::Ready;
            draw_gunner_scene(&mut rbuf, layout, sprites, &rscene);
            let rraw = FrameView::rgb(&rbuf, layout.width, layout.height);
            let rrem = loading_view(rraw, placement, layout, bo);
            let rview = rrem.as_ref().map_or(rraw, |r| r.view());
            let rlayout = BarLayout { cells: 3, shell_slots: 2, first_cell_x: bo.0 + 1117 };
            let rgot = gunner_bar_keyed_bags(&rview, bo, &rlayout, 0);
            if rgot == Some(r_bags) {
                rkey_ok += 1;
            } else {
                details.push(format!("RKEY MISS {} {} want={r_bags} got={rgot:?}", cfg.name, bd.id()));
            }

            // 3. Collapsed strip under full map (sampled on 1/3 of scenes to keep fast runs crisp).
            if (ci + bi) % 3 == 0 {
                strip_tot += 1;
                let mut sbuf = base.clone();
                let mut sscene = GunnerScene::standard("155 mm M284", "+14.55", "045.95", &m284_slots, sel);
                sscene.collapsed_under_map = true;
                draw_gunner_scene(&mut sbuf, layout, sprites, &sscene);
                let sraw = FrameView::rgb(&sbuf, layout.width, layout.height);
                let srem = loading_view(sraw, placement, layout, bo);
                let sview = srem.as_ref().map_or(sraw, |r| r.view());
                let bl_known = BarLayout { cells: 5, shell_slots: 4, first_cell_x: bo.0 + 1007 };
                if gunner_strip_highlight(&sview, bo, &bl_known) == Some(Some(sel)) {
                    strip_ok += 1;
                } else {
                    details.push(format!("STRIP MISS {} {} want={sel} got={:?}", cfg.name, bd.id(), gunner_strip_highlight(&sview, bo, &bl_known)));
                }
            }

            // 4. Negative cases: pure scenery (no HUD), notice pill only, scoreboard cover.
            neg_tot += 1;
            let braw = FrameView::rgb(&base, layout.width, layout.height);
            if matches!(read_aim_frame(braw, placement, layout, bo), AimResult::Read(_)) {
                fp_aim += 1;
                details.push(format!("FP AIM SCENERY {} {}", cfg.name, bd.id()));
            }
            if foreign_labels_found(&foreign_aim, braw, placement, layout, bo) {
                fp_foreign_scenery += 1;
                details.push(format!("FP FOREIGN SCENERY {} {}", cfg.name, bd.id()));
            }
            if foreign_labels_found(&foreign_aim, raw, placement, layout, bo) {
                fp_foreign_english += 1;
                details.push(format!("FP FOREIGN ENGLISH {} {}", cfg.name, bd.id()));
            }
            let brem = loading_view(braw, placement, layout, bo);
            let bview = brem.as_ref().map_or(braw, |r| r.view());
            if weapon_box(&bview, bo).is_some() {
                fp_wbox_scenery += 1;
                details.push(format!("FP WBOX SCENERY {} {}", cfg.name, bd.id()));
            }

            let mut nbuf = base.clone();
            draw_notice_pill(&mut nbuf, layout, "Squadmate Brienty pinged a vehicle");
            let nraw = FrameView::rgb(&nbuf, layout.width, layout.height);
            let nrem = loading_view(nraw, placement, layout, bo);
            let nview = nrem.as_ref().map_or(nraw, |r| r.view());
            if weapon_box(&nview, bo).is_some() {
                fp_wbox_notice += 1;
                details.push(format!("FP WBOX NOTICE {} {}", cfg.name, bd.id()));
            }

            // Empty scenery and the rangefinder "V" cell must never produce a false count.
            let dummy_bar = BarLayout { cells: 5, shell_slots: 4, first_cell_x: bo.0 + 1007 };
            if count_reader.read(&bview, bo, &dummy_bar, 1).is_some() {
                fp_count += 1;
                details.push(format!("FP COUNT SCENERY {} {}", cfg.name, bd.id()));
            }
            if count_reader.read(&lview, bo, &dummy_bar, 4).is_some() {
                fp_count += 1;
                details.push(format!("FP COUNT RANGEFINDER {} {}", cfg.name, bd.id()));
            }
            // Scoreboard cover over ammo bar: BarReader must reject dim covered headers.
            if (ci + bi) % 3 == 0 {
                let mut cbuf = base.clone();
                let mut cscene = GunnerScene::standard("155 mm M284", "+14.55", "045.95", &m284_slots, 1);
                cscene.scoreboard_cover = true;
                draw_gunner_scene(&mut cbuf, layout, sprites, &cscene);
                let craw = FrameView::rgb(&cbuf, layout.width, layout.height);
                let crem = loading_view(craw, placement, layout, bo);
                let cview = crem.as_ref().map_or(craw, |r| r.view());
                if bar_reader.layout(&cview, bo, bo.0 + 934).is_some() {
                    fp_scoreboard += 1;
                    details.push(format!("FP SCOREBOARD BAR {} {}", cfg.name, bd.id()));
                }
            }
        }
    }

    // Extreme overexposure & pure-white stress across all active configs.
    let mut stress_ok = 0usize;
    let mut stress_wrong = 0usize;
    let mut stress_tot = 0usize;
    for cfg in configs {
        let layout = cfg.layout;
        let placement = Placement::new((0, 0), layout);
        let bo = placement.bottom_origin();
        // Pure white (255, 255, 255) + overexposed snowfield.
        let mut cases = vec![("solid_white", solid_frame(layout.width, layout.height, [255, 255, 255]))];
        if let Some(snow) = backdrops.iter().find(|b| b.map == "snowy_fields") {
            let mut over = resize_backdrop(&snow.image, layout.width, layout.height);
            apply_overexpose(&mut over, 1.15, 25.0);
            cases.push(("overexposed_snow", over));
        }
        for (tag, mut buf) in cases {
            stress_tot += 1;
            let scene = GunnerScene::standard("155 mm M284", "-12.34", "270.85", &m284_slots, 1);
            draw_gunner_scene(&mut buf, layout, sprites, &scene);
            let raw = FrameView::rgb(&buf, layout.width, layout.height);
            match read_aim_frame(raw, placement, layout, bo) {
                AimResult::Read(r) if r.elevation_text == "-12.34" && r.azimuth_text == "270.85" => stress_ok += 1,
                AimResult::Read(r) => {
                    stress_wrong += 1;
                    details.push(format!("STRESS AIM WRONG {} {tag}: ({}, {})", cfg.name, r.elevation_text, r.azimuth_text));
                }
                other => details.push(format!("STRESS AIM MISS  {} {tag}: {other:?}", cfg.name)),
            }
        }
    }

    let mode = if full_mode() { "FULL" } else { "FAST" };
    println!("\n=== GUNNER HUD SYNTHETIC MATRIX ({mode}: {} configs x {} backdrops = {} scenes) ===", configs.len(), backdrops.len(), aim_tot);
    println!("  Angle readout   : {aim_ok}/{aim_tot} ok, wrong={aim_wrong}, scenery_fp={fp_aim}/{neg_tot}");
    println!("  Foreign label FP: scenery={fp_foreign_scenery}/{neg_tot}, english_hud={fp_foreign_english}/{aim_tot}");
    println!("  Angle white/HDR : {stress_ok}/{stress_tot} ok, wrong={stress_wrong}");
    println!("  Weapon box      : {wbox_ok}/{aim_tot} ok, scenery_fp={fp_wbox_scenery}/{neg_tot}, notice_fp={fp_wbox_notice}/{neg_tot}");
    println!("  Weapon name     : {wname_ok}/{aim_tot} ok");
    println!("  Ammo bar layout : {bar_ok}/{aim_tot} ok, scoreboard_fp={fp_scoreboard}");
    println!("  Selected slot   : {hilite_ok}/{aim_tot} ok");
    println!("  Shell icon      : {icon_ok}/{aim_tot} ok");
    println!("  Charge bags     : {bags_ok}/{aim_tot} ok");
    println!("  M270 R-key bags : {rkey_ok}/{aim_tot} ok");
    println!("  Slot count (13) : {count_ok}/{aim_tot} ok, wrong={count_wrong}, fp={fp_count}");
    println!("  Collapsed strip : {strip_ok}/{strip_tot} ok");
    if !details.is_empty() {
        println!("\n  --- FIRST 40 DETAILS (total {}) ---", details.len());
        for d in details.iter().take(40) {
            println!("    {d}");
        }
    }

    // Hard zero-tolerance invariants: never misread, never false-trigger on scenery or notice pills.
    assert_eq!(aim_wrong, 0, "angle readout misread on real backdrops");
    assert_eq!(stress_wrong, 0, "angle readout misread on pure white / HDR snow");
    assert_eq!(fp_aim, 0, "angle readout false positive on empty scenery");
    assert_eq!(fp_foreign_scenery, 0, "foreign labels false positive on empty scenery");
    assert_eq!(fp_foreign_english, 0, "foreign labels false positive on English gunner HUD");
    assert_eq!(fp_wbox_scenery, 0, "weapon box false positive on empty scenery");
    assert_eq!(fp_wbox_notice, 0, "weapon box false positive on squadmate notice pill");
    assert_eq!(fp_scoreboard, 0, "ammo bar false positive under scoreboard cover");
    assert!(wbox_ok * 100 >= aim_tot * 99, "weapon box missed too often: {wbox_ok}/{aim_tot}");
    assert!(wname_ok * 100 >= aim_tot * 99, "weapon name missed too often: {wname_ok}/{aim_tot}");
    assert!(bar_ok * 1000 >= aim_tot * 995, "ammo bar layout missed too often: {bar_ok}/{aim_tot}");
    assert!(hilite_ok * 1000 >= aim_tot * 995, "ammo bar highlight missed too often: {hilite_ok}/{aim_tot}");
    assert!(bags_ok * 1000 >= aim_tot * 995, "charge bags missed too often: {bags_ok}/{aim_tot}");
    assert!(rkey_ok * 100 >= aim_tot * 99, "M270 R-key bags missed too often: {rkey_ok}/{aim_tot}");
    assert_eq!(count_wrong, 0, "remaining ammo count misread (e.g. 13 -> 3)");
    assert_eq!(fp_count, 0, "remaining ammo count false positive on empty scenery or rangefinder");
}

/// Diagnoses loading menu cards, charge rows, shell icons, card names/VEL, hover detail box,
/// loader weapon strip, and countdown bar (normal, X move exclusion, E quick reload, blank FP).
#[test]
fn loading_menu_and_countdown_matrix() {
    let backdrops = active_backdrops();
    if backdrops.is_empty() {
        eprintln!("skipped: datasets/backdrops not present");
        return;
    }
    let configs = active_configs();
    let Some(sprites) = SpriteBank::get() else {
        eprintln!("skipped: reference icons not present");
        return;
    };
    let icons = ShellIcons::new();
    let weapons = all_artillery_weapons();

    let m284_cards = [
        CardSpec { icon: "time-fuze", name: "M107 High...", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
        CardSpec { icon: "he", name: "M107", velocity_ms: 563, bags: 2, selected_charge: Some(1), count: 14 },
        CardSpec { icon: "proximity-fuze", name: "M107 High...", velocity_ms: 377, bags: 1, selected_charge: Some(0), count: 14 },
        CardSpec { icon: "smoke-shell", name: "M110", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
    ];
    let card_names_cand: Vec<String> = ["M107 High...", "M107", "M110", "3OF45", "3OF45 Proxy"].map(String::from).to_vec();
    let card_vels_cand: Vec<u32> = vec![684, 563, 377, 548];
    let m284_kinds = ["TIME FUZE", "HE", "PROXIMITY FUZE", "SMOKE"];

    let (mut menu_ok, mut charge_ok, mut card_bags_ok, mut card_icon_ok, mut card_text_ok) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut hover_ok, mut loader_ok, mut loader_wrong) = (0usize, 0usize, 0usize);
    let (mut cd_ok, mut cd_move_ok, mut cd_quick_ok, mut cd_fp) = (0usize, 0usize, 0usize, 0usize);
    let (mut tot, mut menu_sub_tot) = (0usize, 0usize);
    let mut details: Vec<String> = Vec::new();

    for (ci, cfg) in configs.iter().enumerate() {
        let layout = cfg.layout;
        let placement = Placement::new((0, 0), layout);
        let bo = placement.bottom_origin();
        let text_reader = TextReader::for_layout(&layout, 1.0);

        for (bi, bd) in backdrops.iter().enumerate() {
            tot += 1;
            let base = resize_backdrop(&bd.image, layout.width, layout.height);

            // 1. Gunner loading menu (4 cards, Low/Med/High charges, bags, icons, names & VEL).
            let mut mbuf = base.clone();
            let mscene = LoadingMenuScene {
                cards: &m284_cards,
                shift_y: 0.0,
                hover_card: None,
                loader_weapon: None, primary: synth::AMBER,
            };
            draw_loading_menu(&mut mbuf, layout, sprites, &mscene);
            let mraw = FrameView::rgb(&mbuf, layout.width, layout.height);
            let mrem = loading_view(mraw, placement, layout, bo);
            let mview = mrem.as_ref().map_or(mraw, |r| r.view());
            let screen = Screen { view: mraw, placement };

            if let Some(menu) = mtc_vision::loading::checked_menu(&mview, bo, read_menu(&mview, bo), Some(4)) {
                if menu.seat == MenuSeat::Gunner && menu.cards.len() == 4 {
                    menu_ok += 1;
                    let want_charges = [CardCharge::Selected(Charge::High), CardCharge::Selected(Charge::Medium), CardCharge::Selected(Charge::Low), CardCharge::Selected(Charge::High)];
                    if menu.cards.iter().zip(want_charges).all(|(c, w)| c.charge == w) {
                        charge_ok += 1;
                    } else {
                        details.push(format!("MENU CHARGE {} {}: {:?}", cfg.name, bd.id(), menu.cards.iter().map(|c| c.charge).collect::<Vec<_>>()));
                    }
                    let want_bags = [3u32, 2, 1, 3];
                    if menu.cards.iter().zip(want_bags).all(|(c, w)| c.bags == w) {
                        card_bags_ok += 1;
                    } else {
                        details.push(format!("MENU BAGS {} {}: {:?}", cfg.name, bd.id(), menu.cards.iter().map(|c| c.bags).collect::<Vec<_>>()));
                    }
                    let icons_match = (0..4).all(|i| {
                        let wk = mtc_vision::loading::icon_kind(m284_cards[i].icon);
                        icons.read_card_among(&mview, bo, &menu, i, Some(&m284_kinds)).map(|m| m.kind) == Some(wk)
                    });
                    if icons_match {
                        card_icon_ok += 1;
                    } else {
                        details.push(format!("MENU ICONS {} {}", cfg.name, bd.id()));
                    }
                    let texts = read_card_texts_among(
                        &mview,
                        bo,
                        &menu,
                        &text_reader,
                        &|| card_vels_cand.clone(),
                        &|_| card_names_cand.clone(),
                        &screen,
                    );
                    let texts_match = texts.len() == 4
                        && texts[1].name.as_deref() == Some("M107")
                        && texts[1].velocity == Some(563)
                        && texts[3].name.as_deref() == Some("M110")
                        && texts[3].velocity == Some(684);
                    if texts_match {
                        card_text_ok += 1;
                    } else {
                        details.push(format!("MENU TEXTS {} {}: {:?}", cfg.name, bd.id(), texts));
                    }
                } else {
                    details.push(format!("MENU WRONG {} {}: seat={:?} cards={}", cfg.name, bd.id(), menu.seat, menu.cards.len()));
                }
            } else {
                details.push(format!("MENU NONE {} {}", cfg.name, bd.id()));
            }

            // 2. Hover detail box + Loader seat menu + loader weapon strip (sampled 1/3).
            if (ci + bi) % 3 == 0 {
                menu_sub_tot += 1;
                let mut hbuf = base.clone();
                let hscene = LoadingMenuScene {
                    cards: &m284_cards,
                    shift_y: 0.0,
                    hover_card: Some(1),
                    loader_weapon: None, primary: synth::AMBER,
                };
                draw_loading_menu(&mut hbuf, layout, sprites, &hscene);
                let hraw = FrameView::rgb(&hbuf, layout.width, layout.height);
                let hrem = loading_view(hraw, placement, layout, bo);
                let hview = hrem.as_ref().map_or(hraw, |r| r.view());
                if let Some(hm) = mtc_vision::loading::checked_menu(&hview, bo, read_menu(&hview, bo), Some(4)) {
                    if hm.cards.len() == 4 && hm.cards[1].charge == CardCharge::Hidden {
                        hover_ok += 1;
                    } else {
                        details.push(format!("HOVER MISS {} {}: {:?}", cfg.name, bd.id(), hm.cards.iter().map(|c| c.charge).collect::<Vec<_>>()));
                    }
                } else {
                    details.push(format!("HOVER MENU NONE {} {}", cfg.name, bd.id()));
                }

                let mut lbuf = base.clone();
                let lscene = LoadingMenuScene {
                    cards: &m284_cards[..2],
                    shift_y: LOADER_SHIFT as f64,
                    hover_card: None,
                    loader_weapon: Some(("155 mm M284", false)), primary: synth::AMBER,
                };
                draw_loading_menu(&mut lbuf, layout, sprites, &lscene);
                let lraw = FrameView::rgb(&lbuf, layout.width, layout.height);
                let lrem = loading_view(lraw, placement, layout, bo);
                let lview = lrem.as_ref().map_or(lraw, |r| r.view());
                // The loader seat shows no bar: its menu is checked with no slot count. Read at
                // another seat's place or as another number of cards is read wrong.
                let lm = mtc_vision::loading::checked_menu(&lview, bo, read_menu(&lview, bo), None);
                let lm_ok = lm.as_ref().is_some_and(|m| m.seat == MenuSeat::Loader && m.cards.len() == 2);
                if lm.as_ref().is_some_and(|_| !lm_ok) {
                    loader_wrong += 1;
                    details.push(format!("LOADER MENU WRONG {} {}: {:?}", cfg.name, bd.id(), lm.as_ref().map(|m| (m.seat, m.cards.len()))));
                }
                let wl_ok = read_weapon_label_among(&lview, bo, &text_reader, &weapons).as_deref() == Some("155 mm M284");
                if lm_ok && wl_ok {
                    loader_ok += 1;
                } else {
                    details.push(format!("LOADER MISS {} {}: menu={lm_ok} label={wl_ok}", cfg.name, bd.id()));
                }
            }

            // 3. Countdown bar: normal reload, X (Move ammo -> excluded), E (QuickReload), and blank scenery (0 FP).
            let mut c1 = base.clone();
            draw_countdown(&mut c1, layout, &CountdownScene { fill: 0.45, fill_rgb: [135.0, 135.0, 135.0], key: None, seconds_text: "4.2s" });
            let r1 = FrameView::rgb(&c1, layout.width, layout.height);
            let m1 = loading_view(r1, placement, layout, bo);
            let v1 = m1.as_ref().map_or(r1, |r| r.view());
            let p1 = countdown_progress(&v1, bo);
            let k1 = countdown_key(&v1, bo, &COUNTDOWN_BOX);
            if countdown_shown(&v1, bo) && p1.is_some_and(|v| (v - 0.45).abs() < 0.12) && k1.is_none() {
                cd_ok += 1;
            } else {
                details.push(format!("CD NORMAL {} {}: shown={} prog={p1:?} key={k1:?}", cfg.name, bd.id(), countdown_shown(&v1, bo)));
            }

            let mut c2 = base.clone();
            draw_countdown(&mut c2, layout, &CountdownScene { fill: 0.60, fill_rgb: [135.0, 135.0, 135.0], key: Some(CountdownKey::Move), seconds_text: "3.1s" });
            let r2 = FrameView::rgb(&c2, layout.width, layout.height);
            let m2 = loading_view(r2, placement, layout, bo);
            let v2 = m2.as_ref().map_or(r2, |r| r.view());
            if countdown_shown(&v2, bo) && countdown_key(&v2, bo, &COUNTDOWN_BOX) == Some(CountdownKey::Move) {
                cd_move_ok += 1;
            } else {
                details.push(format!("CD MOVE_X {} {}: shown={} key={:?}", cfg.name, bd.id(), countdown_shown(&v2, bo), countdown_key(&v2, bo, &COUNTDOWN_BOX)));
            }

            let mut c3 = base.clone();
            draw_countdown(&mut c3, layout, &CountdownScene { fill: 0.55, fill_rgb: [195.0, 65.0, 65.0], key: Some(CountdownKey::QuickReload), seconds_text: "2.4s" });
            let r3 = FrameView::rgb(&c3, layout.width, layout.height);
            let m3 = loading_view(r3, placement, layout, bo);
            let v3 = m3.as_ref().map_or(r3, |r| r.view());
            if countdown_shown(&v3, bo) && countdown_key(&v3, bo, &COUNTDOWN_BOX) == Some(CountdownKey::QuickReload) {
                cd_quick_ok += 1;
            } else {
                details.push(format!("CD QUICK_E {} {}: shown={} key={:?}", cfg.name, bd.id(), countdown_shown(&v3, bo), countdown_key(&v3, bo, &COUNTDOWN_BOX)));
            }

            let rb = FrameView::rgb(&base, layout.width, layout.height);
            let mb = loading_view(rb, placement, layout, bo);
            let vb = mb.as_ref().map_or(rb, |r| r.view());
            if countdown_shown(&vb, bo) {
                cd_fp += 1;
                details.push(format!("FP COUNTDOWN SCENERY {} {}", cfg.name, bd.id()));
            }
        }
    }

    let mode = if full_mode() { "FULL" } else { "FAST" };
    println!("\n=== LOADING MENU & COUNTDOWN MATRIX ({mode}: {} configs x {} backdrops = {} scenes) ===", configs.len(), backdrops.len(), tot);
    println!("  Menu cards (4)  : {menu_ok}/{tot} ok");
    println!("  Charge rows     : {charge_ok}/{tot} ok");
    println!("  Card bags       : {card_bags_ok}/{tot} ok");
    println!("  Card icons      : {card_icon_ok}/{tot} ok");
    println!("  Card name & VEL : {card_text_ok}/{tot} ok");
    println!("  Hover detail    : {hover_ok}/{menu_sub_tot} ok");
    println!("  Loader seat+lbl : {loader_ok}/{menu_sub_tot} ok, menu read wrong {loader_wrong}");
    println!("  Countdown norm  : {cd_ok}/{tot} ok");
    println!("  Countdown X key : {cd_move_ok}/{tot} ok");
    println!("  Countdown E key : {cd_quick_ok}/{tot} ok");
    println!("  Countdown FP    : {cd_fp}/{tot}");
    if !details.is_empty() {
        println!("\n  --- FIRST 40 DETAILS (total {}) ---", details.len());
        for d in details.iter().take(40) {
            println!("    {d}");
        }
        // The menus' misses all: fewer than the countdown's.
        println!("\n  --- MENU DETAILS ---");
        for d in details.iter().filter(|d| !d.starts_with("CD ")) {
            println!("    {d}");
        }
    }

    assert_eq!(cd_fp, 0, "countdown false positive on empty scenery");
    assert!(menu_ok * 100 >= tot * 99, "loading menu missed too often: {menu_ok}/{tot}");
    assert!(charge_ok * 100 >= tot * 99, "loading menu charge rows missed too often: {charge_ok}/{tot}");
    assert!(card_bags_ok * 100 >= tot * 99, "loading menu card bags missed too often: {card_bags_ok}/{tot}");
    assert!(cd_ok * 100 >= tot * 97, "normal countdown missed too often: {cd_ok}/{tot}");
    assert!(cd_move_ok * 100 >= tot * 97, "X move-ammo key cap missed too often: {cd_move_ok}/{tot}");
    assert!(cd_quick_ok * 100 >= tot * 97, "E quick-reload key cap missed too often: {cd_quick_ok}/{tot}");
}

/// Menus of one to four cards at the gunner's and the loader's place, read as the HUD does: the
/// gunner's checked against the open bar's slot count, and with no count as over a folded bar; the
/// loader's with no count (the loader sees no bar). Never another number of cards, another seat or
/// another charge.
#[test]
fn loading_menu_counts() {
    let backdrops = active_backdrops();
    let Some(sprites) = SpriteBank::get().filter(|_| !backdrops.is_empty()) else {
        eprintln!("skipped: backdrops or reference icons not present");
        return;
    };
    let cards = [
        CardSpec { icon: "time-fuze", name: "M107 High...", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
        CardSpec { icon: "he", name: "M107", velocity_ms: 563, bags: 2, selected_charge: Some(1), count: 14 },
        CardSpec { icon: "proximity-fuze", name: "M107 High...", velocity_ms: 377, bags: 1, selected_charge: Some(0), count: 14 },
        CardSpec { icon: "smoke-shell", name: "M110", velocity_ms: 684, bags: 3, selected_charge: Some(2), count: 14 },
    ];
    let want = [Charge::High, Charge::Medium, Charge::Low, Charge::High];
    let cases = ["gunner, slot count known", "gunner, slot count unknown", "loader"];
    // Per case: right (every charge read), right with a charge not read, wrong, not read.
    let mut tally = [[0usize; 4]; 3];
    let mut by_count = [[[0usize; 4]; 4]; 3];
    let mut details = Vec::new();
    for (ci, cfg) in active_configs().iter().enumerate() {
        let layout = cfg.layout;
        let placement = Placement::new((0, 0), layout);
        let bo = placement.bottom_origin();
        for (bi, bd) in backdrops.iter().enumerate() {
            let n = 1 + (ci + bi) % 4;
            let base = resize_backdrop(&bd.image, layout.width, layout.height);
            for (seat, shift) in [(MenuSeat::Gunner, 0), (MenuSeat::Loader, LOADER_SHIFT)] {
                let mut buf = base.clone();
                let loader_weapon = (seat == MenuSeat::Loader).then_some(("155 mm M284", false));
                draw_loading_menu(&mut buf, layout, sprites, &LoadingMenuScene { cards: &cards[..n], shift_y: f64::from(shift), hover_card: None, loader_weapon, primary: synth::AMBER });
                let raw = FrameView::rgb(&buf, layout.width, layout.height);
                let rem = loading_view(raw, placement, layout, bo);
                let view = rem.as_ref().map_or(raw, |r| r.view());
                let read = read_menu(&view, bo);
                let checks: &[(usize, Option<usize>)] = if seat == MenuSeat::Gunner { &[(0, Some(n)), (1, None)] } else { &[(2, None)] };
                for &(case, slots) in checks {
                    let at = format!("{} {} {}, {n} cards", cases[case], cfg.name, bd.id());
                    let outcome = match mtc_vision::loading::checked_menu(&view, bo, read.clone(), slots) {
                        Some(m) if m.seat == seat && m.cards.len() == n && m.cards.iter().zip(want).all(|(c, w)| !matches!(c.charge, CardCharge::Selected(g) if g != w)) => {
                            if m.cards.iter().zip(want).all(|(c, w)| c.charge == CardCharge::Selected(w)) {
                                0
                            } else {
                                details.push(format!("CHARGE UNREAD {at}: {:?}", m.cards.iter().map(|c| c.charge).collect::<Vec<_>>()));
                                1
                            }
                        }
                        Some(m) => {
                            details.push(format!("WRONG {at}: {:?} {} cards {:?}", m.seat, m.cards.len(), m.cards.iter().map(|c| c.charge).collect::<Vec<_>>()));
                            2
                        }
                        None => {
                            details.push(format!("NOT READ {at}"));
                            3
                        }
                    };
                    tally[case][outcome] += 1;
                    by_count[case][n - 1][outcome] += 1;
                }
            }
        }
    }
    println!("\n=== LOADING MENU CARD COUNTS ({} configs x {} backdrops, 1-4 cards) ===", active_configs().len(), backdrops.len());
    for (case, name) in cases.iter().enumerate() {
        let [right, uncharged, wrong, unread] = tally[case];
        println!("  {name}: right {right}, a charge not read {uncharged}, wrong {wrong}, not read {unread}; by cards (right, charge, wrong, not read) {:?}", by_count[case]);
    }
    for d in details.iter().filter(|d| d.starts_with("WRONG")) {
        println!("    {d}");
    }
    for d in details.iter().filter(|d| !d.starts_with("WRONG")).take(30) {
        println!("    {d}");
    }
    assert_eq!(tally.iter().map(|t| t[2]).sum::<usize>(), 0, "a menu read as another number of cards, seat or charge");
}

/// The whole bar is read beside the readout wherever the label was matched: windows players have
/// (the small ones, where a screen pixel is most, among them), with the readout matched at its text
/// size and 5 % off it, beside bars centred on their cells and on a wider name.
#[test]
fn the_bar_is_read_whole_in_any_window() {
    let Some(sprites) = SpriteBank::get() else {
        eprintln!("skipped: reference icons not present");
        return;
    };
    let windows = [
        (800, 599, 96),
        (1256, 801, 96),
        (1366, 738, 96),
        (1541, 866, 96),
        (1912, 798, 96),
        (1924, 965, 96),
        (1920, 1009, 96),
        (1920, 1080, 96),
        (1920, 1080, 120),
        (2560, 1440, 120),
        (2560, 1600, 144),
        (3840, 2160, 168),
    ];
    let mut read = 0;
    for (width, height, dpi) in windows {
        let layout = UiLayout { width, height, dpi };
        let placement = Placement::new((0, 0), layout);
        let bo = placement.bottom_origin();
        let bars = BarReader::with_text(&TextReader::for_layout(&layout, 1.0));
        for (cells, name_row) in [(2, None), (3, None), (4, None), (5, None), (2, Some(172.0)), (3, Some(240.0))] {
            let slots: Vec<SlotSpec> = (1..cells).map(|_| SlotSpec { icon: "he", bags: 1, keyed_r: false, count: 13, suffix: None }).collect();
            let mut buf: Vec<u8> = (0..width * height).flat_map(|p| [40 + ((p % width / 7 + p / width / 5) % 9) as u8; 3]).collect();
            let mut scene = GunnerScene::standard("155 mm M284", "+14.55", "045.95", &slots, 0);
            scene.name_row = name_row;
            draw_gunner_scene(&mut buf, layout, sprites, &scene);
            let raw = FrameView::rgb(&buf, width, height);
            let loading = loading_view(raw, placement, layout, bo);
            let loading = loading.as_ref().map_or(raw, |r| r.view());
            let area = AimReader::whole_region(bo);
            let (x, y, w, h) = placement.bottom_source(area, (width, height));
            let area = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(x, y, w as u32, h as u32), area));
            let area = area.as_ref().map_or(raw, |r| r.view());
            for size in [0.95, 1.0, 1.05] {
                let mut aim = AimReader::with_scale(layout.readout_text().times(size));
                aim.set_shadow_offsets(layout.readout_shadow());
                let Some(anchor_x) = (0..4).find_map(|_| match aim.read(&area, bo) {
                    AimResult::Read(r) => Some(r.anchor_x),
                    _ => None,
                }) else {
                    assert_ne!(size, 1.0, "readout not read at {width}x{height}");
                    continue;
                };
                let l = bars.layout(&loading, bo, anchor_x);
                assert_eq!(l.map(|l| (l.shell_slots, l.cells)), Some((cells - 1, cells)), "{width}x{height} at {dpi} dpi, name row {name_row:?}, text x{size}, anchor {}", anchor_x - bo.0);
                read += 1;
            }
        }
    }
    println!("bars read whole: {read}");
}

/// Beside a weapon name of any width over the cells', so that the bar stands anywhere from a
/// centred bar's place to past the next one, and with the label matched at any pixel it is at on
/// players' displays: the whole bar is read. Only where the name is a cell wider than the cells does
/// the bar stand as a centred one of one more cell would with that cell covered: not read there, and
/// no gun's name is that wide.
#[test]
fn a_bar_is_read_whole_beside_a_name_of_any_width() {
    let Some(sprites) = SpriteBank::get() else {
        eprintln!("skipped: reference icons not present");
        return;
    };
    let windows = [(1366, 738, 96), (1600, 860, 96), (1920, 1009, 96), (1920, 1080, 96), (2560, 1369, 96), (2560, 1440, 120), (2560, 1600, 144), (3840, 2160, 168)];
    let sweep = |(width, height, dpi): (u32, u32, u32)| -> (usize, Vec<String>) {
        let layout = UiLayout { width, height, dpi };
        let placement = Placement::new((0, 0), layout);
        let bo = placement.bottom_origin();
        let text = TextReader::for_layout(&layout, 1.0);
        let (mut reads, mut wrong) = (0, Vec::new());
        for cells in 2..=4usize {
            let slots: Vec<SlotSpec> = (1..cells).map(|_| SlotSpec { icon: "he", bags: 1, keyed_r: false, count: 13, suffix: None }).collect();
            for wider in (0..=70).step_by(2) {
                let row = (69 * cells - 4 + wider) as f64;
                let mut buf: Vec<u8> = (0..width * height).flat_map(|p| [40 + ((p % width / 7 + p / width / 5) % 9) as u8; 3]).collect();
                let mut scene = GunnerScene::standard("155 mm M284", "+14.55", "045.95", &slots, 0);
                scene.name_row = Some(row);
                draw_gunner_scene(&mut buf, layout, sprites, &scene);
                let raw = FrameView::rgb(&buf, width, height);
                let loading = loading_view(raw, placement, layout, bo);
                let loading = loading.as_ref().map_or(raw, |r| r.view());
                let AimResult::Read(r) = read_aim_frame(raw, placement, layout, bo) else {
                    wrong.push(format!("{width}x{height} {cells} cells, name {wider} wider: readout not read"));
                    continue;
                };
                for off in [-3, -1, 0, 1] {
                    reads += 1;
                    let l = BarReader::with_text(&text).layout(&loading, bo, r.anchor_x + off);
                    let a_cell_wider = (64..=74).contains(&wider);
                    if l.map(|l| (l.shell_slots, l.cells)) != Some((cells - 1, cells)) && !(a_cell_wider && l.is_none()) {
                        wrong.push(format!("{width}x{height} at {dpi} dpi, {cells} cells, name {wider} wider, label {off:+}: {:?}", l.map(|l| (l.shell_slots, l.cells))));
                    }
                }
            }
        }
        (reads, wrong)
    };
    let results: Vec<(usize, Vec<String>)> = std::thread::scope(|s| windows.map(|w| s.spawn({ let sweep = &sweep; move || sweep(w) })).into_iter().map(|t| t.join().expect("sweep")).collect());
    let reads: usize = results.iter().map(|r| r.0).sum();
    let wrong: Vec<&String> = results.iter().flat_map(|r| &r.1).collect();
    let (missed, misread): (Vec<&&String>, Vec<&&String>) = wrong.iter().partition(|w| w.ends_with("None"));
    println!("bars beside wider names: {reads} read, {} missed, {} read wrong", missed.len(), misread.len());
    for w in wrong.iter().take(12) {
        println!("  {w}");
    }
    assert!(wrong.is_empty(), "{} of {reads} bars not read whole", wrong.len());
}
