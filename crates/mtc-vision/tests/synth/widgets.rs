//! Synthetic renderers for left-side independent HUD widgets:
//! - Gun barrel health ring (`gun_ring::read`), using both captured RGBA calibration sprites
//!   and procedural health rings for arbitrary damage levels and non-GUN rings.
//! - Crew seat menu (`seats::SeatReader`), supporting all seven role icons, all four columns,
//!   passenger-group offset, driver sway, health colors, dimming, and occupant name learning.

use mtc_dataset::image::RgbaImage;
use mtc_vision::game_font::Weight;
use mtc_vision::game_ui::{SeatColumn, SeatMenuPlace};
use mtc_vision::layout::UiLayout;
use mtc_vision::seats::SeatKind;

use super::{SpriteBank, blend_px, draw_text_left_box};

const SEAT_SPAN: f64 = 22.0;
const SEAT_MASK_SIDE: usize = 66;
static SEAT_MASKS: &[u8; 7 * SEAT_MASK_SIDE * SEAT_MASK_SIDE] = include_bytes!("../../assets/seat_icons.gray");

const GUN_LABEL_W: usize = 40;
const GUN_LABEL_H: usize = 20;
const GUN_LABEL_UNIT: f64 = 1.4774;
static GUN_LABEL: &[u8; GUN_LABEL_W * GUN_LABEL_H] = include_bytes!("../../assets/gun_label.gray");

/// Soft-edged translucent circle fill.
fn fill_disc(buf: &mut [u8], w: u32, h: u32, cx: f64, cy: f64, radius: f64, rgb: [f64; 3], alpha: f64) {
    let x0 = (cx - radius - 1.5).floor().max(0.0) as i32;
    let x1 = (cx + radius + 1.5).ceil().min(f64::from(w) - 1.0) as i32;
    let y0 = (cy - radius - 1.5).floor().max(0.0) as i32;
    let y1 = (cy + radius + 1.5).ceil().min(f64::from(h) - 1.0) as i32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let r = (f64::from(x) + 0.5 - cx).hypot(f64::from(y) + 0.5 - cy);
            let cov = (radius + 0.5 - r).clamp(0.0, 1.0);
            if cov > 0.004 {
                blend_px(buf, w, h, x, y, rgb, cov * alpha);
            }
        }
    }
}

/// Draws a circular ring arc from 12 o'clock clockwise over `health` (`0.0..=1.0`), with a dark
/// track behind the remaining portion.
fn draw_ring_arc(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f64,
    cy: f64,
    radius: f64,
    half_thick: f64,
    health: f32,
    arc_rgb: [f64; 3],
    track_rgb: [f64; 3],
    alpha: f64,
) {
    let outer = radius + half_thick;
    let inner = (radius - half_thick).max(0.5);
    let x0 = (cx - outer - 1.5).floor().max(0.0) as i32;
    let x1 = (cx + outer + 1.5).ceil().min(f64::from(w) - 1.0) as i32;
    let y0 = (cy - outer - 1.5).floor().max(0.0) as i32;
    let y1 = (cy + outer + 1.5).ceil().min(f64::from(h) - 1.0) as i32;
    let h_frac = f64::from(health.clamp(0.0, 1.0));
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = f64::from(x) + 0.5 - cx;
            let dy = f64::from(y) + 0.5 - cy;
            let r = dx.hypot(dy);
            let cov = (outer + 0.5 - r).min(r - (inner - 0.5)).clamp(0.0, 1.0);
            if cov <= 0.004 {
                continue;
            }
            // Clockwise angle from top (0 = 12 o'clock, 1 = full turn).
            let frac = dx.atan2(-dy).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU;
            let on_arc = h_frac >= 0.999 || (h_frac > 0.001 && frac <= h_frac);
            let rgb = if on_arc { arc_rgb } else { track_rgb };
            let a = if on_arc { alpha } else { alpha * 0.85 };
            blend_px(buf, w, h, x, y, rgb, cov * a);
        }
    }
}

/// Composites a sub-rectangle of an RGBA sprite centered on `(cx, cy)` scaled to `(dst_w, dst_h)`.
pub fn draw_cropped_rgba_centered(
    buf: &mut [u8],
    w: u32,
    h: u32,
    sprite: &RgbaImage,
    crop: (usize, usize, usize, usize),
    cx: f64,
    cy: f64,
    dst_w: f64,
    dst_h: f64,
    opacity: f64,
) {
    let (sx0, sy0, sw, sh) = crop;
    let dw = dst_w.round().max(2.0) as i32;
    let dh = dst_h.round().max(2.0) as i32;
    let x0 = (cx - dst_w / 2.0).round() as i32;
    let y0 = (cy - dst_h / 2.0).round() as i32;
    let scale_x = sw as f64 / dst_w;
    let scale_y = sh as f64 / dst_h;
    for dy in 0..dh {
        let fy0 = dy as f64 * scale_y;
        let fy1 = (dy + 1) as f64 * scale_y;
        let iy0 = fy0.floor().max(0.0) as usize;
        let iy1 = (fy1.ceil() as usize).clamp(iy0 + 1, sh);
        for dx in 0..dw {
            let fx0 = dx as f64 * scale_x;
            let fx1 = (dx + 1) as f64 * scale_x;
            let ix0 = fx0.floor().max(0.0) as usize;
            let ix1 = (fx1.ceil() as usize).clamp(ix0 + 1, sw);
            let (mut pr, mut pg, mut pb, mut pa, mut wsum) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for sy in iy0..iy1 {
                let wy = (fy1.min(sy as f64 + 1.0) - fy0.max(sy as f64)).max(0.0);
                for sx in ix0..ix1 {
                    let wx = (fx1.min(sx as f64 + 1.0) - fx0.max(sx as f64)).max(0.0);
                    let wt = wx * wy;
                    let i = ((sy0 + sy) * sprite.width as usize + (sx0 + sx)) * 4;
                    let a = f64::from(sprite.data[i + 3]) / 255.0;
                    pr += f64::from(sprite.data[i]) * a * wt;
                    pg += f64::from(sprite.data[i + 1]) * a * wt;
                    pb += f64::from(sprite.data[i + 2]) * a * wt;
                    pa += a * wt;
                    wsum += wt;
                }
            }
            if pa > 1e-4 && wsum > 0.0 {
                let out_a = (pa / wsum).clamp(0.0, 1.0) * opacity;
                let rgb = [(pr / pa).clamp(0.0, 255.0), (pg / pa).clamp(0.0, 255.0), (pb / pa).clamp(0.0, 255.0)];
                blend_px(buf, w, h, x0 + dx, y0 + dy, rgb, out_a);
            }
        }
    }
}

/// Draws the GUN barrel health ring using one of the captured RGBA calibration sprites
/// (`gunring_100`, `gunring_055`, `gunring_020`, `gunring_000`) over the authentic translucent
/// dark disc at `layout.game().status_ring(0)`.
pub fn draw_gun_ring_sprite(buf: &mut [u8], layout: &UiLayout, sprite_key: &str, dim: f64) -> bool {
    let Some(sprite) = SpriteBank::get().and_then(|b| b.ui_sprites.get(sprite_key)) else {
        return false;
    };
    let ring = layout.game().status_ring(0);
    let (w, h) = (layout.width, layout.height);
    // Dark disc behind the ring.
    fill_disc(buf, w, h, ring.x, ring.y, ring.radius, [35.0 * dim, 35.0 * dim, 38.0 * dim], 0.55);
    // Calibration sprite was captured at 150% DPI where logical radius 21 => 31.5 px and crop is 67x67
    // starting at (1, 1) with center at (34.0, 34.0).
    let side = 67.0 * (ring.radius / 31.5);
    draw_cropped_rgba_centered(buf, w, h, sprite, (1, 1, 67, 67), ring.x, ring.y, side, side, dim);
    true
}

/// Draws a procedural status ring at `status_ring(nth)` with arbitrary barrel health `0.0..=1.0`.
/// Pass `gun_label = true` for the GUN ring or `false` to draw a decoy non-GUN ring (`TRT`).
pub fn draw_status_ring_procedural(
    buf: &mut [u8],
    layout: &UiLayout,
    nth: usize,
    health: f32,
    gun_label: bool,
    dim: f64,
) {
    let ring = layout.game().status_ring(nth);
    let unit = ring.radius / 21.0;
    let (w, h) = (layout.width, layout.height);
    fill_disc(buf, w, h, ring.x, ring.y, ring.radius, [35.0 * dim, 35.0 * dim, 38.0 * dim], 0.55);
    let arc_rgb = if health > 0.65 {
        [242.0 * dim, 242.0 * dim, 245.0 * dim]
    } else if health > 0.32 {
        [235.0 * dim, 160.0 * dim, 60.0 * dim]
    } else {
        [230.0 * dim, 65.0 * dim, 65.0 * dim]
    };
    draw_ring_arc(
        buf,
        w,
        h,
        ring.x,
        ring.y,
        ring.radius,
        1.7 * unit,
        health,
        arc_rgb,
        [31.0 * dim, 31.0 * dim, 34.0 * dim],
        0.96,
    );
    if gun_label {
        let scale = unit / GUN_LABEL_UNIT;
        let lw = (GUN_LABEL_W as f64 * scale).round().max(1.0) as i32;
        let lh = (GUN_LABEL_H as f64 * scale).round().max(1.0) as i32;
        let x0 = (ring.x - f64::from(lw) / 2.0).round() as i32;
        let y0 = (ring.y - f64::from(lh) / 2.0).round() as i32;
        for dy in 0..lh {
            let sy = ((f64::from(dy) + 0.5) / scale - 0.5).clamp(0.0, (GUN_LABEL_H - 1) as f64);
            let sy0 = sy as usize;
            let sy1 = (sy0 + 1).min(GUN_LABEL_H - 1);
            let fy = sy - sy0 as f64;
            for dx in 0..lw {
                let sx = ((f64::from(dx) + 0.5) / scale - 0.5).clamp(0.0, (GUN_LABEL_W - 1) as f64);
                let sx0 = sx as usize;
                let sx1 = (sx0 + 1).min(GUN_LABEL_W - 1);
                let fx = sx - sx0 as f64;
                let at = |xx: usize, yy: usize| f64::from(GUN_LABEL[yy * GUN_LABEL_W + xx]);
                let g = (at(sx0, sy0) * (1.0 - fx) + at(sx1, sy0) * fx) * (1.0 - fy)
                    + (at(sx0, sy1) * (1.0 - fx) + at(sx1, sy1) * fx) * fy;
                // Template holds luma over the dark disc (~35); map bright strokes to white alpha.
                let a = ((g - 42.0) / 195.0).clamp(0.0, 1.0);
                if a > 0.02 {
                    blend_px(buf, w, h, x0 + dx, y0 + dy, [242.0 * dim, 242.0 * dim, 245.0 * dim], a);
                }
            }
        }
    } else {
        let line_px = (12.0 * unit).round().max(8.0) as i32;
        let bx0 = (ring.x - 16.0 * unit).round() as i32;
        let by0 = (ring.y - 10.0 * unit).round() as i32;
        let bx1 = (ring.x + 16.0 * unit).round() as i32;
        let by1 = (ring.y + 10.0 * unit).round() as i32;
        super::draw_text_centred_box(
            buf,
            w,
            h,
            Weight::Medium,
            "TRT",
            line_px,
            bx0,
            by0,
            bx1,
            by1,
            [240.0 * dim, 240.0 * dim, 244.0 * dim],
            0.95,
            false,
        );
    }
}

/// Occupancy and health state of one seat row.
#[derive(Clone, Copy, Debug)]
pub enum SeatState {
    Empty,
    /// Taken by an occupant with health in `0.0..=1.0` (`0.0` = knocked out, still taken with red disc).
    Taken(f32),
}

#[derive(Clone, Debug)]
pub struct SeatSpec {
    pub kind: SeatKind,
    pub state: SeatState,
    pub name: String,
}

impl SeatSpec {
    pub fn taken(kind: SeatKind, health: f32, name: &str) -> Self {
        Self { kind, state: SeatState::Taken(health), name: name.to_owned() }
    }

    pub fn empty(kind: SeatKind) -> Self {
        Self { kind, state: SeatState::Empty, name: "Empty".to_owned() }
    }
}

fn seat_mask_index(kind: SeatKind) -> usize {
    match kind {
        SeatKind::Driver => 0,
        SeatKind::Gunner => 1,
        SeatKind::Commander => 2,
        SeatKind::Loader => 3,
        SeatKind::Passenger => 4,
        SeatKind::BowGunner => 5,
        SeatKind::AaGunner => 6,
    }
}

/// Draws a full seat menu (rows given top-to-bottom, matching `SeatMenu::rows`) in `column`,
/// optionally shifted above a passenger group, with optional sway offset and dimming factor.
pub fn draw_seat_menu(
    buf: &mut [u8],
    layout: &UiLayout,
    column: SeatColumn,
    above_passengers: bool,
    sway: (f64, f64),
    rows: &[SeatSpec],
    dim: f64,
) {
    let mut place = layout.game().seat_menu(column);
    if above_passengers {
        place = place.above_passengers();
    }
    let unit = place.unit;
    let (w, h) = (layout.width, layout.height);

    for (bottom_idx, spec) in rows.iter().rev().enumerate() {
        let (rx, ry) = place.ring(bottom_idx);
        let (cx, cy) = (rx + sway.0, ry + sway.1);

        let (base_rgb, health) = match spec.state {
            SeatState::Empty => ([132.0, 132.0, 136.0], 0.0f32),
            SeatState::Taken(hp) if hp > 0.65 => ([72.0, 224.0, 96.0], hp),
            SeatState::Taken(hp) if hp > 0.25 => ([236.0, 174.0, 52.0], hp),
            SeatState::Taken(hp) => ([232.0, 62.0, 62.0], hp),
        };
        let disc_rgb = [base_rgb[0] * 0.65 * dim, base_rgb[1] * 0.65 * dim, base_rgb[2] * 0.65 * dim];
        let arc_rgb = [base_rgb[0] * dim, base_rgb[1] * dim, base_rgb[2] * dim];
        let track_rgb = [32.0 * dim, 32.0 * dim, 36.0 * dim];

        // 1. Translucent health-tinted disc behind the role icon (0.65 brightness, 55% opaque).
        fill_disc(buf, w, h, cx, cy, 15.2 * unit, disc_rgb, 0.55);

        // 2. Outer health ring arc around radius 16 menu units.
        draw_ring_arc(buf, w, h, cx, cy, SeatMenuPlace::RING * unit, 1.55 * unit, health, arc_rgb, track_rgb, 0.96);

        // 3. Crisp white role icon from the official 66x66 seat icon masks (22 menu units square).
        let mask_idx = seat_mask_index(spec.kind);
        let mask = &SEAT_MASKS[mask_idx * SEAT_MASK_SIDE * SEAT_MASK_SIDE..];
        let half_px = (SEAT_SPAN * 0.5 * unit).ceil() as i32 + 1;
        let ix0 = (cx.floor() as i32 - half_px).max(0);
        let ix1 = (cx.ceil() as i32 + half_px).min(w as i32 - 1);
        let iy0 = (cy.floor() as i32 - half_px).max(0);
        let iy1 = (cy.ceil() as i32 + half_px).min(h as i32 - 1);
        let mask_unit = SEAT_MASK_SIDE as f64 / SEAT_SPAN;
        for y in iy0..=iy1 {
            let my = ((f64::from(y) + 0.5 - cy) / unit + SEAT_SPAN * 0.5) * mask_unit - 0.5;
            if my < -0.5 || my >= SEAT_MASK_SIDE as f64 - 0.5 {
                continue;
            }
            let my0 = my.floor().clamp(0.0, (SEAT_MASK_SIDE - 1) as f64) as usize;
            let my1 = (my0 + 1).min(SEAT_MASK_SIDE - 1);
            let fy = (my - my0 as f64).clamp(0.0, 1.0);
            for x in ix0..=ix1 {
                let mx = ((f64::from(x) + 0.5 - cx) / unit + SEAT_SPAN * 0.5) * mask_unit - 0.5;
                if mx < -0.5 || mx >= SEAT_MASK_SIDE as f64 - 0.5 {
                    continue;
                }
                let mx0 = mx.floor().clamp(0.0, (SEAT_MASK_SIDE - 1) as f64) as usize;
                let mx1 = (mx0 + 1).min(SEAT_MASK_SIDE - 1);
                let fx = (mx - mx0 as f64).clamp(0.0, 1.0);
                let at = |xx: usize, yy: usize| f64::from(mask[yy * SEAT_MASK_SIDE + xx]);
                let v = (at(mx0, my0) * (1.0 - fx) + at(mx1, my0) * fx) * (1.0 - fy)
                    + (at(mx0, my1) * (1.0 - fx) + at(mx1, my1) * fx) * fy;
                let a = (v / 255.0).clamp(0.0, 1.0);
                if a > 0.01 {
                    blend_px(buf, w, h, x, y, [248.0 * dim, 248.0 * dim, 250.0 * dim], a);
                }
            }
        }

        // 4. Occupant name right of the ring.
        if !spec.name.is_empty() {
            let line_px = (14.5 * unit).round().max(9.0) as i32;
            let nx0 = (cx + SeatMenuPlace::NAME * unit).round() as i32;
            let ny0 = (cy - 10.0 * unit).round() as i32;
            let ny1 = (cy + 10.0 * unit).round() as i32;
            let rgb = match spec.state {
                SeatState::Empty => [180.0 * dim, 180.0 * dim, 186.0 * dim],
                SeatState::Taken(_) => [248.0 * dim, 248.0 * dim, 250.0 * dim],
            };
            draw_text_left_box(buf, w, h, Weight::Medium, &spec.name, line_px, nx0, ny0, ny1, rgb, 0.95, true);
        }
    }
}
