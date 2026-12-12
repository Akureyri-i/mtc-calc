//! Reading the zoomed-V1 grid labels ("Z 19": column letters, row number) to pin the absolute
//! cell of a fitted grid.
//!
//! Every cell carries its label left-aligned just inside its top-left corner, white Titillium Web
//! with a dark outline. Glyphs are segmented by ink columns, the split between letters and digits
//! is the widest gap (the space), and each glyph is classified by correlation against templates
//! (harvested from recordings, the few letters never recorded rendered from the font).
//! Each readable label votes for the grid column/row of the
//! first visible line; the majority wins.
//!
//! Marker labels ("A7", "B21") are green, in a heavier weight of the font. They are read with
//! templates drawn in that weight and size (`assets/marker_glyphs.json`,
//! `tools/vision/make_marker_glyphs.py`) and letters harvested from marker labels where recorded
//! (`assets/marker_letters.json`, `examples/harvest_marker_letters.rs`), the letters alongside the
//! grid's. With the grid's templates alone a marker label's B correlates with B and 8 alike (0.835
//! against 0.836) and was read as a digit, a J is an I, and a 6 is an 8 after most letters.

use std::collections::HashMap;

use serde::Deserialize;

use crate::map::geometry::MapTransform;
use crate::map::zoom::GridFit;
use crate::view::FrameView;

/// A glyph column holds ink when some pixel exceeds this ink strength.
const INK_PRESENT: f32 = 40.0;
/// A label is used when every glyph correlates at least this well with its class.
const MIN_GLYPH_SCORE: f32 = 0.55;
/// At the reference a marker label's digit correlates at least this well with the ones drawn as marker
/// labels: they do with 0.95 and more; pieces of green vehicle icons and pings just starting, which
/// are glyph-sized too, up to 0.67.
pub(crate) const MIN_DIGIT_SCORE: f32 = 0.7;
/// One split off a touching glyph: a label in a raised text size splits into others (an "A1" into
/// "F11").
pub(crate) const MIN_SPLIT_DIGIT_SCORE: f32 = 0.9;
/// Learned shapes of one character this alike are one template.
const LEARNED_ALIKE: f32 = 0.95;
/// Where something else says it is a label (its diamond, or an objective icon that may have cut the
/// digit), this is enough.
pub(crate) const MIN_CUT_DIGIT_SCORE: f32 = MIN_GLYPH_SCORE;
const MAX_GLYPH_WIDTH: usize = 12;
/// A marker label's run wider than `MAX_GLYPH_WIDTH` (touching glyphs) is split no nearer than
/// this to its ends.
const MIN_SPLIT_WIDTH: usize = 4;
/// A glyph has ink in at least this many rows (cap height 11).
const MIN_GLYPH_ROWS: usize = 6;
/// A whole (uncut) marker letter spans at least this many rows of the reference cap height
/// (matching `GLYPH_ROWS.0`), and its ink reaches within `MAX_BASELINE_SHORT` rows of the first
/// digit's bottom.
const MIN_WHOLE_LETTER_ROWS: usize = 8;
const MAX_BASELINE_SHORT: usize = 2;
/// Most blank columns (reference ink box px) between a whole letter and the first digit of a
/// marker label; a wider gap means the letter's right side was cut by an icon.
const MAX_LETTER_RUN_GAP: usize = 4;
/// Rows kept per glyph when templates are learned for another display configuration: two rows past
/// the 11-row cap height so J's descender hook and E's bottom bar stay inside the template even
/// after resampling stretches the cap height or a faint top row shifts the crop up by one row.
pub(crate) const LEARNED_GLYPH_HEIGHT: usize = 13;
const SHIFT: i32 = 1;
/// Letters a marker label can start with: one per squad member, by joining order (a squad is its
/// creator and up to ten more; `targets::LETTERS`). Every letter still takes part in telling a letter from a digit
/// (an A half under an objective icon reads as some letter, so it is not read as a digit), but
/// another letter is reported as cut: in a public match such an A read as T, narrow enough to pass
/// as whole, and the player's A4 was taken for a squad member's.
const SQUAD_LETTERS: std::ops::RangeInclusive<char> = 'A'..='K';

#[derive(Deserialize)]
struct Asset {
    #[serde(rename = "box")]
    label_box: LabelBox,
    ink: Ink,
    height: usize,
    glyphs: HashMap<char, GlyphAsset>,
}

#[derive(Deserialize, Clone, Copy)]
struct LabelBox {
    dx: i32,
    dy: i32,
    width: i32,
    height: i32,
}

#[derive(Deserialize, Clone, Copy)]
struct Ink {
    min_value: f32,
    max_saturation: f32,
}

/// Letter templates harvested from marker labels.
#[derive(Deserialize)]
struct MarkerAsset {
    height: usize,
    glyphs: HashMap<char, GlyphAsset>,
}

/// Letters and digits drawn as the game writes marker labels, each in one or more shapes.
#[derive(Deserialize)]
struct MarkerGlyphs {
    height: usize,
    glyphs: HashMap<char, Vec<GlyphAsset>>,
}

#[derive(Deserialize)]
struct GlyphAsset {
    width: usize,
    rows: Vec<f32>,
}

#[derive(Clone)]
struct Glyph {
    ch: char,
    width: usize,
    data: Vec<f32>,
    /// Sum of `data` and of its squares.
    sum: f64,
    squares: f64,
}

impl Glyph {
    fn new(ch: char, width: usize, data: Vec<f32>) -> Self {
        let (sum, squares) = sums(&data);
        Self { ch, width, data, sum, squares }
    }
}

fn sums(data: &[f32]) -> (f64, f64) {
    data.iter().fold((0.0, 0.0), |(s, q), &v| (s + f64::from(v), q + f64::from(v) * f64::from(v)))
}

/// Grid column/row of the first visible lines, with the votes behind them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LabelVote {
    pub column: i64,
    pub row: i64,
    pub column_votes: usize,
    pub row_votes: usize,
    /// Labels read (each votes once per axis).
    pub labels: usize,
}

pub struct LabelReader {
    label_box: LabelBox,
    ink: Ink,
    height: usize,
    letters: Vec<Glyph>,
    digits: Vec<Glyph>,
    /// Letters for marker labels: the ones harvested from marker labels, the ones drawn as marker
    /// labels, then every grid letter (a letter cut by an icon leaves a part that the grid templates
    /// take for a letter, where the marker A alone lost it to a digit: "A2" read "?42").
    marker_letters: Vec<Glyph>,
    /// Digits for marker labels: the ones drawn as marker labels.
    marker_digits: Vec<Glyph>,
    /// The marker templates were learned at this configuration (`learn_marker_glyphs`).
    learned: bool,
    /// Rows per marker template (`height` at the reference, `LEARNED_GLYPH_HEIGHT` once learned).
    marker_height: usize,
    /// Grid labels against their reference size (`set_grid_scale`).
    grid_k: f64,
}

impl Default for LabelReader {
    fn default() -> Self {
        Self::new()
    }
}

/// Column index of label letters: A = 0 … Z = 25, AA = 26 (bijective base 26).
pub fn column_index(letters: &str) -> i64 {
    letters.bytes().fold(0i64, |n, b| n * 26 + i64::from(b - b'A') + 1) - 1
}

impl LabelReader {
    pub fn new() -> Self {
        let asset: Asset = serde_json::from_str(include_str!("../../assets/grid_glyphs.json")).expect("grid glyph asset");
        let marker: MarkerAsset = serde_json::from_str(include_str!("../../assets/marker_letters.json")).expect("marker letter asset");
        assert_eq!(marker.height, asset.height, "marker letters have the grid glyphs' height");
        let mut marker_letters: Vec<Glyph> = marker.glyphs.into_iter().map(|(ch, g)| Glyph::new(ch, g.width, g.rows)).collect();
        let drawn: MarkerGlyphs = serde_json::from_str(include_str!("../../assets/marker_glyphs.json")).expect("marker glyph asset");
        assert_eq!(drawn.height, asset.height, "marker glyphs have the grid glyphs' height");
        let mut marker_digits = Vec::new();
        for (ch, shapes) in drawn.glyphs {
            let to = if ch.is_ascii_digit() { &mut marker_digits } else { &mut marker_letters };
            to.extend(shapes.into_iter().map(|g| Glyph::new(ch, g.width, g.rows)));
        }
        let mut letters = Vec::new();
        let mut digits = Vec::new();
        for (ch, g) in asset.glyphs {
            if !ch.is_ascii_digit() {
                marker_letters.push(Glyph::new(ch, g.width, g.rows.clone()));
            }
            let glyph = Glyph::new(ch, g.width, g.rows);
            if ch.is_ascii_digit() {
                digits.push(glyph);
            } else {
                letters.push(glyph);
            }
        }
        Self {
            label_box: asset.label_box,
            ink: asset.ink,
            height: asset.height,
            letters,
            digits,
            marker_letters,
            marker_digits,
            learned: false,
            marker_height: asset.height,
            grid_k: 1.0,
        }
    }

    /// Grid labels drawn `k` times their reference size on the view read (another display
    /// configuration mapped to the reference container: they follow the map scale, not the
    /// container). Their box scales with them and is resampled to the reference box; cells
    /// narrower than the box hold no label.
    pub fn set_grid_scale(&mut self, k: f64) {
        self.grid_k = k;
    }

    /// The grid label box at the grid scale: offset from its line crossing, and size.
    fn grid_box(&self) -> (i32, i32, i32, i32) {
        let (b, k) = (self.label_box, self.grid_k);
        if k == 1.0 {
            return (b.dx, b.dy, b.width, b.height);
        }
        let i = |v: i32| (f64::from(v) * k).round() as i32;
        let c = |v: i32| (f64::from(v) * k).ceil() as i32;
        (i(b.dx), i(b.dy), c(b.width), c(b.height))
    }

    /// Marker label templates learned at the configuration read (`MarkerReader::learn_labels`):
    /// they replace the reference's letters and digits; the grid's letters stay behind them for
    /// letters cut by an icon (padded to `LEARNED_GLYPH_HEIGHT`). Shapes of a character that
    /// correlate `LEARNED_ALIKE` or more with one kept already are dropped. Without a letter and a
    /// digit nothing changes (0).
    pub(crate) fn learn_marker_glyphs(&mut self, shapes: Vec<(char, usize, Vec<f32>)>) -> usize {
        let mh = LEARNED_GLYPH_HEIGHT;
        let mut letters: Vec<Glyph> = Vec::new();
        let mut digits: Vec<Glyph> = Vec::new();
        for (ch, width, data) in shapes {
            if data.len() != width * mh {
                continue;
            }
            let to = if ch.is_ascii_digit() { &mut digits } else { &mut letters };
            let same: Vec<Glyph> = to.iter().filter(|g| g.ch == ch).cloned().collect();
            if same.is_empty() || self.classify_at(&data, width, mh, &same).1 < LEARNED_ALIKE {
                to.push(Glyph::new(ch, width, data));
            }
        }
        // Without a letter and a digit learned the reference's templates stay.
        if letters.is_empty() || digits.is_empty() {
            return 0;
        }
        let n = letters.len() + digits.len();
        let pad = |g: &Glyph| {
            let mut data = g.data.clone();
            data.resize(g.width * mh, 0.0);
            Glyph::new(g.ch, g.width, data)
        };
        for g in &self.digits {
            if !digits.iter().any(|d| d.ch == g.ch) {
                digits.push(pad(g));
            }
        }
        letters.extend(self.letters.iter().map(pad));
        self.marker_letters = letters;
        self.marker_digits = digits;
        self.learned = true;
        self.marker_height = mh;
        n
    }

    /// Whether the marker templates were learned at the configuration read.
    pub(crate) fn learned(&self) -> bool {
        self.learned
    }

    /// Width (px) of a marker label's letter, from its template (the harvested one first).
    pub(crate) fn marker_letter_width(&self, ch: char) -> Option<usize> {
        self.marker_letters.iter().find(|g| g.ch == ch).map(|g| g.width)
    }

    /// Narrowest and widest widths (px) among the marker-specific templates for `ch` (excluding the
    /// fallback grid letters behind them).
    fn marker_letter_width_range(&self, ch: char) -> Option<(usize, usize)> {
        let own = &self.marker_letters[..self.marker_letters.len() - self.letters.len()];
        let mut widths = own.iter().filter(|g| g.ch == ch).map(|g| g.width);
        let first = widths.next().or_else(|| self.marker_letter_width(ch))?;
        Some(widths.fold((first, first), |(lo, hi), w| (lo.min(w), hi.max(w))))
    }

    /// Ink strength of a frame pixel: value above the threshold where unsaturated.
    fn ink_at(&self, view: &FrameView, x: i32, y: i32) -> f32 {
        let p = view.px(x, y);
        let max = p[0].max(p[1]).max(p[2]);
        let min = p[0].min(p[1]).min(p[2]);
        let sat = if max == 0 { 0.0 } else { f32::from(max - min) * 255.0 / f32::from(max) };
        if sat < self.ink.max_saturation {
            (f32::from(max) - self.ink.min_value).max(0.0)
        } else {
            0.0
        }
    }

    /// Best correlation of `glyph` (self.height×w) with a template, ±`SHIFT` px shifts.
    fn classify<'g>(&self, glyph: &[f32], w: usize, templates: &'g [Glyph]) -> (&'g Glyph, f32) {
        self.classify_at(glyph, w, self.height, templates)
    }

    /// Best correlation of `glyph` (h×w) with a template of the same height `h`, ±`SHIFT` px
    /// shifts, both on a blank canvas that holds the widest glyph with that margin: only the
    /// product of the two depends on the shift, and only where they overlap.
    fn classify_at<'g>(&self, glyph: &[f32], w: usize, h: usize, templates: &'g [Glyph]) -> (&'g Glyph, f32) {
        let n = ((MAX_GLYPH_WIDTH + 2) * (h + 2)) as f64;
        let (sum, squares) = sums(glyph);
        let spread = squares - sum * sum / n;
        let mut best = (&templates[0], f32::MIN);
        for t in templates {
            let both = (spread * (t.squares - t.sum * t.sum / n)).sqrt();
            for dy in -SHIFT..=SHIFT {
                for dx in -SHIFT..=SHIFT {
                    // Template cell (x, y) lies on glyph cell (x + dx, y + dy).
                    let (from, to) = ((-dx).max(0) as usize, (w as i32 - dx).clamp(0, t.width as i32) as usize);
                    let mut product = 0.0f32;
                    for y in (-dy).max(0)..(h as i32 - dy).min(h as i32) {
                        let a = &glyph[(y + dy) as usize * w..][..w];
                        let b = &t.data[y as usize * t.width..][..t.width];
                        for x in from..to {
                            product += a[(x as i32 + dx) as usize] * b[x];
                        }
                    }
                    let s = if both > 0.0 { ((f64::from(product) - sum * t.sum / n) / both) as f32 } else { 0.0 };
                    if s > best.1 {
                        best = (t, s);
                    }
                }
            }
        }
        best
    }

    /// Text of the grid label whose box starts at frame (x0, y0): (letters, number) or `None`.
    fn read_label(&self, view: &FrameView, x0: i32, y0: i32) -> Option<(String, i64)> {
        let b = self.label_box;
        let (w, h) = (b.width as usize, b.height as usize);
        if self.grid_k != 1.0 {
            let (_, _, sw, sh) = self.grid_box();
            let at = |x: i32, y: i32| if x >= 0 && y >= 0 && x < sw && y < sh { self.ink_at(view, x0 + x, y0 + y) } else { 0.0 };
            let span = (f64::from(b.width) * self.grid_k, f64::from(b.height) * self.grid_k);
            return self.read_text(&crate::map::raster::area_resample(at, (0.0, 0.0), span, (w, h)).data, w, h);
        }
        let mut ink = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                ink[y * w + x] = self.ink_at(view, x0 + x as i32, y0 + y as i32);
            }
        }
        self.read_text(&ink, w, h)
    }

    /// Letters followed by a number ("Z19", "A3") from an ink-strength box `w`×`h`: glyphs are
    /// ink column runs, letters and digits split at the widest gap.
    pub(crate) fn read_text(&self, ink: &[f32], w: usize, h: usize) -> Option<(String, i64)> {
        let col_has = |x: usize| (0..h).any(|y| ink[y * w + x] > INK_PRESENT);
        let mut runs = Vec::new();
        let mut start = None;
        for x in 0..=w {
            let has = x < w && col_has(x);
            match (has, start) {
                (true, None) => start = Some(x),
                (false, Some(a)) => {
                    runs.push((a, x));
                    start = None;
                }
                _ => {}
            }
        }
        // Glyphs span most of the cap height; slivers of neighbouring outlines do not.
        let inked_rows = |&(a, b): &(usize, usize)| (0..h).filter(|&y| (a..b).any(|x| ink[y * w + x] > INK_PRESENT)).count();
        runs.retain(|r| inked_rows(r) >= MIN_GLYPH_ROWS);
        if !(2..=4).contains(&runs.len()) || runs.iter().any(|&(a, b)| b - a > MAX_GLYPH_WIDTH) {
            return None;
        }
        // The space between letters and digits is the widest gap.
        let split = (1..runs.len()).max_by_key(|&i| runs[i].0 - runs[i - 1].1)?;
        if split > 2 || runs.len() - split > 2 {
            return None;
        }
        let (first, last) = (runs.first()?.0, runs.last()?.1);
        let top = (0..h).find(|&y| (first..last).any(|x| ink[y * w + x] > INK_PRESENT))?;
        if top + self.height > h {
            return None;
        }
        let mut letters = String::new();
        let mut digits = String::new();
        for (i, &(a, bx)) in runs.iter().enumerate() {
            let gw = bx - a;
            let glyph: Vec<f32> = (0..self.height)
                .flat_map(|y| (a..bx).map(move |x| (y, x)))
                .map(|(y, x)| ink[(top + y) * w + x])
                .collect();
            let (t, score) = self.classify(&glyph, gw, if i < split { &self.letters } else { &self.digits });
            if score < MIN_GLYPH_SCORE {
                return None;
            }
            if i < split { letters.push(t.ch) } else { digits.push(t.ch) }
        }
        let number: i64 = digits.parse().ok()?;
        (number >= 1).then_some((letters, number))
    }

    /// Reads a marker label ("A7", "B12", "A104"): one letter, then 1–3 digits, no space. Returns
    /// the letter (`None` when the first glyph is not one, not a squad letter, narrower than its
    /// template, or not right before the first digit: cut by an icon or missing), the number, and
    /// the first digit's left column in the `w`×`h` ink box.
    /// `split`: touching glyphs are split (`marker_glyphs`). `min_digit`: what each digit has to
    /// correlate with the ones drawn as marker labels; `None` on a label drawn at another size and
    /// resampled, read with the grid's digits (there the drawn ones, of the reference size, take a 5
    /// for a 6).
    pub(crate) fn read_marker_text(&self, ink: &[f32], w: usize, h: usize, split: bool, min_digit: Option<f32>) -> Option<(Option<char>, u32, usize)> {
        let mh = self.marker_height;
        let glyphs = self.marker_glyph_runs(ink, w, h, split, mh)?;
        // The first glyph is the letter when it reads as one at least as well as as a digit (one of
        // the grid's: the heavier 1 fits what an objective icon leaves of an A better than any
        // letter does, and "A4" read "?14"), or when it reads best as 0: a marker number never starts with 0. D is the letter most like a digit
        // (its grid template correlates 0.80 with the 0, more than the B with the 8, 0.77, which was
        // read as a digit before B was harvested from marker labels), and no squad of four or more has
        // been recorded to harvest it from.
        let ((a0, b0), first) = &glyphs[0];
        let first_width = b0 - a0;
        let (lt, ls) = self.classify_at(first, first_width, mh, &self.marker_letters);
        // Compare against digits at `self.height` rows (the top `self.height` rows of `first`) so
        // the grid digits stay usable at the reference and after learning.
        let first_cap = &first[..first_width * self.height];
        let (dt, ds) = self.classify(first_cap, first_width, &self.digits);
        let letter = if glyphs.len() < 2 || ls < MIN_GLYPH_SCORE {
            None
        } else if ls >= ds {
            Some(lt.ch)
        } else if dt.ch == '0' {
            // A letter for sure: the squad letter it is most like (not the O of the grid font).
            let squad: Vec<Glyph> = self.marker_letters.iter().filter(|g| SQUAD_LETTERS.contains(&g.ch)).cloned().collect();
            Some(self.classify_at(first, first_width, mh, &squad).0.ch)
        } else {
            None
        };
        let digit_glyphs = &glyphs[usize::from(letter.is_some())..];
        if digit_glyphs.is_empty() || digit_glyphs.len() > 3 {
            return None;
        }
        let mut digits = String::new();
        for ((a, b), glyph) in digit_glyphs {
            let gw = b - a;
            let (t, score) = if min_digit.is_some() {
                self.classify_at(glyph, gw, mh, &self.marker_digits)
            } else {
                self.classify(&glyph[..gw * self.height], gw, &self.digits)
            };
            if score < min_digit.unwrap_or(MIN_GLYPH_SCORE) {
                return None;
            }
            digits.push(t.ch);
        }
        let number: u32 = digits.parse().ok()?;
        let first_digit_run = digit_glyphs[0].0;
        let first_digit_col = first_digit_run.0;
        let run_span = |(a, b): (usize, usize)| -> (usize, usize) {
            let mut count = 0usize;
            let mut bot = 0usize;
            for y in 0..h {
                if (a..b).any(|x| ink[y * w + x] > INK_PRESENT) {
                    count += 1;
                    bot = y;
                }
            }
            (count, bot)
        };
        let whole_letter = letter.filter(|&c| {
            if !SQUAD_LETTERS.contains(&c) {
                return false;
            }
            let gap = first_digit_col.saturating_sub(*b0);
            let Some((min_w, max_w)) = self.marker_letter_width_range(c) else { return false };
            let (rows0, bot0) = run_span((*a0, *b0));
            let (_, bot1) = run_span(first_digit_run);
            gap <= MAX_LETTER_RUN_GAP
                && first_width + 1 >= min_w
                && first_width <= max_w + 2
                && rows0 >= MIN_WHOLE_LETTER_ROWS
                && bot0 + MAX_BASELINE_SHORT >= bot1
        });
        (number >= 1).then_some((whole_letter, number, first_digit_col))
    }

    /// The glyphs of a marker label's ink box, left to right: width and ink, `height` rows from
    /// the label's top. `None` unless there are 1–4.
    pub(crate) fn marker_glyphs(&self, ink: &[f32], w: usize, h: usize, split: bool) -> Option<Vec<(usize, Vec<f32>)>> {
        self.marker_glyphs_at(ink, w, h, split, self.height)
    }

    /// As `marker_glyphs`, keeping `rows` rows per glyph (padded with 0 past `h` if needed when
    /// `rows > self.height`).
    pub(crate) fn marker_glyphs_at(&self, ink: &[f32], w: usize, h: usize, split: bool, rows: usize) -> Option<Vec<(usize, Vec<f32>)>> {
        Some(self.marker_glyph_runs(ink, w, h, split, rows)?.into_iter().map(|((a, b), g)| (b - a, g)).collect())
    }

    /// As `marker_glyphs_at`, with each glyph's `(start_col, end_col)` run in the `w`×`h` ink box.
    fn marker_glyph_runs(&self, ink: &[f32], w: usize, h: usize, split: bool, rows: usize) -> Option<Vec<((usize, usize), Vec<f32>)>> {
        let col_has = |x: usize| (0..h).any(|y| ink[y * w + x] > INK_PRESENT);
        let mut runs = Vec::new();
        let mut start = None;
        for x in 0..=w {
            let has = x < w && col_has(x);
            match (has, start) {
                (true, None) => start = Some(x),
                (false, Some(a)) => {
                    runs.push((a, x));
                    start = None;
                }
                _ => {}
            }
        }
        // With `split`, glyphs that touch (a label drawn smaller and scaled up to the reference box
        // loses the one-column gap between the letter and a digit) are split at the column with
        // the least ink, at least `MIN_SPLIT_WIDTH` from either end; that column goes to neither.
        let col_rows = |x: usize| (0..h).filter(|&y| ink[y * w + x] > INK_PRESENT).count();
        let mut pieces = Vec::new();
        let mut todo: Vec<(usize, usize)> = runs.into_iter().rev().collect();
        while let Some((a, b)) = todo.pop() {
            if !split || b - a <= MAX_GLYPH_WIDTH || a + MIN_SPLIT_WIDTH >= b - MIN_SPLIT_WIDTH {
                pieces.push((a, b));
                continue;
            }
            let x = (a + MIN_SPLIT_WIDTH..b - MIN_SPLIT_WIDTH).min_by_key(|&x| (col_rows(x), x.abs_diff((a + b) / 2))).expect("a column between");
            todo.push((x + 1, b));
            todo.push((a, x));
        }
        let mut runs = pieces;
        let inked_rows = |&(a, b): &(usize, usize)| (0..h).filter(|&y| (a..b).any(|x| ink[y * w + x] > INK_PRESENT)).count();
        runs.retain(|r| inked_rows(r) >= MIN_GLYPH_ROWS);
        if !(1..=4).contains(&runs.len()) || runs.iter().any(|&(a, b)| b - a > MAX_GLYPH_WIDTH) {
            return None;
        }
        let (first, last) = (runs.first()?.0, runs.last()?.1);
        let top = (0..h).find(|&y| (first..last).any(|x| ink[y * w + x] > INK_PRESENT))?;
        if top + self.height > h {
            return None;
        }
        let glyph = |(a, b): (usize, usize)| -> Vec<f32> {
            (0..rows)
                .flat_map(|y| (a..b).map(move |x| (y, x)))
                .map(|(y, x)| if top + y < h { ink[(top + y) * w + x] } else { 0.0 })
                .collect()
        };
        Some(runs.into_iter().map(|r| (r, glyph(r))).collect())
    }

    /// Whether the labels put the grid's first visible lines at `column` and `row`, read from the
    /// container's middle outwards until `needed` agree or as many disagree; `None` when too few
    /// are readable (the game draws them only in cells large enough).
    pub fn confirms(&self, view: &FrameView, t: &MapTransform, grid: &GridFit, column: i64, row: i64, needed: usize) -> Option<bool> {
        let (dx, dy, bw, bh) = self.grid_box();
        if grid.period < f64::from(bw) {
            return None;
        }
        let centre = (t.left + t.size / 2.0, t.top + t.size / 2.0);
        let count = (t.size / grid.period).ceil() as i64 + 1;
        let mut boxes: Vec<(f64, i64, i64, i32, i32)> = (0..count)
            .flat_map(|k| (0..count).map(move |j| (k, j)))
            .filter_map(|(k, j)| {
                let (x, y) = (grid.first_line.0 + k as f64 * grid.period, grid.first_line.1 + j as f64 * grid.period);
                let (x0, y0) = (x.round() as i32 + dx, y.round() as i32 + dy);
                let inside = f64::from(x0 + bw) < t.left + t.size && f64::from(y0 + bh) < t.top + t.size && view.covers(x0, y0, bw, bh);
                inside.then_some(((x - centre.0).hypot(y - centre.1), k, j, x0, y0))
            })
            .collect();
        boxes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut right, mut wrong) = (0, 0);
        for (_, k, j, x0, y0) in boxes {
            let Some((letters, number)) = self.read_label(view, x0, y0) else { continue };
            if column_index(&letters) == column + k && number == row + j + 1 {
                right += 1;
            } else {
                wrong += 1;
            }
            if right >= needed || wrong >= needed {
                return Some(right > wrong);
            }
        }
        None
    }

    /// Reads every label inside the container and votes for the grid column/row of the first
    /// visible vertical/horizontal line.
    pub fn read(&self, view: &FrameView, t: &MapTransform, grid: &GridFit) -> Option<LabelVote> {
        let (dx, dy, bw, bh) = self.grid_box();
        if self.grid_k != 1.0 && grid.period < f64::from(bw) {
            return None;
        }
        let right = t.left + t.size;
        let bottom = t.top + t.size;
        let mut columns: HashMap<i64, usize> = HashMap::new();
        let mut rows: HashMap<i64, usize> = HashMap::new();
        let mut labels = 0;
        let mut k = 0i64;
        loop {
            let xc = grid.first_line.0 + k as f64 * grid.period;
            let x0 = xc.round() as i32 + dx;
            if f64::from(x0 + bw) >= right {
                break;
            }
            let mut j = 0i64;
            loop {
                let yc = grid.first_line.1 + j as f64 * grid.period;
                let y0 = yc.round() as i32 + dy;
                if f64::from(y0 + bh) >= bottom {
                    break;
                }
                if view.covers(x0, y0, bw, bh)
                    && let Some((letters, number)) = self.read_label(view, x0, y0)
                {
                    labels += 1;
                    *columns.entry(column_index(&letters) - k).or_default() += 1;
                    *rows.entry(number - 1 - j).or_default() += 1;
                }
                j += 1;
            }
            k += 1;
        }
        let (&column, &column_votes) = columns.iter().max_by_key(|e| *e.1)?;
        let (&row, &row_votes) = rows.iter().max_by_key(|e| *e.1)?;
        Some(LabelVote {
            column,
            row,
            column_votes,
            row_votes,
            labels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{LabelReader, column_index};

    /// A marker label's ink set from the glyphs drawn as in marker labels (the grid's for the
    /// letters past K), glyphs one column apart, a row of margin.
    fn label_ink(reader: &LabelReader, text: &str) -> (Vec<f32>, usize, usize) {
        let own = &reader.marker_letters[..reader.marker_letters.len() - reader.letters.len()];
        let glyphs: Vec<_> = text.chars().map(|c| own.iter().rev().chain(&reader.letters).chain(&reader.marker_digits).find(|g| g.ch == c).expect("template")).collect();
        let (h, w) = (reader.height + 2, glyphs.iter().map(|g| g.width + 1).sum::<usize>() + 1);
        let mut ink = vec![0.0; w * h];
        let mut x0 = 1;
        for g in glyphs {
            for y in 0..reader.height {
                for x in 0..g.width {
                    ink[(y + 1) * w + x0 + x] = g.data[y * g.width + x];
                }
            }
            x0 += g.width + 1;
        }
        (ink, w, h)
    }

    /// `classify` scores as the correlation of the two on a blank canvas, at the best shift.
    #[test]
    fn classify_is_the_correlation_on_a_common_canvas() {
        let reader = LabelReader::new();
        let (cw, ch) = (super::MAX_GLYPH_WIDTH + 2, reader.height + 2);
        let place = |g: &super::Glyph, dx: usize, dy: usize| {
            let mut canvas = vec![0.0f32; cw * ch];
            for y in 0..reader.height {
                canvas[(y + dy) * cw + dx..][..g.width].copy_from_slice(&g.data[y * g.width..][..g.width]);
            }
            canvas
        };
        for a in reader.marker_digits.iter().chain(&reader.letters) {
            for b in &reader.marker_letters {
                let shifts = (0..9).map(|k| crate::map::raster::masked_ncc(&place(a, 1, 1), &place(b, k % 3, k / 3), None));
                let best = shifts.fold(f32::MIN, f32::max);
                let (_, score) = reader.classify(&a.data, a.width, std::slice::from_ref(b));
                assert!((score - best).abs() < 1e-4, "{} on {}: {score} against {best}", a.ch, b.ch);
            }
        }
    }

    #[test]
    fn every_squad_letter_reads_as_a_letter() {
        let reader = LabelReader::new();
        for letter in crate::map::targets::LETTERS {
            assert!(super::SQUAD_LETTERS.contains(&letter));
            for number in [1, 3, 7, 10, 12, 46, 108] {
                let (ink, w, h) = label_ink(&reader, &format!("{letter}{number}"));
                let got = reader.read_marker_text(&ink, w, h, false, Some(super::MIN_DIGIT_SCORE)).map(|(l, n, _)| (l, n));
                assert_eq!(got, Some((Some(letter), number)), "{letter}{number}");
            }
        }
        // Past the last member's: cut, not a squad letter.
        let (ink, w, h) = label_ink(&reader, "T4");
        assert_eq!(reader.read_marker_text(&ink, w, h, false, Some(super::MIN_DIGIT_SCORE)).map(|(l, n, _)| (l, n)), Some((None, 4)));
        // A D drawn so like a 0 that the 0 template wins (the worst case: the 0 itself): still the
        // letter D, not the number 12 with no letter.
        let (ink, w, h) = label_ink(&reader, "012");
        assert_eq!(reader.read_marker_text(&ink, w, h, false, Some(super::MIN_DIGIT_SCORE)).map(|(l, n, _)| (l, n)), Some((Some('D'), 12)));
    }

    #[test]
    fn column_letters_are_bijective_base_26() {
        assert_eq!(column_index("A"), 0);
        assert_eq!(column_index("Z"), 25);
        assert_eq!(column_index("AA"), 26);
        assert_eq!(column_index("AC"), 28);
        assert_eq!(column_index("BC"), 54);
    }
}
