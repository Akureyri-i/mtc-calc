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
    /// Pixels inside the glyph or its immediate 1-px text-stroke border (true = active in ring correlation).
    ring_mask: Vec<bool>,
    /// Zero-mean template values over `ring_mask` (0 outside the mask) and their L2 norm.
    ring_values: Vec<f32>,
    ring_norm: f32,
    /// Raw ink coverage (0..=1) used to separate glyph core from stroke ring when checking contrast.
    raw_ink: Vec<f32>,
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
            // Build local stroke-ring mask: glyph ink plus its immediate 1-px text-stroke border
            // so bright icon fills (like smoke clouds) sitting just beyond the stroke do not
            // spoil template correlation.
            let mut ring_mask = vec![false; tw * th];
            for r in 0..th {
                for c in 0..tw {
                    if box_ink[r * tw + c] <= 0.25 {
                        continue;
                    }
                    let r0 = r.saturating_sub(1);
                    let r1 = (r + 1).min(th - 1);
                    let c0 = c.saturating_sub(1);
                    let c1 = (c + 1).min(tw - 1);
                    for rr in r0..=r1 {
                        for cc in c0..=c1 {
                            ring_mask[rr * tw + cc] = true;
                        }
                    }
                }
            }
            let active_n = ring_mask.iter().filter(|&&m| m).count().max(1) as f32;
            let ring_mean: f32 = box_ink
                .iter()
                .zip(&ring_mask)
                .filter(|&(_, &m)| m)
                .map(|(&v, _)| v)
                .sum::<f32>()
                / active_n;
            let ring_values: Vec<f32> = box_ink
                .iter()
                .zip(&ring_mask)
                .map(|(&v, &m)| if m { v - ring_mean } else { 0.0 })
                .collect();
            let ring_norm = ring_values.iter().map(|v| v * v).sum::<f32>().sqrt();
            Template {
                width: tw as i32,
                height: th as i32,
                values,
                norm,
                ring_mask,
                ring_values,
                ring_norm,
                raw_ink: box_ink,
            }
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
    upscale: f32,
}

impl Default for CountReader {
    fn default() -> Self {
        Self::new()
    }
}

/// Minimum correlation, lead, and foreground-over-background contrast for the direct template
/// fallback used when a bright shell icon (smoke cloud, proximity-fuze wall bar) or bright ground
/// disrupts simple run segmentation.
const DIRECT_MIN_SCORE: f32 = 0.72;
const DIRECT_MIN_LEAD: f32 = 0.08;
const DIRECT_MIN_CONTRAST: f32 = 35.0;
/// Correlation, lead, and ink-over-stroke-ring contrast for the local stroke-ring template used
/// when a bright white icon (such as a smoke cloud) covers the open corners behind a digit while
/// the digit's black text stroke still outlines its shape.
const RING_MIN_SCORE: f32 = 0.70;
const RING_MIN_LEAD: f32 = 0.06;
const RING_MIN_CONTRAST: f32 = 45.0;
/// Lower peak floor for narrow single-pixel stems softened by >1.6x upscaling (720p at 100%).
const UPSCALED_MIN_PEAK: f32 = 135.0;
/// Reference baseline row inside `AREA_Y` (`1288..1318`) and vertical search slack.
const REF_BASELINE_ROW: f32 = 22.0;
const DIRECT_BASELINE_SLACK: i32 = 3;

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
        Self { digits, digit_height, pitch, pitch_range: (pitch_min, pitch_max), scale, upscale }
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
        let eff_peak = if min_peak >= MIN_PEAK && self.upscale >= 1.6 { UPSCALED_MIN_PEAK } else { min_peak };
        let peak = grey.iter().copied().fold(0.0, f32::max);
        if peak < eff_peak {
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
        let mut last_bottom: Option<usize> = None;
        for run in runs.iter().rev() {
            if !tall(run) {
                suffix |= digits.is_empty() && run.3 as f32 >= SUFFIX_BOTTOM * self.scale && (run.3 - run.2 + 1) as f32 >= SUFFIX_HEIGHT * self.scale;
                continue;
            }
            let slash = std::mem::replace(&mut first_tall, false) && suffix;
            let too_wide = (run.1 - run.0) as f32 > MAX_WIDTH_SHARE * pitch_max;
            let matched = if too_wide { None } else { self.digit(grey, w, h, run) };
            let Some((digit, score, centre)) = matched else {
                if slash {
                    continue;
                }
                // If we already read a rightmost digit and a merged or icon-touched run overlaps
                // the expected next digit slot to its left, rescue it directly by template match
                // rather than silently truncating a multi-digit count (e.g. 13 -> 3).
                if let (Some(next), Some(bot)) = (right_of, last_bottom) {
                    let lo = (next - pitch_max).floor().max(0.0) as i32;
                    let hi = (next - pitch_min).ceil().min(w as f32 - 1.0) as i32;
                    if (run.0 as i32) <= hi && (run.1 as i32) >= lo {
                        let rescued = self
                            .match_window(grey, w, h, lo, hi, bot as i32 - 1, bot as i32 + 1, MIN_SCORE, MIN_LEAD, eff_peak, DIRECT_MIN_CONTRAST, false)
                            .or_else(|| self.match_window(grey, w, h, lo, hi, bot as i32 - 1, bot as i32 + 1, RING_MIN_SCORE, RING_MIN_LEAD, eff_peak, RING_MIN_CONTRAST, true));
                        if let Some((d, sc, cx)) = rescued {
                            digits.push((d, sc));
                            right_of = Some(cx);
                            if digits.len() > MAX_DIGITS {
                                return None;
                            }
                            continue;
                        }
                    }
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
            last_bottom = Some(run.3);
            if digits.len() > MAX_DIGITS {
                return None;
            }
        }
        // Check once more for a tens/hundreds digit directly left of the last read digit when a
        // bright icon or 720p upscaling pulled its stem below the run threshold.
        if let (Some(mut next), Some(bot)) = (right_of, last_bottom) {
            while digits.len() < MAX_DIGITS {
                let lo = (next - pitch_max).floor().max(0.0) as i32;
                let hi = (next - pitch_min).ceil().min(w as f32 - 1.0) as i32;
                if hi <= lo {
                    break;
                }
                let rescued = self
                    .match_window(grey, w, h, lo, hi, bot as i32 - 1, bot as i32 + 1, DIRECT_MIN_SCORE, DIRECT_MIN_LEAD, eff_peak, DIRECT_MIN_CONTRAST, false)
                    .or_else(|| self.match_window(grey, w, h, lo, hi, bot as i32 - 1, bot as i32 + 1, RING_MIN_SCORE, RING_MIN_LEAD, eff_peak, RING_MIN_CONTRAST, true));
                let Some((d, sc, cx)) = rescued else {
                    break;
                };
                digits.push((d, sc));
                next = cx;
            }
        }
        if !digits.is_empty() {
            let value = digits.iter().rev().fold(0, |v, d| v * 10 + d.0);
            let score = digits.iter().map(|d| d.1).fold(f32::MAX, f32::min);
            let total = digits.iter().map(|d| d.1).sum();
            return Some(Count { value, score, total, units_x, suffix });
        }
        self.read_plane_direct(grey, w, h, eff_peak, false)
            .or_else(|| self.read_plane_direct(grey, w, h, eff_peak, true))
    }

    /// Fallback when global run segmentation is disrupted by bright shell icons behind the count
    /// (smoke cloud, proximity-fuze vertical bar) or bright terrain bleeding through the cell:
    /// scans the baseline band directly with full-box or local stroke-ring templates.
    fn read_plane_direct(&self, grey: &[f32], w: usize, h: usize, min_peak: f32, use_ring: bool) -> Option<Count> {
        let (tw, th) = (self.digits[0].width, self.digits[0].height);
        let base = REF_BASELINE_ROW.round() as i32;
        let bot_min = (base - DIRECT_BASELINE_SLACK).max(th - 1);
        let bot_max = (base + DIRECT_BASELINE_SLACK).min(h as i32 - 1);
        if bot_min > bot_max || w as i32 <= tw {
            return None;
        }
        let (pitch_min, pitch_max) = self.pitch_range;
        let (min_sc, min_ld, min_ct) = if use_ring {
            (RING_MIN_SCORE, RING_MIN_LEAD, RING_MIN_CONTRAST)
        } else {
            (DIRECT_MIN_SCORE, DIRECT_MIN_LEAD, DIRECT_MIN_CONTRAST)
        };

        // Score every column in the baseline band and locate the rightmost strong digit match.
        let mut col_best: Vec<Option<(u32, f32, f32, i32)>> = vec![None; w];
        let half = tw / 2;
        for middle in half..(w as i32 - half) {
            if let Some((d, sc, cx, bot)) = self.match_column(grey, w, h, middle, bot_min, bot_max, min_sc, min_ld, min_peak, min_ct, use_ring) {
                col_best[middle as usize] = Some((d, sc, cx, bot));
            }
        }

        // Group contiguous matching columns into local peaks so each glyph picks its best centre.
        let mut peaks: Vec<(u32, f32, f32, i32)> = Vec::new();
        let mut c = 0usize;
        while c < w {
            if col_best[c].is_none() {
                c += 1;
                continue;
            }
            let mut best = col_best[c].unwrap();
            let mut j = c + 1;
            while j < w {
                if let Some(cand) = col_best[j] {
                    if cand.1 > best.1 {
                        best = cand;
                    }
                    j += 1;
                } else {
                    break;
                }
            }
            peaks.push(best);
            c = j;
        }

        // Suppress competing local peaks within a digit slot width (e.g. a narrow '1' matching
        // the right vertical stem of '4'/'9'/'0' a couple pixels right of the digit centre).
        let nms_dist = pitch_min * 0.6;
        let mut by_score: Vec<usize> = (0..peaks.len()).collect();
        by_score.sort_by(|&a, &b| peaks[b].1.total_cmp(&peaks[a].1));
        let mut kept: Vec<(u32, f32, f32, i32)> = Vec::new();
        for idx in by_score {
            let cand = peaks[idx];
            if kept.iter().all(|k| (k.2 - cand.2).abs() >= nms_dist) {
                kept.push(cand);
            }
        }
        kept.sort_by(|a, b| a.2.total_cmp(&b.2));

        // Rightmost valid digit must sit in the right half of the count area.
        let units = *kept.iter().rev().find(|p| p.2 >= (w as f32) * 0.45)?;
        let mut digits = vec![(units.0, units.1)];
        let units_x = units.2;
        let mut next = units_x;
        let base_bot = units.3;

        while digits.len() < MAX_DIGITS {
            let lo = (next - pitch_max).floor().max(half as f32) as i32;
            let hi = (next - pitch_min).ceil().min((w as i32 - half - 1) as f32) as i32;
            if hi <= lo {
                break;
            }
            let b0 = (base_bot - 1).max(th - 1);
            let b1 = (base_bot + 1).min(h as i32 - 1);
            let found = self
                .match_window(grey, w, h, lo, hi, b0, b1, MIN_SCORE, MIN_LEAD, min_peak, DIRECT_MIN_CONTRAST, false)
                .or_else(|| self.match_window(grey, w, h, lo, hi, b0, b1, RING_MIN_SCORE, RING_MIN_LEAD, min_peak, RING_MIN_CONTRAST, true));
            let Some((d, sc, cx)) = found else {
                break;
            };
            digits.push((d, sc));
            next = cx;
        }

        let value = digits.iter().rev().fold(0, |v, d| v * 10 + d.0);
        let score = digits.iter().map(|d| d.1).fold(f32::MAX, f32::min);
        let total = digits.iter().map(|d| d.1).sum();
        Some(Count { value, score, total, units_x, suffix: false })
    }

    /// Updates per-digit best `(score, left, bottom)` across `bot_min..=bot_max` at column `left`.
    #[allow(clippy::too_many_arguments)]
    fn accumulate_column(
        &self,
        grey: &[f32],
        w: usize,
        h: usize,
        left: i32,
        bot_min: i32,
        bot_max: i32,
        use_ring: bool,
        patch: &mut [f32],
        scores: &mut [(f32, i32, i32); 10],
    ) {
        let (tw, th) = (self.digits[0].width, self.digits[0].height);
        if left < 0 || left + tw > w as i32 {
            return;
        }
        for bottom in bot_min..=bot_max {
            let top = bottom - th + 1;
            if top < 0 || top + th > h as i32 {
                continue;
            }
            for r in 0..th {
                let row = (top + r) as usize * w + left as usize;
                patch[(r * tw) as usize..((r + 1) * tw) as usize].copy_from_slice(&grey[row..row + tw as usize]);
            }
            if !use_ring {
                let mean = patch.iter().sum::<f32>() / patch.len() as f32;
                let norm = patch.iter().map(|p| (p - mean) * (p - mean)).sum::<f32>().sqrt();
                if norm <= 0.0 {
                    continue;
                }
                for (d, t) in self.digits.iter().enumerate() {
                    let dot: f32 = patch.iter().zip(&t.values).map(|(p, v)| (p - mean) * v).sum();
                    let score = dot / (norm * t.norm);
                    if score > scores[d].0 {
                        scores[d] = (score, left, bottom);
                    }
                }
            } else {
                for (d, t) in self.digits.iter().enumerate() {
                    if t.ring_norm <= 0.0 {
                        continue;
                    }
                    let (mut sum, mut cnt) = (0.0f32, 0usize);
                    for (&p, &m) in patch.iter().zip(&t.ring_mask) {
                        if m {
                            sum += p;
                            cnt += 1;
                        }
                    }
                    if cnt == 0 {
                        continue;
                    }
                    let mean = sum / cnt as f32;
                    let (mut dot, mut p2) = (0.0f32, 0.0f32);
                    for ((&p, &m), &tv) in patch.iter().zip(&t.ring_mask).zip(&t.ring_values) {
                        if m {
                            let dp = p - mean;
                            dot += dp * tv;
                            p2 += dp * dp;
                        }
                    }
                    let pnorm = p2.sqrt();
                    if pnorm <= 0.0 {
                        continue;
                    }
                    let score = dot / (pnorm * t.ring_norm);
                    if score > scores[d].0 {
                        scores[d] = (score, left, bottom);
                    }
                }
            }
        }
    }

    /// Selects the winning digit from `scores` if it clears `min_score`, `min_lead`, `min_peak`,
    /// and `min_contrast`.
    #[allow(clippy::too_many_arguments)]
    fn finalize_scores(
        &self,
        grey: &[f32],
        w: usize,
        scores: &[(f32, i32, i32); 10],
        min_score: f32,
        min_lead: f32,
        min_peak: f32,
        min_contrast: f32,
        use_ring: bool,
    ) -> Option<(u32, f32, f32, i32)> {
        let (tw, th) = (self.digits[0].width, self.digits[0].height);
        let mut order: Vec<usize> = (0..10).collect();
        order.sort_by(|&a, &b| scores[b].0.total_cmp(&scores[a].0));
        let best_d = order[0];
        let (best_sc, best_left, best_bot) = scores[best_d];
        let next_sc = scores[order[1]].0;
        if best_sc < min_score || best_sc - next_sc < min_lead {
            return None;
        }
        // Verify genuine white ink and foreground-over-stroke contrast on the winning glyph.
        let top = best_bot - th + 1;
        let t = &self.digits[best_d];
        let (mut ink_max, mut ink_sum, mut ink_n, mut bg_sum, mut bg_n) = (0.0f32, 0.0f32, 0usize, 0.0f32, 0usize);
        for r in 0..th {
            let row = (top + r) as usize * w + best_left as usize;
            for c in 0..tw {
                let idx = (r * tw + c) as usize;
                let p = grey[row + c as usize];
                let raw = t.raw_ink[idx];
                if raw > 0.45 {
                    ink_max = ink_max.max(p);
                    ink_sum += p;
                    ink_n += 1;
                } else if raw < 0.05 && (!use_ring || t.ring_mask[idx]) {
                    bg_sum += p;
                    bg_n += 1;
                }
            }
        }
        if ink_max < min_peak || ink_n == 0 || bg_n == 0 {
            return None;
        }
        let contrast = ink_sum / ink_n as f32 - bg_sum / bg_n as f32;
        let cx = best_left as f32 + tw as f32 / 2.0;
        (contrast >= min_contrast).then_some((best_d as u32, best_sc, cx, best_bot))
    }

    /// Evaluates all ten digit templates at a single horizontal centre `middle` over `bot_min..=bot_max`.
    #[allow(clippy::too_many_arguments)]
    fn match_column(
        &self,
        grey: &[f32],
        w: usize,
        h: usize,
        middle: i32,
        bot_min: i32,
        bot_max: i32,
        min_score: f32,
        min_lead: f32,
        min_peak: f32,
        min_contrast: f32,
        use_ring: bool,
    ) -> Option<(u32, f32, f32, i32)> {
        let (tw, th) = (self.digits[0].width, self.digits[0].height);
        let left = middle - tw / 2;
        if left < 0 || left + tw > w as i32 {
            return None;
        }
        let mut scores = [(f32::MIN, 0i32, 0i32); 10];
        let mut patch = vec![0.0f32; (tw * th) as usize];
        self.accumulate_column(grey, w, h, left, bot_min, bot_max, use_ring, &mut patch, &mut scores);
        self.finalize_scores(grey, w, &scores, min_score, min_lead, min_peak, min_contrast, use_ring)
    }

    /// Evaluates all ten digit templates across `(x_min..=x_max, bot_min..=bot_max)`, picking the
    /// highest-scoring `(digit, left, bottom)` in the window and checking its lead against every
    /// competing digit within `±3 px` of the winning centre (blocking a narrow `'1'` on a digit's
    /// vertical stem without letting distant icon edges 5–7 px away spoil the lead).
    #[allow(clippy::too_many_arguments)]
    fn match_window(
        &self,
        grey: &[f32],
        w: usize,
        h: usize,
        x_min: i32,
        x_max: i32,
        bot_min: i32,
        bot_max: i32,
        min_score: f32,
        min_lead: f32,
        min_peak: f32,
        min_contrast: f32,
        use_ring: bool,
    ) -> Option<(u32, f32, f32)> {
        let (tw, th) = (self.digits[0].width, self.digits[0].height);
        let mut patch = vec![0.0f32; (tw * th) as usize];
        let mut col_scores: Vec<(i32, [(f32, i32, i32); 10])> = Vec::new();
        let mut best: Option<(usize, f32, i32, i32)> = None;
        for middle in x_min..=x_max {
            let left = middle - tw / 2;
            let mut scores = [(f32::MIN, 0i32, 0i32); 10];
            self.accumulate_column(grey, w, h, left, bot_min, bot_max, use_ring, &mut patch, &mut scores);
            for (d, &(sc, l, b)) in scores.iter().enumerate() {
                if sc >= min_score && best.is_none_or(|b0| sc > b0.1) {
                    best = Some((d, sc, l, b));
                }
            }
            col_scores.push((left, scores));
        }
        let (best_d, best_sc, best_left, best_bot) = best?;
        let mut local = [(f32::MIN, 0i32, 0i32); 10];
        local[best_d] = (best_sc, best_left, best_bot);
        for (left, scores) in &col_scores {
            if (*left - best_left).abs() > 3 {
                continue;
            }
            for d in 0..10 {
                if d != best_d && scores[d].0 > local[d].0 {
                    local[d] = scores[d];
                }
            }
        }
        self.finalize_scores(grey, w, &local, min_score, min_lead, min_peak, min_contrast, use_ring)
            .map(|(d, sc, cx, _)| (d, sc, cx))
    }

    /// The digit a run of ink is, and its centre (px in the area): its templates laid
    /// bottom-aligned (a pixel either way) with their middle anywhere over the run (the shell icon
    /// can touch a digit and widen its run), the best if it scores and leads.
    fn digit(&self, grey: &[f32], w: usize, h: usize, run: &(usize, usize, usize, usize)) -> Option<(u32, f32, f32)> {
        let (start, end, _, bottom) = *run;
        let mut scores = [(f32::MIN, 0.0f32); 10];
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
