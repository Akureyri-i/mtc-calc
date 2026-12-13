//! The gun barrel's health ring: the bottom ring of the status column beside the gunner's (and
//! commander's) seat menu. An arc from the top, clockwise over the barrel's health, white turning
//! amber and red as it falls, the rest of the circle a dark track, and "GUN" in the middle. Where it
//! is comes from the game's layout rules (`GameUi::status_ring`); a vehicle without a gun barrel's
//! health has another ring there, told apart by its label.

use crate::FrameView;
use crate::layout::Placement;

/// Angles the circle is sampled at.
const ANGLES: usize = 120;
/// The red channel that tells the arc (white, amber and red are all 214 or more) from its track
/// (31), as a share of the label's white: both dim together when the game darkens the picture.
const ARC_OF_WHITE: f32 = 0.5;
/// The label's white below which the picture is too dark to tell.
const WHITE_MIN: f32 = 60.0;
/// Minimum luma standard deviation inside the label box (white "GUN" over its dark disc exceeds
/// 30 even when darkened; smooth snow or shadow gradients stay near zero and can otherwise spuriously
/// correlate with the template).
const LABEL_MIN_SPREAD: f32 = 10.0;
/// How well the label has to match ("GUN" 0.90 and above on every client size recorded, the other
/// rings' labels 0.60 and below, textured forest scenery up to 0.78), and the share of the angles
/// that have to fit one arc from the top.
const LABEL_MIN: f32 = 0.80;
const FITS_MIN: f32 = 0.9;
/// Sizes of the label tried about the one the ring's scale gives: the game draws text in whole
/// pixels, a pixel off at small sizes.
const LABEL_SIZES: [f64; 7] = [0.88, 0.92, 0.96, 1.0, 1.04, 1.08, 1.12];
/// How far (px) round the rule's place the ring's centre is looked for, in half pixels, and the
/// label's in whole ones.
const CENTRE_REACH: i32 = 2;
const LABEL_REACH: i32 = 2;

/// The label's template (`tools/vision/make_gun_label.py`): its size, and the scale (px a unit of
/// the ring, 46 units across) it was taken at.
const LABEL_W: usize = 40;
const LABEL_H: usize = 20;
const LABEL_UNIT: f64 = 1.4774;
static LABEL: &[u8; LABEL_W * LABEL_H] = include_bytes!("../assets/gun_label.gray");

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GunRing {
    /// The arc's share of the circle: the barrel's health, 0..1.
    pub health: f32,
    /// How well the label matched.
    pub label: f32,
}

/// The ring's centre (frame px, continuous) and its scale.
fn place(placement: &Placement) -> ((f64, f64), f64) {
    let ring = placement.layout.game().status_ring(0);
    ((f64::from(placement.origin.0) + ring.x, f64::from(placement.origin.1) + ring.y), ring.radius / 21.0)
}

/// The frame rectangle `read` needs.
pub fn region(placement: &Placement, frame_size: (u32, u32)) -> (i32, i32, i32, i32) {
    let ((x, y), unit) = place(placement);
    let half = 26.0 * unit;
    let (left, top) = (((x - half).floor() as i32).max(0), ((y - half).floor() as i32).max(0));
    let right = (x + half).ceil().min(f64::from(frame_size.0)) as i32;
    let bottom = (y + half).ceil().min(f64::from(frame_size.1)) as i32;
    (left, top, (right - left).max(0), (bottom - top).max(0))
}

/// The gun's health ring in a view covering `region`; `None` when it is not there (another seat,
/// a view that hides it) or does not read. `text_factor` is Roblox's text size as measured on
/// screen (1 at its default): the label grows with it, the ring does not.
pub fn read(view: &FrameView, placement: &Placement, text_factor: f32) -> Option<GunRing> {
    let (centre, unit) = place(placement);
    let (x, y, w, h) = region(placement, (u32::MAX / 2, u32::MAX / 2));
    if w <= 0 || h <= 0 || !view.covers(x, y, w, h) {
        return None;
    }
    let (label, white) = label_match(view, centre, unit, f64::from(text_factor), (x, y, w, h));
    if label < LABEL_MIN || white < WHITE_MIN {
        return None;
    }
    let (health, fit) = arc(view, centre, 21.0 * unit, ARC_OF_WHITE * white);
    (fit >= FITS_MIN).then_some(GunRing { health, label })
}

/// The label's template `f` times the size it was taken at, zero-mean, with its norm.
fn label_template(f: f64) -> (usize, usize, Vec<f32>, f32) {
    let f = f.max(0.05);
    let (w, h) = ((LABEL_W as f64 * f).round().max(1.0) as usize, (LABEL_H as f64 * f).round().max(1.0) as usize);
    let mut template = vec![0.0f32; w * h];
    for ty in 0..h {
        for tx in 0..w {
            let sx = ((tx as f64 + 0.5) / f - 0.5).clamp(0.0, (LABEL_W - 1) as f64);
            let sy = ((ty as f64 + 0.5) / f - 0.5).clamp(0.0, (LABEL_H - 1) as f64);
            let (x0, y0) = (sx as usize, sy as usize);
            let (x1, y1) = ((x0 + 1).min(LABEL_W - 1), (y0 + 1).min(LABEL_H - 1));
            let (fx, fy) = ((sx - x0 as f64) as f32, (sy - y0 as f64) as f32);
            let at = |xx: usize, yy: usize| f32::from(LABEL[yy * LABEL_W + xx]);
            template[ty * w + tx] = (at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx) * (1.0 - fy) + (at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx) * fy;
        }
    }
    let mean = template.iter().sum::<f32>() / template.len() as f32;
    template.iter_mut().for_each(|v| *v -= mean);
    let norm = template.iter().map(|v| v * v).sum::<f32>().sqrt();
    (w, h, template, norm)
}

/// The best normalised correlation of the label with the middle of the ring, and the white there
/// (the mean red of the brightest tenth).
fn label_match(view: &FrameView, (cx, cy): (f64, f64), unit: f64, text: f64, (rx, ry, rw, rh): (i32, i32, i32, i32)) -> (f32, f32) {
    let (mut best, mut at) = (0.0f32, (0, 0, 0, 0));
    for size in LABEL_SIZES {
        let (w, h, template, norm) = label_template(size * text * unit / LABEL_UNIT);
        let (left, top) = ((cx - w as f64 / 2.0).round() as i32, (cy - h as f64 / 2.0).round() as i32);
        // Text raised so far that the label no longer fits is cut short by the game.
        if left - LABEL_REACH < rx || top - LABEL_REACH < ry || left + w as i32 + LABEL_REACH > rx + rw || top + h as i32 + LABEL_REACH > ry + rh {
            continue;
        }
        for dy in -LABEL_REACH..=LABEL_REACH {
            for dx in -LABEL_REACH..=LABEL_REACH {
                let (mut dot, mut sum, mut sq) = (0.0f32, 0.0f32, 0.0f32);
                for ty in 0..h {
                    for tx in 0..w {
                        let v = view.luma(left + dx + tx as i32, top + dy + ty as i32);
                        dot += v * template[ty * w + tx];
                        sum += v;
                        sq += v * v;
                    }
                }
                let var = (sq - sum * sum / (w * h) as f32).max(0.0);
                let min_var = LABEL_MIN_SPREAD * LABEL_MIN_SPREAD * (w * h) as f32;
                if var > min_var && dot / (var.sqrt() * norm) > best {
                    (best, at) = (dot / (var.sqrt() * norm), (left + dx, top + dy, w, h));
                }
            }
        }
    }
    let (left, top, w, h) = at;
    let mut reds: Vec<u8> = (0..h as i32).flat_map(|ty| (0..w as i32).map(move |tx| (tx, ty))).map(|(tx, ty)| view.px(left + tx, top + ty)[0]).collect();
    if reds.is_empty() {
        return (0.0, 0.0);
    }
    reds.sort_unstable_by(|a, b| b.cmp(a));
    reds.truncate((reds.len() / 10).max(1));
    let white = reds.iter().map(|&r| f32::from(r)).sum::<f32>() / reds.len() as f32;
    (best, white)
}

/// The red channel at a point (frame px, continuous), between the four pixels round it.
fn red(view: &FrameView, x: f64, y: f64) -> f32 {
    let (x, y) = (x - 0.5, y - 0.5);
    let (x0, y0) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = ((x - f64::from(x0)) as f32, (y - f64::from(y0)) as f32);
    let at = |px: i32, py: i32| f32::from(view.px(px, py)[0]);
    (at(x0, y0) * (1.0 - fx) + at(x0 + 1, y0) * fx) * (1.0 - fy) + (at(x0, y0 + 1) * (1.0 - fx) + at(x0 + 1, y0 + 1) * fx) * fy
}

/// The arc's share of the circle and how much of the circle fits it, at the best centre near the
/// rule's: the change from arc to track that explains the samples best, going clockwise from the top.
fn arc(view: &FrameView, (cx, cy): (f64, f64), radius: f64, level: f32) -> (f32, f32) {
    let around: Vec<(f64, f64)> = (0..ANGLES).map(|i| ((i as f64 + 0.5) * std::f64::consts::TAU / ANGLES as f64).sin_cos()).collect();
    // Health, share of the circle that fits it, margin, and squared shift from the rule centre.
    let mut best = (0.0f32, -1.0f32, 0.0f32, i32::MAX);
    // Keep the best lit-arc candidate separately (with its squared shift distance) so a far-shifted
    // centre cannot dodge a short damaged arc into the dark interior disc (`end == 0`), while also
    // refusing to let a shifted bright-snow leak override an unshifted destroyed (`0%`) ring.
    let mut best_lit: Option<(f32, f32, f32, i32)> = None;
    let mut min_zero_shift = i32::MAX;
    for dy in -CENTRE_REACH..=CENTRE_REACH {
        for dx in -CENTRE_REACH..=CENTRE_REACH {
            let shift_sq = dx * dx + dy * dy;
            let (cx, cy) = (cx + f64::from(dx) / 2.0, cy + f64::from(dy) / 2.0);
            let mut samples = [0.0f32; ANGLES];
            for (v, (sin, cos)) in samples.iter_mut().zip(&around) {
                *v = red(view, cx + radius * sin, cy - radius * cos) - level;
            }
            let (mut sum, mut top, mut end) = (0.0f32, 0.0f32, 0);
            for (i, v) in samples.iter().enumerate() {
                sum += v;
                if sum > top {
                    (top, end) = (sum, i + 1);
                }
            }
            let fits = samples.iter().enumerate().filter(|&(i, &v)| (v > 0.0) == (i < end)).count() as f32 / ANGLES as f32;
            // Among centres that fit as well, prefer the one closer to the rule centre so shifting
            // onto bright snow outside a thin destroyed ring cannot out-margin the true centre.
            let margin = samples.iter().map(|v| v.abs()).sum::<f32>();
            if fits > best.1 || (fits == best.1 && (shift_sq < best.3 || (shift_sq == best.3 && margin > best.2))) {
                best = (end as f32 / ANGLES as f32, fits, margin, shift_sq);
            }
            if end == 0 && fits >= FITS_MIN {
                min_zero_shift = min_zero_shift.min(shift_sq);
            }
            if end > 0
                && dx.abs() <= 1
                && dy.abs() <= 1
                && fits >= FITS_MIN
                && top >= f32::from(end as u16) * 0.15 * level
                && best_lit.is_none_or(|b| fits > b.1 || (fits == b.1 && (shift_sq < b.3 || (shift_sq == b.3 && margin > b.2))))
            {
                best_lit = Some((end as f32 / ANGLES as f32, fits, margin, shift_sq));
            }
        }
    }
    if best.0 == 0.0
        && let Some(lit) = best_lit
        && lit.3 < min_zero_shift
    {
        return (lit.0, lit.1);
    }
    (best.0, best.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::UiLayout;

    /// A frame of `ground` with the ring drawn at its rule's place: a dark disc, a 2 px ring that is
    /// lit over `health` of the circle from the top, and the label (`None`: none).
    fn drawn(layout: UiLayout, health: f64, colour: [u8; 3], ground: [u8; 3], label: bool) -> (Vec<u8>, Placement, u32, u32) {
        let (w, h) = (400u32, layout.height + 34);
        let placement = Placement::new((0, 34), layout);
        let ((cx, cy), unit) = place(&placement);
        let radius = 21.0 * unit;
        let mut data: Vec<u8> = (0..w * h).flat_map(|_| ground).collect();
        for y in 0..h {
            for x in 0..w {
                let (px, py) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
                let r = px.hypot(py);
                if r > radius + 2.0 {
                    continue;
                }
                let i = (y * w + x) as usize * 3;
                let mut c = if r < radius { [56.0, 56.0, 56.0] } else { [f64::from(ground[0]), f64::from(ground[1]), f64::from(ground[2])] };
                // The share of the pixel the 2 px stroke covers, and the arc's side of it.
                let cover = (1.5 - (r - radius).abs()).clamp(0.0, 1.0);
                let angle = (px.atan2(-py) / std::f64::consts::TAU + 1.0) % 1.0;
                let stroke = if angle < health { colour } else { [31, 31, 35] };
                for k in 0..3 {
                    c[k] = c[k] * (1.0 - cover) + f64::from(stroke[k]) * cover;
                }
                data[i..i + 3].copy_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8]);
            }
        }
        if label {
            let f = unit / LABEL_UNIT;
            let (lw, lh) = ((LABEL_W as f64 * f).round() as i32, (LABEL_H as f64 * f).round() as i32);
            let (left, top) = ((cx - f64::from(lw) / 2.0).round() as i32, (cy - f64::from(lh) / 2.0).round() as i32);
            for ty in 0..lh {
                for tx in 0..lw {
                    let (sx, sy) = (((f64::from(tx) + 0.5) / f) as usize, ((f64::from(ty) + 0.5) / f) as usize);
                    let v = LABEL[sy.min(LABEL_H - 1) * LABEL_W + sx.min(LABEL_W - 1)];
                    let i = ((top + ty) as u32 * w + (left + tx) as u32) as usize * 3;
                    data[i..i + 3].copy_from_slice(&[v, v, v]);
                }
            }
        }
        (data, placement, w, h)
    }

    fn read_drawn(layout: UiLayout, health: f64, colour: [u8; 3], ground: [u8; 3], label: bool) -> Option<f32> {
        let (data, placement, w, h) = drawn(layout, health, colour, ground, label);
        read(&FrameView::rgb(&data, w, h), &placement, 1.0).map(|r| r.health)
    }

    #[test]
    fn reads_the_arc_at_every_health_and_size() {
        let layouts = [UiLayout::REFERENCE, UiLayout { width: 2560, height: 1369, dpi: 96 }, UiLayout { width: 1280, height: 720, dpi: 96 }];
        for layout in layouts {
            for (health, colour) in [(1.0, [238, 240, 243]), (0.99, [236, 232, 220]), (0.75, [226, 167, 74]), (0.52, [219, 120, 71]), (0.48, [218, 112, 70]), (0.3, [214, 78, 68]), (0.05, [214, 78, 68]), (0.0, [214, 78, 68])] {
                for ground in [[40, 60, 30], [235, 238, 240], [200, 180, 140], [0, 0, 0]] {
                    let got = read_drawn(layout, health, colour, ground, true).unwrap_or_else(|| panic!("{layout:?} {health} on {ground:?}: not read"));
                    assert!((got - health as f32).abs() <= 0.02, "{layout:?} {health} on {ground:?}: read {got}");
                }
            }
        }
    }

    /// The whole picture darkened, as under a menu, reads the same.
    #[test]
    fn a_darkened_picture_reads_the_same() {
        for health in [1.0, 0.75, 0.3] {
            for share in [0.7, 0.45] {
                let (mut data, placement, w, h) = drawn(UiLayout::REFERENCE, health, [226, 167, 74], [90, 110, 70], true);
                data.iter_mut().for_each(|v| *v = (f64::from(*v) * share) as u8);
                let got = read(&FrameView::rgb(&data, w, h), &placement, 1.0).unwrap_or_else(|| panic!("{health} at {share}: not read"));
                assert!((got.health - health as f32).abs() <= 0.02, "{health} at {share}: read {}", got.health);
            }
        }
    }

    /// A ring with no label, and a plain bright or dark ground with no ring at all, are not read.
    #[test]
    fn no_ring_without_its_label() {
        for ground in [[235, 238, 240], [40, 60, 30], [0, 0, 0]] {
            assert_eq!(read_drawn(UiLayout::REFERENCE, 1.0, [238, 240, 243], ground, false), None, "{ground:?}");
        }
    }

    /// A thin 0% destroyed ring over bright white snow must stay 0% rather than picking up a shifted
    /// bright-snow leak outside the outer edge.
    #[test]
    fn thin_destroyed_ring_on_bright_snow_stays_zero() {
        let layout = UiLayout { width: 1280, height: 720, dpi: 96 };
        let (w, h) = (400u32, layout.height + 34);
        let placement = Placement::new((0, 34), layout);
        let ((cx, cy), unit) = place(&placement);
        let radius = 21.0 * unit;
        let ground = [245u8, 248, 250];
        let mut data: Vec<u8> = (0..w * h).flat_map(|_| ground).collect();
        for y in 0..h {
            for x in 0..w {
                let (px, py) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
                let r = px.hypot(py);
                if r > radius + 1.5 {
                    continue;
                }
                let i = (y * w + x) as usize * 3;
                let mut c = if r < radius { [56.0, 56.0, 56.0] } else { [245.0, 248.0, 250.0] };
                let cover = (1.0 - (r - radius).abs()).clamp(0.0, 1.0);
                for k in 0..3 {
                    c[k] = c[k] * (1.0 - cover) + 31.0 * cover;
                }
                data[i..i + 3].copy_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8]);
            }
        }
        let f = unit / LABEL_UNIT;
        let (lw, lh) = ((LABEL_W as f64 * f).round() as i32, (LABEL_H as f64 * f).round() as i32);
        let (left, top) = ((cx - f64::from(lw) / 2.0).round() as i32, (cy - f64::from(lh) / 2.0).round() as i32);
        for ty in 0..lh {
            for tx in 0..lw {
                let (sx, sy) = (((f64::from(tx) + 0.5) / f) as usize, ((f64::from(ty) + 0.5) / f) as usize);
                let v = LABEL[sy.min(LABEL_H - 1) * LABEL_W + sx.min(LABEL_W - 1)];
                let i = ((top + ty) as u32 * w + (left + tx) as u32) as usize * 3;
                data[i..i + 3].copy_from_slice(&[v, v, v]);
            }
        }
        let got = read(&FrameView::rgb(&data, w, h), &placement, 1.0).expect("destroyed ring read");
        assert!(got.health <= 0.02, "destroyed ring on bright snow must stay 0%, got {}", got.health);
    }
}
