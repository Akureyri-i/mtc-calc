//! The count under a slot of the gunner's ammo bar: how many rounds the slot holds (a rocket pod's
//! rockets, a gun's stowed shells). The game writes it near the slot's bottom right in its light
//! Montserrat, widely spaced and right-aligned; some weapons add a smaller "/N" after it.
//!
//! The light ink is cut into runs of columns; runs about a digit tall are the count's digits (the
//! "/N" is shorter), each matched by correlation against a digit template cut from recorded
//! frames (`assets/count_digits.json`, `tools/vision/make_count_digits.py`), bottom-aligned. The
//! digits are the tall runs read leftwards from the rightmost, while they match and sit a digit's
//! spacing apart.

use serde::Deserialize;

use crate::bar::BarLayout;
use crate::map::raster::{Plane, resize};
use crate::view::FrameView;

/// The count's area at the reference (client px): from the cell's left edge plus these, and these rows.
const AREA_X: (i32, i32) = (20, 104);
const AREA_Y: (i32, i32) = (1288, 1318);
/// A digit's height and spacing at the reference (px); ink this share of a digit's height or taller
/// is a digit (the "/N" after some counts is about two thirds of it).
const DIGIT_HEIGHT: f32 = 15.0;
const DIGIT_PITCH: f32 = 16.5;
const TALL_SHARE: f32 = 0.8;
/// A run wider than this share of the pitch is not one digit (a digit run into the shell icon).
const MAX_WIDTH_SHARE: f32 = 0.95;
/// Neighbouring digits' centres are a pitch apart, give or take this (px at the reference; a 1's
/// flag puts its centre a little left): a thin line of the shell icon beside the count is no 1.
const PITCH_SLACK: f32 = 4.0;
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

#[derive(Deserialize)]
struct DigitFile {
    width: usize,
    height: usize,
    /// Two hex digits a pixel, row by row.
    grey: String,
}

struct Template {
    width: i32,
    height: i32,
    values: Vec<f32>,
    norm: f32,
}

impl Template {
    fn from(file: &DigitFile, scale: f32) -> Self {
        let grey: Vec<f32> = (0..file.width * file.height).map(|i| f32::from(u8::from_str_radix(&file.grey[2 * i..2 * i + 2], 16).expect("hex grey"))).collect();
        let plane = Plane { width: file.width, height: file.height, data: grey };
        let (w, h) = (((file.width as f32 * scale).round() as usize).max(4), ((file.height as f32 * scale).round() as usize).max(4));
        let scaled = resize(&plane, w, h);
        let mean = scaled.data.iter().sum::<f32>() / scaled.data.len() as f32;
        let values: Vec<f32> = scaled.data.iter().map(|v| v - mean).collect();
        let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
        Self { width: w as i32, height: h as i32, values, norm }
    }
}

/// A count read: its value, its weakest digit's score and its digits' scores summed (what tells
/// a template size that reads every digit from one that loses some).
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
    scale: f32,
}

impl Default for CountReader {
    fn default() -> Self {
        Self::new()
    }
}

impl CountReader {
    pub fn new() -> Self {
        Self::with_scale(1.0)
    }

    /// The size the templates are drawn at.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The digits' spacing at this size (px).
    pub fn pitch(&self) -> f32 {
        DIGIT_PITCH * self.scale
    }

    /// `scale`: the count's text size against the reference's in the geometry it is read in.
    pub fn with_scale(scale: f32) -> Self {
        let file: std::collections::BTreeMap<String, DigitFile> = serde_json::from_str(include_str!("../assets/count_digits.json")).expect("count digits asset");
        let digits = (0..10).map(|d| Template::from(&file[&d.to_string()], scale)).collect();
        Self { digits, scale }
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
        let tall = |run: &(usize, usize, usize, usize)| (run.3 - run.2 + 1) as f32 >= TALL_SHARE * DIGIT_HEIGHT * self.scale;
        let pitch = DIGIT_PITCH * self.scale;
        // From the rightmost tall run leftwards: the digits, each a pitch left of the one before.
        // Shorter ink is skipped: the "/N" right of the count, specks of the shell icon's fire. Its
        // slash is as tall as a digit: with the "/N" seen, the first tall run may be no digit and is
        // skipped then (only that one: a units digit not made out must not leave its tens read).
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
            if (run.1 - run.0) as f32 > MAX_WIDTH_SHARE * pitch {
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
                if step > pitch + PITCH_SLACK * self.scale {
                    break;
                }
                if step < pitch - PITCH_SLACK * self.scale {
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
