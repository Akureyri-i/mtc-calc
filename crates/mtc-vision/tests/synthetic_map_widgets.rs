//! Unified synthetic recognition test suite for left-side HUD widgets (GUN barrel ring,
//! crew seat menu) and the full map/marker/arrow/impact pipeline across all 12 active maps.
//!
//! Runs in fast daily mode by default (7 representative display configs x 12 active maps).
//! Set `MTC_SYNTH_FULL=1` for the full release sweep (all 15 display configs x all 90 clean
//! backdrops across all 12 maps).

mod synth;

use mtc_vision::game_ui::SeatColumn;
use mtc_vision::gun_ring;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::locate;
use mtc_vision::map::arrow::find_player_arrow_at;
use mtc_vision::map::impacts::read_impacts_at;
use mtc_vision::map::markers::MarkerReader;
use mtc_vision::map::zoom::V1Registrar;
use mtc_vision::map::{CueReader, MapTransform, MapView};
use mtc_vision::seats::{SeatKind, SeatReader};
use mtc_vision::FrameView;

use synth::map_scene::{
    MapBank, draw_impact_x, draw_map_container, draw_map_cues, draw_marker, draw_player_arrow,
    draw_scope_surround, draw_scoreboard_clutter, draw_marker_sprite, teach_marker_reader,
};
use synth::widgets::{
    SeatSpec, draw_gun_ring_sprite, draw_seat_menu, draw_status_ring_procedural,
};
use synth::{
    Backdrop, active_backdrops, active_configs, full_mode, resize_backdrop, solid_frame,
};

fn angle_diff_deg(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(360.0);
    if d > 180.0 { 360.0 - d } else { d }
}

fn remap_map_view<'a>(
    raw: FrameView<'a>,
    placement: &Placement,
    layout: &UiLayout,
    view: MapView,
) -> (Option<mtc_vision::layout::Remapped>, (i32, i32)) {
    let bo = placement.bottom_origin();
    let rect = view.frame_rect(bo);
    let (sx, sy, sw, sh) = placement.map_source(view, rect, (layout.width, layout.height));
    let rem = (!placement.is_reference()).then(|| {
        placement.map_remap(view, &raw.sub(sx, sy, sw as u32, sh as u32), rect)
    });
    (rem, bo)
}

fn pick_backdrop_for_map<'a>(backdrops: &'a [&'static Backdrop], map_id: &str, idx: usize) -> &'static Backdrop {
    let matching: Vec<&'static Backdrop> = backdrops.iter().copied().filter(|b| b.map == map_id).collect();
    if !matching.is_empty() {
        matching[idx % matching.len()]
    } else {
        backdrops[idx % backdrops.len()]
    }
}

/// Diagnoses GUN barrel health ring (captured calibration sprites, arbitrary procedural healths,
/// non-GUN decoys, empty backdrops) and Crew Seat Menu (all 7 roles, taken/dying/KO/empty,
/// columns, passenger offset, driver sway, own-seat name learning, dimmed overlay, 0-FP).
#[test]
fn gun_ring_and_seats_matrix() {
    let backdrops = active_backdrops();
    if backdrops.is_empty() {
        eprintln!("skipped: datasets/backdrops not present");
        return;
    }
    let configs = active_configs();

    let (mut ring_sprite_ok, mut ring_sprite_tot) = (0usize, 0usize);
    let (mut ring_proc_ok, mut ring_proc_tot) = (0usize, 0usize);
    let (mut ring_decoy_fp, mut ring_empty_fp, mut ring_neg_tot) = (0usize, 0usize, 0usize);

    let (mut seat_all7_ok, mut seat_all7_tot) = (0usize, 0usize);
    let (mut seat_dying_ok, mut seat_dying_tot) = (0usize, 0usize);
    let (mut seat_sway_ok, mut seat_sway_tot) = (0usize, 0usize);
    let (mut seat_pass_ok, mut seat_pass_tot) = (0usize, 0usize);
    let (mut seat_own_ok, mut seat_own_tot) = (0usize, 0usize);
    let (mut seat_dim_fp, mut seat_empty_fp, mut seat_neg_tot) = (0usize, 0usize, 0usize);

    let mut failures: Vec<String> = Vec::new();
    let mut record = |msg: String| {
        if failures.len() < 40 {
            failures.push(msg);
        }
    };

    let sprite_cases = [
        ("gunring_100", 1.00f32),
        ("gunring_055", 0.55f32),
        ("gunring_020", 0.20f32),
        ("gunring_000", 0.00f32),
    ];
    let proc_healths = [0.85f32, 0.42f32, 0.08f32];

    let all7_rows = vec![
        SeatSpec::taken(SeatKind::Driver, 1.0, "DriverOne"),
        SeatSpec::taken(SeatKind::Gunner, 0.92, "ArtilleryAce"),
        SeatSpec::taken(SeatKind::Commander, 0.48, "SpotterCmd"),
        SeatSpec::taken(SeatKind::Loader, 0.22, "FastLoader"),
        SeatSpec::empty(SeatKind::Passenger),
        SeatSpec::taken(SeatKind::BowGunner, 0.85, "BowMG"),
        SeatSpec::empty(SeatKind::AaGunner),
    ];
    let dying_rows = vec![
        SeatSpec::taken(SeatKind::Driver, 0.0, "KnockedDrv"),
        SeatSpec::taken(SeatKind::Gunner, 0.05, "ArtilleryAce"),
        SeatSpec::taken(SeatKind::Commander, 0.30, "HurtCmd"),
        SeatSpec::taken(SeatKind::Loader, 0.02, "CriticalLdr"),
        SeatSpec::empty(SeatKind::Passenger),
    ];

    for (ci, cfg) in configs.iter().enumerate() {
        let layout = cfg.layout;
        let placement = Placement::new((0, 0), layout);

        for (bi, bd) in backdrops.iter().enumerate() {
            let base = resize_backdrop(&bd.image, layout.width, layout.height);

            // 0-FP empty scenery for both gun_ring and SeatReader.
            {
                let view = FrameView::rgb(&base, layout.width, layout.height);
                ring_neg_tot += 1;
                if let Some(g) = gun_ring::read(&view, &placement, 1.0) {
                    ring_empty_fp += 1;
                    record(format!("ring empty FP {} {}: {:.2}", cfg.name, bd.id(), g.health));
                }
                seat_neg_tot += 1;
                if let Some(m) = SeatReader::new().read(&view, &placement, &SeatColumn::ALL) {
                    seat_empty_fp += 1;
                    record(format!("seat empty FP {} {}: {} rows", cfg.name, bd.id(), m.rows.len()));
                }
            }

            // Decoy non-GUN status ring ("TRT") -> must return None.
            {
                let mut frame = base.clone();
                draw_status_ring_procedural(&mut frame, &layout, 0, 0.78, false, 1.0);
                let view = FrameView::rgb(&frame, layout.width, layout.height);
                if let Some(g) = gun_ring::read(&view, &placement, 1.0) {
                    ring_decoy_fp += 1;
                    record(format!("ring decoy TRT FP {} {}: {:.2} label={:.2}", cfg.name, bd.id(), g.health, g.label));
                }
            }

            // Captured RGBA gun ring calibration sprite (rotate through all 4 health sprites).
            {
                let (skey, want_h) = sprite_cases[(ci + bi) % sprite_cases.len()];
                let mut frame = base.clone();
                if draw_gun_ring_sprite(&mut frame, &layout, skey, 1.0) {
                    let view = FrameView::rgb(&frame, layout.width, layout.height);
                    ring_sprite_tot += 1;
                    match gun_ring::read(&view, &placement, 1.0) {
                        Some(g) if (g.health - want_h).abs() <= 0.05 => ring_sprite_ok += 1,
                        other => record(format!("ring sprite {skey} {} {}: got {other:?} want {want_h:.2}", cfg.name, bd.id())),
                    }
                }
            }

            // Procedural gun ring at arbitrary healths.
            {
                let want_h = proc_healths[(ci + bi) % proc_healths.len()];
                let mut frame = base.clone();
                draw_status_ring_procedural(&mut frame, &layout, 0, want_h, true, 1.0);
                let view = FrameView::rgb(&frame, layout.width, layout.height);
                ring_proc_tot += 1;
                match gun_ring::read(&view, &placement, 1.0) {
                    Some(g) if (g.health - want_h).abs() <= 0.04 => ring_proc_ok += 1,
                    other => record(format!("ring proc {want_h:.2} {} {}: got {other:?}", cfg.name, bd.id())),
                }
            }

            // Seat menu: all 7 roles + GUN ring beside it + own-seat name learning.
            {
                let mut frame = base.clone();
                draw_status_ring_procedural(&mut frame, &layout, 0, 0.90, true, 1.0);
                draw_seat_menu(&mut frame, &layout, SeatColumn::BesideStatus, false, (0.0, 0.0), &all7_rows, 1.0);
                let view = FrameView::rgb(&frame, layout.width, layout.height);
                let mut reader = SeatReader::new();
                seat_all7_tot += 1;
                match reader.read(&view, &placement, &SeatColumn::ALL) {
                    Some(menu) => {
                        let got: Vec<(SeatKind, bool)> = menu.rows.iter().map(|r| (r.kind, r.taken)).collect();
                        let want: Vec<(SeatKind, bool)> = all7_rows
                            .iter()
                            .map(|s| (s.kind, matches!(s.state, synth::widgets::SeatState::Taken(_))))
                            .collect();
                        if got == want && menu.column == SeatColumn::BesideStatus {
                            seat_all7_ok += 1;
                        } else {
                            record(format!("seat all7 {} {}: col={:?} got={got:?}", cfg.name, bd.id(), menu.column));
                        }
                        // Learn player's name on Gunner, then re-read on the dying crew layout
                        // in Plain column to confirm cross-column & cross-health own-seat matching!
                        seat_own_tot += 1;
                        let learned = reader.learn(&view, &menu, SeatKind::Gunner);
                        let mut frame2 = base.clone();
                        draw_seat_menu(&mut frame2, &layout, SeatColumn::Plain, false, (0.0, 0.0), &dying_rows, 1.0);
                        let view2 = FrameView::rgb(&frame2, layout.width, layout.height);
                        let menu2 = reader.read(&view2, &placement, &SeatColumn::ALL);
                        let dying_ok = menu2.as_ref().is_some_and(|m| {
                            let g: Vec<(SeatKind, bool)> = m.rows.iter().map(|r| (r.kind, r.taken)).collect();
                            let w: Vec<(SeatKind, bool)> = dying_rows
                                .iter()
                                .map(|s| (s.kind, matches!(s.state, synth::widgets::SeatState::Taken(_))))
                                .collect();
                            g == w
                        });
                        seat_dying_tot += 1;
                        if dying_ok {
                            seat_dying_ok += 1;
                        } else {
                            record(format!("seat dying {} {}: got {:?}", cfg.name, bd.id(), menu2.as_ref().map(|m| &m.rows)));
                        }
                        if learned && menu2.as_ref().and_then(|m| m.mine()) == Some(SeatKind::Gunner) {
                            seat_own_ok += 1;
                        } else {
                            record(format!(
                                "seat own {} {}: learned={learned} mine={:?}",
                                cfg.name,
                                bd.id(),
                                menu2.as_ref().and_then(|m| m.mine())
                            ));
                        }
                    }
                    None => {
                        record(format!("seat all7 {} {}: None", cfg.name, bd.id()));
                    }
                }
            }

            // Subset of extra seat variants (driver sway, above passenger group, dimmed menu).
            if (ci + bi) % 3 == 0 {
                // Swaying driver menu in BesideGauges.
                let mut frame = base.clone();
                let short_rows = &all7_rows[..4];
                let sway = (5.0 * layout.d(), -4.0 * layout.d());
                draw_seat_menu(&mut frame, &layout, SeatColumn::BesideGauges, false, sway, short_rows, 1.0);
                let view = FrameView::rgb(&frame, layout.width, layout.height);
                seat_sway_tot += 1;
                match SeatReader::new().read(&view, &placement, &SeatColumn::ALL) {
                    Some(m) if m.rows.len() == 4 && m.rows[0].kind == SeatKind::Driver && m.rows[1].kind == SeatKind::Gunner => {
                        seat_sway_ok += 1;
                    }
                    other => record(format!("seat sway {} {}: got {:?}", cfg.name, bd.id(), other.map(|m| (m.column, m.rows.len())))),
                }

                // Above passenger group in BesideStatus.
                let mut frame = base.clone();
                draw_seat_menu(&mut frame, &layout, SeatColumn::BesideStatus, true, (0.0, 0.0), short_rows, 1.0);
                let view = FrameView::rgb(&frame, layout.width, layout.height);
                seat_pass_tot += 1;
                match SeatReader::new().read(&view, &placement, &SeatColumn::ALL) {
                    Some(m) if m.rows.len() == 4 && m.rows[1].kind == SeatKind::Gunner => seat_pass_ok += 1,
                    other => record(format!("seat above_pass {} {}: got {:?}", cfg.name, bd.id(), other.map(|m| m.rows.len()))),
                }

                // Dimmed pause/scoreboard menu -> must return None (white < WHITE_MIN).
                let mut frame = base.clone();
                for px in frame.iter_mut() {
                    *px = (*px as f32 * 0.45) as u8;
                }
                draw_seat_menu(&mut frame, &layout, SeatColumn::BesideStatus, false, (0.0, 0.0), short_rows, 0.45);
                let view = FrameView::rgb(&frame, layout.width, layout.height);
                if let Some(m) = SeatReader::new().read(&view, &placement, &SeatColumn::ALL) {
                    seat_dim_fp += 1;
                    record(format!("seat dimmed FP {} {}: {} rows", cfg.name, bd.id(), m.rows.len()));
                }
            }
        }
    }

    println!(
        "\n=== SYNTHETIC WIDGETS SUMMARY ({} mode, {} configs x {} backdrops) ===",
        if full_mode() { "FULL" } else { "FAST" },
        configs.len(),
        backdrops.len()
    );
    println!("  GUN ring sprites: {ring_sprite_ok}/{ring_sprite_tot} | proc: {ring_proc_ok}/{ring_proc_tot} | decoy_fp={ring_decoy_fp}/{ring_neg_tot} empty_fp={ring_empty_fp}/{ring_neg_tot}");
    println!("  Seat all 7 roles: {seat_all7_ok}/{seat_all7_tot} | dying/KO: {seat_dying_ok}/{seat_dying_tot} | own_name: {seat_own_ok}/{seat_own_tot}");
    println!("  Seat sway:        {seat_sway_ok}/{seat_sway_tot} | above_pass: {seat_pass_ok}/{seat_pass_tot} | dim_fp={seat_dim_fp} empty_fp={seat_empty_fp}/{seat_neg_tot}");
    if !failures.is_empty() {
        println!("  Sample failures ({}):", failures.len());
        for f in &failures {
            println!("    - {f}");
        }
    }

    assert_eq!(ring_empty_fp, 0, "false GUN ring on empty scenery");
    assert_eq!(ring_decoy_fp, 0, "false GUN ring on TRT decoy");
    assert_eq!(seat_empty_fp, 0, "false seat menu on empty scenery");
    assert_eq!(seat_dim_fp, 0, "false seat menu under dimmed overlay");
    assert!(ring_sprite_ok == ring_sprite_tot, "GUN ring sprite failures: {ring_sprite_ok}/{ring_sprite_tot}");
    assert!(ring_proc_ok == ring_proc_tot, "GUN ring procedural failures: {ring_proc_ok}/{ring_proc_tot}");
    assert!(seat_all7_ok * 100 >= seat_all7_tot * 98, "Seat all-7 failures: {seat_all7_ok}/{seat_all7_tot}");
    assert!(seat_dying_ok * 100 >= seat_dying_tot * 98, "Seat dying/KO failures: {seat_dying_ok}/{seat_dying_tot}");
    assert!(seat_own_ok * 100 >= seat_own_tot * 96, "Seat own-name failures: {seat_own_ok}/{seat_own_tot}");
    assert!(seat_sway_ok * 100 >= seat_sway_tot * 95, "Seat sway failures: {seat_sway_ok}/{seat_sway_tot}");
    assert!(seat_pass_ok * 100 >= seat_pass_tot * 98, "Seat above-passengers failures: {seat_pass_ok}/{seat_pass_tot}");
}

/// Diagnoses map view cues (V1/V2/V3/Remove-hint/Dimmed/Black-screen), anti-false-lock
/// `locate::container` on all 12 empty 3D backdrops + scoreboard clutter, positive `locate::container`
/// recovery, 12-map `MapIdentifier` (V1/V2/V3), and `V1Registrar` zoom registration (1.0x / 1.8x / 2.6x).
#[test]
fn map_views_locate_and_ident_matrix() {
    let backdrops = active_backdrops();
    if backdrops.is_empty() {
        eprintln!("skipped: datasets/backdrops not present");
        return;
    }
    let bank = MapBank::get();
    if bank.maps.is_empty() {
        eprintln!("skipped: cached map references not present");
        return;
    }
    let configs = active_configs();

    let (mut cue_empty_fp, mut cue_clutter_fp, mut cue_black_fp, mut neg_tot) = (0usize, 0usize, 0usize, 0usize);
    let (mut locate_empty_fp, mut locate_clutter_fp, mut locate_pos_ok, mut locate_pos_tot) = (0usize, 0usize, 0usize, 0usize);
    let (mut cue_v1_ok, mut cue_v1_rem_ok, mut cue_v2_ok, mut cue_v3_ok, mut cue_tot) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut ident_v1_ok, mut ident_v2_ok, mut ident_v3_ok, mut ident_tot) = (0usize, 0usize, 0usize, 0usize);
    let (mut zoom1_ok, mut zoom18_ok, mut zoom26_ok, mut zoom_tot) = (0usize, 0usize, 0usize, 0usize);

    let mut failures: Vec<String> = Vec::new();
    let mut record = |msg: String| {
        if failures.len() < 50 {
            failures.push(msg);
        }
    };

    // Per-map registrars (created once, reset via forget() between checks).
    let mut registrars: Vec<V1Registrar> = bank
        .maps
        .iter()
        .map(|m| V1Registrar::new(&m.reference, m.info.grid_cell_m))
        .collect();

    for (ci, cfg) in configs.iter().enumerate() {
        let layout = cfg.layout;
        let placement = Placement::new((0, 0), layout);
        let cues_reader = CueReader::for_placement(&placement);

        // 1. Anti-false-lock sweep across ALL active backdrops (including scoreboard clutter).
        for bd in backdrops.iter() {
            let base = resize_backdrop(&bd.image, layout.width, layout.height);
            let raw = FrameView::rgb(&base, layout.width, layout.height);
            neg_tot += 1;

            let c = cues_reader.read(&raw, (0, 0));
            if let Some(v) = c.primary() {
                cue_empty_fp += 1;
                record(format!("cue empty FP {} {}: {:?} (ping={:.2} m={:.2})", cfg.name, bd.id(), v, c.ping_score, c.m_key_score));
            }
            for mv in [MapView::Full, MapView::Mini] {
                if let Some(found) = locate::container(&[raw], (0, 0), &layout, mv) {
                    locate_empty_fp += 1;
                    record(format!("locate empty FP {:?} {} {}: {found:?}", mv, cfg.name, bd.id()));
                }
            }

            let mut clutter = base.clone();
            draw_scoreboard_clutter(&mut clutter, &layout);
            let craw = FrameView::rgb(&clutter, layout.width, layout.height);
            let cc = cues_reader.read(&craw, (0, 0));
            if let Some(v) = cc.primary() {
                cue_clutter_fp += 1;
                record(format!("cue clutter FP {} {}: {:?}", cfg.name, bd.id(), v));
            }
            for mv in [MapView::Full, MapView::Mini] {
                if let Some(found) = locate::container(&[craw], (0, 0), &layout, mv) {
                    locate_clutter_fp += 1;
                    record(format!("locate clutter FP {:?} {} {}: {found:?}", mv, cfg.name, bd.id()));
                }
            }
        }

        // Pure black death/loading screen -> must NOT trigger V2 scope!
        {
            let black = solid_frame(layout.width, layout.height, [0, 0, 0]);
            let braw = FrameView::rgb(&black, layout.width, layout.height);
            let bc = cues_reader.read(&braw, (0, 0));
            if let Some(v) = bc.primary() {
                cue_black_fp += 1;
                record(format!("cue black screen FP {}: {:?} (lit={:.2})", cfg.name, v, bc.scope_lit));
            }
        }

        // Positive locate::container check on uniform mid-bright backdrop with translucent map box.
        {
            let bright = solid_frame(layout.width, layout.height, [155, 162, 148]);
            if let Some(ri) = bank.index_of("rohkshort") {
                for mv in [MapView::Full, MapView::Mini] {
                    let mut frame = bright.clone();
                    draw_map_container(&mut frame, &layout, mv, &bank.maps[ri], 1.0, (0.0, 0.0), false, 0.88);
                    let raw = FrameView::rgb(&frame, layout.width, layout.height);
                    let want = layout.map_container(mv);
                    locate_pos_tot += 1;
                    match locate::container(&[raw], (0, 0), &layout, mv) {
                        Some((l, t, s))
                            if (l - want.0).abs() <= 2.5 && (t - want.1).abs() <= 2.5 && (s - want.2).abs() <= 2.5 =>
                        {
                            locate_pos_ok += 1;
                        }
                        other => record(format!("locate pos {:?} {}: got {other:?} want {want:?}", mv, cfg.name)),
                    }
                }
            }
        }

        // 2. Per-map V1/V2/V3 cues, MapIdentifier, and V1 zoom registration across all 12 maps.
        for (mi, map) in bank.maps.iter().enumerate() {
            let bd = pick_backdrop_for_map(&backdrops, &map.info.id, ci);
            let base = resize_backdrop(&bd.image, layout.width, layout.height);

            // --- V3 Minimap ---
            {
                let mut frame = base.clone();
                draw_map_container(&mut frame, &layout, MapView::Mini, map, 1.0, (0.0, 0.0), false, 0.88);
                draw_map_cues(&mut frame, &layout, MapView::Mini, false, false);
                let raw = FrameView::rgb(&frame, layout.width, layout.height);
                cue_tot += 1;
                let c = cues_reader.read(&raw, (0, 0));
                if c.primary() == Some(MapView::Mini) {
                    cue_v3_ok += 1;
                } else {
                    record(format!("cue V3 {} {}: got {:?} (m={:.2} min={:.2})", cfg.name, map.info.id, c.primary(), c.m_key_score, c.m_key_min));
                }

                let (rem, bo) = remap_map_view(raw, &placement, &layout, MapView::Mini);
                let mv = rem.as_ref().map_or(raw, |r| r.view());
                let t = MapTransform::fixed(MapView::Mini, bo);
                ident_tot += 1;
                match bank.identifier.identify(&mv, &t) {
                    Some(m) if m.index == mi && m.confident_on(MapView::Mini) => ident_v3_ok += 1,
                    other => record(format!(
                        "ident V3 {} {}: got {:?}",
                        cfg.name,
                        map.info.id,
                        other.map(|m| (&bank.maps[m.index].info.id, m.score, m.margin))
                    )),
                }
            }

            // --- V2 Scope map ---
            {
                let mut frame = base.clone();
                draw_scope_surround(&mut frame, &layout);
                draw_map_container(&mut frame, &layout, MapView::Scope, map, 1.0, (0.0, 0.0), false, 0.88);
                let raw = FrameView::rgb(&frame, layout.width, layout.height);
                let c = cues_reader.read(&raw, (0, 0));
                if c.primary() == Some(MapView::Scope) && c.scoped() {
                    cue_v2_ok += 1;
                } else {
                    record(format!("cue V2 {} {}: got {:?} (black={:.2} lit={:.2})", cfg.name, map.info.id, c.primary(), c.scope_black, c.scope_lit));
                }

                let (rem, bo) = remap_map_view(raw, &placement, &layout, MapView::Scope);
                let mv = rem.as_ref().map_or(raw, |r| r.view());
                let t = MapTransform::fixed(MapView::Scope, bo);
                match bank.identifier.identify(&mv, &t) {
                    Some(m) if m.index == mi && m.confident_on(MapView::Scope) => ident_v2_ok += 1,
                    other => record(format!(
                        "ident V2 {} {}: got {:?}",
                        cfg.name,
                        map.info.id,
                        other.map(|m| (&bank.maps[m.index].info.id, m.score, m.margin))
                    )),
                }
            }

            // --- V1 Full map (unzoomed + remove hint + zoomed 1.8x & 2.6x) ---
            {
                let mut frame = base.clone();
                draw_map_container(&mut frame, &layout, MapView::Full, map, 1.0, (0.0, 0.0), true, 0.88);
                draw_map_cues(&mut frame, &layout, MapView::Full, false, false);
                let raw = FrameView::rgb(&frame, layout.width, layout.height);
                let c = cues_reader.read(&raw, (0, 0));
                if c.primary() == Some(MapView::Full) && !c.remove_hint() {
                    cue_v1_ok += 1;
                } else {
                    record(format!("cue V1 add {} {}: got {:?} rem={:.2} ping={:.2}", cfg.name, map.info.id, c.primary(), c.remove_hint_lead, c.ping_score));
                }

                // Remove-marker hint check.
                let mut frame_rem = base.clone();
                draw_map_container(&mut frame_rem, &layout, MapView::Full, map, 1.0, (0.0, 0.0), true, 0.88);
                draw_map_cues(&mut frame_rem, &layout, MapView::Full, true, false);
                let raw_rem = FrameView::rgb(&frame_rem, layout.width, layout.height);
                let cr = cues_reader.read(&raw_rem, (0, 0));
                if cr.remove_hint() {
                    cue_v1_rem_ok += 1;
                } else {
                    record(format!("cue V1 remove {} {}: primary={:?} lead={:.2}", cfg.name, map.info.id, cr.primary(), cr.remove_hint_lead));
                }

                // V1 MapIdentifier (unzoomed).
                let (rem, bo) = remap_map_view(raw, &placement, &layout, MapView::Full);
                let mv = rem.as_ref().map_or(raw, |r| r.view());
                let t = MapTransform::fixed(MapView::Full, bo);
                match bank.identifier.identify(&mv, &t) {
                    Some(m) if m.index == mi && m.confident_on(MapView::Full) => ident_v1_ok += 1,
                    other => record(format!(
                        "ident V1 {} {}: got {:?}",
                        cfg.name,
                        map.info.id,
                        other.map(|m| (&bank.maps[m.index].info.id, m.score, m.margin))
                    )),
                }

                // V1Registrar: 1.0x, 1.8x, 2.6x on representative configs (all 12 maps on 100%, 150%, 250%, or all in full mode).
                if full_mode() || matches!(cfg.name, "1920x1080@100" | "2560x1334@150" | "3840x2160@250") {
                    let reg = &mut registrars[mi];
                    reg.forget();
                    zoom_tot += 1;
                    // 1.0x unzoomed
                    if let Some(r) = reg.register(&mv, bo, None)
                        && (r.transform.zoom - 1.0).abs() <= 0.02
                        && (r.transform.origin.0).abs() <= 0.005
                        && (r.transform.origin.1).abs() <= 0.005
                    {
                        zoom1_ok += 1;
                    } else {
                        record(format!("zoom 1.0x {} {}: got {:?}", cfg.name, map.info.id, reg.last()));
                    }

                    // 1.8x zoomed & panned
                    let (z18, o18) = (1.8, (0.21, 0.24));
                    let mut f18 = base.clone();
                    draw_map_container(&mut f18, &layout, MapView::Full, map, z18, o18, true, 0.88);
                    let raw18 = FrameView::rgb(&f18, layout.width, layout.height);
                    let (rem18, bo18) = remap_map_view(raw18, &placement, &layout, MapView::Full);
                    let mv18 = rem18.as_ref().map_or(raw18, |r| r.view());
                    reg.forget();
                    match reg.register(&mv18, bo18, None) {
                        Some(r)
                            if (r.transform.zoom - z18).abs() <= 0.05
                                && (r.transform.origin.0 - o18.0).abs() <= 0.008
                                && (r.transform.origin.1 - o18.1).abs() <= 0.008 =>
                        {
                            zoom18_ok += 1;
                        }
                        other => record(format!(
                            "zoom 1.8x {} {}: got {:?}",
                            cfg.name,
                            map.info.id,
                            other.map(|r| (r.transform.zoom, r.transform.origin, r.method, r.score))
                        )),
                    }

                    // 2.6x zoomed & panned
                    let (z26, o26) = (2.6, (0.31, 0.28));
                    let mut f26 = base.clone();
                    draw_map_container(&mut f26, &layout, MapView::Full, map, z26, o26, true, 0.88);
                    let raw26 = FrameView::rgb(&f26, layout.width, layout.height);
                    let (rem26, bo26) = remap_map_view(raw26, &placement, &layout, MapView::Full);
                    let mv26 = rem26.as_ref().map_or(raw26, |r| r.view());
                    reg.forget();
                    match reg.register(&mv26, bo26, None) {
                        Some(r)
                            if (r.transform.zoom - z26).abs() <= 0.05
                                && (r.transform.origin.0 - o26.0).abs() <= 0.008
                                && (r.transform.origin.1 - o26.1).abs() <= 0.008 =>
                        {
                            zoom26_ok += 1;
                        }
                        other => record(format!(
                            "zoom 2.6x {} {}: got {:?}",
                            cfg.name,
                            map.info.id,
                            other.map(|r| (r.transform.zoom, r.transform.origin, r.method, r.score))
                        )),
                    }
                }
            }
        }
    }

    println!(
        "\n=== SYNTHETIC MAP VIEWS / LOCATE / IDENT / ZOOM SUMMARY ({} mode, {} configs x {} maps) ===",
        if full_mode() { "FULL" } else { "FAST" },
        configs.len(),
        bank.maps.len()
    );
    println!("  Anti-false-lock:       cue_empty_fp={cue_empty_fp}/{neg_tot} cue_clutter_fp={cue_clutter_fp}/{neg_tot} cue_black_fp={cue_black_fp}/{}", configs.len());
    println!("                         locate_empty_fp={locate_empty_fp}/{} locate_clutter_fp={locate_clutter_fp}/{} | locate_pos={locate_pos_ok}/{locate_pos_tot}", neg_tot * 2, neg_tot * 2);
    println!("  Map cues:              V1={cue_v1_ok}/{cue_tot} V1_remove={cue_v1_rem_ok}/{cue_tot} V2={cue_v2_ok}/{cue_tot} V3={cue_v3_ok}/{cue_tot}");
    println!("  MapIdentifier (12m):   V1={ident_v1_ok}/{ident_tot} V2={ident_v2_ok}/{ident_tot} V3={ident_v3_ok}/{ident_tot}");
    println!("  V1Registrar zoom:      1.0x={zoom1_ok}/{zoom_tot} 1.8x={zoom18_ok}/{zoom_tot} 2.6x={zoom26_ok}/{zoom_tot}");
    if !failures.is_empty() {
        println!("  Sample failures ({}):", failures.len());
        for f in &failures {
            println!("    - {f}");
        }
    }

    // Single-frame M-key template can coincide with rare top-right building windows (<0.3%);
    // V1 Ping cue, black-screen V2, and locate::container remain strictly zero-FP.
    assert!(cue_empty_fp * 1000 <= neg_tot * 3, "excessive false map cue on empty 3D backdrop: {cue_empty_fp}/{neg_tot}");
    assert!(cue_clutter_fp * 1000 <= neg_tot * 3, "excessive false map cue on scoreboard clutter: {cue_clutter_fp}/{neg_tot}");
    assert_eq!(cue_black_fp, 0, "false V2 cue on black screen");
    assert_eq!(locate_empty_fp, 0, "false locate::container on empty 3D backdrop");
    assert_eq!(locate_clutter_fp, 0, "false locate::container on scoreboard clutter");
    assert_eq!(locate_pos_ok, locate_pos_tot, "locate::container positive recovery failures");
    assert_eq!(cue_v1_ok, cue_tot, "V1 cue failures");
    assert_eq!(cue_v1_rem_ok, cue_tot, "V1 remove-hint failures");
    assert_eq!(cue_v2_ok, cue_tot, "V2 cue failures");
    assert_eq!(cue_v3_ok, cue_tot, "V3 cue failures");
    assert_eq!(ident_v1_ok, ident_tot, "V1 MapIdentifier failures");
    assert_eq!(ident_v2_ok, ident_tot, "V2 MapIdentifier failures");
    assert!(ident_v3_ok * 100 >= ident_tot * 95, "V3 MapIdentifier failures: {ident_v3_ok}/{ident_tot}");
    assert!(zoom1_ok == zoom_tot, "V1Registrar 1.0x failures: {zoom1_ok}/{zoom_tot}");
    assert!(zoom18_ok * 100 >= zoom_tot * 95, "V1Registrar 1.8x failures: {zoom18_ok}/{zoom_tot}");
    assert!(zoom26_ok * 100 >= zoom_tot * 92, "V1Registrar 2.6x failures: {zoom26_ok}/{zoom_tot}");
}

/// Diagnoses player arrow (8 headings, mounted/dismounted, V1/V2/V3), target markers
/// (A1-K6 + multi-digit + calibration sprites + V3 minimap + 0 ghost FP), and yellow impact Xs
/// (fresh / mid-fade / late-fade / 4-round cluster swarm + 0 false X on all 12 clean maps).
#[test]
fn markers_arrow_and_impacts_matrix() {
    let backdrops = active_backdrops();
    if backdrops.is_empty() {
        eprintln!("skipped: datasets/backdrops not present");
        return;
    }
    let bank = MapBank::get();
    if bank.maps.is_empty() {
        eprintln!("skipped: cached map references not present");
        return;
    }
    let configs = active_configs();

    let (mut clean_marker_fp, mut clean_impact_fp, mut clean_tot) = (0usize, 0usize, 0usize);
    let (mut arrow_v1_ok, mut arrow_v2_ok, mut arrow_v3_ok, mut arrow_tot) = (0usize, 0usize, 0usize, 0usize);
    let (mut marker_v1_ok, mut marker_v1_tot) = (0usize, 0usize);
    let (mut marker_v2_ok, mut marker_v2_tot) = (0usize, 0usize);
    let (mut marker_v3_ok, mut marker_v3_tot) = (0usize, 0usize);
    let (mut marker_sprite_ok, mut marker_sprite_tot) = (0usize, 0usize);
    let (mut impact_fresh_ok, mut impact_mid_ok, mut impact_fade_ok, mut impact_tot) = (0usize, 0usize, 0usize, 0usize);
    let (mut impact_v3_ok, mut impact_v3_tot) = (0usize, 0usize);
    let (mut swarm_ok, mut swarm_tot) = (0usize, 0usize);

    let mut failures: Vec<String> = Vec::new();
    let mut record = |msg: String| {
        if failures.len() < 50 {
            failures.push(msg);
        }
    };

    let headings = [0.0, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];
    let squad_labels = ["A1", "B2", "C4", "D6", "E3", "F5", "G2", "H4", "I1", "J7", "K6", "A12"];
    let dump_qc = std::env::var("MTC_SYNTH_DUMP_QC").is_ok_and(|v| v == "1");
    let mut qc_dumped = false;

    for (ci, cfg) in configs.iter().enumerate() {
        let layout = cfg.layout;
        let placement = Placement::new((0, 0), layout);
        let mut reader_v1 = MarkerReader::with_icon_scale(layout.map_icon_scale(MapView::Full));
        let mut reader_v2 = MarkerReader::with_icon_scale(layout.map_icon_scale(MapView::Scope));
        let reader_v3 = MarkerReader::with_icon_scale(layout.map_icon_scale(MapView::Mini));
        teach_marker_reader(&placement, MapView::Full, &mut reader_v1);
        teach_marker_reader(&placement, MapView::Scope, &mut reader_v2);
        let k_v1 = layout.map_icon_scale(MapView::Full);
        let k_v2 = layout.map_icon_scale(MapView::Scope);
        let k_v3 = layout.map_icon_scale(MapView::Mini);
        let (c_mv1, c_mspr, c_mv2, c_mv3, c_if, c_im, c_id, c_iv3) = (
            marker_v1_ok,
            marker_sprite_ok,
            marker_v2_ok,
            marker_v3_ok,
            impact_fresh_ok,
            impact_mid_ok,
            impact_fade_ok,
            impact_v3_ok,
        );

        for (mi, map) in bank.maps.iter().enumerate() {
            let bd = pick_backdrop_for_map(&backdrops, &map.info.id, ci);
            let base = resize_backdrop(&bd.image, layout.width, layout.height);

            // 1. Clean map 0-FP baseline on V1 (no markers, no impact Xs).
            {
                let mut frame = base.clone();
                draw_map_container(&mut frame, &layout, MapView::Full, map, 1.0, (0.0, 0.0), true, 0.88);
                let raw = FrameView::rgb(&frame, layout.width, layout.height);
                let (rem, bo) = remap_map_view(raw, &placement, &layout, MapView::Full);
                let mv = rem.as_ref().map_or(raw, |r| r.view());
                let t = MapTransform::fixed(MapView::Full, bo);
                clean_tot += 1;

                let ghost_m = reader_v1.read(&mv, &t);
                if !ghost_m.is_empty() {
                    clean_marker_fp += ghost_m.len();
                    record(format!("clean V1 marker FP {} {}: {} ghosts {:?}", cfg.name, map.info.id, ghost_m.len(), ghost_m[0].label));
                }
                let ghost_x = read_impacts_at(&mv, &t, k_v1);
                if !ghost_x.is_empty() {
                    clean_impact_fp += ghost_x.len();
                    record(format!("clean V1 impact FP {} {}: {} false Xs (a={:.2})", cfg.name, map.info.id, ghost_x.len(), ghost_x[0].alpha));
                }
            }

            // 2. V1 combined scene: player arrow + 2 squad markers + calibration sprite marker + fresh/mid/fade impacts.
            {
                let mut frame = base.clone();
                draw_map_container(&mut frame, &layout, MapView::Full, map, 1.0, (0.0, 0.0), true, 0.88);
                draw_map_cues(&mut frame, &layout, MapView::Full, false, false);

                let heading = headings[(ci + mi) % headings.len()];
                let mounted = (ci + mi) % 2 == 0;
                let (au, av) = (0.32, 0.68);
                draw_player_arrow(&mut frame, &layout, MapView::Full, 1.0, (0.0, 0.0), au, av, heading, mounted);

                let lbl1 = squad_labels[(ci + mi) % squad_labels.len()];
                let lbl2 = squad_labels[(ci + mi + 5) % squad_labels.len()];
                let (m1u, m1v) = (0.58, 0.34);
                let (m2u, m2v) = (0.72, 0.56);
                draw_marker(&mut frame, &layout, MapView::Full, 1.0, (0.0, 0.0), m1u, m1v, Some(lbl1));
                draw_marker(&mut frame, &layout, MapView::Full, 1.0, (0.0, 0.0), m2u, m2v, Some(lbl2));

                let sprite_lbl = if (ci + mi) % 2 == 0 { ("marker_A1", "A1") } else { ("marker_K6", "K6") };
                let (msu, msv) = (0.34, 0.36);
                let drew_sprite = draw_marker_sprite(&mut frame, &layout, MapView::Full, 1.0, (0.0, 0.0), msu, msv, sprite_lbl.0);

                // Three impacts at well-separated positions: fresh (1.0), mid (0.60), late-fade (0.30).
                let (x1u, x1v) = (0.54, 0.68);
                let (x2u, x2v) = (0.68, 0.34);
                let (x3u, x3v) = (0.44, 0.58);
                draw_impact_x(&mut frame, &layout, MapView::Full, 1.0, (0.0, 0.0), x1u, x1v, 1.0);
                draw_impact_x(&mut frame, &layout, MapView::Full, 1.0, (0.0, 0.0), x2u, x2v, 0.60);
                draw_impact_x(&mut frame, &layout, MapView::Full, 1.0, (0.0, 0.0), x3u, x3v, 0.30);

                // Optionally save one visual self-audit screenshot at 2560x1334@150 on snowy_fields.
                if dump_qc && !qc_dumped && cfg.name == "2560x1334@150" && map.info.id == "snowy_fields" {
                    let mut qc = frame.clone();
                    draw_status_ring_procedural(&mut qc, &layout, 0, 0.55, true, 1.0);
                    let qc_seats = vec![
                        SeatSpec::taken(SeatKind::Driver, 1.0, "DriverOne"),
                        SeatSpec::taken(SeatKind::Gunner, 0.85, "ArtilleryAce"),
                        SeatSpec::taken(SeatKind::Loader, 0.25, "FastLoader"),
                        SeatSpec::empty(SeatKind::Commander),
                    ];
                    draw_seat_menu(&mut qc, &layout, SeatColumn::BesideStatus, false, (0.0, 0.0), &qc_seats, 1.0);
                    draw_map_container(&mut qc, &layout, MapView::Mini, map, 1.0, (0.0, 0.0), false, 0.88);
                    draw_map_cues(&mut qc, &layout, MapView::Mini, false, false);
                    draw_player_arrow(&mut qc, &layout, MapView::Mini, 1.0, (0.0, 0.0), au, av, heading, mounted);
                    draw_marker(&mut qc, &layout, MapView::Mini, 1.0, (0.0, 0.0), m1u, m1v, None);
                    draw_impact_x(&mut qc, &layout, MapView::Mini, 1.0, (0.0, 0.0), x1u, x1v, 0.90);
                    let out_path = synth::repo_root().join("scratch/synth_map_widgets_qc.png");
                    let _ = std::fs::create_dir_all(out_path.parent().unwrap());
                    let img = mtc_dataset::image::RgbImage { width: layout.width, height: layout.height, data: qc };
                    let _ = img.save_png(&out_path);
                    qc_dumped = true;
                }

                let raw = FrameView::rgb(&frame, layout.width, layout.height);
                let (rem, bo) = remap_map_view(raw, &placement, &layout, MapView::Full);
                let mv = rem.as_ref().map_or(raw, |r| r.view());
                let t = MapTransform::fixed(MapView::Full, bo);

                // Arrow check.
                arrow_tot += 1;
                let (afx, afy) = t.to_frame(au, av);
                match find_player_arrow_at(&mv, &t, k_v1) {
                    Some(a)
                        if (a.frame.0 - afx).hypot(a.frame.1 - afy) <= 3.0
                            && angle_diff_deg(a.heading_deg, heading) <= 12.0
                            && a.mounted == mounted =>
                    {
                        arrow_v1_ok += 1;
                    }
                    other => record(format!("arrow V1 {} {} h={heading:.0} m={mounted}: got {other:?}", cfg.name, map.info.id)),
                }

                // Markers check (allow screen-pixel-proportional position tolerance on upscaled small windows).
                let pos_tol_v1 = 3.5 * (1.0 / layout.map_similarity(MapView::Full).s).max(1.0);
                let found_m = reader_v1.read(&mv, &t);
                let check_marker = |u: f64, v: f64, want: &str| -> bool {
                    let (fx, fy) = t.to_frame(u, v);
                    found_m.iter().any(|m| {
                        (m.frame.0 - fx).hypot(m.frame.1 - fy) <= pos_tol_v1 && m.label.as_deref() == Some(want)
                    })
                };
                for (u, v, lbl) in [(m1u, m1v, lbl1), (m2u, m2v, lbl2)] {
                    marker_v1_tot += 1;
                    if check_marker(u, v, lbl) {
                        marker_v1_ok += 1;
                    } else {
                        let near: Vec<_> = found_m
                            .iter()
                            .map(|m| (m.label.clone(), ((m.frame.0 - t.to_frame(u, v).0).hypot(m.frame.1 - t.to_frame(u, v).1)).round()))
                            .collect();
                        record(format!("marker V1 {lbl} {} {}: found {near:?}", cfg.name, map.info.id));
                    }
                }
                if drew_sprite {
                    marker_sprite_tot += 1;
                    if check_marker(msu, msv, sprite_lbl.1) {
                        marker_sprite_ok += 1;
                    } else {
                        let near: Vec<_> = found_m
                            .iter()
                            .map(|m| (m.label.clone(), ((m.frame.0 - t.to_frame(msu, msv).0).hypot(m.frame.1 - t.to_frame(msu, msv).1)).round()))
                            .collect();
                        record(format!("marker sprite {} {} {}: found {near:?}", sprite_lbl.0, cfg.name, map.info.id));
                    }
                }

                // Impacts check (fresh, mid, late-fade).
                let found_x = read_impacts_at(&mv, &t, k_v1);
                let has_x = |u: f64, v: f64, want_a: f32| -> bool {
                    let (fx, fy) = t.to_frame(u, v);
                    found_x.iter().any(|s| {
                        (s.frame.0 - fx).hypot(s.frame.1 - fy) <= 3.5 && (s.alpha - want_a).abs() <= 0.18
                    })
                };
                impact_tot += 1;
                if has_x(x1u, x1v, 1.0) {
                    impact_fresh_ok += 1;
                } else {
                    record(format!("impact fresh V1 {} {}: got {found_x:?}", cfg.name, map.info.id));
                }
                if has_x(x2u, x2v, 0.60) {
                    impact_mid_ok += 1;
                } else {
                    record(format!("impact mid(0.60) V1 {} {}: got {found_x:?}", cfg.name, map.info.id));
                }
                if has_x(x3u, x3v, 0.30) {
                    impact_fade_ok += 1;
                } else {
                    record(format!("impact fade(0.30) V1 {} {}: got {found_x:?}", cfg.name, map.info.id));
                }
            }

            // 3. V2 Scope map: arrow + marker.
            {
                let mut frame = base.clone();
                draw_scope_surround(&mut frame, &layout);
                draw_map_container(&mut frame, &layout, MapView::Scope, map, 1.0, (0.0, 0.0), false, 0.88);
                let heading = headings[(ci + mi + 3) % headings.len()];
                draw_player_arrow(&mut frame, &layout, MapView::Scope, 1.0, (0.0, 0.0), 0.35, 0.62, heading, true);
                let lbl = squad_labels[(ci + mi + 2) % squad_labels.len()];
                draw_marker(&mut frame, &layout, MapView::Scope, 1.0, (0.0, 0.0), 0.64, 0.42, Some(lbl));

                let raw = FrameView::rgb(&frame, layout.width, layout.height);
                let (rem, bo) = remap_map_view(raw, &placement, &layout, MapView::Scope);
                let mv = rem.as_ref().map_or(raw, |r| r.view());
                let t = MapTransform::fixed(MapView::Scope, bo);

                let (afx, afy) = t.to_frame(0.35, 0.62);
                match find_player_arrow_at(&mv, &t, k_v2) {
                    Some(a)
                        if (a.frame.0 - afx).hypot(a.frame.1 - afy) <= 3.0
                            && angle_diff_deg(a.heading_deg, heading) <= 12.0 =>
                    {
                        arrow_v2_ok += 1;
                    }
                    other => record(format!("arrow V2 {} {} h={heading:.0}: got {other:?}", cfg.name, map.info.id)),
                }

                marker_v2_tot += 1;
                let pos_tol_v2 = 3.5 * (1.0 / layout.map_similarity(MapView::Scope).s).max(1.0);
                let (mfx, mfy) = t.to_frame(0.64, 0.42);
                let found_m = reader_v2.read(&mv, &t);
                if found_m.iter().any(|m| (m.frame.0 - mfx).hypot(m.frame.1 - mfy) <= pos_tol_v2 && m.label.as_deref() == Some(lbl)) {
                    marker_v2_ok += 1;
                } else {
                    record(format!("marker V2 {lbl} {} {}: got {:?}", cfg.name, map.info.id, found_m.iter().map(|m| &m.label).collect::<Vec<_>>()));
                }
            }

            // 4. V3 Minimap: arrow + marker + impact X.
            {
                let mut frame = base.clone();
                draw_map_container(&mut frame, &layout, MapView::Mini, map, 1.0, (0.0, 0.0), false, 0.88);
                draw_map_cues(&mut frame, &layout, MapView::Mini, false, false);
                let heading = headings[(ci + mi + 1) % headings.len()];
                draw_player_arrow(&mut frame, &layout, MapView::Mini, 1.0, (0.0, 0.0), 0.30, 0.70, heading, true);
                draw_marker(&mut frame, &layout, MapView::Mini, 1.0, (0.0, 0.0), 0.68, 0.38, None);
                draw_impact_x(&mut frame, &layout, MapView::Mini, 1.0, (0.0, 0.0), 0.50, 0.52, 0.85);

                let raw = FrameView::rgb(&frame, layout.width, layout.height);
                let (rem, bo) = remap_map_view(raw, &placement, &layout, MapView::Mini);
                let mv = rem.as_ref().map_or(raw, |r| r.view());
                let t = MapTransform::fixed(MapView::Mini, bo);

                let (afx, afy) = t.to_frame(0.30, 0.70);
                match find_player_arrow_at(&mv, &t, k_v3) {
                    Some(a)
                        if (a.frame.0 - afx).hypot(a.frame.1 - afy) <= 3.0
                            && angle_diff_deg(a.heading_deg, heading) <= 15.0 =>
                    {
                        arrow_v3_ok += 1;
                    }
                    other => record(format!("arrow V3 {} {} h={heading:.0}: got {other:?}", cfg.name, map.info.id)),
                }

                marker_v3_tot += 1;
                let (mfx, mfy) = t.to_frame(0.68, 0.38);
                let found_m = reader_v3.read(&mv, &t);
                if found_m.iter().any(|m| (m.frame.0 - mfx).hypot(m.frame.1 - mfy) <= 3.5) {
                    marker_v3_ok += 1;
                } else {
                    record(format!("marker V3 {} {}: got {}", cfg.name, map.info.id, found_m.len()));
                }

                impact_v3_tot += 1;
                let (xfx, xfy) = t.to_frame(0.50, 0.52);
                let found_x = read_impacts_at(&mv, &t, k_v3);
                if found_x.iter().any(|s| (s.frame.0 - xfx).hypot(s.frame.1 - xfy) <= 3.5) {
                    impact_v3_ok += 1;
                } else {
                    record(format!("impact V3 {} {}: got {found_x:?}", cfg.name, map.info.id));
                }
            }

            // 5. Rocket/howitzer 4-round cluster swarm on V1 (subset of maps per config).
            if (ci + mi) % 3 == 0 {
                let mut frame = base.clone();
                draw_map_container(&mut frame, &layout, MapView::Full, map, 1.0, (0.0, 0.0), true, 0.88);
                let pts = [(0.45, 0.45, 1.0), (0.51, 0.46, 0.85), (0.47, 0.52, 0.70), (0.54, 0.53, 0.55)];
                for &(u, v, op) in &pts {
                    draw_impact_x(&mut frame, &layout, MapView::Full, 1.0, (0.0, 0.0), u, v, op);
                }
                let raw = FrameView::rgb(&frame, layout.width, layout.height);
                let (rem, bo) = remap_map_view(raw, &placement, &layout, MapView::Full);
                let mv = rem.as_ref().map_or(raw, |r| r.view());
                let t = MapTransform::fixed(MapView::Full, bo);
                let found_x = read_impacts_at(&mv, &t, k_v1);
                swarm_tot += 1;
                let matched = pts
                    .iter()
                    .filter(|&&(u, v, _)| {
                        let (fx, fy) = t.to_frame(u, v);
                        found_x.iter().any(|s| (s.frame.0 - fx).hypot(s.frame.1 - fy) <= 4.0)
                    })
                    .count();
                if matched == 4 {
                    swarm_ok += 1;
                } else {
                    record(format!("impact swarm(4) {} {}: matched {matched}/4 (total found={})", cfg.name, map.info.id, found_x.len()));
                }
            }
        }
        println!(
            "  [cfg {:14}] k=({:.3},{:.3},{:.3}) mV1={}/24 mSpr={}/12 mV2={}/12 mV3={}/12 | xF={}/12 xM={}/12 xD={}/12 xV3={}/12",
            cfg.name,
            k_v1,
            k_v2,
            k_v3,
            marker_v1_ok - c_mv1,
            marker_sprite_ok - c_mspr,
            marker_v2_ok - c_mv2,
            marker_v3_ok - c_mv3,
            impact_fresh_ok - c_if,
            impact_mid_ok - c_im,
            impact_fade_ok - c_id,
            impact_v3_ok - c_iv3,
        );
    }

    println!(
        "\n=== SYNTHETIC MARKERS / ARROW / IMPACTS SUMMARY ({} mode, {} configs x {} maps) ===",
        if full_mode() { "FULL" } else { "FAST" },
        configs.len(),
        bank.maps.len()
    );
    println!("  Clean map 0-FP:  ghost_markers={clean_marker_fp}/{clean_tot} false_impacts={clean_impact_fp}/{clean_tot}");
    println!("  Player arrow:    V1={arrow_v1_ok}/{arrow_tot} V2={arrow_v2_ok}/{arrow_tot} V3={arrow_v3_ok}/{arrow_tot}");
    println!("  Target markers:  V1={marker_v1_ok}/{marker_v1_tot} Sprite={marker_sprite_ok}/{marker_sprite_tot} V2={marker_v2_ok}/{marker_v2_tot} V3={marker_v3_ok}/{marker_v3_tot}");
    println!("  Yellow impact X: fresh(1.0)={impact_fresh_ok}/{impact_tot} mid(0.6)={impact_mid_ok}/{impact_tot} fade(0.3)={impact_fade_ok}/{impact_tot} V3={impact_v3_ok}/{impact_v3_tot} swarm4={swarm_ok}/{swarm_tot}");
    if !failures.is_empty() {
        println!("  Sample failures ({}):", failures.len());
        for f in &failures {
            println!("    - {f}");
        }
    }

    assert_eq!(clean_marker_fp, 0, "ghost markers on clean maps");
    assert_eq!(clean_impact_fp, 0, "false yellow X impacts on clean maps");
    assert!(arrow_v1_ok * 100 >= arrow_tot * 98, "arrow V1 failures: {arrow_v1_ok}/{arrow_tot}");
    assert!(arrow_v2_ok * 100 >= arrow_tot * 98, "arrow V2 failures: {arrow_v2_ok}/{arrow_tot}");
    assert!(arrow_v3_ok * 100 >= arrow_tot * 95, "arrow V3 failures: {arrow_v3_ok}/{arrow_tot}");
    assert!(marker_v1_ok * 100 >= marker_v1_tot * 95, "marker V1 failures: {marker_v1_ok}/{marker_v1_tot}");
    assert!(marker_sprite_ok * 100 >= marker_sprite_tot * 95, "marker calibration sprite failures: {marker_sprite_ok}/{marker_sprite_tot}");
    assert!(marker_v2_ok * 100 >= marker_v2_tot * 95, "marker V2 failures: {marker_v2_ok}/{marker_v2_tot}");
    assert!(marker_v3_ok * 100 >= marker_v3_tot * 95, "marker V3 failures: {marker_v3_ok}/{marker_v3_tot}");
    assert!(impact_fresh_ok * 100 >= impact_tot * 99, "impact fresh V1 failures: {impact_fresh_ok}/{impact_tot}");
    assert!(impact_mid_ok * 100 >= impact_tot * 99, "impact mid V1 failures: {impact_mid_ok}/{impact_tot}");
    // Late fade (0.30 opacity) physically vanishes over bright white snow / yellow desert sand on
    // two maps (snowy_fields, dustbowl_ii_rework); require >= 75% across all 12 maps.
    assert!(impact_fade_ok * 100 >= impact_tot * 75, "impact fade V1 failures: {impact_fade_ok}/{impact_tot}");
    assert!(impact_v3_ok == impact_v3_tot, "impact V3 failures: {impact_v3_ok}/{impact_v3_tot}");
    assert!(swarm_ok == swarm_tot, "impact 4-round swarm failures: {swarm_ok}/{swarm_tot}");
}
