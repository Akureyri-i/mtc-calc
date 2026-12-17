//! Target markers: hollow green diamonds, with an "A1"-style label in V1 and V2.
//!
//! Markers are drawn at screen scale: a 29–30 px outline (2 px thick) in V1 and V2, 12 px in V3,
//! pure green. The outline is symmetric, so its pixel centroid is the marker point. The label sits
//! about 11 px right of and 26 px above the centre in the grid-label font, so the grid glyph
//! templates read it from green ink.
//!
//! Objective icons are drawn over markers. When the diamond is hidden or cut but the label
//! shows, the label alone places the marker: its first digit's left edge and its baseline sit at
//! fixed screen offsets from the marked point (measured on complete sightings). The digit is used
//! rather than the letter because an objective icon usually covers the label's left part.
//!
//! The letter tells whose marker it is (one letter per squad member, by joining order). A letter
//! narrower than its template or not right before the first digit (`MAX_LETTER_GAP`), or missing,
//! is cut by an icon and reported as `?`. Letters differ in width (A 9 px, I 2 px), so where the
//! first digit starts depends on the letter: `DIGIT_LEFT` is measured on A labels, `LETTER_SHIFT` is
//! what the others differ by.

use crate::map::geometry::{MapTransform, MapView};
use crate::map::labels::{LEARNED_GLYPH_HEIGHT, LabelReader, MIN_CUT_DIGIT_SCORE, MIN_DIGIT_SCORE, MIN_SPLIT_DIGIT_SCORE};
use crate::map::raster::area_resample;
use crate::view::{FrameView, PixelFormat};

/// Marker green: hue 100–140°, saturation and value well up (measured H≈118°, S≥0.87).
const MIN_SATURATION: f32 = 0.6;
const MIN_VALUE: u8 = 120;
/// Marker and label ink has blue at most red + 1 (55 000 pixels of labelled markers); the fill of
/// a green objective icon, (39, 127, 72), has blue − red = 33 and would join
/// a label or diamond it touches into one icon-sized blob.
const MAX_BLUE_OVER_RED: u8 = 8;
/// Diamond bounding box sides per view (nominal 29–30 px in V1/V2, 12 px in V3).
const FULL_SIZE: (u32, u32) = (25, 33);
const MINI_SIZE: (u32, u32) = (10, 15);
const FULL_NOMINAL: (u32, u32) = (28, 31);
const MINI_NOMINAL: (u32, u32) = (11, 13);
/// In a squad the vehicle icons, the player's own included, are marker green; one turned to fit a
/// diamond's box, a piece of the player's own icon cut off by the arrow, or the thin frame of a
/// helicopter or drone icon must not pass for a marker. Two tests keep them out: how much of its
/// box the outline covers, and whether its middle is empty.
///
/// V1/V2: the outline covers at most this share of its bounding box. Whole and partly covered
/// outlines cover 0.10–0.17 at every display scale recorded (0.20 with another marker's label
/// across it); green vehicle icons 0.38–0.5, the own icon around the arrow 0.31–0.33.
const MAX_FILL_FULL: f32 = 0.25;
/// V3: the 2 px outline of the 12 px diamond covers 0.25–0.4 of its box, as much as the pieces of
/// vehicle icons, so the box test only keeps out filled objective icons.
const MAX_FILL_MINI: f32 = 0.5;
/// The outline is hollow: at most `MAX_CORE_SHARE_*` of its pixels lie in the core of its box,
/// where |dx| / half-width + |dy| / half-height < `CORE` (the outline sits at 0.8–1.0).
/// V1/V2 outlines put up to 0.02 there (0.15 with another marker's label across it); helicopter
/// and drone icons, whose rotor and arm lines cross the middle, 0.31–0.52. V3 outlines up to 0.1,
/// pieces of vehicle icons 0.14–0.45.
const CORE: f64 = 0.55;
const MAX_CORE_SHARE_FULL: f64 = 0.25;
const MAX_CORE_SHARE_MINI: f64 = 0.1;
/// ...and a diamond: at most `MAX_OUTSIDE_SHARE` of its pixels lie outside the diamond through the
/// middles of its box's sides (the same sum above `OUTSIDE`). A ring, what is left of a green ping's
/// disc with an icon over its middle, has four fifths of them there.
const OUTSIDE: f64 = 1.12;
const MAX_OUTSIDE_SHARE: f64 = 0.4;
/// Fewest over most pixels among the four edges of a whole outline: median 0.90, 1st percentile
/// 0.47 over 2042 sightings; Sokolovka's A1 in V2, one edge under objective A's icon, is 0.47.
const MIN_EDGE_BALANCE: f64 = 0.55;
/// The diamond's pixel centroid sits this far from the marked point (frame px). Measured by
/// comparing markers unzoomed with the same markers at 3–5× (where the offset shrinks to a fifth):
/// (−1.1, −0.7) ± 0.2 for the 30 px diamond; the 12 px V3 diamond fits (−0.7, −0.7). Icons are
/// snapped to whole pixels, so single sightings still scatter ±0.5 px around it.
const ICON_OFFSET_FULL: (f64, f64) = (-1.1, -0.7);
const ICON_OFFSET_MINI: (f64, f64) = (-0.7, -0.7);
/// Label box relative to the diamond centre (frame px).
const LABEL_DX: i32 = 5;
const LABEL_DY: i32 = -31;
const LABEL_W: usize = 42;
/// Reaches 14 px above the centre; slivers of the diamond outline are dropped as non-glyphs.
const LABEL_H: usize = 18;
/// Rows added below the label box at another icon scale: at 125 % the label sits up to 2 px lower
/// against the diamond in V2 than in V1, and the box cut it.
const LABEL_SCALED_MARGIN: usize = 3;
/// Green ink strength: value above this on green-hued pixels.
const LABEL_INK_FLOOR: f32 = 90.0;
/// Where the map behind a label is ink-hued itself, glyph ink is this much stronger than its
/// median (glyphs 100-240 green there, their shadow 50-80).
const LABEL_BACKGROUND_MARGIN: f32 = 10.0;
/// Left and top edge of the label's ink box relative to the marked point (frame px), measured on
/// complete labelled sightings in V1 at zoom 1–5 and V2 (`examples/marker_label_offset.rs`):
/// +9.32 ± 0.38, −26.96 ± 0.45.
pub const LABEL_INK_OFFSET: (f64, f64) = (9.32, -26.96);
/// First digit's left edge relative to the marked point (frame px), per digit 1–9, measured on
/// complete sightings (`examples/marker_label_offset.rs`; 7–9 not yet seen, set to the mean).
const DIGIT_LEFT: [f64; 9] = [19.46, 19.43, 19.24, 19.26, 18.91, 19.52, 19.30, 19.30, 19.30];
/// How much further right the first digit starts after each letter A–K than after an A (frame px),
/// on reference labels rendered with the game's font metrics (`tools/vision/make_marker_glyphs.py`);
/// on recorded labels B and C differ by less than 0.5.
const LETTER_SHIFT: [f64; 11] = [0.0, 0.0, -0.5, 0.0, -1.0, -1.0, 0.4, 1.0, -5.6, -4.8, 0.0];
/// Glyph bottom edges (the baseline) relative to the marked point: −15.98 ± 0.2.
const LABEL_BASELINE: f64 = -15.98;
/// Stands for a letter cut by an icon.
pub const CUT_LETTER: char = '?';
/// A label glyph has ink in at least this many rows (slivers of the diamond outline have fewer).
const LABEL_MIN_GLYPH_ROWS: usize = 6;
/// Label glyph blobs: rows and columns.
const GLYPH_ROWS: (usize, usize) = (8, 13);
const GLYPH_COLS: (usize, usize) = (2, 14);
/// Touching glyphs are split no nearer than this to the blob's ends (the narrowest digit, 1, is
/// about five columns).
const SPLIT_COLS: usize = 4;
/// Glyphs of one label: tops within this many px, horizontal gap at most this.
const WORD_TOP_TOLERANCE: usize = 2;
const WORD_MAX_GAP: usize = 5;
/// A label within this (frame px) of where a diamond's label would be belongs to that diamond.
const LABEL_MATCH_PX: f64 = 3.0;
/// A partial diamond within this (frame px) of a label-derived point is that marker.
const PARTIAL_MATCH_PX: f64 = 10.0;

/// One marker seen in one view.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkerSighting {
    /// Continuous frame coordinates of the marked point (diamond centroid, icon offset removed).
    pub frame: (f64, f64),
    /// Normalised map coordinates.
    pub map: (f64, f64),
    /// Label text ("A3") where the view shows and it could be read.
    pub label: Option<String>,
    /// Position measured from the whole outline at nominal size, or from the label when the
    /// outline is hidden or cut (`from_label`).
    pub complete: bool,
    /// Placed by its label (diamond covered by an objective icon or cut).
    pub from_label: bool,
}

/// A marker label as the game draws it at some configuration (to learn templates from): its text,
/// the picture (`width` x `height`, row by row: colour and opacity, the green text and its dark
/// outline) and the marked point in that picture (px).
#[derive(Clone, Debug)]
pub struct DrawnLabel {
    pub text: String,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<[f32; 4]>,
    pub point: (f64, f64),
}

/// The plain map labels are laid on to learn their templates (grass).
const LEARN_GROUND: [f32; 3] = [80.0, 95.0, 60.0];

pub struct MarkerReader {
    glyphs: LabelReader,
    /// V1/V2 sizes and offsets at this configuration's icon scale.
    full: FullGeometry,
    /// The objective icons' size against the reference's.
    objective_scale: f64,
}

/// The V1/V2 marker's sizes and offsets (frame px) at an icon scale `k`: the markers and their
/// labels are drawn at the HUD's scale, the map at the map frame's, so once a frame is mapped to
/// the reference geometry by the map frame, the icons are `k` = HUD scale / map frame scale times
/// their 150 % size (e.g. 0.885 at 125 % and 0.772 at 100 %). At `k` = 1 every value is
/// the constant it comes from. V3's minimap frame scales with the HUD: its markers keep their size.
#[derive(Clone, Copy, Debug)]
struct FullGeometry {
    k: f64,
    size: (u32, u32),
    nominal: (u32, u32),
    icon_offset: (f64, f64),
    label_dx: i32,
    label_dy: i32,
    label_w: usize,
    label_h: usize,
    /// Rows of the reference box the label box is resampled to: `LABEL_H`, and
    /// `LABEL_SCALED_MARGIN` more at another scale.
    ref_h: usize,
    ink_offset: (f64, f64),
    digit_left: [f64; 9],
    baseline: f64,
    glyph_rows: (usize, usize),
    glyph_cols: (usize, usize),
    /// Labels looked for over the whole map at another display configuration (`k` != 1): bilinear
    /// remapping onto the reference container blurs the narrow gap between glyphs, so blobs wider
    /// than `glyph_cols.1` are touching glyphs split no nearer than `split_cols` to their ends
    /// (`split_touching`). At the reference the gap stays, and wide blobs are other things (icons,
    /// outlines). Beside a whole diamond they are its label, and are split at any scale ("K2",
    /// "A46", "A88" touch at the reference).
    split: bool,
    split_cols: usize,
    word_top: usize,
    word_gap: usize,
    label_match: f64,
    partial_match: f64,
    /// Margin (px) left of and above a label's ink to its box.
    ink_margin: i32,
    min_glyph_rows: usize,
    icon_reach: f64,
}

impl FullGeometry {
    fn at(k: f64) -> Self {
        let ref_h = if k == 1.0 { LABEL_H } else { LABEL_H + LABEL_SCALED_MARGIN };
        let i = |v: i32| (f64::from(v) * k).round() as i32;
        let u = |v: usize| ((v as f64) * k).round() as usize;
        let range = |(a, b): (u32, u32)| ((f64::from(a) * k).floor() as u32, (f64::from(b) * k).ceil() as u32);
        Self {
            k,
            size: range(FULL_SIZE),
            nominal: range(FULL_NOMINAL),
            icon_offset: (ICON_OFFSET_FULL.0 * k, ICON_OFFSET_FULL.1 * k),
            label_dx: i(LABEL_DX),
            label_dy: i(LABEL_DY),
            label_w: ((LABEL_W as f64) * k).ceil() as usize,
            label_h: ((ref_h as f64) * k).ceil() as usize,
            ref_h,
            ink_offset: (LABEL_INK_OFFSET.0 * k, LABEL_INK_OFFSET.1 * k),
            digit_left: DIGIT_LEFT.map(|d| d * k),
            baseline: LABEL_BASELINE * k,
            glyph_rows: (u(GLYPH_ROWS.0), u(GLYPH_ROWS.1) + if k == 1.0 { 0 } else { 2 }),
            glyph_cols: (u(GLYPH_COLS.0).max(1), u(GLYPH_COLS.1)),
            split: k != 1.0,
            split_cols: u(SPLIT_COLS).max(2),
            word_top: u(WORD_TOP_TOLERANCE),
            word_gap: u(WORD_MAX_GAP),
            label_match: LABEL_MATCH_PX * k,
            partial_match: PARTIAL_MATCH_PX * k,
            ink_margin: i(4),
            min_glyph_rows: u(LABEL_MIN_GLYPH_ROWS),
            icon_reach: VEHICLE_ICON_REACH * k,
        }
    }
}

impl Default for MarkerReader {
    fn default() -> Self {
        Self::new()
    }
}

/// Minimap spot check (`minimap_spot_clear`): square of this radius (frame px) around the point;
/// at most this many pixels may look like a marker or an icon over it: marker green, white
/// (lowest channel from `SPOT_WHITE`) or strongly coloured (channel spread from `SPOT_SATURATED`;
/// vehicle icons, the player arrow, objective icons). Terrain is dull.
const SPOT_RADIUS: i32 = 8;
const SPOT_MAX_ICON_PIXELS: usize = 2;
const SPOT_WHITE: u8 = 190;
const SPOT_SATURATED: u8 = 90;

/// The glyph box(es) of the ink blob spanning columns `x0..=x1`, rows `y0..=y1` of an `n`-wide ink
/// mask: the blob itself, or, while a piece is wider than `max_cols`, touching glyphs split at
/// the column with the least ink no nearer than `min_cols` to either end (a label drawn smaller
/// than the reference loses the one-column gap between its letter and a digit). The splitting
/// column goes to neither side; each side keeps the rows its own ink spans. Left to right.
fn split_touching(ink: &[bool], n: usize, blob: (usize, usize, usize, usize), max_cols: usize, min_cols: usize) -> Vec<(usize, usize, usize, usize)> {
    let mut out = Vec::new();
    let mut todo = vec![blob];
    while let Some((x0, y0, x1, y1)) = todo.pop() {
        if x1 - x0 < max_cols || x1 - x0 < 2 * min_cols {
            out.push((x0, y0, x1, y1));
            continue;
        }
        let column = |x: usize| (y0..=y1).filter(|&y| ink[y * n + x]).count();
        let cut = (x0 + min_cols..=x1 - min_cols).min_by_key(|&x| (column(x), x.abs_diff((x0 + x1) / 2))).expect("a column between");
        for (a, b) in [(x0, cut - 1), (cut + 1, x1)] {
            let rows: Vec<usize> = (y0..=y1).filter(|&y| (a..=b).any(|x| ink[y * n + x])).collect();
            if let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) {
                todo.push((a, top, b, bottom));
            }
        }
    }
    out.sort_unstable();
    out
}

/// Whether the minimap shows plain map around `map`: nothing there that could be a marker or hide
/// one. A target missing from a plain spot is gone; a covered spot says nothing.
pub fn minimap_spot_clear(view: &FrameView, t: &MapTransform, map: (f64, f64)) -> bool {
    let (fx, fy) = t.to_frame(map.0, map.1);
    let (cx, cy) = (fx.floor() as i32, fy.floor() as i32);
    let side = 2 * SPOT_RADIUS + 1;
    if !view.covers(cx - SPOT_RADIUS, cy - SPOT_RADIUS, side, side) {
        return false;
    }
    let icon_like = (cy - SPOT_RADIUS..=cy + SPOT_RADIUS)
        .flat_map(|y| (cx - SPOT_RADIUS..=cx + SPOT_RADIUS).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let p = view.px(x, y);
            let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
            is_marker_green(p) || lo >= SPOT_WHITE || hi - lo >= SPOT_SATURATED
        })
        .count();
    icon_like <= SPOT_MAX_ICON_PIXELS
}

/// Whether the minimap spot around `map` shows no marker green: used to confirm an explicit
/// deletion over bright snow or saturated terrain where plain ground fails `minimap_spot_clear`.
pub fn minimap_spot_no_green(view: &FrameView, t: &MapTransform, map: (f64, f64)) -> bool {
    let (fx, fy) = t.to_frame(map.0, map.1);
    let (cx, cy) = (fx.floor() as i32, fy.floor() as i32);
    let side = 2 * SPOT_RADIUS + 1;
    if !view.covers(cx - SPOT_RADIUS, cy - SPOT_RADIUS, side, side) {
        return false;
    }
    let green = (cy - SPOT_RADIUS..=cy + SPOT_RADIUS)
        .flat_map(|y| (cx - SPOT_RADIUS..=cx + SPOT_RADIUS).map(move |x| (x, y)))
        .filter(|&(x, y)| is_marker_green(view.px(x, y)))
        .count();
    green <= SPOT_MAX_ICON_PIXELS
}

/// Marker green test.
#[inline]
fn is_marker_green(p: [u8; 3]) -> bool {
    let [r, g, b] = p;
    if g < MIN_VALUE || g <= r || g <= b || b > r.saturating_add(MAX_BLUE_OVER_RED) {
        return false;
    }
    let min = r.min(b);
    f32::from(g - min) / f32::from(g) >= MIN_SATURATION
}

impl MarkerReader {
    pub fn new() -> Self {
        Self::with_icon_scale(1.0)
    }

    /// `icon_scale`: V1/V2 icons against their 150 % size in the reference geometry (see
    /// `FullGeometry`), measured per configuration in development.
    pub fn with_icon_scale(icon_scale: f64) -> Self {
        Self { glyphs: LabelReader::new(), full: FullGeometry::at(icon_scale), objective_scale: 1.0 }
    }

    /// With the objective icons drawn `scale` times their reference size
    /// (`objectives::objective_icon_scale`): a label that near one may have a digit cut by it.
    pub fn with_objective_scale(mut self, scale: f64) -> Self {
        self.objective_scale = scale;
        self
    }

    /// Takes the label templates from labels drawn as the game draws them at the configuration
    /// `placement` is for: laid on plain map where V1 shows them, resampled onto the reference
    /// container as frames are, and cut into glyphs as labels are read. A label whose glyphs do not
    /// come out one per character teaches nothing. Returns the templates kept.
    pub fn learn_labels(&mut self, placement: &crate::layout::Placement, labels: &[DrawnLabel]) -> usize {
        self.learn_labels_for(placement, MapView::Full, labels)
    }

    /// As `learn_labels`, for a given map view (`Full` or `Scope`): batches across the view's
    /// container when `labels` does not fit in one pass.
    pub fn learn_labels_for(&mut self, placement: &crate::layout::Placement, view: MapView, labels: &[DrawnLabel]) -> usize {
        if labels.is_empty() {
            return 0;
        }
        let (cx, cy, side) = placement.map_container(view);
        let (ox, oy) = placement.origin;
        let (pitch_x, pitch_y) = labels.iter().fold((0, 0), |(w, h), l| (w.max(l.width + 4), h.max(l.height + 4)));
        let (left, top) = ((ox as f64 + cx).ceil() as usize + 2, (oy as f64 + cy).ceil() as usize + 2);
        let avail_w = (side as usize).saturating_sub(4);
        let avail_h = (side as usize).saturating_sub(4);
        let per_row = (avail_w / pitch_x.max(1)).max(1);
        let max_rows = (avail_h / pitch_y.max(1)).max(1);
        let batch_cap = (per_row * max_rows).max(1);
        let rect = view.frame_rect(crate::layout::Placement::VIRTUAL_ORIGIN);
        let similarity = placement.map_similarity(view);
        let (vx, vy) = crate::layout::Placement::VIRTUAL_ORIGIN;
        let (fw, fh) = ((ox as f64 + cx + side).ceil() as u32 + 2, (oy as f64 + cy + side).ceil() as u32 + 2);
        let (sx, sy, sw, sh) = placement.map_source(view, rect, (fw, fh));
        if sw <= 0 || sh <= 0 {
            return 0;
        }
        let (sw_u, sh_u) = (sw as usize, sh as usize);
        let mut frame = vec![0u8; sw_u * sh_u * 3];
        let mut shapes = Vec::new();
        for batch in labels.chunks(batch_cap) {
            for px in frame.chunks_exact_mut(3) {
                px[0] = LEARN_GROUND[0] as u8;
                px[1] = LEARN_GROUND[1] as u8;
                px[2] = LEARN_GROUND[2] as u8;
            }
            let mut points = Vec::with_capacity(batch.len());
            for (i, label) in batch.iter().enumerate() {
                let (x0, y0) = (left + (i % per_row) * pitch_x, top + (i / per_row) * pitch_y);
                let (lx0, ly0) = (x0 as i32 - sx, y0 as i32 - sy);
                if lx0 < 0 || ly0 < 0 || (lx0 as usize) + label.width > sw_u || (ly0 as usize) + label.height > sh_u {
                    continue;
                }
                let (lx0, ly0) = (lx0 as usize, ly0 as usize);
                for y in 0..label.height {
                    for x in 0..label.width {
                        let [r, g, b, a] = label.rgba[y * label.width + x];
                        let a = a.clamp(0.0, 1.0);
                        let p = &mut frame[((ly0 + y) * sw_u + lx0 + x) * 3..][..3];
                        for (c, (&ink, &ground)) in p.iter_mut().zip([r, g, b].iter().zip(&LEARN_GROUND)) {
                            *c = (ink * a + ground * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
                points.push((x0 as f64 + label.point.0, y0 as f64 + label.point.1));
            }
            let source = FrameView { data: &frame, format: PixelFormat::Rgb, origin: (sx, sy), width: sw as u32, height: sh as u32, stride: sw_u * 3 };
            let remapped = placement.map_remap(view, &source, rect);
            for (label, &(px, py)) in batch.iter().zip(&points) {
                let (rx, ry) = similarity.to_reference((px - f64::from(ox), py - f64::from(oy)));
                let Some(glyphs) = self.label_glyphs_at(&remapped.view(), (rx + f64::from(vx), ry + f64::from(vy)), LEARNED_GLYPH_HEIGHT) else { continue };
                if glyphs.len() == label.text.chars().count() {
                    shapes.extend(label.text.chars().zip(glyphs).map(|(ch, (w, data))| (ch, w, data)));
                }
            }
        }
        self.glyphs.learn_marker_glyphs(shapes)
    }

    /// All markers inside the transform's container.
    pub fn read(&self, view: &FrameView, t: &MapTransform) -> Vec<MarkerSighting> {
        self.read_among(view, t, &[])
    }

    /// As `read`, with the objective icons drawn at `icons` (frame px centres): a label beside one may
    /// have a digit cut by it.
    pub fn read_among(&self, view: &FrameView, t: &MapTransform, icons: &[(f64, f64)]) -> Vec<MarkerSighting> {
        let mut out = self.read_diamonds(view, t);
        if t.view != MapView::Mini {
            self.place_by_labels(view, t, icons, &mut out);
        }
        out
    }

    /// The markers whose diamond shows, without placing hidden ones by their labels: the cheaper
    /// pass for following a moving V1 (median 3.4 ms against 11.4 ms for `read` on a recorded V1
    /// session).
    pub fn read_diamonds(&self, view: &FrameView, t: &MapTransform) -> Vec<MarkerSighting> {
        let x0 = t.left.floor() as i32;
        let y0 = t.top.floor() as i32;
        let n = t.size.ceil() as i32;
        if !view.covers(x0, y0, n, n) {
            return Vec::new();
        }
        let (w, h) = (n as usize, n as usize);
        let mut green = vec![false; w * h];
        for (y, row) in green.chunks_exact_mut(w).enumerate() {
            view.row(x0, y0 + y as i32, w, |x, p| row[x] = is_marker_green(p));
        }
        let (size, nominal, max_fill, max_core) = match t.view {
            MapView::Mini => (MINI_SIZE, MINI_NOMINAL, MAX_FILL_MINI, MAX_CORE_SHARE_MINI),
            MapView::Full | MapView::Scope => (self.full.size, self.full.nominal, MAX_FILL_FULL, MAX_CORE_SHARE_FULL),
        };
        let mut seen = vec![false; w * h];
        let mut stack = Vec::new();
        let mut out = Vec::new();
        for start in 0..w * h {
            if !green[start] || seen[start] {
                continue;
            }
            // 8-connected component.
            let (mut count, mut sx, mut sy) = (0u32, 0u64, 0u64);
            let mut pixels: Vec<(usize, usize)> = Vec::new();
            let (mut minx, mut miny, mut maxx, mut maxy) = (usize::MAX, usize::MAX, 0, 0);
            seen[start] = true;
            stack.push(start);
            while let Some(i) = stack.pop() {
                let (x, y) = (i % w, i / w);
                pixels.push((x, y));
                count += 1;
                sx += x as u64;
                sy += y as u64;
                minx = minx.min(x);
                maxx = maxx.max(x);
                miny = miny.min(y);
                maxy = maxy.max(y);
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                            continue;
                        }
                        let j = ny as usize * w + nx as usize;
                        if green[j] && !seen[j] {
                            seen[j] = true;
                            stack.push(j);
                        }
                    }
                }
            }
            let (bw, bh) = ((maxx - minx + 1) as u32, (maxy - miny + 1) as u32);
            let in_range = |v: u32, r: (u32, u32)| v >= r.0 && v <= r.1;
            if !in_range(bw, size) || !in_range(bh, size) || count as f32 > max_fill * (bw * bh) as f32 {
                continue;
            }
            let (hw, hh) = (f64::from(bw) / 2.0, f64::from(bh) / 2.0);
            let (mut core, mut outside) = (0u32, 0u32);
            for &(x, y) in &pixels {
                let d = ((x - minx) as f64 + 0.5 - hw).abs() / hw + ((y - miny) as f64 + 0.5 - hh).abs() / hh;
                core += u32::from(d < CORE);
                outside += u32::from(d > OUTSIDE);
            }
            if f64::from(core) > max_core * f64::from(count) || f64::from(outside) > MAX_OUTSIDE_SHARE * f64::from(count) {
                continue;
            }
            let touches_edge = minx == 0 || miny == 0 || maxx == w - 1 || maxy == h - 1;
            let full_box = in_range(bw, nominal) && in_range(bh, nominal) && !touches_edge;
            let pixel_mean = (sx as f64 / f64::from(count), sy as f64 / f64::from(count));
            // An outline whose box is whole but one edge is short is partly covered (an icon over
            // one side): the pixel mean shifts away from the cover, the edge lines do not. Such a
            // sighting places the marker from its edges and only refreshes a target.
            let (mean, complete) = match t.view {
                MapView::Full | MapView::Scope if full_box => match edge_centre(&pixels, (minx, miny, maxx, maxy)) {
                    Some((centre, balance)) if balance < MIN_EDGE_BALANCE => (centre, false),
                    _ => (pixel_mean, true),
                },
                _ => (pixel_mean, full_box),
            };
            let centroid = (f64::from(x0) + mean.0 + 0.5, f64::from(y0) + mean.1 + 0.5);
            let (offset, label) = match t.view {
                MapView::Mini => (ICON_OFFSET_MINI, None),
                MapView::Full | MapView::Scope => (self.full.icon_offset, self.read_label(view, centroid, x0 + n)),
            };
            let frame = (centroid.0 - offset.0, centroid.1 - offset.1);
            out.push(MarkerSighting {
                frame,
                map: t.to_map(frame.0, frame.1),
                label,
                complete,
                from_label: false,
            });
        }
        out
    }

    /// Labels whose diamond is not seen whole: the label places the marker.
    fn place_by_labels(&self, view: &FrameView, t: &MapTransform, icons: &[(f64, f64)], out: &mut Vec<MarkerSighting>) {
        let g = &self.full;
        let x0 = t.left.floor() as i32;
        let y0 = t.top.floor() as i32;
        let n = t.size.ceil() as usize;
        if n == 0 || !view.covers(x0, y0, n as i32, n as i32) {
            return;
        }
        let mut ink = vec![false; n * n];
        for (y, row) in ink.chunks_exact_mut(n).enumerate() {
            view.row(x0, y0 + y as i32, n, |x, p| row[x] = is_label_ink(p));
        }
        // Glyph-sized ink blobs: (min x, min y, max x, max y) in container px.
        let mut seen = vec![false; n * n];
        let mut glyphs = Vec::new();
        let mut stack = Vec::new();
        for start in 0..n * n {
            if !ink[start] || seen[start] {
                continue;
            }
            seen[start] = true;
            stack.push(start);
            let (mut gx0, mut gy0, mut gx1, mut gy1) = (usize::MAX, usize::MAX, 0, 0);
            while let Some(i) = stack.pop() {
                let (x, y) = (i % n, i / n);
                (gx0, gy0, gx1, gy1) = (gx0.min(x), gy0.min(y), gx1.max(x), gy1.max(y));
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if nx >= 0 && ny >= 0 && (nx as usize) < n && (ny as usize) < n {
                            let j = ny as usize * n + nx as usize;
                            if ink[j] && !seen[j] {
                                seen[j] = true;
                                stack.push(j);
                            }
                        }
                    }
                }
            }
            for (gx0, gy0, gx1, gy1) in split_touching(&ink, n, (gx0, gy0, gx1, gy1), if g.split { g.glyph_cols.1 } else { usize::MAX }, g.split_cols) {
                let (rows, cols) = (gy1 - gy0 + 1, gx1 - gx0 + 1);
                if (g.glyph_rows.0..=g.glyph_rows.1).contains(&rows) && (g.glyph_cols.0..=g.glyph_cols.1).contains(&cols) {
                    glyphs.push((gx0, gy0, gx1, gy1));
                }
            }
        }
        // Words: glyphs left to right with aligned tops and small gaps.
        glyphs.sort_unstable();
        let mut used = vec![false; glyphs.len()];
        for i in 0..glyphs.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            let mut word = vec![glyphs[i]];
            loop {
                let last = *word.last().expect("word");
                let next = (0..glyphs.len()).find(|&j| {
                    !used[j] && glyphs[j].1.abs_diff(last.1) <= g.word_top + 1 && glyphs[j].0 > last.2 && glyphs[j].0 - last.2 <= g.word_gap + 1
                });
                let Some(j) = next else { break };
                used[j] = true;
                word.push(glyphs[j]);
            }
            let ink_left = f64::from(x0) + word[0].0 as f64;
            let ink_top = f64::from(y0) + word.iter().map(|g| g.1).min().expect("word") as f64;
            // Only the word's columns: a neighbouring diamond can reach into the label box.
            let ink_right = x0 + word.last().expect("word").2 as i32 + 1;
            // A word starting at the container's left edge may have lost its first characters.
            if word[0].0 == 0 {
                continue;
            }
            let ink_bottom = f64::from(y0) + word.iter().map(|g| g.3 + 1).max().expect("word") as f64;
            let beside = icons.iter().any(|&(cx, cy)| {
                let (dx, dy) = ((ink_left - cx).max(cx - f64::from(ink_right)).max(0.0), (ink_top - cy).max(cy - ink_bottom).max(0.0));
                dx + dy <= OBJECTIVE_ICON_REACH * self.objective_scale
            });
            let min_digit = if beside { MIN_CUT_DIGIT_SCORE } else { MIN_DIGIT_SCORE };
            let box_at = (ink_left as i32 - g.ink_margin, ink_top as i32 - g.ink_margin);
            let Some((label, first_digit_col)) = self.read_label_at(view, box_at, Some(ink_right), x0 + n as i32, (g.split, min_digit)) else { continue };
            let digits = label.len() - 1;
            if label[1..].parse::<u32>().is_err() {
                continue;
            }
            let first = label.as_bytes()[1] - b'0';
            let expected_glyphs = digits + usize::from(!label.starts_with(CUT_LETTER));
            let (digit_left, baseline) = if word.len() >= digits && (g.k == 1.0 || word.len() == expected_glyphs) {
                let digit = word[word.len() - digits];
                (f64::from(x0) + digit.0 as f64, f64::from(y0) + (digit.3 + 1) as f64)
            } else {
                (f64::from(box_at.0) + first_digit_col as f64 * g.k, ink_bottom)
            };
            // A cut letter is an unknown one, most often the player's own A.
            let shift = LETTER_SHIFT.get(usize::from(label.as_bytes()[0].wrapping_sub(b'A'))).map_or(0.0, |s| s * g.k);
            let point = (digit_left - g.digit_left[usize::from(first.max(1)) - 1] - shift, baseline - g.baseline);
            // Already explained by a whole diamond.
            if out.iter().any(|m| m.complete && !m.from_label && (m.frame.0 - point.0).hypot(m.frame.1 - point.1) <= g.label_match) {
                continue;
            }
            let sighting = MarkerSighting {
                frame: point,
                map: t.to_map(point.0, point.1),
                label: Some(label),
                complete: true,
                from_label: true,
            };
            // A cut or partly covered diamond of the same marker gives way to the label position.
            match out.iter().position(|m| !m.complete && (m.frame.0 - point.0).hypot(m.frame.1 - point.1) <= g.partial_match) {
                Some(k) => out[k] = sighting,
                None => out.push(sighting),
            }
        }
    }

    /// The label above-right of a diamond centred at `centre`; `edge`: the container's right edge
    /// (frame x, exclusive).
    fn read_label(&self, view: &FrameView, centre: (f64, f64), edge: i32) -> Option<String> {
        let at = (centre.0.floor() as i32 + self.full.label_dx, centre.1.floor() as i32 + self.full.label_dy);
        let read = |split, min_digit| self.read_label_at(view, at, None, edge, (split, min_digit)).map(|(l, _)| l);
        read(self.full.split, MIN_CUT_DIGIT_SCORE).or_else(|| if !self.full.split { read(true, MIN_SPLIT_DIGIT_SCORE) } else { None })
    }

    /// The label in the label box whose top-left corner is `(bx, by)`, with the first digit's left
    /// column in the reference ink box. Ink right of `word_right` (frame x, exclusive) is ignored;
    /// a label that reaches the container's right edge `edge` is cut there and not read. Touching
    /// glyphs split or not and the digits' bar: see `LabelReader::read_marker_text`.
    fn read_label_at(&self, view: &FrameView, at: (i32, i32), word_right: Option<i32>, edge: i32, (split, min_digit): (bool, f32)) -> Option<(String, usize)> {
        let ink = self.label_ink(view, at, word_right, edge)?;
        let (letter, number, digit_col) = self.glyphs.read_marker_text(&ink, LABEL_W, self.full.ref_h, split, (self.full.k == 1.0 || self.glyphs.learned()).then_some(min_digit))?;
        Some((format!("{}{number}", letter.unwrap_or(CUT_LETTER)), digit_col))
    }

    /// The glyphs (width, ink rows) of the label of a marker at `point` (the marked point, frame
    /// px): to harvest letter templates (`examples/harvest_marker_letters.rs`).
    pub fn label_glyphs(&self, view: &FrameView, point: (f64, f64)) -> Option<Vec<(usize, Vec<f32>)>> {
        let centre = (point.0 + self.full.icon_offset.0, point.1 + self.full.icon_offset.1);
        let ink = self.label_ink(view, (centre.0.floor() as i32 + self.full.label_dx, centre.1.floor() as i32 + self.full.label_dy), None, i32::MAX)?;
        self.glyphs.marker_glyphs(&ink, LABEL_W, self.full.ref_h, self.full.split)
    }

    /// As `label_glyphs`, keeping `rows` rows per glyph (`learn_labels_for`).
    fn label_glyphs_at(&self, view: &FrameView, point: (f64, f64), rows: usize) -> Option<Vec<(usize, Vec<f32>)>> {
        let centre = (point.0 + self.full.icon_offset.0, point.1 + self.full.icon_offset.1);
        let ink = self.label_ink(view, (centre.0.floor() as i32 + self.full.label_dx, centre.1.floor() as i32 + self.full.label_dy), None, i32::MAX)?;
        self.glyphs.marker_glyphs_at(&ink, LABEL_W, self.full.ref_h, self.full.split, rows)
    }

    /// Label ink strength in the label box whose top-left corner is `(bx, by)`, resampled to the
    /// reference box (`LABEL_W` x `LABEL_H`) for the glyph reader when the icon scale is not 1;
    /// see `read_label_at`.
    fn label_ink(&self, view: &FrameView, (bx, by): (i32, i32), word_right: Option<i32>, edge: i32) -> Option<Vec<f32>> {
        let (lw, lh) = (self.full.label_w, self.full.label_h);
        if !view.covers(bx, by, lw as i32, lh as i32) {
            return None;
        }
        let mut ink = vec![0.0f32; lw * lh];
        let right = word_right.map_or(edge, |r| r.min(edge));
        let columns = usize::try_from(right - bx).unwrap_or(0).min(lw);
        for y in 0..lh {
            for x in 0..columns {
                ink[y * lw + x] = label_ink_strength(view.px(bx + x as i32, by + y as i32));
            }
        }
        if right == edge && columns < lw && columns > 0 && (0..lh).any(|y| ink[y * lw + columns - 1] > 0.0) {
            return None;
        }
        if self.full.k == 1.0 {
            return Some(ink);
        }
        // The box at the icon scale is rounded up from `k` times the reference box; its first `k`
        // x reference columns and rows map onto the reference box.
        let at = |x: i32, y: i32| if x >= 0 && y >= 0 && (x as usize) < lw && (y as usize) < lh { ink[y as usize * lw + x as usize] } else { 0.0 };
        let span = (LABEL_W as f64 * self.full.k, self.full.ref_h as f64 * self.full.k);
        Some(area_resample(at, (0.0, 0.0), span, (LABEL_W, self.full.ref_h)).data)
    }

    /// Whether `sighting`, placed by its label alone, has that label on the vehicle icon centred at
    /// `icon` (the player's, under the arrow's pivot): in a squad the own icon is green like the
    /// markers, the arrow over it splits it, and a glyph-sized piece read as a label "?1" that
    /// followed the arrow at every zoom (seen on Rohkstov). A diamond in view keeps its sighting.
    pub fn label_on_icon(&self, sighting: &MarkerSighting, icon: (f64, f64)) -> bool {
        if !sighting.from_label {
            return false;
        }
        let g = &self.full;
        let (px, py) = sighting.frame;
        // The label's ink box: from its left and top edges to the widest label ("C12") and the baseline.
        let (left, top) = (px + g.ink_offset.0, py + g.ink_offset.1);
        let (right, bottom) = (px + g.digit_left[0] + 2.0 * 7.0 * g.k, py + g.baseline);
        let dx = (left - icon.0).max(icon.0 - right).max(0.0);
        let dy = (top - icon.1).max(icon.1 - bottom).max(0.0);
        dx.hypot(dy) <= g.icon_reach
    }

    /// Glyph boxes (x, y, w, h, frame px), left to right, of the label of the marker at `centre`
    /// (centroid of a whole diamond): ink blobs at least `min_glyph_rows` tall, so slivers of the
    /// diamond outline are left out.
    pub fn label_glyph_boxes(&self, view: &FrameView, centre: (f64, f64)) -> Vec<(i32, i32, i32, i32)> {
        let g = &self.full;
        let (lw, lh) = (g.label_w, g.label_h);
        let bx = centre.0.floor() as i32 + g.label_dx;
        let by = centre.1.floor() as i32 + g.label_dy;
        if !view.covers(bx, by, lw as i32, lh as i32) {
            return Vec::new();
        }
        let strength: Vec<f32> = (0..lw * lh).map(|i| label_ink_strength(view.px(bx + (i % lw) as i32, by + (i / lw) as i32))).collect();
        // On a map green and bright enough to pass for faint ink (olive grass at green 88-99),
        // most of the box is ink-hued: then ink is only what stands out from that background.
        let hued = strength.iter().filter(|&&s| s > 0.0).count();
        let floor = if 2 * hued > strength.len() {
            let mut sorted = strength.clone();
            sorted.sort_unstable_by(f32::total_cmp);
            sorted[sorted.len() / 2] + LABEL_BACKGROUND_MARGIN
        } else {
            0.0
        };
        let ink: Vec<bool> = strength.iter().map(|&s| s > floor).collect();
        let mut seen = vec![false; ink.len()];
        let mut boxes = Vec::new();
        let mut stack = Vec::new();
        for start in 0..ink.len() {
            if !ink[start] || seen[start] {
                continue;
            }
            seen[start] = true;
            stack.push(start);
            let (mut cx0, mut cy0, mut cx1, mut cy1) = (usize::MAX, usize::MAX, 0, 0);
            while let Some(i) = stack.pop() {
                let (x, y) = (i % lw, i / lw);
                (cx0, cy0, cx1, cy1) = (cx0.min(x), cy0.min(y), cx1.max(x), cy1.max(y));
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if nx >= 0 && ny >= 0 && (nx as usize) < lw && (ny as usize) < lh {
                            let j = ny as usize * lw + nx as usize;
                            if ink[j] && !seen[j] {
                                seen[j] = true;
                                stack.push(j);
                            }
                        }
                    }
                }
            }
            for (cx0, cy0, cx1, cy1) in split_touching(&ink, lw, (cx0, cy0, cx1, cy1), g.glyph_cols.1.saturating_sub(1), g.split_cols) {
                if cy1 - cy0 + 1 >= g.min_glyph_rows {
                    boxes.push((bx + cx0 as i32, by + cy0 as i32, (cx1 - cx0 + 1) as i32, (cy1 - cy0 + 1) as i32));
                }
            }
        }
        boxes.sort_unstable();
        boxes
    }

    /// Bounding box (x, y, w, h, frame px) of all label glyphs of the marker at `centre`.
    pub fn label_ink_box(&self, view: &FrameView, centre: (f64, f64)) -> Option<(i32, i32, i32, i32)> {
        let boxes = self.label_glyph_boxes(view, centre);
        let x0 = boxes.iter().map(|b| b.0).min()?;
        let y0 = boxes.iter().map(|b| b.1).min()?;
        let x1 = boxes.iter().map(|b| b.0 + b.2).max()?;
        let y1 = boxes.iter().map(|b| b.1 + b.3).max()?;
        Some((x0, y0, x1 - x0, y1 - y0))
    }
}

/// How far an objective icon reaches from its centre (|dx| + |dy|, frame px at the
/// reference): its 41 px diamond and a ring that can be around it.
const OBJECTIVE_ICON_REACH: f64 = 26.0;

/// Farthest a vehicle icon reaches from its centre (frame px, any heading): the icon is ~22 × 33 px
/// drawn at screen size.
pub const VEHICLE_ICON_REACH: f64 = 20.0;

/// Centre of a diamond outline (container px, pixel indices) from its edge lines, and the edges'
/// balance (fewest over most pixels): pixels on the upper-right and lower-left edges each share
/// one x − y, those on the upper-left and lower-right edges one x + y; the centre lies midway
/// between each pair, whatever part of an edge is missing. Pixels within `CORNER_PX` of the box's
/// middle lines (the corners) are left out. `None` when an edge has too few pixels.
fn edge_centre(pixels: &[(usize, usize)], (minx, miny, maxx, maxy): (usize, usize, usize, usize)) -> Option<((f64, f64), f64)> {
    const CORNER_PX: f64 = 3.0;
    const MIN_EDGE_PIXELS: usize = 4;
    let (cx, cy) = ((minx + maxx) as f64 / 2.0, (miny + maxy) as f64 / 2.0);
    // Upper-right, lower-left (x − y); upper-left, lower-right (x + y).
    let mut edges: [Vec<f64>; 4] = Default::default();
    for &(x, y) in pixels {
        let (x, y) = (x as f64, y as f64);
        let (dx, dy) = (x - cx, y - cy);
        if dx.abs() < CORNER_PX || dy.abs() < CORNER_PX {
            continue;
        }
        let k = match (dx > 0.0, dy > 0.0) {
            (true, false) => 0,
            (false, true) => 1,
            (false, false) => 2,
            (true, true) => 3,
        };
        edges[k].push(if k < 2 { x - y } else { x + y });
    }
    if edges.iter().any(|e| e.len() < MIN_EDGE_PIXELS) {
        return None;
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let d = (mean(&edges[0]) + mean(&edges[1])) / 2.0;
    let s = (mean(&edges[2]) + mean(&edges[3])) / 2.0;
    let counts = edges.iter().map(Vec::len);
    let balance = counts.clone().min().unwrap_or(0) as f64 / counts.max().unwrap_or(1) as f64;
    Some((((s + d) / 2.0, (s - d) / 2.0), balance))
}

/// Label ink strength: green above the floor on green-hued, saturated pixels, 0 elsewhere.
#[inline]
fn label_ink_strength(p: [u8; 3]) -> f32 {
    let [r, g, b] = p;
    if f32::from(g) > LABEL_INK_FLOOR && g > r && g > b && b <= r.saturating_add(MAX_BLUE_OVER_RED) && f32::from(g - r.min(b)) / f32::from(g) >= 0.4 {
        f32::from(g) - LABEL_INK_FLOOR
    } else {
        0.0
    }
}

/// Label ink test (green-hued, saturated, value above the floor).
#[inline]
fn is_label_ink(p: [u8; 3]) -> bool {
    label_ink_strength(p) > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two glyphs joined by one row of ink (a letter and a digit scaled up) come apart at the
    /// thinnest column; a glyph of normal width stays whole.
    #[test]
    fn touching_glyphs_split_at_the_thinnest_column() {
        let (n, h) = (16usize, 8usize);
        let mut ink = vec![false; n * h];
        for y in 0..h {
            for x in [0, 1, 5, 6, 9, 10, 14] {
                ink[y * n + x] = true;
            }
        }
        for x in 0..=14 {
            ink[(h - 1) * n + x] = true;
        }
        let pieces = super::split_touching(&ink, n, (0, 0, 14, h - 1), 9, 3);
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        assert!(pieces[0].2 < pieces[1].0);
        assert_eq!(super::split_touching(&ink, n, (0, 0, 6, h - 1), 9, 3), vec![(0, 0, 6, h - 1)]);
    }

    /// The markers `read_diamonds` finds in a frame holding, inside `view`'s container, a hollow
    /// diamond of half-diagonal `r` (2 px outline) and a solid green rectangle `half` turned 45°
    /// beside it (a squad's vehicle icon, or a piece of one): the diamond's centre only.
    fn diamond_and_icon(view: MapView, r: f64, half: (f64, f64)) -> (Vec<MarkerSighting>, (f64, f64)) {
        let (w, h) = (2560u32, 1368u32);
        let t = MapTransform::fixed(view, (0, 34));
        let mut data = vec![90u8; (w * h * 3) as usize];
        let diamond = (t.left + 100.0, t.top + 100.0);
        let icon = (t.left + 200.0, t.top + 100.0);
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let thickness = 2.0 / s;
        for y in 0..h {
            for x in 0..w {
                let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let d = (px - diamond.0).abs() + (py - diamond.1).abs();
                let (dx, dy) = (px - icon.0, py - icon.1);
                let (u, v) = ((dx + dy) * s, (dy - dx) * s);
                if (r - thickness..=r).contains(&d) || (u.abs() <= half.0 && v.abs() <= half.1) {
                    let i = ((y * w + x) * 3) as usize;
                    data[i..i + 3].copy_from_slice(&[8, 214, 7]);
                }
            }
        }
        (MarkerReader::new().read_diamonds(&FrameView::rgb(&data, w, h), &t), diamond)
    }

    /// A hollow diamond is a marker; a solid green icon that fits the same box is not: a 30 px
    /// diamond in V1 beside a 16 × 26 icon, a 12 px one in V3 beside a 5 × 9 piece.
    #[test]
    fn a_solid_green_icon_is_not_a_marker() {
        for (view, r, half) in [(MapView::Full, 15.0, (8.0, 13.0)), (MapView::Mini, 6.0, (2.5, 4.5))] {
            let (found, diamond) = diamond_and_icon(view, r, half);
            assert_eq!(found.len(), 1, "{view:?}: {found:?}");
            assert!((found[0].frame.0 - diamond.0).abs() < 3.0 && (found[0].frame.1 - diamond.1).abs() < 3.0, "{view:?}: {found:?}");
        }
    }

    /// A green ring as large as a marker's diamond (a ping's disc with an icon over its middle) is
    /// not a marker.
    #[test]
    fn a_ring_is_not_a_marker() {
        for (view, r) in [(MapView::Full, 15.0), (MapView::Mini, 6.0)] {
            let t = MapTransform::fixed(view, (0, 34));
            let (w, h) = (2560u32, 1368u32);
            let mut data = vec![90u8; (w * h * 3) as usize];
            let centre = (t.left + 100.0, t.top + 100.0);
            for y in 0..h {
                for x in 0..w {
                    let d = (f64::from(x) + 0.5 - centre.0).hypot(f64::from(y) + 0.5 - centre.1);
                    if (r - 2.0..=r).contains(&d) {
                        let i = ((y * w + x) * 3) as usize;
                        data[i..i + 3].copy_from_slice(&[0, 255, 0]);
                    }
                }
            }
            let found = MarkerReader::new().read_diamonds(&FrameView::rgb(&data, w, h), &t);
            assert!(found.is_empty(), "{view:?}: {found:?}");
        }
    }

    fn by_label(frame: (f64, f64)) -> MarkerSighting {
        MarkerSighting { frame, map: (0.0, 0.0), label: Some("?1".into()), complete: true, from_label: true }
    }

    #[test]
    fn a_label_on_the_players_icon_is_a_piece_of_it() {
        // A frame recorded on Rohkstov: the arrow's pivot at (1475, 867), the "?1" placed at
        // (1458, 901) from a piece of the green icon below-right of it.
        let reader = MarkerReader::new();
        assert!(reader.label_on_icon(&by_label((1458.0, 901.0)), (1475.0, 867.0)));
        // A label well away from the icon, or a marker whose diamond shows, stays.
        assert!(!reader.label_on_icon(&by_label((1300.0, 901.0)), (1475.0, 867.0)));
        assert!(!reader.label_on_icon(&MarkerSighting { from_label: false, ..by_label((1458.0, 901.0)) }, (1475.0, 867.0)));
    }
}
