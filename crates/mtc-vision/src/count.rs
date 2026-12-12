//! The count under a slot of the gunner's ammo bar: how many rounds the slot holds (a rocket pod's
//! rockets, a gun's stowed shells). The game writes it near the slot's bottom right in its Regular
//! Montserrat at size 16, widely spaced in fixed-width digit slots (9 or 10 logical gunner units
//! depending on Windows display scaling) and right-aligned; some weapons add a smaller size-11
//! "/N" after it.
//!
//! The light ink is cut into runs of columns; runs about a digit tall are the count's digits (the
//! "/N" is shorter), each matched by correlation against digit templates rendered from
//! [`GameFont`] at the configuration's screen line height and mapped to the reference geometry,
//! bottom-aligned. The digits are the tall runs read leftwards from the rightmost, while they
//! match and sit a digit slot's spacing apart.

use crate::bar::BarLayout;
use crate::game_font::{Drawn, GameFont, Weight};
use crate::layout::UiLayout;
use crate::view::FrameView;

/// The count's area at the reference (client px): from the cell's left edge plus these, and these rows.
const AREA_X: (i32, i32) = (20, 104);
const AREA_Y: (i32, i32) = (1288, 1318);
/// The count's main font size (logical gunner HUD units).
const COUNT_FONT_SIZE: f64 = 16.0;
/// One logical gunner HUD unit in reference pixels (`gunner_scale * 1.5` at the reference).
const GUNNER_UNIT: f32 = 1.595_556;
/// Reference digit height (px), used to scale the suffix thresholds.
const REF_DIGIT_HEIGHT: f32 = 15.0;
/// Ink this share of the rendered digit height or taller is a digit (the "/N" after some counts is
/// about two thirds of it).
const TALL_SHARE: f32 = 0.78;
/// A run wider than this share of the maximum slot pitch is not one digit (a digit run into the
/// shell icon).
const MAX_WIDTH_SHARE: f32 = 0.95;
/// Ink: this share of the way from the area's median grey to its brightest; and the brightest must
/// be this bright (the count is white, on the slot's dark backing).
const INK_SHARE: f32 = 0.6;
const MIN_PEAK: f32 = 180.0;
/// An emptied slot's red 0: its redness (red less the mean of green and blue) at least this.
const MIN_RED_PEAK: f32 = 30.0;
/// A digit's best template must score this (normalised correlation), and beat the next digit by
/// this much.
const MIN_SCORE: f32 = 0.6;
const MIN_LEAD: f32 = 0.05;
/// More digits than this is not a count (a pod holds at most 40, a belt 300).
const MAX_DIGITS: usize = 3;
/// Short ink whose bottom is this low in the area (px from its top at the reference: the count's
/// baseline is at 22) and at least this tall is the "/N" after a count, not a speck of the icon.
const SUFFIX_BOTTOM: f32 = 14.0;
const SUFFIX_HEIGHT: f32 = 4.0;
/// Ink coverage cutoff when trimming a rendered digit glyph to its core inked rows/columns.
const TEMPLATE_INK_CUT: f32 = 0.45;
/// Extra columns of background around the widest digit so correlation sees the stroke edges.
const TEMPLATE_PAD_X: usize = 1;

/// Logical gunner HUD units per main-digit slot across the five Windows DPI scales (100–200 %):
/// 9 at 100 %, 125 %, and 200 %; 10 at 150 % and 175 %.
fn slot_width_units(dpi: u32) -> f32 {
    if (132..=180).contains(&dpi) { 10.0 } else { 9.0 }
}

/// Bilinear sample of a [`Drawn`] glyph's ink plane (0 outside).
fn sample_drawn(d: &Drawn, x: f32, y: f32) -> f32 {
    if x < -1.0 || y < -1.0 || x > d.width as f32 || y > d.height as f32 {
        return 0.0;
    }
    let at = |ix: i32, iy: i32| -> f32 {
        if ix < 0 || iy < 0 || ix >= d.width as i32 || iy >= d.height as i32 {
            0.0
        } else {
            d.ink[iy as usize * d.width + ix as usize]
        }
    };
    let (fx, fy) = (x.floor(), y.floor());
    let (ax, ay) = (x - fx, y - fy);
    let (ix, iy) = (fx as i32, fy as i32);
    let top = at(ix, iy) * (1.0 - ax) + at(ix + 1, iy) * ax;
    let bottom = at(ix, iy + 1) * (1.0 - ax) + at(ix + 1, iy + 1) * ax;
    top * (1.0 - ay) + bottom * ay
}

struct Template {
    width: i32,
    height: i32,
    values: Vec<f32>,
    norm: f32,
}

/// Renders all ten count digits (`'0'..='9'`) from [`GameFont`] at `line` px and resamples them by
/// `upscale` into a shared `(tw, th)` bottom-aligned template box.
fn build_templates(line: i32, upscale: f32) -> (Vec<Template>, f32) {
    let font = GameFont::get();
    let drawn: Vec<Drawn> = ('0'..='9')
        .map(|ch| font.glyph(Weight::Regular, ch, line, 0).expect("count digit in font"))
        .collect();
    // Resample each glyph by `upscale` using exact pixel-centre mapping into its own inked span.
    let resample_one = |d: &Drawn| -> (i32, i32, usize, usize, Vec<f32>) {
        let span = |from: i32, len: usize| {
            ((from as f32 * upscale).floor() as i32 - 1, ((from + len as i32) as f32 * upscale).ceil() as i32 + 1)
        };
        let val = |i: i32, j: i32| {
            let sx = (i as f32 + 0.5) / upscale - 0.5 - d.left as f32;
            let sy = (j as f32 + 0.5) / upscale - 0.5 - d.top as f32;
            sample_drawn(d, sx, sy)
        };
        let (xs, ys) = (span(d.left, d.width), span(d.top, d.height));
        let cols: Vec<i32> = (xs.0..xs.1).filter(|&x| (ys.0..ys.1).any(|y| val(x, y) > TEMPLATE_INK_CUT)).collect();
        let rows: Vec<i32> = (ys.0..ys.1).filter(|&y| (xs.0..xs.1).any(|x| val(x, y) > TEMPLATE_INK_CUT)).collect();
        let (x0, x1) = (*cols.first().unwrap_or(&xs.0), *cols.last().unwrap_or(&xs.0));
        let (y0, y1) = (*rows.first().unwrap_or(&ys.0), *rows.last().unwrap_or(&ys.0));
        let (w, h) = ((x1 - x0 + 1).max(1) as usize, (y1 - y0 + 1).max(1) as usize);
        let mut buf = Vec::with_capacity(w * h);
        for y in y0..=y1 {
            for x in x0..=x1 {
                buf.push(val(x, y));
            }
        }
        (x0, y1, w, h, buf)
    };
    let glyphs: Vec<(i32, i32, usize, usize, Vec<f32>)> = drawn.iter().map(resample_one).collect();
    let tw = (glyphs.iter().map(|g| g.2).max().unwrap_or(4) + 2 * TEMPLATE_PAD_X).max(4);
    let th = glyphs[0].3.max(4);
    let templates = glyphs
        .into_iter()
        .map(|(_, _, gw, gh, buf)| {
            let mut box_ink = vec![0.0f32; tw * th];
            let x_off = (tw.saturating_sub(gw)) / 2;
            for r in 0..gh.min(th) {
                // Bottom-align each glyph inside the shared box.
                let src_r = gh.saturating_sub(th) + r;
                let dst_r = th.saturating_sub(gh) + r;
                for c in 0..gw.min(tw) {
                    box_ink[dst_r * tw + x_off + c] = buf[src_r * gw + c];
                }
            }
            let mean = box_ink.iter().sum::<f32>() / box_ink.len() as f32;
            let values: Vec<f32> = box_ink.iter().map(|v| v - mean).collect();
            let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
            Template { width: tw as i32, height: th as i32, values, norm }
        })
        .collect();
    (templates, th as f32)
}

/// A count read: its value, its weakest digit's score and its digits' scores summed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Count {
    pub value: u32,
    pub score: f32,
    pub total: f32,
    /// The units digit's middle (px from the area's left edge), and whether a "/N" follows.
    pub units_x: f32,
    pub suffix: bool,
}

pub struct CountReader {
    digits: Vec<Template>,
    digit_height: f32,
    pitch: f32,
    pitch_range: (f32, f32),
    scale: f32,
}

impl Default for CountReader {
    fn default() -> Self {
        Self::new()
    }
}

impl CountReader {
    pub fn new() -> Self {
        Self::for_layout(&UiLayout::REFERENCE, 1.0)
    }

    /// Builds a count reader for display configuration `layout` and Roblox text size multiple
    /// `factor` (1.0: default), drawing digits from [`GameFont`] at the game's rule line height
    /// (size 16) and accepting the 9–10 logical-unit digit slot widths across Windows DPI scales
    /// (±1 unit slack for live DPI switches and per-machine rounding).
    pub fn for_layout(layout: &UiLayout, factor: f64) -> Self {
        let line = layout.text_line_at(COUNT_FONT_SIZE, factor) as i32;
        let upscale = (1.0 / layout.hud_scale()) as f32;
        let (digits, digit_height) = build_templates(line, upscale);
        let scale = digit_height / REF_DIGIT_HEIGHT;
        let f = factor as f32;
        let pitch = slot_width_units(layout.dpi) * GUNNER_UNIT * f;
        // Across the 5 DPI scales, the game creates main-digit slots 9 or 10 logical units wide
        // (±1 unit difference from measurement, plus up to ~1.5 px centre shift on a narrow "1").
        let pitch_min = (8.0 * GUNNER_UNIT - 1.5) * f;
        let pitch_max = (11.0 * GUNNER_UNIT + 2.5) * f;
        Self { digits, digit_height, pitch, pitch_range: (pitch_min, pitch_max), scale }
    }

    /// The size the templates are drawn at relative to the reference.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The digits' expected slot spacing at this configuration (reference px).
    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    /// The count under `slot` of the bar `layout` (`None`: no count read there).
    pub fn read(&self, view: &FrameView, client_origin: (i32, i32), layout: &BarLayout, slot: usize) -> Option<Count> {
        let cell = layout.cell_x(slot);
        let (x0, x1) = (cell + AREA_X.0, cell + AREA_X.1);
        let (y0, y1) = (client_origin.1 + AREA_Y.0, client_origin.1 + AREA_Y.1);
        if !view.covers(x0, y0, x1 - x0, y1 - y0) {
            return None;
        }
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let plane = |f: &dyn Fn([u8; 3]) -> f32| -> Vec<f32> { (0..h).flat_map(|r| (0..w).map(move |c| (r, c))).map(|(r, c)| f(view.px(x0 + c as i32, y0 + r as i32))).collect() };
        // The count in white; an emptied slot's 0 is red (and dim, the slot no longer lit).
        let white = plane(&|p| f32::from(p[0].min(p[1]).min(p[2])));
        if let Some(count) = self.read_plane(&white, w, h, MIN_PEAK) {
            return Some(count);
        }
        let red = plane(&|p| (f32::from(p[0]) - (f32::from(p[1]) + f32::from(p[2])) / 2.0).max(0.0));
        self.read_plane(&red, w, h, MIN_RED_PEAK).filter(|c| c.value == 0)
    }

    /// The count on one plane of the area (`w` × `h`, row by row), its brightest at least `min_peak`.
    fn read_plane(&self, grey: &[f32], w: usize, h: usize, min_peak: f32) -> Option<Count> {
        let peak = grey.iter().copied().fold(0.0, f32::max);
        if peak < min_peak {
            return None;
        }
        let mut sorted = grey.to_vec();
        sorted.sort_by(f32::total_cmp);
        let median = sorted[sorted.len() / 2];
        let ink = median + INK_SHARE * (peak - median);
        let at = |c: usize, r: usize| grey[r * w + c];
        // Runs of columns with ink, with their ink's rows.
        let mut runs: Vec<(usize, usize, usize, usize)> = Vec::new();
        let mut current: Option<(usize, usize, usize)> = None;
        for c in 0..=w {
            let rows = (c < w).then(|| (0..h).filter(|&r| at(c, r) >= ink).fold(None, |acc: Option<(usize, usize)>, r| Some(acc.map_or((r, r), |(a, b)| (a.min(r), b.max(r))))));
            match (rows.flatten(), current.as_mut()) {
                (Some((top, bottom)), Some(run)) => {
                    run.1 = run.1.min(top);
                    run.2 = run.2.max(bottom);
                }
                (Some((top, bottom)), None) => current = Some((c, top, bottom)),
                (None, Some(&mut (start, top, bottom))) => {
                    runs.push((start, c, top, bottom));
                    current = None;
                }
                (None, None) => {}
            }
        }
        let tall = |run: &(usize, usize, usize, usize)| (run.3 - run.2 + 1) as f32 >= TALL_SHARE * self.digit_height;
        let (pitch_min, pitch_max) = self.pitch_range;
        // From the rightmost tall run leftwards: the digits, each a slot width left of the one
        // before. Shorter ink is skipped: the "/N" right of the count, specks of the shell icon's
        // fire. Its slash is as tall as a digit: with the "/N" seen, the first tall run may be no
        // digit and is skipped then (only that one: a units digit not made out must not leave its
        // tens read).
        let mut digits: Vec<(u32, f32)> = Vec::new();
        let mut right_of: Option<f32> = None;
        let mut units_x = 0.0;
        let mut suffix = false;
        let mut first_tall = true;
        for run in runs.iter().rev() {
            if !tall(run) {
                suffix |= digits.is_empty() && run.3 as f32 >= SUFFIX_BOTTOM * self.scale && (run.3 - run.2 + 1) as f32 >= SUFFIX_HEIGHT * self.scale;
                continue;
            }
            let slash = std::mem::replace(&mut first_tall, false) && suffix;
            if (run.1 - run.0) as f32 > MAX_WIDTH_SHARE * pitch_max {
                if slash {
                    continue;
                }
                break;
            }
            let Some((digit, score, centre)) = self.digit(grey, w, h, run) else {
                if slash {
                    continue;
                }
                break;
            };
            if let Some(next) = right_of {
                let step = next - centre;
                if step > pitch_max {
                    break;
                }
                if step < pitch_min {
                    return None;
                }
            }
            if digits.is_empty() {
                units_x = centre;
            }
            digits.push((digit, score));
            right_of = Some(centre);
            if digits.len() > MAX_DIGITS {
                return None;
            }
        }
        if digits.is_empty() {
            return None;
        }
        let value = digits.iter().rev().fold(0, |v, d| v * 10 + d.0);
        let score = digits.iter().map(|d| d.1).fold(f32::MAX, f32::min);
        let total = digits.iter().map(|d| d.1).sum();
        Some(Count { value, score, total, units_x, suffix })
    }

    /// The digit a run of ink is, and its centre (px in the area): its templates laid
    /// bottom-aligned (a pixel either way) with their middle anywhere over the run (the shell icon
    /// can touch a digit and widen its run), the best if it scores and leads.
    fn digit(&self, grey: &[f32], w: usize, h: usize, run: &(usize, usize, usize, usize)) -> Option<(u32, f32, f32)> {
        let (start, end, _, bottom) = *run;
        let mut scores = [(f32::MIN, 0.0f32); 10];
        // The templates share one size: each place's patch is cut once and laid under all ten.
        let (tw, th) = (self.digits[0].width, self.digits[0].height);
        let mut patch = vec![0.0f32; (tw * th) as usize];
        for dy in -1..=1 {
            for middle in start as i32 - 1..=end as i32 {
                let left = middle - tw / 2;
                let top = bottom as i32 - th + 1 + dy;
                if left < 0 || top < 0 || left + tw > w as i32 || top + th > h as i32 {
                    continue;
                }
                for r in 0..th {
                    let row = (top + r) as usize * w + left as usize;
                    patch[(r * tw) as usize..((r + 1) * tw) as usize].copy_from_slice(&grey[row..row + tw as usize]);
                }
                let mean = patch.iter().sum::<f32>() / patch.len() as f32;
                let norm = patch.iter().map(|p| (p - mean) * (p - mean)).sum::<f32>().sqrt();
                if norm <= 0.0 {
                    continue;
                }
                for (d, t) in self.digits.iter().enumerate() {
                    let dot: f32 = patch.iter().zip(&t.values).map(|(p, v)| (p - mean) * v).sum();
                    let score = dot / (norm * t.norm);
                    if score > scores[d].0 {
                        scores[d] = (score, left as f32 + tw as f32 / 2.0);
                    }
                }
            }
        }
        let mut order: Vec<usize> = (0..10).collect();
        order.sort_by(|&a, &b| scores[b].0.total_cmp(&scores[a].0));
        let (best, next) = (scores[order[0]], scores[order[1]].0);
        (best.0 >= MIN_SCORE && best.0 - next >= MIN_LEAD).then_some((order[0] as u32, best.0, best.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_render_at_rule_size_and_dpi_slot_widths() {
        let r = CountReader::new();
        assert_eq!(r.digits.len(), 10);
        assert!((r.digit_height - 15.0).abs() <= 1.0, "ref digit height {}", r.digit_height);
        assert!((r.pitch() - 10.0 * GUNNER_UNIT).abs() < 0.01);
        for (dpi, units) in [(96, 9.0), (120, 9.0), (144, 10.0), (168, 10.0), (192, 9.0)] {
            let l = UiLayout { width: 2560, height: 1440, dpi };
            let c = CountReader::for_layout(&l, 1.0);
            assert!((c.pitch() - units * GUNNER_UNIT).abs() < 0.01, "dpi {dpi}");
            assert!(c.pitch_range.0 < 9.0 * GUNNER_UNIT && c.pitch_range.1 > 10.0 * GUNNER_UNIT);
        }
    }
}
