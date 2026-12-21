//! Authentic MTC loading menu, countdown bar, and loader strip compositor.

use mtc_vision::game_font::Weight;
use mtc_vision::layout::UiLayout;
use mtc_vision::loading::{CARD_PITCH, CountdownKey, LOADER_SHIFT};

use super::{
    SpriteBank, blend_px, draw_rgba_sprite, draw_text_centred_box, draw_text_left_box,
    draw_text_right_box, fill_rect, stroke_rect, stroke_rect_aa,
};

const CARD_CENTRE_X: f64 = 1279.5;
const CARD_HALF_WIDTH: f64 = 70.75;
const NUMBER_TOP: f64 = 873.0;
const NUMBER_BOT: f64 = 899.0;
const CHARGE_TOP: f64 = 751.0;
const CHARGE_ROW: f64 = 38.5;
const CARD_BOTTOM: f64 = 1131.0;

const KEY_CAPS: &[u8] = include_bytes!("../../assets/key_caps.gray");
const KEY_CAP_SIDE: usize = 45;

#[derive(Clone, Copy)]
pub struct CardSpec<'a> {
    pub icon: &'a str,
    pub name: &'a str,
    pub velocity_ms: u32,
    pub bags: u32,
    /// Selected charge row (0=Low, 1=Medium, 2=High), or None when the shell has no charge panel.
    pub selected_charge: Option<usize>,
    pub count: u32,
}

pub struct LoadingMenuScene<'a> {
    pub cards: &'a [CardSpec<'a>],
    /// Vertical shift in reference px: 0 for gunner seat, `LOADER_SHIFT` for loader, `DISMOUNTED_SHIFT` on foot.
    pub shift_y: f64,
    /// Optional hovered card index whose detail box covers its charge panel and neighbours.
    pub hover_card: Option<usize>,
    /// Optional loader weapon label strip beneath the cards (or ready-rack-empty red text).
    pub loader_weapon: Option<(&'a str, bool)>,
    /// The "Action bar color" setting (`super::AMBER` by default).
    pub primary: [f64; 3],
}

pub struct CountdownScene {
    /// Fill fraction in `0.0..=1.0`.
    pub fill: f64,
    /// Fill RGB color (flat grey for gunner reload, red for loader, cyan for quick reload).
    pub fill_rgb: [f64; 3],
    /// Optional key cap left of the bar (`Move` = X, `QuickReload` = E).
    pub key: Option<CountdownKey>,
    pub seconds_text: &'static str,
}

/// Composites the loading ammo cards and charge panels onto `buf`.
pub fn draw_loading_menu(buf: &mut [u8], layout: UiLayout, sprites: &SpriteBank, scene: &LoadingMenuScene<'_>) {
    let (w, h) = (layout.width, layout.height);
    let sim = layout.bottom();
    let s = layout.hud_scale();
    let to_s = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };
    let n = scene.cards.len();
    if n == 0 {
        return;
    }
    let dy = scene.shift_y;
    let l11 = layout.text_line_px(11.0) as i32;
    let l12 = layout.text_line_px(12.0) as i32;
    let l13 = layout.text_line_px(13.0) as i32;

    for (i, card) in scene.cards.iter().enumerate() {
        let cx = CARD_CENTRE_X + (i as f64 - (n as f64 - 1.0) * 0.5) * CARD_PITCH;
        let x_left = cx - CARD_HALF_WIDTH;
        let x_right = cx + CARD_HALF_WIDTH;

        // 1. Charge selector panel above the card (3 rows: Low, Medium, High).
        if let Some(sel) = card.selected_charge {
            let (pl, pt) = to_s(x_left, CHARGE_TOP + dy);
            let (pr, pb) = to_s(x_right, CHARGE_TOP + 3.0 * CHARGE_ROW + dy);
            let (px0, py0, px1, py1) = (pl.round() as i32, pt.round() as i32, pr.round() as i32, pb.round() as i32);
            fill_rect(buf, w, h, px0, py0, px1, py1, [12.0, 15.0, 18.0], 0.58);
            for (r_idx, lbl) in ["Low", "Medium", "High"].iter().enumerate() {
                let rt_ref = CHARGE_TOP + r_idx as f64 * CHARGE_ROW + dy;
                let rb_ref = rt_ref + CHARGE_ROW;
                let (_, rt) = to_s(x_left, rt_ref);
                let (_, rb) = to_s(x_right, rb_ref);
                let (ry0, ry1) = (rt.round() as i32, rb.round() as i32);
                let (tx, _) = to_s(x_left + 12.0, rt_ref);
                if r_idx == sel {
                    fill_rect(buf, w, h, px0 + 1, ry0, px1 - 1, ry1, scene.primary, 0.96);
                    draw_text_left_box(buf, w, h, Weight::Regular, lbl, l12, tx.round() as i32, ry0, ry1, super::text_on(scene.primary), 1.0, false);
                } else {
                    draw_text_left_box(buf, w, h, Weight::Regular, lbl, l12, tx.round() as i32, ry0, ry1, [242.0, 245.0, 248.0], 0.92, true);
                }
            }
            stroke_rect_aa(buf, w, h, px0, py0, px1, py1, 1.0 * s, [255.0, 255.0, 255.0], 0.34);
        }

        // 2. Number row header (y = 873..899 + dy).
        let (nl, nt) = to_s(x_left, NUMBER_TOP + dy);
        let (nr, nb) = to_s(x_right, NUMBER_BOT + dy);
        let (nx0, ny0, nx1, ny1) = (nl.round() as i32, nt.round() as i32, nr.round() as i32, nb.round() as i32);
        fill_rect(buf, w, h, nx0, ny0, nx1, ny1, [12.0, 15.0, 18.0], 0.56);
        stroke_rect_aa(buf, w, h, nx0, ny0, nx1, ny1, 1.0 * s, [240.0, 244.0, 248.0], 0.48);
        draw_text_centred_box(buf, w, h, Weight::Regular, &(i + 1).to_string(), l11, nx0, ny0, nx1, ny1, [235.0, 240.0, 244.0], 0.90, true);

        // 3. Card body (y = 899..1131 + dy).
        let (_, bb) = to_s(x_right, CARD_BOTTOM + dy);
        let by1 = bb.round() as i32;
        fill_rect(buf, w, h, nx0, ny1 + 1, nx1, by1, [12.0, 15.0, 18.0], 0.56);
        stroke_rect_aa(buf, w, h, nx0, ny1, nx1, by1, 1.0 * s, [240.0, 244.0, 248.0], 0.36);

        // Charge bag capsule at top-left (centred on y = 914 + dy) and shell icon (`CARD_ICON_TOP = 901`).
        let (ibx, iby) = to_s(x_left + 1.0, NUMBER_BOT + 1.0 + dy);
        let (scx, scy) = to_s(cx - 50.0, 901.0 + dy);
        if let Some(shell_rgba) = sprites.shells.get(card.icon) {
            draw_rgba_sprite(buf, w, h, shell_rgba, scx, scy, 100.0 * s, 1.0);
        }
        if (1..=3).contains(&card.bags) {
            draw_rgba_sprite(buf, w, h, &sprites.charges[(card.bags - 1) as usize], ibx, iby, 104.0 * s, 1.0);
        }

        // Card shell name (`NAME_BOX = (-66..68, 1006..1034)`).
        let (namel, namet) = to_s(cx - 60.0, 1006.0 + dy);
        let (_, nameb) = to_s(cx + 64.0, 1034.0 + dy);
        draw_text_left_box(buf, w, h, Weight::Medium, card.name, l13, namel.round() as i32, namet.round() as i32, nameb.round() as i32, [248.0, 250.0, 252.0], 1.0, false);

        // Stat rows (`PEN`, `VEL`, `EXP`); VEL value right-aligned in `VALUE_BOX = (-16..68, 1063..1092)`.
        let (_, vt) = to_s(cx - 60.0, 1063.0 + dy);
        let (vr, vb) = to_s(cx + 62.0, 1092.0 + dy);
        draw_text_left_box(buf, w, h, Weight::Regular, "VEL", l12, namel.round() as i32, vt.round() as i32, vb.round() as i32, [175.0, 184.0, 190.0], 0.95, false);
        draw_text_right_box(buf, w, h, Weight::Regular, &format!("{} m/s", card.velocity_ms), l12, vr.round() as i32, vt.round() as i32, vb.round() as i32, [248.0, 250.0, 252.0], 1.0, false);
    }

    // Optional hover detail box covering the hovered card's charge panel and its neighbours.
    if let Some(hi) = scene.hover_card {
        let cx = CARD_CENTRE_X + (hi as f64 - (n as f64 - 1.0) * 0.5) * CARD_PITCH;
        let (dl, dt) = to_s(cx - 191.0, NUMBER_TOP - 150.0 + dy);
        let (dr, db) = to_s(cx + 190.0, NUMBER_TOP - 6.0 + dy);
        fill_rect(buf, w, h, dl.round() as i32, dt.round() as i32, dr.round() as i32, db.round() as i32, [12.0, 16.0, 20.0], 0.96);
        stroke_rect(buf, w, h, dl.round() as i32, dt.round() as i32, dr.round() as i32, db.round() as i32, 1, [200.0, 208.0, 214.0], 0.35);
    }

    // Optional loader weapon strip under the cards (`LOADER_LABEL = (1000, 1294, 1560, 1314)`).
    // Spans the full width of the card row so its outer borders sit outside `LOADER_LABEL`.
    if let Some((wlabel, rack_empty)) = scene.loader_weapon {
        let extra = (dy - LOADER_SHIFT as f64).max(0.0);
        let (ll, lt) = to_s(986.0, 1288.0 + extra);
        let (lr, lb) = to_s(1574.0, 1320.0 + extra);
        let (x0, y0, x1, y1) = (ll.round() as i32, lt.round() as i32, lr.round() as i32, lb.round() as i32);
        fill_rect(buf, w, h, x0, y0, x1, y1, [10.0, 13.0, 15.0], 0.62);
        stroke_rect_aa(buf, w, h, x0, y0, x1, y1, 1.0 * s, [255.0, 255.0, 255.0], 0.24);
        let (txt, rgb) = if rack_empty {
            ("Ready rack empty", [255.0, 106.0, 77.0])
        } else {
            (wlabel, [255.0, 255.0, 255.0])
        };
        draw_text_centred_box(buf, w, h, Weight::Regular, txt, l12, x0, y0, x1, y1, rgb, 1.0, false);
    }
}

/// Composites the loading countdown bar (and optional X or E key cap left of it) onto `buf`.
pub fn draw_countdown(buf: &mut [u8], layout: UiLayout, scene: &CountdownScene) {
    let (w, h) = (layout.width, layout.height);
    let sim = layout.bottom();
    let s = layout.hud_scale();
    let to_s = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };

    // Interior: (1058, 996, 1502, 1019) with a crisp dark border outside.
    let (bl, bt) = to_s(1058.0, 996.0);
    let (br, bb) = to_s(1502.0, 1019.0);
    let (x0, y0, x1, y1) = (bl.round() as i32, bt.round() as i32, br.round() as i32, bb.round() as i32);
    fill_rect(buf, w, h, x0 - 2, y0 - 2, x1 + 2, y1 + 2, [0.0, 0.0, 0.0], 1.0);
    stroke_rect(buf, w, h, x0 - 2, y0 - 2, x1 + 2, y1 + 2, 1, [185.0, 190.0, 195.0], 0.65);

    let fill_x1 = x0 + (((x1 - x0) as f64) * scene.fill.clamp(0.0, 1.0)).round() as i32;
    if fill_x1 > x0 {
        fill_rect(buf, w, h, x0, y0, fill_x1, y1, scene.fill_rgb, 1.0);
    }
    let l12 = layout.text_line_px(12.0) as i32;
    draw_text_centred_box(buf, w, h, Weight::Medium, scene.seconds_text, l12, x0, y0, x1, y1, [255.0, 255.0, 255.0], 1.0, false);

    // Optional X (Move) or E (QuickReload) key cap at (995, 985, 1040, 1030).
    if let Some(key) = scene.key {
        let k_idx = match key {
            CountdownKey::Move => 0usize,
            CountdownKey::QuickReload => 1usize,
        };
        let plane = |p: usize| &KEY_CAPS[(2 * k_idx + p) * KEY_CAP_SIDE * KEY_CAP_SIDE..][..KEY_CAP_SIDE * KEY_CAP_SIDE];
        let luma = plane(0);
        let alpha_p = plane(1);
        let (kl, kt) = to_s(995.0, 985.0);
        let (kr, _kb) = to_s(1040.0, 1030.0);
        let (kx0, ky0) = (kl.round() as i32, kt.round() as i32);
        let side = ((kr - kl).round() as i32).max(4);
        let scale = KEY_CAP_SIDE as f64 / side as f64;
        for dy in 0..side {
            let sy = ((dy as f64 + 0.5) * scale - 0.5).clamp(0.0, (KEY_CAP_SIDE - 1) as f64);
            let sy0 = sy.floor() as usize;
            let sy1 = (sy0 + 1).min(KEY_CAP_SIDE - 1);
            let fy = sy - sy0 as f64;
            for dx in 0..side {
                let sx = ((dx as f64 + 0.5) * scale - 0.5).clamp(0.0, (KEY_CAP_SIDE - 1) as f64);
                let sx0 = sx.floor() as usize;
                let sx1 = (sx0 + 1).min(KEY_CAP_SIDE - 1);
                let fx = sx - sx0 as f64;
                let sample = |arr: &[u8]| {
                    let v00 = f64::from(arr[sy0 * KEY_CAP_SIDE + sx0]);
                    let v10 = f64::from(arr[sy0 * KEY_CAP_SIDE + sx1]);
                    let v01 = f64::from(arr[sy1 * KEY_CAP_SIDE + sx0]);
                    let v11 = f64::from(arr[sy1 * KEY_CAP_SIDE + sx1]);
                    (v00 * (1.0 - fx) + v10 * fx) * (1.0 - fy) + (v01 * (1.0 - fx) + v11 * fx) * fy
                };
                let a = (sample(alpha_p) / 255.0).clamp(0.0, 1.0);
                let v = sample(luma);
                // Key cap pixels store luma over black; recover unpremultiplied brightness.
                let rgb_v = if a > 0.05 { (v / a).clamp(0.0, 255.0) } else { 0.0 };
                blend_px(buf, w, h, kx0 + dx, ky0 + dy, [rgb_v, rgb_v, rgb_v], a);
            }
        }
        let _ = s;
    }
}

/// The loader's simplified bar (no menu up): a translucent box per slot, 106 px wide at a 110 px
/// pitch about the cards' centre, client rows 1222–1281, with the shell's icon and count; the
/// loaded slot's frame in the action-bar colour (`primary`), the others light grey.
pub fn draw_loader_bar(buf: &mut [u8], layout: UiLayout, sprites: &SpriteBank, icons: &[&str], loaded: Option<usize>, primary: [f64; 3]) {
    let (w, h) = (layout.width, layout.height);
    let sim = layout.bottom();
    let s = layout.hud_scale();
    let to_s = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };
    let stroke_f = (layout.dpi as f64 / 96.0).max(1.0);
    let n = icons.len() as f64;
    let l_count = layout.text_line_at(18.0, 1.0) as i32;
    for (i, icon) in icons.iter().enumerate() {
        let c = 1279.5 + 110.0 * (i as f64 - (n - 1.0) / 2.0);
        let (x0, y0) = to_s(c - 53.0, 1222.0);
        let (x1, y1) = to_s(c + 53.0, 1281.0);
        let (x0, y0, x1, y1) = (x0.round() as i32, y0.round() as i32, x1.round() as i32, y1.round() as i32);
        fill_rect(buf, w, h, x0, y0, x1, y1, [10.0, 13.0, 15.0], 0.12);
        if loaded == Some(i) {
            stroke_rect_aa(buf, w, h, x0, y0, x1, y1, stroke_f, primary, 0.7);
        } else {
            stroke_rect_aa(buf, w, h, x0, y0, x1, y1, stroke_f, [255.0, 255.0, 255.0], 0.3);
        }
        if let Some(sprite) = sprites.shells.get(*icon) {
            let (ix, iy) = to_s(c - 47.0, 1232.0);
            draw_rgba_sprite(buf, w, h, sprite, ix, iy, 40.0 * s / 1.5, 0.9);
        }
        let (tx0, ty0) = to_s(c + 4.0, 1236.0);
        let (tx1, ty1) = to_s(c + 50.0, 1272.0);
        draw_text_centred_box(buf, w, h, Weight::Regular, "13", l_count, tx0.round() as i32, ty0.round() as i32, tx1.round() as i32, ty1.round() as i32, [255.0, 255.0, 255.0], 0.85, false);
    }
}
