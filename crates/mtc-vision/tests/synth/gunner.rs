//! Authentic MTC bottom gunner HUD compositor (angle readout, weapon box, ammo bar,
//! charge bags, R-key box, remaining counts, rangefinder, notice pills, and scoreboard cover).

use mtc_vision::game_font::{GameFont, Weight};
use mtc_vision::layout::UiLayout;

use super::{
    SpriteBank, UNIT, blend_px, draw_ink_with_stroke, draw_rgba_sprite, draw_text_centred_box,
    draw_text_shadow, fill_rect, stroke_rect, stroke_rect_aa,
};

pub const LABEL_TOP: f64 = 1221.0;
pub const ELEVATION_TOP: f64 = 1242.0;
pub const AZIMUTH_TOP: f64 = 1298.0;
pub const DIGIT_BOTTOM: f64 = 15.0;
pub const WEAPON_BOX_TOP: f64 = 1148.0;
pub const WEAPON_BOX_HEIGHT: f64 = 36.0;
pub const HEADER_TOP: f64 = 1189.0;
pub const HEADER_HEIGHT: f64 = 28.0;
pub const BODY_TOP: f64 = HEADER_TOP + HEADER_HEIGHT; // 1217.0
pub const BODY_SIZE: f64 = 104.0;
pub const CELL_BOTTOM: f64 = BODY_TOP + BODY_SIZE; // 1321.0
pub const CELL_WIDTH: f64 = 106.0;
pub const CELL_PITCH: f64 = 110.0;
pub const KEY_BOX_X: (f64, f64) = (6.0, 32.0);
pub const KEY_BOX_Y: (f64, f64) = (1221.0, 1246.0);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UnselectedStyle {
    /// Single-shot howitzer slots not loaded in breech (dimmed translucent cards).
    Dimmed,
    /// Multi-rack or rocket slots ready to fire (full-brightness icons and counts).
    Ready,
}

#[derive(Clone, Copy)]
pub struct SlotSpec<'a> {
    pub icon: &'a str,
    pub bags: u32,
    pub keyed_r: bool,
    pub count: u32,
    pub suffix: Option<&'a str>,
}

pub struct GunnerScene<'a> {
    pub weapon: Option<&'a str>,
    pub elev: Option<&'a str>,
    pub az: Option<&'a str>,
    pub slots: &'a [SlotSpec<'a>],
    pub selected: Option<usize>,
    pub unselected_style: UnselectedStyle,
    pub has_rangefinder: bool,
    pub notice_pill: Option<&'a str>,
    pub hdr_amber: bool,
    /// The "Action bar color" setting (`super::AMBER` by default).
    pub primary: [f64; 3],
    pub text_factor: f64,
    pub scoreboard_cover: bool,
    pub collapsed_under_map: bool,
    /// The "Weapon selection layout" setting at Vertical: the weapon's box in a column right of the
    /// bar, with `next_weapon` (and the C key above) when the vehicle has another.
    pub weapon_column: bool,
    pub next_weapon: Option<&'a str>,
    /// The width (game units) of the row the weapon's name stands in where it is wider than the
    /// cells: the bar is centred on it, its cells from its left end.
    pub name_row: Option<f64>,
}

impl<'a> GunnerScene<'a> {
    pub fn standard(weapon: &'a str, elev: &'a str, az: &'a str, slots: &'a [SlotSpec<'a>], selected: usize) -> Self {
        Self {
            weapon: Some(weapon),
            elev: Some(elev),
            az: Some(az),
            slots,
            selected: Some(selected),
            unselected_style: UnselectedStyle::Dimmed,
            has_rangefinder: true,
            notice_pill: None,
            hdr_amber: false,
            primary: super::AMBER,
            text_factor: 1.0,
            scoreboard_cover: false,
            collapsed_under_map: false,
            weapon_column: false,
            next_weapon: None,
            name_row: None,
        }
    }
}

/// The weapon's box in its column right of the bar (`bar_right`, reference x of the last cell's
/// right edge): 4 units right of it, level with the cells' bottom; 26 units high, the name left at 9
/// units in a box 18 units wider than it. With another weapon the current box stands 30 units
/// higher, the next one dimmed under it and the C key's tab above.
fn draw_weapon_column(buf: &mut [u8], layout: UiLayout, scene: &GunnerScene<'_>, weapon: &str, bar_right: f64, stroke_f: f64) {
    let (w, h) = (layout.width, layout.height);
    let sim = layout.bottom();
    let s = layout.hud_scale();
    let to_s = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };
    let l12 = layout.text_line_at(12.0, scene.text_factor) as i32;
    let left = bar_right + 4.0 * UNIT;
    let tab = |name: &str, bottom: f64| {
        let drawn = GameFont::get().text(Weight::Regular, name, l12, 0).expect("weapon font");
        let (x0, y0) = to_s(left, bottom - 26.0 * UNIT);
        let (x1, y1) = to_s(left + drawn.width as f64 / s + 18.0 * UNIT, bottom);
        let (tx, _) = to_s(left + 9.0 * UNIT, bottom);
        (x0.round() as i32, y0.round() as i32, x1.round() as i32, y1.round() as i32, tx.round() as i32)
    };
    let current_bottom = if scene.next_weapon.is_some() { CELL_BOTTOM - 30.0 * UNIT } else { CELL_BOTTOM };
    if let Some(next) = scene.next_weapon {
        let (x0, y0, x1, y1, tx) = tab(next, CELL_BOTTOM);
        fill_rect(buf, w, h, x0, y0, x1, y1, [10.0, 13.0, 15.0], 0.216);
        stroke_rect_aa(buf, w, h, x0, y0, x1, y1, stroke_f, [255.0, 255.0, 255.0], 0.23);
        super::draw_text_left_box(buf, w, h, Weight::Regular, next, l12, tx, y0, y1, [255.0, 255.0, 255.0], 0.72, true);
        let (cx0, cy0) = to_s(left, current_bottom - 26.0 * UNIT - 31.0 * UNIT);
        let (cx1, cy1) = to_s(left + 28.0 * UNIT, current_bottom - 26.0 * UNIT - 9.0 * UNIT);
        let (cx0, cy0, cx1, cy1) = (cx0.round() as i32, cy0.round() as i32, cx1.round() as i32, cy1.round() as i32);
        fill_rect(buf, w, h, cx0, cy0, cx1, cy1, [10.0, 13.0, 15.0], 0.42);
        stroke_rect_aa(buf, w, h, cx0, cy0, cx1, cy1, stroke_f, [255.0, 255.0, 255.0], 0.22);
        draw_text_centred_box(buf, w, h, Weight::Regular, "C", layout.text_line_at(14.0, scene.text_factor) as i32, cx0, cy0, cx1, cy1, [255.0, 255.0, 255.0], 0.9, true);
    }
    let (x0, y0, x1, y1, tx) = tab(weapon, current_bottom);
    let frame = if scene.hdr_amber { [255.0, 255.0, 106.0] } else { scene.primary };
    fill_rect(buf, w, h, x0, y0, x1, y1, [10.0, 13.0, 15.0], 0.66);
    stroke_rect_aa(buf, w, h, x0, y0, x1, y1, stroke_f, frame, 1.0);
    super::draw_text_left_box(buf, w, h, Weight::Regular, weapon, l12, tx, y0, y1, [255.0, 255.0, 255.0], 1.0, true);
}

fn draw_collapse_button(
    buf: &mut [u8],
    w: u32,
    h: u32,
    s: f64,
    to_s: &impl Fn(f64, f64) -> (f64, f64),
    right_ref: f64,
    bot_ref: f64,
) {
    let side_ref = 35.0;
    let (l, t) = to_s(right_ref - side_ref, bot_ref - side_ref);
    let (r, b) = to_s(right_ref, bot_ref);
    let (x0, y0, x1, y1) = (l.round() as i32, t.round() as i32, r.round() as i32, b.round() as i32);
    fill_rect(buf, w, h, x0, y0, x1, y1, [10.0, 13.0, 15.0], 0.36);
    stroke_rect_aa(buf, w, h, x0, y0, x1, y1, 1.0 * s, [255.0, 255.0, 255.0], 0.22);

    let cx = (x0 + x1) as f64 * 0.5;
    let arm = (6.5 * s).round().max(3.0) as i32;
    let thick = (2.2 * s).round().max(1.0) as i32;
    for (idx, alpha) in [0.42, 0.68, 0.96].iter().enumerate() {
        let tip_y = (y0 as f64 + (13.0 + idx as f64 * 6.5) * s).round() as i32;
        for d in -arm..=arm {
            let px = cx.round() as i32 + d;
            let py = tip_y - d.abs();
            for t_dy in 0..thick {
                blend_px(buf, w, h, px, py + t_dy + 1, [0.0, 0.0, 0.0], 0.25 * alpha);
                blend_px(buf, w, h, px, py + t_dy, [242.0, 245.0, 248.0], *alpha);
            }
        }
    }
}

fn draw_slot_count(
    buf: &mut [u8],
    w: u32,
    h: u32,
    layout: &UiLayout,
    to_s: &impl Fn(f64, f64) -> (f64, f64),
    cell_x: f64,
    count: u32,
    suffix: Option<&str>,
    alpha: f64,
    text_factor: f64,
) {
    let font = GameFont::get();
    let s = layout.hud_scale();
    let line16 = layout.text_line_at(16.0, text_factor) as i32;
    let line11 = layout.text_line_at(11.0, text_factor) as i32;
    let slot_u16 = if (132..=180).contains(&layout.dpi) { 10.0 } else { 9.0 };
    let pitch16_ref = slot_u16 * UNIT;
    let slot_u11 = 6.5;
    let slash_u11 = 4.5;
    let sfx_w_ref = suffix.map_or(0.0, |sf| {
        sf.chars()
            .map(|ch| if ch == '/' { slash_u11 } else { slot_u11 } * UNIT)
            .sum::<f64>()
    });
    let right_edge_ref = cell_x + CELL_WIDTH - 6.0 * UNIT;
    let main_right_ref = right_edge_ref - sfx_w_ref;
    let base_ref = 1311.0;
    let stroke_r = if s >= 1.85 { 2 } else { 1 };
    let stroke_alpha = if alpha >= 0.9 { 0.62 } else { 0.42 };

    let digits = count.to_string();
    for (idx, ch) in digits.chars().rev().enumerate() {
        let cx_ref = main_right_ref - (idx as f64 + 0.5) * pitch16_ref;
        let (sx, sy) = to_s(cx_ref, base_ref);
        let s_ch = ch.to_string();
        if let Some(drawn) = font.text(Weight::Regular, &s_ch, line16, 0) {
            let x0 = (sx - drawn.width as f64 / 2.0).round() as i32;
            let y0 = (sy - drawn.height as f64).round() as i32;
            draw_ink_with_stroke(buf, w, h, &drawn, x0, y0, [252.0, 252.0, 252.0], alpha, stroke_r, stroke_alpha);
        }
    }

    if let Some(sf) = suffix {
        let mut cursor_ref = main_right_ref;
        for ch in sf.chars() {
            let cw_ref = if ch == '/' { slash_u11 } else { slot_u11 } * UNIT;
            let cx_ref = cursor_ref + cw_ref * 0.5;
            let (sx, sy) = to_s(cx_ref, base_ref);
            let s_ch = ch.to_string();
            if let Some(drawn) = font.text(Weight::Regular, &s_ch, line11, 0) {
                let x0 = (sx - drawn.width as f64 / 2.0).round() as i32;
                let y0 = (sy - drawn.height as f64).round() as i32;
                draw_ink_with_stroke(buf, w, h, &drawn, x0, y0, [207.0, 214.0, 218.0], alpha, stroke_r, stroke_alpha);
            }
            cursor_ref += cw_ref;
        }
    }
}

/// Draws a standalone yellow-green squadmate notice pill in the weapon-box band.
pub fn draw_notice_pill(buf: &mut [u8], layout: UiLayout, msg: &str) {
    let (w, h) = (layout.width, layout.height);
    let sim = layout.bottom();
    let s = layout.hud_scale();
    let to_s = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };
    let stroke_f = (layout.dpi as f64 / 96.0).max(1.0);
    let l_notice = layout.text_line_px(13.0) as i32;
    let nd = GameFont::get().text(Weight::Regular, msg, l_notice, 0).expect("notice font");
    let pw_ref = (nd.width as f64 / s + 36.0).max(260.0);
    let (nl, nt) = to_s(1280.0 - pw_ref / 2.0, WEAPON_BOX_TOP - 2.0);
    let (nr, nb) = to_s(1280.0 + pw_ref / 2.0, WEAPON_BOX_TOP + 40.0);
    let (nx0, ny0, nx1, ny1) = (nl.round() as i32, nt.round() as i32, nr.round() as i32, nb.round() as i32);
    fill_rect(buf, w, h, nx0, ny0, nx1, ny1, [40.0, 46.0, 52.0], 0.80);
    stroke_rect_aa(buf, w, h, nx0, ny0, nx1, ny1, stroke_f + 0.5, [208.0, 230.0, 110.0], 1.0);
    draw_text_centred_box(buf, w, h, Weight::Regular, msg, l_notice, nx0, ny0, nx1, ny1, [242.0, 245.0, 248.0], 1.0, false);
}

/// Composites a complete bottom gunner HUD onto an existing frame buffer in place.
pub fn draw_gunner_scene(buf: &mut [u8], layout: UiLayout, sprites: &SpriteBank, scene: &GunnerScene<'_>) {
    let (w, h) = (layout.width, layout.height);
    let sim = layout.bottom();
    let s = layout.hud_scale();
    let to_s = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };
    let total_cells = scene.slots.len() + usize::from(scene.has_rangefinder);
    let bar_w = if total_cells > 0 { total_cells as f64 * CELL_PITCH - 4.0 } else { 0.0 };
    let first_cell_x = (1280.0 - scene.name_row.map_or(bar_w, |row| bar_w.max(row * UNIT)) / 2.0).round();
    let ref_cx = first_cell_x - (48.0 * UNIT - 3.6);
    let stroke_f = (layout.dpi as f64 / 96.0).max(1.0);
    let tf = scene.text_factor;

    // 1. Angle readout (Elevation + Azimuth with black drop shadow).
    if let (Some(elev), Some(az)) = (scene.elev, scene.az) {
        let sd = (2.0 * s).round().max(1.0) as i32;
        let l10 = layout.text_line_at(10.0, tf) as i32;
        let l14 = layout.text_line_at(14.0, tf) as i32;
        let (scx, el_bot) = to_s(ref_cx, LABEL_TOP + 11.0);
        let (_, ev_bot) = to_s(ref_cx, ELEVATION_TOP + DIGIT_BOTTOM);
        let (_, al_bot) = to_s(ref_cx, LABEL_TOP + (AZIMUTH_TOP - ELEVATION_TOP) + 11.0);
        let (_, av_bot) = to_s(ref_cx, AZIMUTH_TOP + DIGIT_BOTTOM);
        draw_text_shadow(buf, w, h, Weight::Regular, "Elevation", l10, scx, el_bot, [207.0, 214.0, 218.0], 1.0, sd, sd, 0.37);
        draw_text_shadow(buf, w, h, Weight::Medium, &format!("{elev}°"), l14, scx, ev_bot, [255.0, 255.0, 255.0], 1.0, sd, sd, 0.38);
        draw_text_shadow(buf, w, h, Weight::Regular, "Azimuth", l10, scx, al_bot, [207.0, 214.0, 218.0], 1.0, sd, sd, 0.37);
        draw_text_shadow(buf, w, h, Weight::Medium, &format!("{az}°"), l14, scx, av_bot, [255.0, 255.0, 255.0], 1.0, sd, sd, 0.38);
    }

    // 2. Weapon box above the first cell (shifted down 103 ref px when collapsed under full map).
    let wbox_top = if scene.collapsed_under_map { WEAPON_BOX_TOP + 103.0 } else { WEAPON_BOX_TOP };
    if let Some(weapon) = scene.weapon.filter(|_| scene.weapon_column) {
        draw_weapon_column(buf, layout, scene, weapon, first_cell_x + bar_w, stroke_f);
    }
    if let Some(weapon) = scene.weapon.filter(|_| !scene.weapon_column) {
        let l12 = layout.text_line_at(12.0, tf) as i32;
        let w_drawn = GameFont::get().text(Weight::Regular, weapon, l12, 0).expect("weapon font");
        let box_w_ref = (w_drawn.width as f64 / s + 28.0).max(118.0);
        let (wl, wt) = to_s(first_cell_x, wbox_top);
        let (wr, wb) = to_s(first_cell_x + box_w_ref, wbox_top + WEAPON_BOX_HEIGHT);
        let (wx0, wy0, wx1, wy1) = (wl.round() as i32, wt.round() as i32, wr.round() as i32, wb.round() as i32);
        let amber = if scene.hdr_amber { [255.0, 255.0, 106.0] } else { scene.primary };
        fill_rect(buf, w, h, wx0, wy0, wx1, wy1, [10.0, 13.0, 15.0], 0.66);
        stroke_rect_aa(buf, w, h, wx0, wy0, wx1, wy1, stroke_f, amber, 1.0);
        draw_text_centred_box(buf, w, h, Weight::Regular, weapon, l12, wx0, wy0, wx1, wy1, [255.0, 255.0, 255.0], 1.0, true);
    }

    if total_cells > 0 {
        if scene.collapsed_under_map {
            // Collapsed strip under full map: single 28 px header row at y=1294..1322.
            draw_collapse_button(buf, w, h, s, &to_s, first_cell_x + bar_w, 1294.0 - 5.0);
            let l_hdr = layout.text_line_at(11.0, tf) as i32;
            for (i, _slot) in scene.slots.iter().enumerate() {
                let cx_ref = first_cell_x + i as f64 * CELL_PITCH;
                let selected = scene.selected == Some(i);
                let (cl, ht) = to_s(cx_ref, 1294.0);
                let (cr, hb) = to_s(cx_ref + CELL_WIDTH, 1322.0);
                let (x0, y0, x1, y1) = (cl.round() as i32, ht.round() as i32, cr.round() as i32, hb.round() as i32);
                if selected {
                    fill_rect(buf, w, h, x0, y0, x1, y1, scene.primary, 0.98);
                    stroke_rect_aa(buf, w, h, x0, y0, x1, y1, stroke_f, scene.primary, 1.0);
                    draw_text_centred_box(buf, w, h, Weight::Regular, &(i + 1).to_string(), l_hdr, x0, y0, x1, y1, super::text_on(scene.primary), 1.0, false);
                } else {
                    fill_rect(buf, w, h, x0, y0, x1, y1, [10.0, 13.0, 15.0], 0.78);
                    stroke_rect_aa(buf, w, h, x0, y0, x1, y1, 1.0 * s, [255.0, 255.0, 255.0], 0.22);
                    draw_text_centred_box(buf, w, h, Weight::Regular, &(i + 1).to_string(), l_hdr, x0, y0, x1, y1, [255.0, 255.0, 255.0], 0.85, true);
                }
            }
            // The rangefinder's cell folds to its key, left, and its reading, right ("V — m").
            if scene.has_rangefinder {
                let cx_ref = first_cell_x + scene.slots.len() as f64 * CELL_PITCH;
                let (cl, ht) = to_s(cx_ref, 1294.0);
                let (cr, hb) = to_s(cx_ref + CELL_WIDTH, 1322.0);
                let (x0, y0, x1, y1) = (cl.round() as i32, ht.round() as i32, cr.round() as i32, hb.round() as i32);
                fill_rect(buf, w, h, x0, y0, x1, y1, [10.0, 13.0, 15.0], 0.78);
                stroke_rect_aa(buf, w, h, x0, y0, x1, y1, 1.0 * s, [255.0, 255.0, 255.0], 0.22);
                let (kl, _) = to_s(cx_ref + 8.0 * UNIT, 1294.0);
                let (kr, _) = to_s(cx_ref + 20.0 * UNIT, 1294.0);
                draw_text_centred_box(buf, w, h, Weight::Regular, "V", l_hdr, kl.round() as i32, y0, kr.round() as i32, y1, [255.0, 255.0, 255.0], 0.85, true);
                let (vl, _) = to_s(cx_ref + CELL_WIDTH - 34.0 * UNIT, 1294.0);
                let (vr, _) = to_s(cx_ref + CELL_WIDTH - 4.0 * UNIT, 1294.0);
                draw_text_centred_box(buf, w, h, Weight::Regular, "— m", l_hdr, vl.round() as i32, y0, vr.round() as i32, y1, [235.0, 240.0, 244.0], 0.85, true);
            }
        } else {
            draw_collapse_button(buf, w, h, s, &to_s, first_cell_x + bar_w, HEADER_TOP - 5.0);
            let l_hdr = layout.text_line_at(11.0, tf) as i32;
            let l_r = layout.text_line_at(11.0, tf) as i32;
            for (i, slot) in scene.slots.iter().enumerate() {
                let cx_ref = first_cell_x + i as f64 * CELL_PITCH;
                let selected = scene.selected == Some(i);
                let ready = selected || scene.unselected_style == UnselectedStyle::Ready;
                let (cl, ht) = to_s(cx_ref, HEADER_TOP);
                let (cr, hb) = to_s(cx_ref + CELL_WIDTH, BODY_TOP);
                let (_, cb) = to_s(cx_ref + CELL_WIDTH, CELL_BOTTOM);
                let (x0, y0, x1, yh, y1) = (cl.round() as i32, ht.round() as i32, cr.round() as i32, hb.round() as i32, cb.round() as i32);
                if selected {
                    fill_rect(buf, w, h, x0, y0, x1, yh, scene.primary, 0.98);
                    fill_rect(buf, w, h, x0, yh + 1, x1, y1, [10.0, 13.0, 15.0], 0.66);
                    stroke_rect_aa(buf, w, h, x0, y0, x1, y1, stroke_f, scene.primary, 1.0);
                    draw_text_centred_box(buf, w, h, Weight::Regular, &(i + 1).to_string(), l_hdr, x0, y0, x1, yh, super::text_on(scene.primary), 1.0, false);
                } else if ready {
                    fill_rect(buf, w, h, x0, y0, x1, yh, [10.0, 13.0, 15.0], 0.60);
                    fill_rect(buf, w, h, x0, yh + 1, x1, y1, [10.0, 13.0, 15.0], 0.32);
                    stroke_rect_aa(buf, w, h, x0, y0, x1, y1, 1.0 * s, [255.0, 255.0, 255.0], 0.28);
                    draw_text_centred_box(buf, w, h, Weight::Regular, &(i + 1).to_string(), l_hdr, x0, y0, x1, yh, [255.0, 255.0, 255.0], 1.0, true);
                } else {
                    fill_rect(buf, w, h, x0, y0, x1, yh, [10.0, 13.0, 15.0], 0.34);
                    fill_rect(buf, w, h, x0, yh + 1, x1, y1, [10.0, 13.0, 15.0], 0.18);
                    stroke_rect_aa(buf, w, h, x0, y0, x1, y1, 1.0 * s, [255.0, 255.0, 255.0], 0.12);
                    draw_text_centred_box(buf, w, h, Weight::Regular, &(i + 1).to_string(), l_hdr, x0, y0, x1, yh, [255.0, 255.0, 255.0], 0.72, true);
                }

                let (bx, by) = to_s(cx_ref + 1.0, BODY_TOP);
                let body_px = BODY_SIZE * s;
                let icon_opacity = if ready { 1.0 } else { 0.42 };
                if let Some(shell_rgba) = sprites.shells.get(slot.icon) {
                    let inset = 2.0 * s;
                    draw_rgba_sprite(buf, w, h, shell_rgba, bx + inset, by + 3.0 * s, (BODY_SIZE - 4.0) * s, icon_opacity);
                }
                if (1..=3).contains(&slot.bags) {
                    let charge_rgba = &sprites.charges[(slot.bags - 1) as usize];
                    draw_rgba_sprite(buf, w, h, charge_rgba, bx, by + 1.0 * s, body_px, icon_opacity);
                }
                if slot.keyed_r {
                    let (kl, kt) = to_s(cx_ref + KEY_BOX_X.0, KEY_BOX_Y.0);
                    let (kr, kb) = to_s(cx_ref + KEY_BOX_X.1, KEY_BOX_Y.1);
                    let (kx0, ky0, kx1, ky1) = (kl.round() as i32, kt.round() as i32, kr.round() as i32, kb.round() as i32);
                    fill_rect(buf, w, h, kx0, ky0, kx1, ky1, [10.0, 13.0, 15.0], 0.58 * icon_opacity);
                    stroke_rect_aa(buf, w, h, kx0, ky0, kx1, ky1, 1.0 * s, [242.0, 242.0, 242.0], 0.85 * icon_opacity);
                    draw_text_centred_box(buf, w, h, Weight::Regular, "R", l_r, kx0, ky0, kx1, ky1, [255.0, 255.0, 255.0], icon_opacity, true);
                }

                let count_alpha = if ready { 1.0 } else { 0.42 };
                draw_slot_count(buf, w, h, &layout, &to_s, cx_ref, slot.count, slot.suffix, count_alpha, tf);
            }

            if scene.has_rangefinder {
                let cx_ref = first_cell_x + scene.slots.len() as f64 * CELL_PITCH;
                let (cl, ht) = to_s(cx_ref, HEADER_TOP);
                let (cr, hb) = to_s(cx_ref + CELL_WIDTH, BODY_TOP);
                let (_, cb) = to_s(cx_ref + CELL_WIDTH, CELL_BOTTOM);
                let (x0, y0, x1, yh, y1) = (cl.round() as i32, ht.round() as i32, cr.round() as i32, hb.round() as i32, cb.round() as i32);
                fill_rect(buf, w, h, x0, y0, x1, yh, [10.0, 13.0, 15.0], 0.60);
                fill_rect(buf, w, h, x0, yh + 1, x1, y1, [10.0, 13.0, 15.0], 0.32);
                stroke_rect_aa(buf, w, h, x0, y0, x1, y1, 1.0 * s, [255.0, 255.0, 255.0], 0.24);
                draw_text_centred_box(buf, w, h, Weight::Regular, "V", l_hdr, x0, y0, x1, yh, [255.0, 255.0, 255.0], 1.0, true);
                let (bl, bt) = to_s(cx_ref + 4.0 * UNIT, BODY_TOP + 10.0 * UNIT);
                let (br, bb) = to_s(cx_ref + CELL_WIDTH - 4.0 * UNIT, BODY_TOP + 38.0 * UNIT);
                fill_rect(buf, w, h, bl.round() as i32, bt.round() as i32, br.round() as i32, bb.round() as i32, [10.0, 13.0, 15.0], 0.80);
                let (dl, dt) = to_s(cx_ref + CELL_WIDTH / 2.0 - 11.0, BODY_TOP + 23.5 * UNIT);
                let (dr, db) = to_s(cx_ref + CELL_WIDTH / 2.0 + 11.0, BODY_TOP + 24.5 * UNIT);
                let (dx0, dy0, dx1, dy1) = (dl.round() as i32, dt.round() as i32, dr.round() as i32, db.round().max(dt.round() + 1.0) as i32);
                stroke_rect(buf, w, h, dx0 - 1, dy0 - 1, dx1 + 1, dy1 + 1, 1, [0.0, 0.0, 0.0], 0.65);
                fill_rect(buf, w, h, dx0, dy0, dx1, dy1, [242.0, 244.0, 246.0], 1.0);
                let l12m = layout.text_line_at(12.0, tf) as i32;
                let (_, mt) = to_s(cx_ref, BODY_TOP + 39.0 * UNIT);
                let (_, mb) = to_s(cx_ref, BODY_TOP + 53.0 * UNIT);
                draw_text_centred_box(buf, w, h, Weight::Regular, "meters", l12m, x0, mt.round() as i32, x1, mb.round() as i32, [235.0, 240.0, 244.0], 0.95, true);
            }
        }
    }

    if let Some(msg) = scene.notice_pill {
        draw_notice_pill(buf, layout, msg);
    }

    // Optional dark translucent scoreboard overlay covering the entire bottom HUD.
    if scene.scoreboard_cover {
        let (sl, st) = to_s(600.0, 200.0);
        let (sr, sb) = to_s(1960.0, 1334.0);
        fill_rect(buf, w, h, sl.round() as i32, st.round() as i32, sr.round() as i32, sb.round() as i32, [12.0, 14.0, 18.0], 0.78);
    }
}
