//! The game's "Action bar color" setting: the colour the gunner's bar fills its loaded slot's header
//! with, the selected charge row of the loading menu, the frame of the active weapon tab and of the
//! loader's loaded box. The game's default is amber (240, 183, 74); a player may pick any colour.
//!
//! The recognizers test pixels for this colour. Until a colour other than amber is set (`set`, from
//! `loading::measure_action_color` on the player's screen) they use their amber tests, unchanged;
//! with another colour they test for that colour instead: a fill as the colour itself, a frame or a
//! tint along the colour's own direction away from grey.
//!
//! The colour is kept per thread: the recognizers that use it run on the thread that sets it (the
//! HUD's frame loop, a replay, a test).

use std::cell::Cell;

/// The game's default "Action bar color".
pub const DEFAULT: [u8; 3] = [240, 183, 74];
/// A colour this far from grey (its channels' spread from their mean, as a vector's length) or less
/// is not told from the bar's grey and white: such a setting is not recognized.
const MIN_CHROMA: f32 = 60.0;
/// A fill pixel of the colour: each channel within this of it (the colour measured on this screen).
const FILL_REACH: i32 = 40;
/// A frame or tinted pixel points the colour's way from grey: the cosine of the angle between the
/// two at least this.
const MIN_HUE_COS: f32 = 0.92;

thread_local! {
    static CURRENT: Cell<Option<Custom>> = const { Cell::new(None) };
}

/// A colour other than amber, with what the tests need of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Custom {
    rgb: [f32; 3],
    /// The colour's direction away from grey, of unit length, and its length.
    unit: [f32; 3],
    chroma: f32,
}

fn away_from_grey(p: [f32; 3]) -> [f32; 3] {
    let mean = (p[0] + p[1] + p[2]) / 3.0;
    [p[0] - mean, p[1] - mean, p[2] - mean]
}

fn f(p: [u8; 3]) -> [f32; 3] {
    [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])]
}

/// Red minus blue of the default colour, and its (red + green) / 2 − blue: the scales of the amber
/// tests' `lean` and `yellowness`, which another colour's tint is put on.
const DEFAULT_LEAN: f32 = 166.0;
const DEFAULT_YELLOWNESS: f32 = 137.5;

/// How far a pixel leans the colour's way, on the amber tests' scale: red minus blue for amber.
pub fn lean(p: [u8; 3]) -> f32 {
    lean_for(custom().as_ref(), p)
}

/// `lean` for the colour `c` (`custom`, taken once for a loop over pixels).
#[inline]
pub fn lean_for(c: Option<&Custom>, p: [u8; 3]) -> f32 {
    match c {
        Some(c) => c.tint(p) * DEFAULT_LEAN,
        None => f32::from(p[0]) - f32::from(p[2]),
    }
}

/// The same with (red + green) / 2 − blue for amber.
pub fn yellowness(p: [u8; 3]) -> i32 {
    yellowness_for(custom().as_ref(), p)
}

/// `yellowness` for the colour `c`.
#[inline]
pub fn yellowness_for(c: Option<&Custom>, p: [u8; 3]) -> i32 {
    match c {
        Some(c) => (c.tint(p) * DEFAULT_YELLOWNESS).round() as i32,
        None => (i32::from(p[0]) + i32::from(p[1])) / 2 - i32::from(p[2]),
    }
}

/// The amber tests' own judgement of a fill pixel (`loading::is_selected_fill`).
pub fn amber_fill(p: [u8; 3]) -> bool {
    let (r, g, b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
    r > 200 && g >= 150 && b < 130 && r + g - 2 * b >= 220 && r >= g - 8
}

impl Custom {
    /// `rgb` as a colour the tests can use: `None` for one the amber tests take already (the default,
    /// or it brightened by an HDR capture) and for one too near grey to tell.
    pub fn of(rgb: [u8; 3]) -> Option<Self> {
        if amber_fill(rgb) {
            return None;
        }
        let v = away_from_grey(f(rgb));
        let chroma = v.iter().map(|c| c * c).sum::<f32>().sqrt();
        (chroma >= MIN_CHROMA).then(|| Self { rgb: f(rgb), unit: v.map(|c| c / chroma), chroma })
    }

    /// A pixel of the colour's fill.
    pub fn is_fill(&self, p: [u8; 3]) -> bool {
        (0..3).all(|i| (i32::from(p[i]) - self.rgb[i] as i32).abs() <= FILL_REACH)
    }

    /// How far a pixel lies the colour's way from grey, as a share of the colour's own distance
    /// (1 for the colour, 0 for grey; negative the other way).
    pub fn tint(&self, p: [u8; 3]) -> f32 {
        let v = away_from_grey(f(p));
        (v[0] * self.unit[0] + v[1] * self.unit[1] + v[2] * self.unit[2]) / self.chroma
    }

    /// A pixel of a thin frame in the colour, blended with what is beside it: the colour's hue, at
    /// least `min_tint` of its distance from grey.
    pub fn is_frame(&self, p: [u8; 3], min_tint: f32) -> bool {
        let v = away_from_grey(f(p));
        let len = v.iter().map(|c| c * c).sum::<f32>().sqrt();
        len > 0.0 && (v[0] * self.unit[0] + v[1] * self.unit[1] + v[2] * self.unit[2]) / len >= MIN_HUE_COS && len / self.chroma >= min_tint
    }
}

/// Sets the colour the recognizers on this thread test for: the measured "Action bar color", or
/// `None` for the default.
pub fn set(rgb: Option<[u8; 3]>) {
    CURRENT.with(|c| c.set(rgb.and_then(Custom::of)));
}

/// The colour the recognizers on this thread test for, when it is not amber.
pub fn custom() -> Option<Custom> {
    CURRENT.with(Cell::get)
}

/// A pixel of the action-bar colour's fill as this thread tests for it: the colour set, else amber.
pub fn is_action_fill(p: [u8; 3]) -> bool {
    custom().map_or_else(|| amber_fill(p), |c| c.is_fill(p))
}

/// Whether a measured colour can be recognized: amber (the default tests) or far enough from grey.
pub fn usable(rgb: [u8; 3]) -> bool {
    amber_fill(rgb) || Custom::of(rgb).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amber_and_its_hdr_brightening_keep_the_default_tests() {
        assert_eq!(Custom::of(DEFAULT), None);
        assert_eq!(Custom::of([255, 255, 106]), None);
        assert_eq!(Custom::of([228, 176, 72]), None);
    }

    #[test]
    fn a_blue_setting_is_tested_as_blue() {
        let c = Custom::of([0, 86, 247]).expect("blue is a usable colour");
        assert!(c.is_fill([0, 86, 247]) && c.is_fill([10, 100, 230]));
        assert!(!c.is_fill(DEFAULT) && !c.is_fill([60, 60, 60]));
        assert!(c.tint([0, 86, 247]) > 0.99 && c.tint([128, 128, 128]).abs() < 1e-3 && c.tint(DEFAULT) < 0.0);
        // A 1 px blue frame half over the dark box: still blue, weaker.
        assert!(c.is_frame([20, 60, 140], 0.4));
        assert!(!c.is_frame([140, 120, 90], 0.4) && !c.is_frame([90, 90, 92], 0.4));
    }

    #[test]
    fn greys_are_not_usable() {
        assert!(!usable([200, 200, 200]) && !usable([30, 30, 34]));
        assert!(usable(DEFAULT) && usable([0, 86, 247]) && usable([60, 200, 60]));
    }
}
