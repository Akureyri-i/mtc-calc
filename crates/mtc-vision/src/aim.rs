//! Gunner angle readout ("Elevation +12.34°", "Azimuth 056.78°"), read by glyph shape so that it
//! reads at any display scaling and window size once the frame is mapped to the reference geometry.
//!
//! - How large the label and the digits are drawn at the current configuration is given
//!   ([`TextScale`], measured for each configuration); nothing is searched over scales at run
//!   time.
//! - Ink is grey coverage over the ground, (lowest channel − ground) / (255 − ground), each value
//!   line stretched so its brightest strokes count as full ink.
//! - The "Elevation" label is found by normalised correlation of a grey template (blurred, broad
//!   light ramps taken out) at the given scale, light on dark and dark on bright (snow), at the few
//!   places the ammo bar's rule leaves it (the game hangs it left of the centred bar) and where it
//!   was read before; the whole row, half resolution first, only now and then. The best few are
//!   tried in turn; the "Azimuth" label must sit under the one taken.
//! - Each value line is resampled so its digits match the templates (their bottom on a fixed row),
//!   and every run of ink is compared with each symbol's mean glyph slid along it (one row up or
//!   down allowed). A dynamic program fits the runs to the readout's format.
//! - A line is skipped rather than read wrong: its total cost, each glyph's cost and lead over the
//!   next candidate (more for a glyph that is the runner-up plus strokes), and the two lines'
//!   alignment under the label are all checked.
//!
//! The place that read last is tried first on the next frame, so the label search only runs when
//! the readout moves or first appears.

use serde::Deserialize;

use crate::game_font::{Drawn, GameFont, Weight};
use crate::map::raster::{Plane, resize};
use crate::view::FrameView;

/// Rows in client coordinates at the reference geometry (2560×1334 client, 150 %).
const LABEL_TOP: i32 = 1221;
const ELEVATION_TOP: i32 = 1242;
const AZIMUTH_TOP: i32 = 1298;
/// The digits' bottom row below a value line's top (the same at every configuration measured:
/// larger or smaller digits grow upwards).
const DIGIT_BOTTOM: f32 = 15.0;
/// Value line rows, the margin around them in a line window, and the window's half width.
const ROWS: usize = 18;
const MARGIN: usize = 3;
const HALF: i32 = 64;
/// Widest single glyph (px); runs up to `GW + 2` are one glyph, wider ones two.
const GW: usize = 13;
/// Coverage above which a pixel is ink when cutting a line into runs.
const SEG: f32 = 0.55;
/// Runs at most `CHAIN_GAP_ANY` columns apart are one line of text, and text-shaped runs (within
/// the digit band's rows) up to `CHAIN_GAP`: a "1" before the dot stands 3 apart at the reference
/// and 4-5 at 100 % (1920x760), where 4 dropped the "+11"; a grid line 5 columns past the degree
/// sign is no text.
const CHAIN_GAP_ANY: usize = 4;
const CHAIN_GAP: usize = 6;
/// A gap between text-shaped runs up to this wide is bridged when it holds coverage above
/// `DOT_FAINT` on the dot's rows.
const DOT_BRIDGE: usize = 12;
const DOT_FAINT: f32 = 0.25;
/// Runs this wide and up to `GW + 2` are also read as two glyphs, one of them a "1".
const NARROW_PAIR: usize = 11;
/// A run's 8-connected pieces sharing more columns than this are one glyph (`split_run`).
const SPLIT_OVERLAP: usize = 2;
/// A run's pieces with fewer px than this are specks that belong to their neighbour.
const SPLIT_MIN_INK: usize = 6;
/// How white a pixel is: its lowest channel less the spread of its channels. The readout's text
/// and drop shadow are neutral and keep their lowest channel; coloured ground behind them drops
/// (bluish snow about 205 → 168, sand about 130 → 50), so white digits and grey labels on bright
/// snow or sand stand out of it instead of fading into it. Neutral grit on coloured ground stands
/// out with them, and small grey labels on snow are found by their drop shadow in the lowest
/// channel, so the reader keeps both planes (`Area`).
#[inline]
fn whiteness(mn: f32, mx: f32) -> f32 {
    (2.0 * mn - mx).max(0.0)
}
/// The frame area the reader needs (client x, y, width, height).
const AREA: (i32, i32, i32, i32) = (330, 1205, 1340, 129);
/// Spare columns each side of what reading at a known place looks at (`AimReader::near`).
const NEAR_MARGIN: i32 = 4;
/// Label search: client columns, strip rows around `LABEL_TOP`, blur, high-pass.
const LABEL_SEARCH: (i32, i32) = (396, 1604);
/// `find_rows`: rows above and below the rule the readout is looked for, coarse seeds kept (times a
/// strip's), the candidates tried, and the rows each side of a label's place the lines are decoded
/// at.
pub const ROW_REACH: i32 = 40;
const ROW_SEED_FACTOR: usize = 2;
const ROW_CANDIDATES: usize = 6;
const ROW_FINE: i32 = 2;
const LABEL_STRIP: (i32, i32) = (-6, 20);
const LABEL_BLUR: f32 = 1.2;
const LABEL_HIGHPASS: f32 = 4.0;
const LABEL_MIN: f32 = 0.45;
/// Windows flatter than this (standard deviation after the high-pass) are not scored: the sight's
/// black surround gives meaningless correlations.
const LABEL_MIN_STD: f32 = 4.0;
const LABEL_CANDIDATES: usize = 6;
const LABEL_APART: i32 = 30;
/// Half-resolution search: lowest score kept, flatness bar relative to `LABEL_MIN_STD`, how far
/// apart (half px) and how many places go on to the full-resolution refinement; the margin of the
/// local strip prepared around each.
const COARSE_MIN: f32 = 0.3;
const COARSE_STD: f32 = 0.5;
const COARSE_APART: i32 = 8;
const COARSE_SEEDS: usize = 8;
const REFINE_MARGIN: i32 = 24;
/// The "Azimuth" label's score a candidate needs before its lines are decoded (the decode's own
/// checks keep wrong readings out). At 0.5 faint snow readouts and labels partly behind a
/// building were passed over; 0.3 read 43 more frames of 19091, all right, none changed.
const AZ_MIN: f32 = 0.3;
const GLYPH_BLUR: f32 = 0.6;
const W_SHAPE: f32 = 30.0;
const W_EXTRA: f32 = 2.0;
const NOISE_PER_PX: f32 = 0.4;
/// The most of the digit height a "+" or "-" sign's ink may span ("+" spans about 0.57 of it;
/// "-" is a thin horizontal bar spanning at most ~0.35, never a tall broken digit half).
const SIGN_MAX_HEIGHT: f32 = 0.8;
const MINUS_MAX_HEIGHT: f32 = 0.45;
/// Columns a run may be wider than the glyph it is read as.
const RUN_SPARE: usize = 3;
const TALL_NOISE: f32 = 3.0;
/// A missing dot costs more than dropping a dot-shaped run as background and reading the rest
/// shifted (a line merged into the last digits read "+00.07" for "+0.00").
const MISSING_DOT: f32 = 12.0;
const MISSING_DEGREE: f32 = 6.0;
const MISSING_OTHER: f32 = 60.0;
const MAX_COST: f32 = 60.0;
const G_MAX_DIGIT: f32 = 12.0;
/// Tighter per-digit ceiling under the forward shadow model: genuine shadow-model digits score
/// 0.6–7.5 (and narrow "1" scores 0.6–4.5), while a split half-digit or degree+noise shard read
/// as "1" scores >= 7.5.
const G_MAX_DIGIT_FWD: f32 = 8.5;
const G_MAX_ONE_FWD: f32 = 7.2;
const G_MAX_OTHER: f32 = 15.0;
/// A sign and the digit after it cut out of one run (bright ground joining them): where the cut goes
/// is a guess, and a loose fit takes strokes from the one for the other ("+9" read as "+4").
const G_MAX_SIGN_AND_DIGIT: f32 = 17.0;
const M_MIN: f32 = 3.0;
/// Minimum runner-up margin even for a loose cross-check read so an exact tie (0.0 margin) on a
/// blurry low-res digit cannot be rubber-stamped by coincidence.
const M_LOOSE: f32 = 0.4;
/// A sign with more ink than the runner-up ("+" over "-") must lead by this much: specks add
/// strokes, they never take them away, and a flipped sign is the worst misreading.
const M_SUPERSET: f32 = 8.0;
/// Ink ratio above which the chosen glyph counts as the runner-up plus strokes.
const SUPERSET_INK: f32 = 1.1;
/// A glyph matching its template this closely needs only the usual lead.
const SUPERSET_CLEAN: f32 = 2.0;
/// Shapes by where their ink is (heights as fractions of the digits' height): a digit's ink spans
/// at least `DIGIT_MIN_HEIGHT`; at most `STRAY_INK` of a dot's ink lies above the bottom
/// `DOT_ZONE`, of a degree ring's below the top `DEGREE_ZONE` (a piece cut from a run may carry a
/// little of its neighbour). A piece with more than `SPILL_INK` of its ink over `BAND_SPILL` rows
/// above or below the digits (a line, a grass blade across the text) is no digit or sign.
const DIGIT_MIN_HEIGHT: f32 = 0.75;
const DOT_ZONE: f32 = 0.4;
const DEGREE_ZONE: f32 = 0.6;
const STRAY_INK: f32 = 0.25;
const BAND_SPILL: usize = 2;
const SPILL_INK: f32 = 0.15;
/// Rows off the digits with ink on them that make a piece a line rather than a digit or sign.
const STRAY_ROWS: usize = 3;
/// Empty rows that part a piece's ink into separate things. The readout is drawn over the scene,
/// so a glyph is never broken up: of a piece's row segments only the one with the
/// most ink on the digits is the text, the others are background (a flower under a "-").
const STRAY_GAP: usize = 2;

/// Horizontal sub-pixel offsets a value line is resampled at when it does not decode level: the
/// digits' sub-pixel position is not known (the string's width moves them), and cutting a line
/// into runs is sensitive to it.
const PHASES: [f32; 2] = [-1.0 / 3.0, 1.0 / 3.0];
/// Translated labels: the elevation label along the strip and the azimuth label under it score at
/// least these, the English label at the same place stays below `FOREIGN_MAX_ENGLISH` and at least
/// `FOREIGN_OVER_ENGLISH` lower; then the value lines must decode under them, a little above or
/// below the reference rows (`FOREIGN_LINE_DYS`, px on top of the learnt offset).
const FOREIGN_MIN_SCORE: f32 = 0.65;
const FOREIGN_MIN_AZIMUTH: f32 = 0.62;
const FOREIGN_OVER_ENGLISH: f32 = 0.25;
const FOREIGN_MAX_ENGLISH: f32 = 0.45;
const FOREIGN_LINE_DYS: [i32; 5] = [0, 1, -1, 2, -2];
/// A readout that does not decode is reported as there (`Unreadable`) only with labels this sure.
const UNREADABLE_LABEL: f32 = 0.7;
const UNREADABLE_AZ: f32 = 0.55;
/// Labels this sure are read again with the forward shadow model when the plain decode fails:
/// on bright snow or across brightness cliffs the grey labels lose contrast; the value-line
/// decode's own checks keep wrong readings out.
const SHADOW_LABEL: f32 = 0.45;
const SHADOW_AZ: f32 = 0.30;
const SHADOW_PAIR_MAX: f32 = 0.55;
/// The best this many label candidates of a search are read with the forward shadow model.
const SHADOW_CANDIDATES: usize = 3;
/// The game hangs the readout left of the ammo bar, which it centres on the client, so a search
/// looks at the places bars of 1–9 cells put it (`bar::centred_readout_anchor`). On recordings of
/// six display configurations the readout stood at most 2 px off them; a reading within this many
/// columns of a place stands there.
const PLACE_REACH: i32 = 8;
/// The half-resolution look at a place spans half the way to the next one (bars one cell apart
/// put it 55 px apart), so a label anywhere between two (a bar centred on its weapon tabs) is
/// matched where it stands: at the edge of a look short of it the digits would still read, and
/// `read_near` keep them there, beside which no ammo bar is found.
const LOOK_REACH: i32 = 28;
/// The places are looked at at half resolution first (both labels, both planes, the plain, mid-light
/// and bright templates); this many, best first, are matched at full resolution within
/// `FINE_REACH` px of the half-resolution match and read. Columns each side of a place's window
/// let the blur and high-pass settle (full resolution).
const PLACES_READ: usize = 2;
const FINE_REACH: i32 = 3;
/// How much better the "Azimuth" label has to match than the "Elevation" one to place the readout:
/// a faint "Elevation" label on rough ground matched 0.37 below it, a clear one within 0.01, and
/// a pixel's difference in the place can cost a sign on white ground.
const AZ_PLACES_LABEL: f32 = 0.15;
const PLACE_PAD: i32 = 12;
/// While the readout does not read, the forward shadow model and the rescue templates are tried at
/// the places at most this often (ms of the frames' clock, `set_clock`): a decode through the model
/// costs about five plain ones. A readout on snow is still read within half a second, then at its
/// place every frame. Without a clock every search tries them.
const DEEP_MS: u64 = 500;
/// Where the readout's anchor stands from those places until it was read here: up to 2 px left, now
/// and then a pixel right, on every configuration recorded. Readings at the places then give this
/// machine's own shift (the median of the last `SHIFTS_KEPT`).
const PLACE_SHIFT: f32 = -1.0;
const SHIFTS_KEPT: usize = 15;
/// A readout read farther than `PLACE_REACH` from every place stands beside a bar centred on
/// its weapon tabs (wider than its cells) or placed by settings the rule does not know; up to this
/// many such places are kept and looked at like the others.
const OTHER_PLACES: usize = 6;
/// While the places hold no readout, the whole strip is searched (labels on one plane, plain
/// decode) at most this often (ms of the frames' clock, `set_clock`), for a readout where no place
/// is yet. Without a clock every search does.
const STRIP_SEARCH_MS: u64 = 2_000;
/// While the readout is read at its place, its label is scored again this often (ms of the frames'
/// clock, `set_clock`; without one on every frame): it takes a sixth as long as the reading.
const LABEL_AGAIN_MS: u64 = 250;
/// Soft-clipping scale for high-pass label strips on the fallback rescue pass so strong
/// background brightness cliffs do not drown out faint grey labels.
const LABEL_SOFT_CLIP: f32 = 16.0;
/// Maximum blank column gap allowed between two consecutive matched format slots (when no
/// punctuation slot was skipped): a wider gap means a narrow digit (like "1") was erased by a
/// background cliff.
const MAX_ADJ_GAP: usize = 6;
/// Extra columns right and rows below a glyph's ink canvas that hold its drop shadow in the
/// forward-model templates.
const FWD_PAD_R: usize = 1;
const FWD_EXTRA_ROWS: usize = 2;
/// Above this local ground brightness, the plain positive-only line decoder is bypassed in
/// favour of the forward shadow model when forward offsets are active so low-contrast positive ink
/// cannot drop thin digits.
const PLAIN_MAX_GROUND: f32 = 210.0;
/// Vertical difference between top and bottom clean border strips that marks a horizontal or
/// diagonal brightness cliff in that column (handled with a local 2D median background).
const BG_CLIFF_DIFF: f32 = 28.0;
const BG_MEDIAN_RADIUS: usize = 5;
/// Label ink brightness (grey RGB ~(201, 208, 211), lowest channel ~201).
const LABEL_INK_BRIGHT: f32 = 201.0;
/// The glyph chain's centre relative to the label centre, and between the two lines.
const POS_X_RANGE: (f32, f32) = (-20.0, 10.0);
const PAIR_TOL_X: f32 = 8.0;
/// The readout's drop shadow: the same glyphs 2 reference px right and 2 down,
/// 35 % black, unblurred.
const SHADOW_OFFSET: f32 = 2.0;
const SHADOW_ALPHA: f32 = 0.35;
/// Half-width of the box the local ground brightness is averaged over (reference px): wider than a
/// stroke, narrower than the ground's own changes behind a line of text.
const GROUND_RADIUS: f32 = 8.0;

/// Development: `MTC_AIM_DEBUG` set prints why lines do not decode (read once).
fn debug_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MTC_AIM_DEBUG").is_some())
}

const SYMBOLS: [char; 14] = [
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '+', '-', '.', '°',
];
const INF: f32 = 1e30;

/// How large the readout's text is drawn at the current configuration, relative to the reference
/// (150 %, 2560×1334), once the frame is mapped to the reference geometry: (x, y) scale of the
/// labels and of the value lines' digits, plus the screen line heights (px) of the label (size 10)
/// and digits (size 14) used to render hinted templates from [`GameFont`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextScale {
    pub label: (f32, f32),
    pub digits: (f32, f32),
    pub lines: (i32, i32),
}

impl TextScale {
    pub const REFERENCE: Self = Self {
        label: (1.0, 1.0),
        digits: (1.0, 1.0),
        lines: (16, 22),
    };

    /// Labels and digits both `factor` times as large.
    pub fn times(self, factor: f32) -> Self {
        let line = |l: i32| (((l - 1) as f32 * factor).floor() as i32 + 1).max(8);
        Self {
            label: (self.label.0 * factor, self.label.1 * factor),
            digits: (self.digits.0 * factor, self.digits.1 * factor),
            lines: (line(self.lines.0), line(self.lines.1)),
        }
    }
}

/// "label x, label y, digits x, digits y" (the development tools' `MTC_AIM_SCALE`).
impl std::str::FromStr for TextScale {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let f: Vec<f32> = s.split(',').map(|x| x.trim().parse::<f32>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
        match f[..] {
            [lx, ly, dx, dy] => Ok(Self { label: (lx, ly), digits: (dx, dy), lines: Self::REFERENCE.lines }),
            _ => Err(format!("four numbers, got {}", f.len())),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AimReading {
    /// Displayed text without the degree sign ("+12.34", "056.78").
    pub elevation_text: String,
    pub azimuth_text: String,
    pub elevation: f64,
    pub azimuth: f64,
    /// Frame x of the label centre (the readout's horizontal anchor).
    pub anchor_x: i32,
    /// Frame x of the "Elevation" label's left edge (locates the ammo bar).
    pub label_x: i32,
    /// Decoding cost of both lines, rounded; 0 is a perfect match.
    pub cost: u32,
    /// How well the "Elevation" label matches over these digits, scored where the readout was found
    /// and there again every `LABEL_AGAIN_MS` (normalised correlation at the reader's scale): a weak
    /// match can be the label translated over the same digits, or washed out by bright ground.
    pub label: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AimResult {
    /// No angle readout on screen (not in a gunner seat, a menu covers it, ...).
    Absent,
    /// The labels are there but a line did not decode; the frame is skipped.
    Unreadable {
        anchor_x: i32,
        label_x: i32,
    },
    Read(AimReading),
}

/// The labels as the game draws them translated to Chinese, at the reference size
/// (`tools/vision/make_foreign_labels.py`).
#[derive(Deserialize)]
struct ForeignFile {
    elevation: Vec<Vec<f32>>,
    azimuth: Vec<Vec<f32>>,
}

/// Labels in another language where the readout's labels belong (`AimReader::foreign_labels`):
/// how well the translated elevation label matches along the label strip, the translated azimuth
/// label under it, the English elevation label at the same place, whether the value lines decode
/// under them (tried only when the labels pass), the elevation label's centre (frame x), and
/// whether that all makes translated labels (`found`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ForeignLabels {
    pub score: f32,
    pub azimuth: f32,
    pub english: f32,
    pub digits: bool,
    pub centre: i32,
    pub found: bool,
}

/// A symbol's glyph over the digit band rows, drawn at its own width and one pixel narrower and
/// wider (the same glyph comes out a pixel narrower or wider at different sub-pixel positions):
/// blurred, zero mean, unit norm.
struct GlyphPatch {
    widths: Vec<Plane>,
}

/// Forward-model templates for one glyph width and one shadow offset: blurred ink coverage `a`
/// and blurred self-occluded drop shadow `s = -(1 - a) * a_shift`, padded right by `FWD_PAD_R`
/// and below by `FWD_EXTRA_ROWS`, plus precomputed moments for each right-shadow margin `0..=FWD_PAD_R`.
struct ForwardGlyphWidth {
    width: usize,
    a: Plane,
    s: Plane,
    /// `[sum_a, sum_s, dot_aa, dot_ss, dot_as]` over `0..(width + extra_r)` columns.
    stats: [[f32; 5]; FWD_PAD_R + 1],
}

/// All 14 symbols' forward-model templates for one drop-shadow offset `(sdx, sdy)` in line-window px.
struct ForwardSet {
    sdx: f32,
    sdy: f32,
    glyphs: Vec<Vec<ForwardGlyphWidth>>,
}

/// Bilinear sample of a [`Plane`] (0 outside).
fn sample_plane(p: &Plane, x: f32, y: f32) -> f32 {
    if x < -1.0 || y < -1.0 || x > p.width as f32 || y > p.height as f32 {
        return 0.0;
    }
    let at = |ix: i32, iy: i32| -> f32 {
        if ix < 0 || iy < 0 || ix >= p.width as i32 || iy >= p.height as i32 {
            0.0
        } else {
            p.data[iy as usize * p.width + ix as usize]
        }
    };
    let (fx, fy) = (x.floor(), y.floor());
    let (ax, ay) = (x - fx, y - fy);
    let (ix, iy) = (fx as i32, fy as i32);
    let top = at(ix, iy) * (1.0 - ax) + at(ix + 1, iy) * ax;
    let bottom = at(ix, iy + 1) * (1.0 - ax) + at(ix + 1, iy + 1) * ax;
    top * (1.0 - ay) + bottom * ay
}

/// Label template blurred, high-passed, and zero-meaned at full and half resolution.
fn highpass_label(raw: &Plane) -> ((Plane, f32), (Plane, f32)) {
    let b = blur(raw, LABEL_BLUR);
    let ramp = blur(&b, LABEL_HIGHPASS);
    let t = Plane {
        data: b.data.iter().zip(&ramp.data).map(|(a, r)| a - r).collect(),
        ..b
    };
    let half = centred(resize(&t, t.width.div_ceil(2), t.height.div_ceil(2)));
    (centred(t), half)
}

/// Exact label residual `(I - B)` on uniform ground `bg` with ink over its `(+dx, +dy)` drop shadow.
fn label_rendered_on(ink_255: &Plane, bg: f32, dx: f32, dy: f32) -> Plane {
    let mut out = Plane::new(ink_255.width, ink_255.height);
    for y in 0..ink_255.height {
        for x in 0..ink_255.width {
            let a = (ink_255.data[y * ink_255.width + x] / 255.0).clamp(0.0, 1.0);
            let a_sh = (sample_plane(ink_255, x as f32 - dx, y as f32 - dy) / 255.0).clamp(0.0, 1.0);
            out.data[y * ink_255.width + x] = (LABEL_INK_BRIGHT - bg) * a - SHADOW_ALPHA * bg * (1.0 - a) * a_sh;
        }
    }
    out
}

/// Builds the forward-model glyph templates for drop-shadow offset `(sdx, sdy)` in line-window px.
fn build_forward_set(raw_glyphs: &[Vec<Plane>], sdx: f32, sdy: f32) -> ForwardSet {
    let glyphs = raw_glyphs
        .iter()
        .map(|variants| {
            variants
                .iter()
                .map(|raw| {
                    let w = raw.width;
                    let w_ext = w + FWD_PAD_R;
                    let h_ext = raw.height + FWD_EXTRA_ROWS;
                    let mut a_raw = Plane::new(w_ext, h_ext);
                    for r in 0..raw.height {
                        for c in 0..w {
                            a_raw.data[r * w_ext + c] = raw.data[r * w + c];
                        }
                    }
                    let mut s_raw = Plane::new(w_ext, h_ext);
                    for r in 0..h_ext {
                        for c in 0..w_ext {
                            let a = a_raw.data[r * w_ext + c];
                            let a_sh = sample_plane(&a_raw, c as f32 - sdx, r as f32 - sdy);
                            s_raw.data[r * w_ext + c] = -(1.0 - a) * a_sh;
                        }
                    }
                    let a = blur(&a_raw, GLYPH_BLUR);
                    let s = blur(&s_raw, GLYPH_BLUR);
                    let mut stats = [[0.0f32; 5]; FWD_PAD_R + 1];
                    for (extra_r, st) in stats.iter_mut().enumerate() {
                        let cw = w + extra_r;
                        let (mut sa, mut ss, mut aa, mut s2, mut as_) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
                        for r in 0..h_ext {
                            let arow = &a.data[r * w_ext..][..cw];
                            let srow = &s.data[r * w_ext..][..cw];
                            for c in 0..cw {
                                let (av, sv) = (arow[c], srow[c]);
                                sa += av;
                                ss += sv;
                                aa += av * av;
                                s2 += sv * sv;
                                as_ += av * sv;
                            }
                        }
                        *st = [sa, ss, aa, s2, as_];
                    }
                    ForwardGlyphWidth { width: w, a, s, stats }
                })
                .collect()
        })
        .collect();
    ForwardSet { sdx, sdy, glyphs }
}

/// A place the "Elevation" label may be.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Candidate {
    score: f32,
    /// Frame x of the label's left edge and frame y of its top.
    x: i32,
    y: i32,
}

/// The labels at one place of the readout (`AimReader::look_at_places`): both labels' half-resolution
/// scores summed, the plane they matched on, and the rough frame top-left of the "Elevation" label.
#[derive(Clone, Copy, Debug)]
struct Look {
    score: f32,
    white: bool,
    at: (i32, i32),
}

/// Reference digit height and baseline row in the value-line canvas (`ROWS + 2 * MARGIN` rows).
const REF_DIGIT_H: usize = 13;
const REF_BASE: usize = 18;
/// Zero padding (px) around rendered label templates, matching the high-pass neighbourhood.
const LABEL_PAD: usize = 2;

/// Core inked row span (first row, last row) of a drawn glyph above coverage threshold `cut`.
fn ink_row_span(d: &Drawn, cut: f32) -> (usize, usize) {
    let first = (0..d.height).find(|&y| (0..d.width).any(|x| d.ink[y * d.width + x] > cut));
    let last = (0..d.height).rfind(|&y| (0..d.width).any(|x| d.ink[y * d.width + x] > cut));
    match (first, last) {
        (Some(a), Some(b)) => (a, b),
        _ => (0, d.height.saturating_sub(1)),
    }
}

/// Core inked height (px) of the readout digit `'0'` at screen line height `line`.
pub(crate) fn digit_ink_height(line: i32) -> usize {
    let zero = GameFont::get().glyph(Weight::Medium, '0', line, 0).expect("digit 0 in font");
    let (a, b) = ink_row_span(&zero, 0.5);
    (b - a + 1).max(1)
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

/// Renders one readout label (`"Elevation"` or `"Azimuth"`) from [`GameFont`] at `line` as a
/// raw unpadded ink plane (0–255).
fn render_label_ink(text: &str, line: i32) -> Plane {
    let d = GameFont::get().text(Weight::Regular, text, line, 0).expect("readout label in font");
    let mut p = Plane::new(d.width.max(1), d.height.max(1));
    for y in 0..d.height {
        for x in 0..d.width {
            p.data[y * p.width + x] = d.ink[y * d.width + x] * 255.0;
        }
    }
    p
}

/// Pads `p` on all four sides with `pad` zero pixels (matching the label high-pass neighbourhood).
fn pad_plane(p: &Plane, pad: usize) -> Plane {
    let (w, h) = (p.width + 2 * pad, p.height + 2 * pad);
    let mut out = Plane::new(w, h);
    for y in 0..p.height {
        for x in 0..p.width {
            out.data[(y + pad) * w + (x + pad)] = p.data[y * p.width + x];
        }
    }
    out
}

/// Builds the 14 value-line glyph templates, their unblurred patches (for forward shadow
/// modelling), and their ink totals from [`GameFont`] for screen line height `line`: digits are
/// drawn at the reference height (`REF_DIGIT_H` px native, avoiding upscale blur of small
/// counters), while signs and punctuation are drawn at `line` and normalised to `'0'`'s hinted
/// height at `line` so their light-hinted proportions (`+`, `-`, `.`, `°`) match what Roblox
/// draws there.
fn build_glyphs(line: i32) -> (Vec<GlyphPatch>, Vec<Vec<Plane>>, [f32; 14]) {
    let font = GameFont::get();
    let ref_line = TextScale::REFERENCE.lines.1;
    let zero_at = |l: i32| {
        let z = font.glyph(Weight::Medium, '0', l, 0).expect("digit 0 in font");
        let (a, b) = ink_row_span(&z, 0.5);
        let h0 = (b - a + 1).max(1) as f32;
        let bot0 = z.top as f32 + b as f32;
        (REF_DIGIT_H as f32 / h0, bot0)
    };
    let (ky_ref, bot_ref) = zero_at(ref_line);
    let (ky_line, bot_line) = zero_at(line);
    let kx_line = GameFont::em(ref_line) / GameFont::em(line);
    let (lo, hi) = (REF_BASE + 1 - REF_DIGIT_H - 4, REF_BASE + 2);
    let ph = hi - lo;

    let mut glyphs = Vec::with_capacity(SYMBOLS.len());
    let mut raw_glyphs = Vec::with_capacity(SYMBOLS.len());
    let mut ink = [0.0f32; 14];
    for (i, &ch) in SYMBOLS.iter().enumerate() {
        let d_ref = font.glyph(Weight::Medium, ch, ref_line, 0).expect("ref readout symbol in font");
        let ref_max = d_ref.ink.iter().copied().fold(0.0f32, f32::max).max(1e-3);
        let ref_cols: Vec<usize> = (0..d_ref.width)
            .filter(|&x| (0..d_ref.height).any(|y| d_ref.ink[y * d_ref.width + x] / ref_max > 0.3))
            .collect();
        let (rc0, rc1) = match (ref_cols.first(), ref_cols.last()) {
            (Some(&a), Some(&b)) => (a, b),
            _ => (0, d_ref.width.saturating_sub(1)),
        };
        let tw = (rc1 - rc0 + 1).max(2);
        let (d, ky, bot0, kx) = if ch.is_ascii_digit() {
            (d_ref.clone(), ky_ref, bot_ref, 1.0f32)
        } else {
            (font.glyph(Weight::Medium, ch, line, 0).expect("readout symbol in font"), ky_line, bot_line, kx_line)
        };
        let max_ink = d.ink.iter().copied().fold(0.0f32, f32::max).max(1e-3);
        let x_start = (d_ref.left as f32 + rc0 as f32) / kx - d.left as f32;
        let src_w = tw as f32 / kx;

        let make_patch = |w: usize| -> Plane {
            let mut patch = Plane::new(w, ph);
            for r in 0..ph {
                let canvas_row = (lo + r) as f32;
                let src_y = bot0 + 0.5 + (canvas_row - REF_BASE as f32 - 0.5) / ky - d.top as f32;
                for col in 0..w {
                    let src_x = x_start + (col as f32 + 0.5) * src_w / w as f32 - 0.5;
                    patch.data[r * w + col] = (sample_drawn(&d, src_x, src_y) / max_ink).clamp(0.0, 1.0);
                }
            }
            patch
        };

        let natural = make_patch(tw);
        ink[i] = natural.data.iter().sum();

        let mut raw_variants = Vec::new();
        let widths = [tw.saturating_sub(1).max(2), tw, tw + 1]
            .into_iter()
            .fold(Vec::new(), |mut v: Vec<usize>, w| {
                if !v.contains(&w) {
                    v.push(w);
                }
                v
            })
            .into_iter()
            .map(|w| {
                let patch = if w == tw { natural.clone() } else { make_patch(w) };
                raw_variants.push(patch.clone());
                let (mut t, ss) = centred(blur(&patch, GLYPH_BLUR));
                let n = ss.sqrt().max(1e-6);
                t.data.iter_mut().for_each(|v| *v /= n);
                t
            })
            .collect();
        glyphs.push(GlyphPatch { widths });
        raw_glyphs.push(raw_variants);
    }
    (glyphs, raw_glyphs, ink)
}

pub struct AimReader {
    scale: TextScale,
    /// The translated labels (`ForeignFile`), and prepared at this scale: the elevation label at
    /// half and full resolution as the label search prepares its strip, the azimuth one blurred.
    foreign_src: (Plane, Plane),
    foreign_half: (Plane, f32),
    foreign_full: (Plane, f32),
    foreign_az: Plane,
    /// Scaled padded raw ink planes (0–255) for "Elevation" and "Azimuth", retained so shadow-aware
    /// label templates can be rebuilt when `set_shadow_offsets` updates the shadow offset.
    elev_ink: Plane,
    az_ink: Plane,
    /// The "Elevation" label at the current scale, blurred and high-passed, zero mean (with its sum
    /// of squares), at full and half resolution; plus shadow-aware dipole (mid-light grey ground)
    /// and bright/white-ground templates, and the matching set for "Azimuth".
    label: (Plane, f32),
    label_half: (Plane, f32),
    label_mid: (Plane, f32),
    label_mid_half: (Plane, f32),
    label_bright: (Plane, f32),
    label_bright_half: (Plane, f32),
    az: (Plane, f32),
    az_half: (Plane, f32),
    az_mid: (Plane, f32),
    az_mid_half: (Plane, f32),
    az_bright: (Plane, f32),
    az_bright_half: (Plane, f32),
    glyphs: Vec<GlyphPatch>,
    /// Unblurred glyph ink patches for building forward-model shadow templates lazily per offset.
    raw_glyphs: Vec<Vec<Plane>>,
    forward_sets: std::cell::RefCell<Vec<Option<std::sync::Arc<ForwardSet>>>>,
    /// Each symbol's template ink (sum of its mean coverage).
    ink: [f32; 14],
    /// Line height (px) that `glyphs` were built for, avoiding redundant rebuilds.
    glyphs_line: i32,
    /// Template digit height and the canvas row of the digits' bottom.
    digit_h: usize,
    base: usize,
    /// The candidate that read last, tried first on the next frame, and whether it read through
    /// the forward shadow model.
    last: Option<Candidate>,
    last_corrected: bool,
    /// The drop shadow's offsets to try (view px; `set_shadow_offsets`), empty for the reference
    /// rule scaled by the digits.
    shadow_offsets: Vec<(f32, f32)>,
    /// The shadow offset that read last, tried first.
    shadow_first: usize,
    /// How each value line read last (elevation, azimuth), tried first.
    line_paths: std::cell::Cell<[Option<LinePath>; 2]>,
    /// Searches so far: the shadow offsets rotate over these.
    searches: usize,
    /// The frame about to be read and the last search of the whole strip, on the caller's clock
    /// (ms).
    now_ms: Option<u64>,
    strip_at_ms: Option<u64>,
    /// The last search that tried the forward shadow model and the rescue templates (`DEEP_MS`).
    deep_at_ms: Option<u64>,
    /// The label's score at the last place and when it was made (`LABEL_AGAIN_MS`).
    label_now: Option<(f32, u64)>,
    /// The plane the labels were last found on (whiteness rather than the lowest channel), tried
    /// first; strip searches since a reading, the other plane taken on every other one.
    labels_on_whiteness: bool,
    searches_unread: usize,
    /// The plane the value lines last read from (whiteness rather than the lowest channel), tried
    /// first, the other one after it: whiteness lifts white digits out of bright coloured ground
    /// (snow, sand), the lowest channel keeps neutral grit on coloured ground from joining them.
    digits_on_whiteness: bool,
    /// The readout's anchor offsets from the places it was read at (`PLACE_SHIFT`), latest last.
    shifts: std::collections::VecDeque<f32>,
    /// Places (client x of the anchor) the readout was read at off the bar's rule
    /// (`OTHER_PLACES`), and the latest such place found, until taken (`take_new_place`).
    other_places: Vec<f32>,
    new_place: Option<i32>,
    /// Rows the value lines sit below where the reference geometry puts them (`fit`): the rules
    /// place them a pixel or two off on configurations they were not measured on, and raising
    /// Roblox's text size moves them.
    line_dy: i32,
}

/// A text scale and value-line offset that read the readout on one frame (`AimReader::fit`):
/// the multiple of the configuration's rule scale, the offset (rows) and the decode's cost.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReadoutFit {
    pub factor: f32,
    pub dy: i32,
    pub cost: u32,
}

impl Default for AimReader {
    fn default() -> Self {
        Self::new()
    }
}

/// Lowest channel over a frame rectangle, 0 outside the view, and its whiteness (`whiteness`);
/// which of the two the labels are searched on and the value lines read from.
#[derive(Clone)]
struct Area {
    x0: i32,
    y0: i32,
    w: usize,
    h: usize,
    data: std::rc::Rc<Vec<f32>>,
    white: std::rc::Rc<Vec<f32>>,
    labels_white: bool,
    digits_white: bool,
}

/// How a value line was read: strictly on the plain plane or through the forward shadow model
/// (its offset's index), or the same text loosely on both.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LinePath {
    Plain,
    Shadow(usize),
    Loose(usize),
}

/// Drop-shadow offsets to try with the forward shadow model during a decode, and which offset read.
struct Shadows {
    order: Vec<usize>,
    hit: std::cell::Cell<Option<usize>>,
}

impl Shadows {
    fn none() -> Self {
        Self { order: Vec::new(), hit: std::cell::Cell::new(None) }
    }

    fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// The offsets' indices in the order they are tried.
    fn order(&self) -> impl Iterator<Item = usize> + '_ {
        self.order.iter().copied()
    }
}

impl Area {
    fn from_view(view: &FrameView, x0: i32, y0: i32, w: usize, h: usize) -> Self {
        let mut data = vec![0.0f32; w * h];
        let mut white = vec![0.0f32; w * h];
        let (vx0, vy0) = view.origin;
        let (vx1, vy1) = (vx0 + view.width as i32, vy0 + view.height as i32);
        for y in y0.max(vy0)..(y0 + h as i32).min(vy1) {
            for x in x0.max(vx0)..(x0 + w as i32).min(vx1) {
                let p = view.px(x, y);
                let (mn, mx) = (
                    f32::from(p[0].min(p[1]).min(p[2])),
                    f32::from(p[0].max(p[1]).max(p[2])),
                );
                let i = (y - y0) as usize * w + (x - x0) as usize;
                data[i] = mn;
                white[i] = whiteness(mn, mx);
            }
        }
        Self {
            x0,
            y0,
            w,
            h,
            data: std::rc::Rc::new(data),
            white: std::rc::Rc::new(white),
            labels_white: false,
            digits_white: false,
        }
    }

    /// The same area with the labels searched on the whiteness plane.
    fn whiteness_labels(&self) -> Self {
        Self { labels_white: true, ..self.clone() }
    }

    /// The same area with the value lines read from the whiteness plane (`white`) or the lowest
    /// channel.
    fn digits_on(&self, white: bool) -> Self {
        Self { digits_white: white, ..self.clone() }
    }

    fn label_plane(&self) -> &[f32] {
        if self.labels_white { &self.white } else { &self.data }
    }

    fn digit_plane(&self) -> &[f32] {
        if self.digits_white { &self.white } else { &self.data }
    }

    #[inline]
    fn get(data: &[f32], x0: i32, y0: i32, w: usize, h: usize, x: i32, y: i32) -> f32 {
        let (bx, by) = (x - x0, y - y0);
        if bx < 0 || by < 0 || bx >= w as i32 || by >= h as i32 {
            return 0.0;
        }
        data[by as usize * w + bx as usize]
    }

    /// Bilinear sample of the value-line plane at frame coordinates (pixel centres on integers),
    /// 0 outside.
    #[inline]
    fn bilinear(&self, x: f32, y: f32) -> f32 {
        let at = |x: i32, y: i32| Self::get(self.digit_plane(), self.x0, self.y0, self.w, self.h, x, y);
        let (fx, fy) = (x.floor(), y.floor());
        let (ax, ay) = (x - fx, y - fy);
        let (ix, iy) = (fx as i32, fy as i32);
        let top = at(ix, iy) * (1.0 - ax) + at(ix + 1, iy) * ax;
        let bottom = at(ix, iy + 1) * (1.0 - ax) + at(ix + 1, iy + 1) * ax;
        top * (1.0 - ay) + bottom * ay
    }

    fn crop(&self, x: i32, y: i32, w: usize, h: usize) -> Plane {
        let mut p = Plane::new(w, h);
        let data = self.label_plane();
        // The columns of the crop inside the area, copied row by row; the rest stays 0.
        let (c0, c1) = ((self.x0 - x).clamp(0, w as i32) as usize, (self.x0 + self.w as i32 - x).clamp(0, w as i32) as usize);
        if c0 >= c1 {
            return p;
        }
        let bx = (x + c0 as i32 - self.x0) as usize;
        for r in 0..h {
            let by = y + r as i32 - self.y0;
            if by < 0 || by >= self.h as i32 {
                continue;
            }
            let row = by as usize * self.w;
            p.data[r * w + c0..r * w + c1].copy_from_slice(&data[row + bx..row + bx + (c1 - c0)]);
        }
        p
    }

    /// The glyphs' coverage estimated from both things they leave on the ground, scaled to 0–255
    /// like the value plane: their own brightness over the local ground (box mean of half-width
    /// `radius`), and the darkening of their drop shadow `offset` (frame px) away. Each estimate is
    /// weighted by the contrast it can carry, the glyph's 255 − B against the shadow's 0.35·B, so
    /// on dark ground this is the glyphs' own estimate and on ground about as bright as they are
    /// (snow), where the shadow is the only contrast left, it is the shadow moved back under them.
    fn shadow_corrected(&self, offset: (f32, f32), radius: usize) -> Self {
        let (w, h) = (self.w, self.h);
        let src = self.digit_plane();
        let mut sums = vec![0.0f64; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0.0f64;
            for x in 0..w {
                row += f64::from(src[y * w + x]);
                sums[(y + 1) * (w + 1) + x + 1] = sums[y * (w + 1) + x + 1] + row;
            }
        }
        let mut ground = vec![0.0f32; w * h];
        for y in 0..h {
            let (y0, y1) = (y.saturating_sub(radius), (y + radius + 1).min(h));
            for x in 0..w {
                let (x0, x1) = (x.saturating_sub(radius), (x + radius + 1).min(w));
                let s = sums[y1 * (w + 1) + x1] - sums[y0 * (w + 1) + x1] - sums[y1 * (w + 1) + x0] + sums[y0 * (w + 1) + x0];
                ground[y * w + x] = (s / ((y1 - y0) * (x1 - x0)) as f64) as f32;
            }
        }
        let sample = |plane: &[f32], x: f32, y: f32| -> f32 {
            let (x, y) = (x.clamp(0.0, (w - 1) as f32), y.clamp(0.0, (h - 1) as f32));
            let (ix, iy) = (x.floor() as usize, y.floor() as usize);
            let (jx, jy) = ((ix + 1).min(w - 1), (iy + 1).min(h - 1));
            let (ax, ay) = (x - ix as f32, y - iy as f32);
            let top = plane[iy * w + ix] * (1.0 - ax) + plane[iy * w + jx] * ax;
            let bottom = plane[jy * w + ix] * (1.0 - ax) + plane[jy * w + jx] * ax;
            top * (1.0 - ay) + bottom * ay
        };
        // A whole-pixel non-negative offset (the reference size) is read straight from the planes.
        let whole = (offset.0 >= 0.0 && offset.1 >= 0.0 && offset.0.fract() == 0.0 && offset.1.fract() == 0.0)
            .then(|| (offset.0 as usize, offset.1 as usize));
        let mut data = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let (v, b) = (src[y * w + x], ground[y * w + x]);
                let glyph = ((v - b) / (255.0 - b).max(8.0)).clamp(0.0, 1.0);
                let glyph_weight = ((255.0 - b) / (SHADOW_ALPHA * b).max(1.0)).min(1.0);
                let (vs, bs) = match whole {
                    Some((dx, dy)) => {
                        let i = (y + dy).min(h - 1) * w + (x + dx).min(w - 1);
                        (src[i], ground[i])
                    }
                    None => {
                        let (sx, sy) = (x as f32 + offset.0, y as f32 + offset.1);
                        (sample(src, sx, sy), sample(&ground, sx, sy))
                    }
                };
                let shadow = ((1.0 - vs / bs.max(1.0)) / SHADOW_ALPHA).clamp(0.0, 1.0);
                let shadow_weight = (SHADOW_ALPHA * bs / (255.0 - bs).max(1.0)).min(1.0);
                data[y * w + x] = 255.0 * (glyph_weight * glyph).max(shadow_weight * shadow);
            }
        }
        Self {
            x0: self.x0,
            y0: self.y0,
            w,
            h,
            data: std::rc::Rc::new(data),
            white: std::rc::Rc::new(Vec::new()),
            labels_white: false,
            digits_white: false,
        }
    }
}

/// OpenCV's reflect-101 border index.
#[inline]
fn reflect101(mut i: isize, n: isize) -> usize {
    if n == 1 {
        return 0;
    }
    while i < 0 || i >= n {
        i = if i < 0 { -i } else { 2 * (n - 1) - i };
    }
    i as usize
}

/// Gaussian blur as OpenCV's `GaussianBlur(src, (0, 0), sigma)` on float images: kernel size
/// `round(sigma·8 + 1) | 1`, reflect-101 borders.
fn blur(p: &Plane, sigma: f32) -> Plane {
    let ksize = ((sigma * 8.0 + 1.0).round() as isize) | 1;
    let r = ksize / 2;
    let mut k: Vec<f32> = (-r..=r)
        .map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= total);
    let (w, h) = (p.width as isize, p.height as isize);
    let mut tmp = Plane::new(p.width, p.height);
    for y in 0..h {
        for x in 0..w {
            let mut s = 0.0;
            for (j, kv) in k.iter().enumerate() {
                s += kv * p.data[y as usize * p.width + reflect101(x + j as isize - r, w)];
            }
            tmp.data[y as usize * p.width + x as usize] = s;
        }
    }
    let mut out = Plane::new(p.width, p.height);
    for y in 0..h {
        for x in 0..w {
            let mut s = 0.0;
            for (j, kv) in k.iter().enumerate() {
                s += kv * tmp.data[reflect101(y + j as isize - r, h) * p.width + x as usize];
            }
            out.data[y as usize * p.width + x as usize] = s;
        }
    }
    out
}

fn plane_of(rows: &[Vec<f32>]) -> Plane {
    let (h, w) = (rows.len(), rows[0].len());
    Plane {
        width: w,
        height: h,
        data: rows.iter().flatten().copied().collect(),
    }
}

fn sub_plane(p: &Plane, x: usize, y: usize, w: usize, h: usize) -> Plane {
    let mut out = Plane::new(w, h);
    for r in 0..h {
        out.data[r * w..(r + 1) * w]
            .copy_from_slice(&p.data[(y + r) * p.width + x..(y + r) * p.width + x + w]);
    }
    out
}

/// Zero mean and its sum of squares.
fn centred(mut p: Plane) -> (Plane, f32) {
    let mean = p.data.iter().sum::<f32>() / p.data.len() as f32;
    p.data.iter_mut().for_each(|v| *v -= mean);
    let ss = p.data.iter().map(|v| v * v).sum();
    (p, ss)
}

/// Normalised cross-correlation (OpenCV TM_CCOEFF_NORMED) of the zero-mean template `t` (sum of
/// squares `tt`) at every position of `img`; also each window's standard deviation.
fn match_template(img: &Plane, t: &Plane, tt: f32) -> (Plane, Plane) {
    let (rw, rh) = (img.width + 1 - t.width, img.height + 1 - t.height);
    let mut res = Plane::new(rw, rh);
    let mut sd = Plane::new(rw, rh);
    let n = (t.width * t.height) as f64;
    // integral images of the image and its square
    let iw = img.width + 1;
    let mut s1 = vec![0.0f64; iw * (img.height + 1)];
    let mut s2 = vec![0.0f64; iw * (img.height + 1)];
    for y in 0..img.height {
        let (mut r1, mut r2) = (0.0f64, 0.0f64);
        for x in 0..img.width {
            let v = f64::from(img.data[y * img.width + x]);
            r1 += v;
            r2 += v * v;
            s1[(y + 1) * iw + x + 1] = s1[y * iw + x + 1] + r1;
            s2[(y + 1) * iw + x + 1] = s2[y * iw + x + 1] + r2;
        }
    }
    let rect = |s: &[f64], x: usize, y: usize| {
        s[(y + t.height) * iw + x + t.width] - s[y * iw + x + t.width] - s[(y + t.height) * iw + x]
            + s[y * iw + x]
    };
    for y in 0..rh {
        for x in 0..rw {
            let mut num = 0.0f32;
            for ty in 0..t.height {
                let row = &img.data[(y + ty) * img.width + x..][..t.width];
                let trow = &t.data[ty * t.width..][..t.width];
                num += row.iter().zip(trow).map(|(a, b)| a * b).sum::<f32>();
            }
            let (a, b) = (rect(&s1, x, y), rect(&s2, x, y));
            let var = (b - a * a / n).max(0.0);
            sd.data[y * rw + x] = (var / n).sqrt() as f32;
            let den = (f64::from(tt) * var).sqrt();
            res.data[y * rw + x] = if den > 1e-9 {
                (f64::from(num) / den) as f32
            } else {
                0.0
            };
        }
    }
    (res, sd)
}

/// Normalised cross-correlation of the zero-mean template `t` at one position of `img`, and the
/// window's standard deviation.
fn ncc_at(img: &Plane, x: usize, y: usize, t: &Plane, tt: f32) -> (f32, f32) {
    let n = (t.width * t.height) as f32;
    let (mut sum, mut sq, mut dot) = (0.0f32, 0.0f32, 0.0f32);
    for ty in 0..t.height {
        let row = &img.data[(y + ty) * img.width + x..][..t.width];
        let trow = &t.data[ty * t.width..][..t.width];
        for (a, b) in row.iter().zip(trow) {
            sum += a;
            sq += a * a;
            dot += a * b;
        }
    }
    let var = (sq - sum * sum / n).max(0.0);
    let den = (tt * var).sqrt();
    (if den > 1e-9 { dot / den } else { 0.0 }, (var / n).sqrt())
}

/// np.median: the middle value, or the mean of the two middle values.
fn median(mut v: Vec<f32>) -> f32 {
    let n = v.len();
    let (_, hi, _) = v.select_nth_unstable_by(n / 2, f32::total_cmp);
    let hi = *hi;
    if n % 2 == 1 {
        return hi;
    }
    let lo = v[..n / 2].iter().copied().fold(f32::MIN, f32::max);
    (lo + hi) / 2.0
}

/// np.percentile with linear interpolation.
fn percentile(mut v: Vec<f32>, q: f32) -> f32 {
    let pos = q / 100.0 * (v.len() - 1) as f32;
    let (i, a) = (pos.floor() as usize, pos - pos.floor());
    let (_, lo, rest) = v.select_nth_unstable_by(i, f32::total_cmp);
    let lo = *lo;
    match rest.iter().copied().reduce(f32::min) {
        Some(hi) if a > 0.0 => lo * (1.0 - a) + hi * a,
        _ => lo,
    }
}

/// The digit band of a line window with one spare row above and below: raw and blurred, with
/// column prefix sums for each of the three row offsets (the template one row up, level, down).
struct Band {
    width: usize,
    /// Rows compared with a template (the band without its spare rows).
    rows: usize,
    bb: Plane,
    raw_cols: Vec<f32>,
    b_cols: [Vec<f32>; 3],
    bb_cols: [Vec<f32>; 3],
}

impl Band {
    fn new(raw: &Plane) -> Self {
        let bb = blur(raw, GLYPH_BLUR);
        let rows = raw.height - 2;
        let prefix = |p: &Plane, from: usize, f: &dyn Fn(f32) -> f32| -> Vec<f32> {
            let mut out = vec![0.0f32; p.width + 1];
            for x in 0..p.width {
                out[x + 1] = out[x]
                    + (from..from + rows)
                        .map(|y| f(p.data[y * p.width + x]))
                        .sum::<f32>();
            }
            out
        };
        Self {
            width: raw.width,
            rows,
            raw_cols: prefix(raw, 1, &|v| v),
            b_cols: [0, 1, 2].map(|d| prefix(&bb, d, &|v| v)),
            bb_cols: [0, 1, 2].map(|d| prefix(&bb, d, &|v| v * v)),
            bb,
        }
    }

    /// Raw ink over columns a..b (level rows).
    fn raw(&self, a: usize, b: usize) -> f32 {
        self.raw_cols[b] - self.raw_cols[a]
    }

    /// Sum and sum of squares of the blurred band over columns a..b at row offset `d`.
    fn blurred(&self, d: usize, a: usize, b: usize) -> (f32, f32) {
        (
            self.b_cols[d][b] - self.b_cols[d][a],
            self.bb_cols[d][b] - self.bb_cols[d][a],
        )
    }
}

/// A run of ink columns in a line window.
#[derive(Clone, Copy, Debug)]
struct Run {
    x: usize,
    w: usize,
    top: usize,
    bottom: usize,
}

/// Column runs of `cov > SEG` cut between glyphs (`split_run`, at most 31 wide), the inkiest chain
/// of runs at most `CHAIN_GAP_ANY` apart (`CHAIN_GAP`, or `DOT_BRIDGE` over a faint dot on
/// `dot_rows`, between runs within `text_rows`), and the degree ring's broken columns joined.
fn runs_of_inner(cov: &Plane, dot_rows: (usize, usize), text_rows: (usize, usize), forward: bool) -> Vec<Run> {
    let (w, h) = (cov.width, cov.height);
    let ink = |x: usize, y: usize| cov.data[y * w + x] > SEG;
    let col = |x: usize| (0..h).any(|y| ink(x, y));
    let mut runs = Vec::new();
    let mut x = 0;
    while x < w {
        if !col(x) {
            x += 1;
            continue;
        }
        let s = x;
        while x < w && col(x) {
            x += 1;
        }
        let spans = if forward { split_run_forward(cov, s, x, dot_rows) } else { split_run(cov, s, x) };
        for (a, b) in spans {
            for a in (a..b).step_by(31) {
                let b = (a + 31).min(b);
                let rows: Vec<usize> = (0..h).filter(|&y| (a..b).any(|c| ink(c, y))).collect();
                runs.push(Run {
                    x: a,
                    w: b - a,
                    top: rows[0],
                    bottom: *rows.last().expect("ink"),
                });
            }
        }
    }
    // A dot too faint to be ink (12-13 px digits at 100 %) leaves a wider gap: bridged when the
    // gap has faint ink on the dot's rows ("+51.23" lost its "+51" at 1280x720).
    let faint_dot = |a: usize, b: usize| (a..b).any(|c| (dot_rows.0..=dot_rows.1.min(h - 1)).any(|y| cov.data[y * w + c] > DOT_FAINT));
    let text_like = |r: &Run| r.top >= text_rows.0 && r.bottom <= text_rows.1;
    let mut groups: Vec<Vec<Run>> = Vec::new();
    for r in runs {
        match groups.last_mut() {
            Some(g) if {
                let last = g.last().expect("group");
                let (end, gap) = (last.x + last.w, r.x - (last.x + last.w));
                gap <= CHAIN_GAP_ANY || (text_like(last) && text_like(&r) && (gap <= CHAIN_GAP || (gap <= DOT_BRIDGE && faint_dot(end, r.x))))
            } => g.push(r),
            _ => groups.push(vec![r]),
        }
    }
    let count = |g: &Vec<Run>| -> usize {
        g.iter()
            .map(|r| {
                (r.x..r.x + r.w)
                    .map(|c| (0..h).filter(|&y| ink(c, y)).count())
                    .sum::<usize>()
            })
            .sum()
    };
    let mut best: Option<(usize, Vec<Run>)> = None;
    for g in groups {
        let c = count(&g);
        if best.as_ref().is_none_or(|(bc, _)| c > *bc) {
            best = Some((c, g));
        }
    }
    let Some((_, chain)) = best else {
        return Vec::new();
    };
    let mut out: Vec<Run> = Vec::new();
    for r in chain {
        if let Some(p) = out.last_mut()
            && r.bottom <= 9 + MARGIN
            && p.bottom <= 9 + MARGIN
            && r.x - (p.x + p.w) <= 2
            && r.x + r.w - p.x <= GW
        {
            p.w = r.x + r.w - p.x;
            p.top = p.top.min(r.top);
            p.bottom = p.bottom.max(r.bottom);
            continue;
        }
        out.push(r);
    }
    out
}

/// Columns `s..e` (all with ink) cut where the ink's 8-connected pieces part: at small sizes
/// neighbouring glyphs follow column on column without touching ("247" at 100 %, 1920x920: the
/// "4"'s bar starts in the column after the "2"'s base; "+1" at 1920x1000), so column gaps alone
/// leave them in one run. Pieces sharing more than `SPLIT_OVERLAP` columns are one glyph (strokes
/// that broke apart), specks under `SPLIT_MIN_INK` px go to their nearest piece; pieces that
/// share a column or two are cut in the middle of what they share.
fn split_run(cov: &Plane, s: usize, e: usize) -> Vec<(usize, usize)> {
    let (w, h) = (cov.width, cov.height);
    let ink = |x: usize, y: usize| cov.data[y * w + x] > SEG;
    let mut seen = vec![false; (e - s) * h];
    // (first column, last column, px)
    let mut pieces: Vec<(usize, usize, usize)> = Vec::new();
    for x0 in s..e {
        for y0 in 0..h {
            if !ink(x0, y0) || seen[(x0 - s) * h + y0] {
                continue;
            }
            seen[(x0 - s) * h + y0] = true;
            let mut stack = vec![(x0, y0)];
            let mut p = (x0, x0, 0usize);
            while let Some((x, y)) = stack.pop() {
                p = (p.0.min(x), p.1.max(x), p.2 + 1);
                for nx in x.saturating_sub(1).max(s)..(x + 2).min(e) {
                    for ny in y.saturating_sub(1)..(y + 2).min(h) {
                        if ink(nx, ny) && !seen[(nx - s) * h + ny] {
                            seen[(nx - s) * h + ny] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            pieces.push(p);
        }
    }
    let shared = |p: (usize, usize, usize), q: (usize, usize, usize)| (p.1.min(q.1) + 1).saturating_sub(p.0.max(q.0));
    let gap = |p: (usize, usize, usize), q: (usize, usize, usize)| p.0.max(q.0).saturating_sub(p.1.min(q.1));
    let join = |pieces: &mut Vec<(usize, usize, usize)>, i: usize, j: usize| {
        let q = pieces.remove(j.max(i));
        let p = &mut pieces[i.min(j)];
        *p = (p.0.min(q.0), p.1.max(q.1), p.2 + q.2);
    };
    while let Some((i, j)) = (0..pieces.len()).flat_map(|i| (i + 1..pieces.len()).map(move |j| (i, j))).find(|&(i, j)| shared(pieces[i], pieces[j]) > SPLIT_OVERLAP) {
        join(&mut pieces, i, j);
    }
    while pieces.len() > 1
        && let Some(i) = pieces.iter().position(|p| p.2 < SPLIT_MIN_INK)
    {
        let j = (0..pieces.len()).filter(|&j| j != i).min_by_key(|&j| gap(pieces[i], pieces[j])).expect("another piece");
        join(&mut pieces, i, j);
    }
    pieces.sort_by_key(|p| p.0);
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (k, p) in pieces.iter().enumerate() {
        let end = match pieces.get(k + 1) {
            Some(q) if q.0 > p.1 => q.0,
            Some(q) => (q.0 + p.1 + 1).div_ceil(2),
            None => e,
        };
        let start = out.last().map_or(s, |l| l.1);
        if end <= start {
            continue;
        }
        out.push((start, end));
    }
    if let Some(l) = out.last_mut() {
        l.1 = e;
    }
    out
}

/// Forward-model variant of `split_run`: on bright white ground, self-occlusion and bilinear
/// resampling can dim a 1-px bridge inside a single digit (`'0'`, `'7'`, `'4'`) below `SEG`,
/// so connectivity is traced at a softer bridge threshold (`0.35`) and a run narrower than
/// `NARROW_PAIR` is only split when a piece is punctuation (dot/degree) rather than two halves
/// of one digit.
fn split_run_forward(cov: &Plane, s: usize, e: usize, dot_rows: (usize, usize)) -> Vec<(usize, usize)> {
    const BRIDGE: f32 = 0.35;
    let (w, h) = (cov.width, cov.height);
    let ink = |x: usize, y: usize| cov.data[y * w + x] > BRIDGE;
    let mut seen = vec![false; (e - s) * h];
    // (first_col, last_col, top_row, bottom_row, px)
    let mut pieces: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
    for x0 in s..e {
        for y0 in 0..h {
            if !ink(x0, y0) || seen[(x0 - s) * h + y0] {
                continue;
            }
            seen[(x0 - s) * h + y0] = true;
            let mut stack = vec![(x0, y0)];
            let mut p = (x0, x0, y0, y0, 0usize);
            while let Some((x, y)) = stack.pop() {
                p = (p.0.min(x), p.1.max(x), p.2.min(y), p.3.max(y), p.4 + 1);
                for nx in x.saturating_sub(1).max(s)..(x + 2).min(e) {
                    for ny in y.saturating_sub(1)..(y + 2).min(h) {
                        if ink(nx, ny) && !seen[(nx - s) * h + ny] {
                            seen[(nx - s) * h + ny] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            // Only keep pieces that have at least one core pixel above `SEG`.
            let has_core = (p.0..=p.1).any(|cx| (p.2..=p.3).any(|cy| cov.data[cy * w + cx] > SEG));
            if has_core {
                pieces.push(p);
            }
        }
    }
    let shared = |p: (usize, usize, usize, usize, usize), q: (usize, usize, usize, usize, usize)| (p.1.min(q.1) + 1).saturating_sub(p.0.max(q.0));
    let gap = |p: (usize, usize, usize, usize, usize), q: (usize, usize, usize, usize, usize)| p.0.max(q.0).saturating_sub(p.1.min(q.1));
    let join = |pieces: &mut Vec<(usize, usize, usize, usize, usize)>, i: usize, j: usize| {
        let q = pieces.remove(j.max(i));
        let p = &mut pieces[i.min(j)];
        *p = (p.0.min(q.0), p.1.max(q.1), p.2.min(q.2), p.3.max(q.3), p.4 + q.4);
    };
    while let Some((i, j)) = (0..pieces.len()).flat_map(|i| (i + 1..pieces.len()).map(move |j| (i, j))).find(|&(i, j)| shared(pieces[i], pieces[j]) > SPLIT_OVERLAP) {
        join(&mut pieces, i, j);
    }
    while pieces.len() > 1
        && let Some(i) = pieces.iter().position(|p| p.4 < SPLIT_MIN_INK)
    {
        let j = (0..pieces.len()).filter(|&j| j != i).min_by_key(|&j| gap(pieces[i], pieces[j])).expect("another piece");
        join(&mut pieces, i, j);
    }
    if pieces.len() <= 1 {
        return vec![(s, e)];
    }
    let is_punct = |p: &(usize, usize, usize, usize, usize)| {
        let w = p.1 - p.0 + 1;
        let dot = w <= 4 && p.2 >= dot_rows.0 + 1;
        let deg = w <= 7 && p.3 <= 12;
        let minus = w <= 7 && p.2 >= 11 && p.3 <= 15 && p.3 - p.2 <= 3;
        dot || deg || minus
    };
    // Never cut a single-digit-width run (`<= GW`) into two tall halves (self-occluded '0', '4',
    // or '7'): narrow touching pairs (`11..=15` px) are already tested as two glyphs by `decode_with`,
    // so only split here when a narrow merged piece sits strictly in the dot or degree zone.
    if e - s <= GW && !pieces.iter().any(is_punct) {
        return vec![(s, e)];
    }
    pieces.sort_by_key(|p| p.0);
    // Merge adjacent tall non-punctuation pieces inside a wider touching run (e.g. '74') when they
    // touch/overlap and fit inside a single digit's width (`<= GW`), rejoining a self-occluded
    // digit without merging genuine wide pairs.
    let mut pi = 0;
    while pi + 1 < pieces.len() {
        let (p, q) = (pieces[pi], pieces[pi + 1]);
        if !is_punct(&p) && !is_punct(&q) && q.0 <= p.1 + 2 && q.1.max(p.1) - p.0 + 1 <= GW {
            pieces[pi] = (p.0, p.1.max(q.1), p.2.min(q.2), p.3.max(q.3), p.4 + q.4);
            pieces.remove(pi + 1);
        } else {
            pi += 1;
        }
    }
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (k, p) in pieces.iter().enumerate() {
        let end = match pieces.get(k + 1) {
            Some(q) if q.0 > p.1 => q.0,
            Some(q) => (q.0 + p.1 + 1).div_ceil(2),
            None => e,
        };
        let start = out.last().map_or(s, |l| l.1);
        if end <= start {
            continue;
        }
        out.push((start, end));
    }
    if let Some(l) = out.last_mut() {
        l.1 = e;
    }
    out
}

/// Zeroes a piece's row ink outside its text segment: segments are parted by at least `STRAY_GAP`
/// empty rows, the text one has the most ink on rows `lo..=hi`.
fn keep_text_segment(row_ink: &mut [f32], lo: usize, hi: usize) {
    let mut segments: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<usize> = None;
    for (y, v) in row_ink.iter().enumerate() {
        if *v <= 0.0 {
            continue;
        }
        match (last, segments.last_mut()) {
            (Some(l), Some(s)) if y - l <= STRAY_GAP => s.1 = y,
            _ => segments.push((y, y)),
        }
        last = Some(y);
    }
    if segments.len() < 2 {
        return;
    }
    let on_digits = |&(a, b): &(usize, usize)| -> f32 { (a.max(lo)..=b.min(hi)).map(|y| row_ink[y]).sum() };
    let keep = segments
        .iter()
        .copied()
        .max_by(|p, q| on_digits(p).total_cmp(&on_digits(q)))
        .expect("segments");
    for (y, v) in row_ink.iter_mut().enumerate() {
        if y < keep.0 || y > keep.1 {
            *v = 0.0;
        }
    }
}

/// Like `keep_text_segment`, but retains every segment overlapping the digit band `lo..=hi` so
/// self-occlusion gaps inside a glyph on bright white ground do not chop the glyph in half while
/// stray blobs wholly outside the digit band are still discarded.
fn keep_text_segment_in_band(row_ink: &mut [f32], lo: usize, hi: usize) {
    let mut segments: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<usize> = None;
    for (y, v) in row_ink.iter().enumerate() {
        if *v <= 0.0 {
            continue;
        }
        match (last, segments.last_mut()) {
            (Some(l), Some(s)) if y - l <= STRAY_GAP => s.1 = y,
            _ => segments.push((y, y)),
        }
        last = Some(y);
    }
    if segments.len() < 2 {
        return;
    }
    let (mut keep_lo, mut keep_hi) = (usize::MAX, 0usize);
    for &(a, b) in &segments {
        if b >= lo && a <= hi {
            keep_lo = keep_lo.min(a);
            keep_hi = keep_hi.max(b);
        }
    }
    if keep_lo > keep_hi {
        let on_digits = |&(a, b): &(usize, usize)| -> f32 { (a.max(lo)..=b.min(hi)).map(|y| row_ink[y]).sum() };
        (keep_lo, keep_hi) = segments
            .iter()
            .copied()
            .max_by(|p, q| on_digits(p).total_cmp(&on_digits(q)))
            .expect("segments");
    }
    for (y, v) in row_ink.iter_mut().enumerate() {
        if y < keep_lo || y > keep_hi {
            *v = 0.0;
        }
    }
}

/// Bilinear sample of a [`Plane`] with coordinates clamped to its interior.
fn sample_plane_clamped(p: &Plane, x: f32, y: f32) -> f32 {
    let x = x.clamp(0.0, (p.width - 1) as f32);
    let y = y.clamp(0.0, (p.height - 1) as f32);
    let (ix, iy) = (x.floor() as usize, y.floor() as usize);
    let (jx, jy) = ((ix + 1).min(p.width - 1), (iy + 1).min(p.height - 1));
    let (ax, ay) = (x - ix as f32, y - iy as f32);
    let top = p.data[iy * p.width + ix] * (1.0 - ax) + p.data[iy * p.width + jx] * ax;
    let bottom = p.data[jy * p.width + ix] * (1.0 - ax) + p.data[jy * p.width + jx] * ax;
    top * (1.0 - ay) + bottom * ay
}

/// Smooth soft-clip of a high-pass plane so sharp background brightness cliffs do not dominate
/// normalised cross-correlation over faint grey labels.
fn soft_clip_plane(p: &Plane, scale: f32) -> Plane {
    Plane {
        width: p.width,
        height: p.height,
        data: p.data.iter().map(|&v| scale * (v / scale).tanh()).collect(),
    }
}

/// Edge-preserving local background on a 24-row value-line window sampled with 2 extra bottom rows
/// (`win_ext`, height 26): rows 0..=3 sit above the digits and rows 22..=25 below their drop
/// shadow. Smooth and vertically-split columns are linearly interpolated between their top and
/// bottom clean strips (using a single-column median right on vertical cliffs to match sub-pixel
/// blending); columns crossed by a horizontal or diagonal cliff use an 11x11 local median.
/// Returns `(bg_24, bg_mad, centre_bg_span)`.
fn estimate_line_bg(win_ext: &Plane) -> (Plane, f32, f32) {
    let w = win_ext.width;
    let rows = ROWS + 2 * MARGIN;
    let col_med = |col: usize, r0: usize, r1: usize| -> f32 {
        let mut v = [0.0f32; 4];
        let mut n = 0;
        for r in r0..=r1 {
            v[n] = win_ext.data[r * w + col];
            n += 1;
        }
        v[..n].sort_by(f32::total_cmp);
        if n % 2 == 1 { v[n / 2] } else { 0.5 * (v[n / 2 - 1] + v[n / 2]) }
    };
    let top_raw: Vec<f32> = (0..w).map(|c| col_med(c, 0, 3)).collect();
    let bot_raw: Vec<f32> = (0..w).map(|c| col_med(c, 22, 25)).collect();
    let smooth_strip = |raw: &[f32], r0: usize, r1: usize| -> Vec<f32> {
        let mut out = vec![0.0f32; w];
        let mut buf = Vec::with_capacity(12);
        for c in 0..w {
            let cliff_l = c > 0 && (raw[c] - raw[c - 1]).abs() > 25.0;
            let cliff_r = c + 1 < w && (raw[c] - raw[c + 1]).abs() > 25.0;
            if cliff_l || cliff_r {
                out[c] = raw[c];
            } else {
                buf.clear();
                for cc in c.saturating_sub(1)..=(c + 1).min(w - 1) {
                    for r in r0..=r1 {
                        buf.push(win_ext.data[r * w + cc]);
                    }
                }
                out[c] = median(std::mem::take(&mut buf));
                buf = Vec::with_capacity(12);
            }
        }
        out
    };
    let b_top = smooth_strip(&top_raw, 0, 3);
    let b_bot = smooth_strip(&bot_raw, 22, 25);

    let mut devs = Vec::with_capacity(w * 4);
    for c in (0..w).step_by(2) {
        for r in 0..=3 {
            devs.push((win_ext.data[r * w + c] - b_top[c]).abs());
        }
        for r in 22..=25 {
            devs.push((win_ext.data[r * w + c] - b_bot[c]).abs());
        }
    }
    let bg_mad = median(devs);

    let mut centre_vals = Vec::with_capacity(160);
    for c in (w / 6)..(5 * w / 6) {
        centre_vals.push(b_top[c]);
        centre_vals.push(b_bot[c]);
    }
    let bg_span = percentile(centre_vals.clone(), 90.0) - percentile(centre_vals, 10.0);

    let mut bg = Plane::new(w, rows);
    let mut patch = Vec::with_capacity((2 * BG_MEDIAN_RADIUS + 1).pow(2));
    for col in 0..w {
        if (b_top[col] - b_bot[col]).abs() <= BG_CLIFF_DIFF {
            for r in 0..rows {
                let t = ((r as f32 - 1.5) / 22.0).clamp(0.0, 1.0);
                bg.data[r * w + col] = b_top[col] * (1.0 - t) + b_bot[col] * t;
            }
        } else {
            let x0 = col.saturating_sub(BG_MEDIAN_RADIUS);
            let x1 = (col + BG_MEDIAN_RADIUS).min(w - 1);
            for r in 0..rows {
                let y0 = r.saturating_sub(BG_MEDIAN_RADIUS);
                let y1 = (r + BG_MEDIAN_RADIUS).min(win_ext.height - 1);
                patch.clear();
                for yy in y0..=y1 {
                    let row = &win_ext.data[yy * w + x0..=yy * w + x1];
                    patch.extend_from_slice(row);
                }
                let n = patch.len();
                let (_, hi, _) = patch.select_nth_unstable_by(n / 2, f32::total_cmp);
                bg.data[r * w + col] = *hi;
            }
        }
    }
    (bg, bg_mad, bg_span)
}

/// What a run can be read as: one glyph; two (wider than one glyph); a digit, a dot and a digit (the
/// dot touching both).
struct RunCosts {
    one: Option<[f32; 14]>,
    two: Option<Box<[[f32; 14]; 14]>>,
    three: Option<Box<[[f32; 10]; 10]>>,
    /// A run no wider than one glyph (`NARROW_PAIR`): read as two glyphs only when one is a "1".
    /// `two` still holds every pair, so that a pair without a "1" that fits better (a "0°" joined
    /// by a grid line) is the runner-up and the reading is dropped.
    narrow: bool,
}

impl RunCosts {
    /// The cost of reading the run as `symbols` (one, two or digit-dot-digit).
    fn of(&self, symbols: &[usize]) -> f32 {
        match symbols {
            [a] => self.one.map_or(INF, |c| c[*a]),
            [a, b] => self.two.as_ref().map_or(INF, |c| c[*a][*b]),
            [a, 12, b] => self.three.as_ref().map_or(INF, |c| c[*a][*b]),
            _ => INF,
        }
    }

    /// Every reading the slots allow, as (symbols, cost).
    fn readings(&self, slots: &[char]) -> Vec<(Vec<usize>, f32)> {
        match slots {
            [s] => allowed(*s).iter().map(|&a| (vec![a], self.of(&[a]))).collect(),
            [s, t] => allowed(*s).iter().flat_map(|&a| allowed(*t).iter().map(move |&b| (vec![a, b], self.of(&[a, b])))).collect(),
            _ => (0..10).flat_map(|a| (0..10).map(move |b| (vec![a, 12, b], self.of(&[a, 12, b])))).collect(),
        }
    }
}

fn allowed(slot: char) -> &'static [usize] {
    match slot {
        's' => &[10, 11],
        'd' => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        // The first of two whole-degree digits: the game writes no leading zero ("-9.01", never
        // "-09.01").
        'n' => &[1, 2, 3, 4, 5, 6, 7, 8, 9],
        '.' => &[12],
        _ => &[13],
    }
}

fn missing(slot: char) -> f32 {
    match slot {
        '.' => MISSING_DOT,
        '°' => MISSING_DEGREE,
        _ => MISSING_OTHER,
    }
}

#[derive(Clone, Copy)]
enum Step {
    Start,
    Missing,
    Noise,
    One(usize),
    Two(usize, usize),
    Three(usize, usize),
}

/// One assignment of a run in the cheapest decode: run index, its starting format slot, its slots,
/// and its symbols.
struct Pick {
    run: usize,
    slot: usize,
    slots: Vec<char>,
    symbols: Vec<usize>,
}

/// The cheapest fit of runs to `format` (each run one slot, two slots, a digit-dot-digit, or
/// background); the text, its cost and the picks. A missing digit or sign is not a reading.
/// `digit_like`: runs shaped as a whole digit (in the digit band, full height). Such a run is not
/// noise once the text has begun and before it ends: dropping a thin "1" whose ink is little read
/// "+11.32" as "+1.32" at 100 % (1920x720 with the digits drawn at 12 px).
fn fit(costs: &[RunCosts], noise: &[f32], digit_like: &[bool], format: &[char]) -> Option<(String, f32, Vec<Pick>)> {
    let (n, m) = (costs.len(), format.len());
    let mut d = vec![vec![(INF, Step::Start); m + 1]; n + 1];
    d[0][0].0 = 0.0;
    for i in 0..=n {
        for j in 0..=m {
            let here = d[i][j].0;
            if here >= INF {
                continue;
            }
            if j < m {
                let c = here + missing(format[j]);
                if c < d[i][j + 1].0 {
                    d[i][j + 1] = (c, Step::Missing);
                }
            }
            if i == n {
                continue;
            }
            let c = here + noise[i];
            if !(digit_like[i] && j > 0 && j < m) && c < d[i + 1][j].0 {
                d[i + 1][j] = (c, Step::Noise);
            }
            let rc = &costs[i];
            if let Some(cc) = &rc.one
                && j < m
            {
                for &s in allowed(format[j]) {
                    let c = here + cc[s];
                    if c < d[i + 1][j + 1].0 {
                        d[i + 1][j + 1] = (c, Step::One(s));
                    }
                }
            }
            if let Some(cc) = &rc.two
                && j + 1 < m
            {
                for &a in allowed(format[j]) {
                    for &b in allowed(format[j + 1]) {
                        if rc.narrow && a != 1 && b != 1 {
                            continue;
                        }
                        let c = here + cc[a][b];
                        if c < d[i + 1][j + 2].0 {
                            d[i + 1][j + 2] = (c, Step::Two(a, b));
                        }
                    }
                }
            }
            if let Some(cc) = &rc.three
                && j + 2 < m
                && format[j..j + 3] == ['d', '.', 'd']
            {
                for (a, row) in cc.iter().enumerate() {
                    for (b, v) in row.iter().enumerate() {
                        let c = here + v;
                        if c < d[i + 1][j + 3].0 {
                            d[i + 1][j + 3] = (c, Step::Three(a, b));
                        }
                    }
                }
            }
        }
    }
    let total = d[n][m].0;
    if total >= INF {
        return None;
    }
    let (mut text, mut picks) = (Vec::new(), Vec::new());
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        match d[i][j].1 {
            Step::Noise => i -= 1,
            Step::Missing => {
                j -= 1;
                if !matches!(format[j], '.' | '°') {
                    return None;
                }
                text.push(format[j]);
            }
            Step::One(s) => {
                text.push(SYMBOLS[s]);
                i -= 1;
                j -= 1;
                picks.push(Pick { run: i, slot: j, slots: vec![format[j]], symbols: vec![s] });
            }
            Step::Two(a, b) => {
                text.push(SYMBOLS[b]);
                text.push(SYMBOLS[a]);
                i -= 1;
                j -= 2;
                picks.push(Pick { run: i, slot: j, slots: vec![format[j], format[j + 1]], symbols: vec![a, b] });
            }
            Step::Three(a, b) => {
                text.push(SYMBOLS[b]);
                text.push('.');
                text.push(SYMBOLS[a]);
                i -= 1;
                j -= 3;
                picks.push(Pick { run: i, slot: j, slots: vec!['d', '.', 'd'], symbols: vec![a, 12, b] });
            }
            Step::Start => return None,
        }
    }
    text.reverse();
    Some((text.into_iter().collect(), total, picks))
}

impl AimReader {
    pub fn new() -> Self {
        Self::with_scale(TextScale::REFERENCE)
    }

    pub fn with_scale(scale: TextScale) -> Self {
        let (glyphs, raw_glyphs, ink) = build_glyphs(scale.lines.1);
        let empty = (Plane::new(1, 1), 0.0);
        let mut reader = Self {
            scale,
            foreign_src: {
                let f: ForeignFile = serde_json::from_str(include_str!("../assets/foreign_labels.json")).expect("foreign labels asset");
                (plane_of(&f.elevation), plane_of(&f.azimuth))
            },
            foreign_half: (Plane::new(1, 1), 0.0),
            foreign_full: (Plane::new(1, 1), 0.0),
            foreign_az: Plane::new(1, 1),
            elev_ink: Plane::new(1, 1),
            az_ink: Plane::new(1, 1),
            label: empty.clone(),
            label_half: empty.clone(),
            label_mid: empty.clone(),
            label_mid_half: empty.clone(),
            label_bright: empty.clone(),
            label_bright_half: empty.clone(),
            az: empty.clone(),
            az_half: empty.clone(),
            az_mid: empty.clone(),
            az_mid_half: empty.clone(),
            az_bright: empty.clone(),
            az_bright_half: empty,
            glyphs,
            raw_glyphs,
            forward_sets: std::cell::RefCell::new(Vec::new()),
            ink,
            glyphs_line: scale.lines.1,
            digit_h: REF_DIGIT_H,
            base: REF_BASE,
            last: None,
            last_corrected: false,
            shadow_offsets: Vec::new(),
            shadow_first: 0,
            line_paths: std::cell::Cell::new([None; 2]),
            searches: 0,
            now_ms: None,
            strip_at_ms: None,
            deep_at_ms: None,
            label_now: None,
            labels_on_whiteness: false,
            searches_unread: 0,
            digits_on_whiteness: false,
            shifts: std::collections::VecDeque::new(),
            other_places: Vec::new(),
            new_place: None,
            line_dy: 0,
        };
        reader.set_scale(scale);
        reader
    }

    /// Rebuilds the shadow-aware label templates (mid-light dipole and bright/white shadow) and
    /// clears lazily built forward-model digit templates for the active scale and shadow offsets.
    fn rebuild_shadow_templates(&mut self) {
        let (dx, dy) = self.offsets().first().copied().unwrap_or((SHADOW_OFFSET, SHADOW_OFFSET));
        (self.label_mid, self.label_mid_half) = highpass_label(&label_rendered_on(&self.elev_ink, 160.0, dx, dy));
        (self.label_bright, self.label_bright_half) = highpass_label(&label_rendered_on(&self.elev_ink, 225.0, dx, dy));
        (self.az_mid, self.az_mid_half) = highpass_label(&label_rendered_on(&self.az_ink, 160.0, dx, dy));
        (self.az_bright, self.az_bright_half) = highpass_label(&label_rendered_on(&self.az_ink, 225.0, dx, dy));
        self.forward_sets.borrow_mut().clear();
    }

    /// Forward-model glyph templates for shadow offset index `i`, built once on first use.
    fn forward_set(&self, i: usize) -> Option<std::sync::Arc<ForwardSet>> {
        let offsets = self.offsets();
        let (ox, oy) = *offsets.get(i)?;
        let mut cache = self.forward_sets.borrow_mut();
        if cache.len() != offsets.len() {
            *cache = vec![None; offsets.len()];
        }
        if let Some(set) = &cache[i] {
            return Some(std::sync::Arc::clone(set));
        }
        let (sx, sy) = self.scale.digits;
        let set = std::sync::Arc::new(build_forward_set(&self.raw_glyphs, ox / sx.max(1e-3), oy / sy.max(1e-3)));
        cache[i] = Some(std::sync::Arc::clone(&set));
        Some(set)
    }

    /// The configuration's text scale; the label and glyph templates are redrawn for it.
    pub fn set_scale(&mut self, scale: TextScale) {
        self.scale = scale;
        if self.glyphs_line != scale.lines.1 {
            (self.glyphs, self.raw_glyphs, self.ink) = build_glyphs(scale.lines.1);
            self.glyphs_line = scale.lines.1;
        }
        let (sx, sy) = scale.label;
        // Render English labels at the screen's hinted line height, resize the inked glyph box to
        // reference geometry (`ref_box * scale.label`), then add `LABEL_PAD` zero margin so the
        // border does not compress the ink.
        let ref_elev = render_label_ink("Elevation", TextScale::REFERENCE.lines.0);
        let ref_az = render_label_ink("Azimuth", TextScale::REFERENCE.lines.0);
        let elev_src = render_label_ink("Elevation", scale.lines.0);
        let az_src = render_label_ink("Azimuth", scale.lines.0);
        let elev_w = ((ref_elev.width as f32 * sx).round() as usize).max(6);
        let elev_h = ((ref_elev.height as f32 * sy).round() as usize).max(4);
        self.elev_ink = pad_plane(&resize(&elev_src, elev_w, elev_h), LABEL_PAD);
        (self.label, self.label_half) = highpass_label(&self.elev_ink);
        let az_w = ((ref_az.width as f32 * sx).round() as usize).max(6);
        let az_h = ((ref_az.height as f32 * sy).round() as usize).max(4);
        self.az_ink = pad_plane(&resize(&az_src, az_w, az_h), LABEL_PAD);
        (self.az, self.az_half) = highpass_label(&self.az_ink);
        self.rebuild_shadow_templates();

        let b = blur(&self.foreign_src.0, LABEL_BLUR);
        let ramp = blur(&b, LABEL_HIGHPASS);
        let prepared = Plane { data: b.data.iter().zip(&ramp.data).map(|(a, r)| a - r).collect(), ..b };
        let t = resize(
            &prepared,
            ((prepared.width as f32 * sx).round() as usize).max(1),
            ((prepared.height as f32 * sy).round() as usize).max(1),
        );
        self.foreign_half = centred(resize(&t, t.width.div_ceil(2), t.height.div_ceil(2)));
        self.foreign_full = centred(t);
        let az = blur(&self.foreign_src.1, LABEL_BLUR);
        self.foreign_az = resize(&az, ((az.width as f32 * sx).round() as usize).max(8), ((az.height as f32 * sy).round() as usize).max(6));
        self.last = None;
    }

    pub fn scale(&self) -> TextScale {
        self.scale
    }

    /// The readout's drop shadow offsets to try in turn, in the view's px (the configuration's,
    /// `UiLayout::readout_shadow`); empty: the reference's 2 px scaled by the digits.
    pub fn set_shadow_offsets(&mut self, offsets: Vec<(f32, f32)>) {
        self.shadow_offsets = offsets;
        self.shadow_first = 0;
        self.rebuild_shadow_templates();
        self.last = None;
    }

    /// The value lines' offset below the reference rows (`fit`).
    pub fn set_line_offset(&mut self, dy: i32) {
        self.line_dy = dy;
        self.last = None;
    }

    pub fn line_offset(&self) -> i32 {
        self.line_dy
    }

    /// The best of `factors` (multiples of `base`) and `dys` (value-line offsets) that decodes both
    /// lines on this frame, by the decode's cost; `None` when none decodes. The label is searched at
    /// each factor, the lines at each offset under it. Costs about 20 ms per factor: run off the
    /// frame loop.
    pub fn fit(base: TextScale, view: &FrameView, client_origin: (i32, i32), factors: &[f32], dys: std::ops::RangeInclusive<i32>) -> Option<ReadoutFit> {
        let (ox, oy) = client_origin;
        let mut best: Option<ReadoutFit> = None;
        for &factor in factors {
            let mut reader = Self::with_scale(base.times(factor));
            let area = Area::from_view(view, ox + AREA.0, oy + AREA.1, AREA.2 as usize, AREA.3 as usize);
            let Some(&c) = reader.candidates(&area, ox, oy).first() else { continue };
            for dy in dys.clone() {
                reader.line_dy = dy;
                if let Some(r) = reader.decode_at(&area, &Shadows::none(), oy, c, false)
                    && best.is_none_or(|b| r.cost < b.cost)
                {
                    best = Some(ReadoutFit { factor, dy, cost: r.cost });
                }
            }
        }
        best
    }

    /// The frame rectangle (x, y, width, height) of the whole area the readout is searched in.
    pub fn whole_region(client_origin: (i32, i32)) -> (i32, i32, i32, i32) {
        (client_origin.0 + AREA.0, client_origin.1 + AREA.1, AREA.2, AREA.3)
    }

    /// The "Elevation" label's best score on this frame at `scale` (a quick look for a readout the
    /// current scale misses; `None` when no place scores).
    pub fn label_score_at(scale: TextScale, view: &FrameView, client_origin: (i32, i32)) -> Option<f32> {
        let (ox, oy) = client_origin;
        let reader = Self::with_scale(scale);
        let area = Area::from_view(view, ox + AREA.0, oy + AREA.1, AREA.2 as usize, AREA.3 as usize);
        reader.candidates(&area, ox, oy).first().map(|c| c.score)
    }

    /// The frame rectangle `find_rows` reads: the search area, `ROW_REACH` rows taller above and
    /// below.
    pub fn rows_region(client_origin: (i32, i32)) -> (i32, i32, i32, i32) {
        let (ox, oy) = client_origin;
        (ox + AREA.0, oy + AREA.1 - ROW_REACH, AREA.2, AREA.3 + 2 * ROW_REACH)
    }

    /// The readout looked for up to `ROW_REACH` rows above and below its rule, from a view holding
    /// `rows_region`: the rows it sits off the rule and its reading there. Found only where both
    /// lines decode under an "Elevation" label with the "Azimuth" label below it. The label is
    /// searched over the whole height (`candidates_over`), the lines decoded at the rows its place
    /// implies.
    pub fn find_rows(&self, view: &FrameView, client_origin: (i32, i32)) -> Option<(i32, AimReading)> {
        let (ox, oy) = client_origin;
        let (ax, ay, aw, ah) = Self::rows_region(client_origin);
        let area = Area::from_view(view, ax, ay, aw as usize, ah as usize);
        for c in self.candidates_over(&area, ox, oy, ROW_REACH) {
            let az = self.az_score(&area, self.centre(c), c.y as f32);
            if debug_on() {
                eprintln!("  rows: label candidate x {} y {} score {:.2}, azimuth label {az:.2}", c.x, c.y, c.score);
            }
            if az < AZ_MIN {
                continue;
            }
            // The rows next to the label's own first; farther only when none of them decodes.
            let at = c.y - oy - LABEL_TOP;
            let will_shadow = c.score >= SHADOW_LABEL && az >= SHADOW_AZ && c.score.max(az) >= SHADOW_PAIR_MAX;
            let decode = |rows: &mut dyn Iterator<Item = i32>, sh: &Shadows, skip_bright: bool| {
                rows.filter_map(|s| self.decode_at(&area, sh, oy + s, c, skip_bright).map(|r| (s, r))).min_by_key(|(s, r)| (r.cost, (s - at).abs()))
            };
            let best = decode(&mut (at - 1..=at + 1), &Shadows::none(), will_shadow)
                .or_else(|| decode(&mut (2..=ROW_FINE).flat_map(|d| [at - d, at + d]), &Shadows::none(), will_shadow))
                .or_else(|| {
                    will_shadow
                        .then(|| decode(&mut (at - 1..=at + 1), &self.shadows_for_search(0), true))
                        .flatten()
                });
            if best.is_some() {
                return best;
            }
        }
        None
    }

    /// Whether the last reading came from the forward shadow model (ground about as bright as the
    /// glyphs or crossed by a brightness cliff).
    pub fn last_from_shadow(&self) -> bool {
        self.last.is_some() && self.last_corrected
    }

    /// Frame y of the (label, value) line centres for elevation and azimuth.
    pub fn line_centers(client_origin: (i32, i32)) -> [(i32, i32); 2] {
        let oy = client_origin.1;
        let label_mid = 7;
        let value_mid = ROWS as i32 / 2;
        [
            (oy + LABEL_TOP + label_mid, oy + ELEVATION_TOP + value_mid),
            (
                oy + LABEL_TOP + (AZIMUTH_TOP - ELEVATION_TOP) + label_mid,
                oy + AZIMUTH_TOP + value_mid,
            ),
        ]
    }

    /// The frame rectangle (x, y, width, height) to read back: the columns around the last place
    /// once the readout is found (`read_near`), the whole search area otherwise (`read`). The HUD
    /// reads back only this (the whole area every frame was 737 KB against about 150 KB, and the
    /// graphics driver's threads took 0.06–0.10 core instead of 0.04, measured in play).
    pub fn wanted_region(&self, client_origin: (i32, i32)) -> (i32, i32, i32, i32) {
        let (ox, oy) = client_origin;
        let (ax, ay, aw, ah) = (ox + AREA.0, oy + AREA.1, AREA.2, AREA.3);
        match self.last {
            Some(c) => {
                let (x0, x1) = self.near(c, ax, aw);
                (x0, ay, x1 - x0, ah)
            }
            None => (ax, ay, aw, ah),
        }
    }

    /// Frame columns x0..x1 that reading at candidate `c` looks at, within the search area: both
    /// value lines' windows (`HALF` digit widths each side of the label's centre, the bilinear
    /// sample and the third-pixel phases) and the "Azimuth" label's window with its blur, plus
    /// `NEAR_MARGIN`. Two windows each side of the label would read back 322 px.
    fn near(&self, c: Candidate, ax: i32, aw: i32) -> (i32, i32) {
        let cx = self.centre(c);
        let line = HALF as f32 * self.scale.digits.0 + 2.0;
        let az = self.az.0.width as f32 / 2.0 + 6.0 + (LABEL_BLUR * 4.0).ceil() + 1.0;
        let half = line.max(az) + NEAR_MARGIN as f32;
        let x0 = ((cx - half).floor() as i32).max(ax);
        let x1 = ((cx + half).ceil() as i32).min(ax + aw);
        (x0, x1.max(x0 + 1))
    }

    /// The label's score for a reading at the last place `c`: made again when due.
    fn label_again(&mut self, area: &Area, oy: i32, c: Candidate) -> f32 {
        if let (Some((score, at)), Some(now)) = (self.label_now, self.now_ms)
            && now.saturating_sub(at) < LABEL_AGAIN_MS
        {
            return score;
        }
        let score = self.label_at(area, oy, c);
        self.label_now = self.now_ms.map(|now| (score, now));
        score
    }

    /// The "Elevation" label's match at `c` itself, on the plane the labels were last found on
    /// (`AimReading::label`).
    fn label_at(&self, area: &Area, oy: i32, c: Candidate) -> f32 {
        let strip = (LABEL_STRIP.1 - LABEL_STRIP.0) as usize;
        let elev: [(&(Plane, f32), &[f32]); 2] = [(&self.label, &[1.0]), (&self.label_bright, &[1.0])];
        let on = |area: &Area| self.fine_near(area, (c.x, c.y), 0, oy + LABEL_TOP + LABEL_STRIP.0, strip, &elev, false, 0.0, -1.0);
        let found = if self.labels_on_whiteness { on(&area.whiteness_labels()) } else { on(area) };
        found.map_or(0.0, |f| f.score)
    }

    /// Whether the readout's place is known: `wanted_region` is then the columns around it.
    pub fn knows_place(&self) -> bool {
        self.last.is_some()
    }

    /// The readout at the last place only, from a view holding just `wanted_region` (what the HUD
    /// reads back while the place is known). `None` when there is no last place or it does not
    /// read there: the place is forgotten, `wanted_region` becomes the whole area, and `read` on
    /// that (read back from the same frame) searches it.
    pub fn read_near(&mut self, view: &FrameView, client_origin: (i32, i32)) -> Option<AimResult> {
        let c = self.last?;
        let (ax, ay, aw, ah) = (client_origin.0 + AREA.0, client_origin.1 + AREA.1, AREA.2, AREA.3);
        let (x0, x1) = self.near(c, ax, aw);
        let area = Area::from_view(view, x0, ay, (x1 - x0) as usize, ah as usize);
        let az = self.az_score(&area, self.centre(c), c.y as f32);
        // At the last place the digits are read whatever the "Azimuth" label scores: on bright
        // sand or cliffs the small grey label washes out while the white digits still read. The
        // decode's own checks keep wrong readings out.
        // Try the last-used plain plane with the forward shadow model first, then the alternate
        // plain plane (without repeating the forward model, which always reads the lowest channel).
        let shadows = self.shadows();
        let first = area.digits_on(self.digits_on_whiteness);
        if let Some(r) = self.decode_at(&first, &shadows, client_origin.1, c, true) {
            if let Some(i) = shadows.hit.get() {
                self.shadow_first = i;
            }
            self.last_corrected = shadows.hit.get().is_some();
            return Some(AimResult::Read(AimReading { label: self.label_again(&area, client_origin.1, c), ..r }));
        }
        let alt = area.digits_on(!self.digits_on_whiteness);
        if let Some(r) = self.decode_at(&alt, &Shadows::none(), client_origin.1, c, true) {
            self.last_corrected = false;
            self.digits_on_whiteness = !self.digits_on_whiteness;
            return Some(AimResult::Read(AimReading { label: self.label_again(&area, client_origin.1, c), ..r }));
        }
        if debug_on() {
            eprintln!("  cached place {c:?} failed (az {az:.2})");
        }
        self.last = None;
        None
    }

    /// The readout from a view holding the whole search area (`wanted_region` with no last place):
    /// the last place first, then every candidate.
    /// The readout's labels translated to Chinese where the English ones belong: the translated
    /// elevation label's best match along the label strip (half resolution, then refined), and
    /// the translated azimuth label under it. Evidence of a game whose text is not English, which
    /// the reader does not read; looked for only when the English labels are not found.
    pub fn foreign_labels(&self, view: &FrameView, client_origin: (i32, i32)) -> Option<ForeignLabels> {
        let (ox, oy) = client_origin;
        let area = Area::from_view(view, ox + AREA.0, oy + AREA.1, AREA.2 as usize, AREA.3 as usize);
        // The English labels' strip, taller where the translated label (full-height glyphs) does
        // not fit in it: at small display scalings the text is larger against the bottom group.
        let (ht, htt) = &self.foreign_half;
        let strip = (LABEL_STRIP.1 - LABEL_STRIP.0) as usize;
        let extra = (2 * (ht.height + 2)).saturating_sub(strip);
        let (x0, y0) = (ox + LABEL_SEARCH.0, oy + LABEL_TOP + LABEL_STRIP.0 - (extra / 2) as i32);
        let w = (LABEL_SEARCH.1 - LABEL_SEARCH.0) as usize;
        let half = self.prepared_rows(&area, x0, y0, w, strip + extra, true);
        if ht.height > half.height || ht.width > half.width {
            return None;
        }
        let (res, sd) = match_template(&half, ht, *htt);
        let mut best: Option<(f32, usize, usize, f32)> = None;
        for sign in [1.0f32, -1.0] {
            for y in 0..res.height {
                for x in 0..res.width {
                    if sd.at(x, y) < LABEL_MIN_STD * COARSE_STD {
                        continue;
                    }
                    let v = sign * res.at(x, y);
                    if best.is_none_or(|b| v > b.0) {
                        best = Some((v, x, y, sign));
                    }
                }
            }
        }
        let (_, hx, hy, sign) = best?;
        // Full resolution around the coarse peak.
        let (ft, ftt) = &self.foreign_full;
        let (fx0, fy0) = (x0 + 2 * hx as i32 - 4, y0 + 2 * hy as i32 - 4);
        let full = self.prepared_rows(&area, fx0, fy0, ft.width + 8, ft.height + 8, false);
        let (res, _) = match_template(&full, ft, *ftt);
        let (mut score, mut at) = (-1.0f32, (0usize, 0usize));
        for y in 0..res.height {
            for x in 0..res.width {
                let v = sign * res.at(x, y);
                if v > score {
                    (score, at) = (v, (x, y));
                }
            }
        }
        let left = fx0 + at.0 as i32;
        let top = fy0 + at.1 as i32;
        let centre = left as f32 + ft.width as f32 / 2.0;
        // The azimuth label at the readout's spacing under it (flat windows left out: at the
        // area's edge they are zeros).
        let t = &self.foreign_az;
        let az_top = top as f32 + (AZIMUTH_TOP - ELEVATION_TOP) as f32;
        let (ay0, ax0) = (az_top.round() as i32 - 5, (centre - t.width as f32 / 2.0).round() as i32 - 6);
        let win = blur(&area.crop(ax0, ay0, t.width + 12, t.height + 10), LABEL_BLUR);
        let (t, tt) = centred(t.clone());
        let (res, sd) = match_template(&win, &t, tt);
        let azimuth = res.data.iter().zip(&sd.data).filter(|(_, s)| **s >= LABEL_MIN_STD).fold(-1.0f32, |m, (v, _)| m.max(sign * v));
        // The English label laid where the translated one matched: on snow or sand whose English
        // labels wash out, the translated template must not stand in for them.
        let (lt, ltt) = &self.label;
        let ex0 = (centre - lt.width as f32 / 2.0).round() as i32 - 4;
        let english_win = self.prepared_rows(&area, ex0, top - 4, lt.width + 8, lt.height + 8, false);
        let (res, sd) = match_template(&english_win, lt, *ltt);
        let english = res.data.iter().zip(&sd.data).filter(|(_, s)| **s >= LABEL_MIN_STD * COARSE_STD).fold(-1.0f32, |m, (v, _)| m.max(v.abs()));
        // And the value lines decode under them: a readout is there.
        let c = Candidate { score, x: (centre - lt.width as f32 / 2.0).round() as i32, y: top };
        // The game's value-line offset is learnt from English readings, which a translated game
        // never gives: the lines are tried a little above and below the reference rows.
        let labels = score >= FOREIGN_MIN_SCORE
            && azimuth >= FOREIGN_MIN_AZIMUTH
            && english <= FOREIGN_MAX_ENGLISH
            && score - english >= FOREIGN_OVER_ENGLISH;
        let digits = labels && FOREIGN_LINE_DYS.iter().any(|&dy| [false, true].into_iter().any(|white| self.decode_lines(&area.digits_on(white), &Shadows::none(), oy, c, self.line_dy + dy, false).is_some()));
        Some(ForeignLabels { score, azimuth, english, digits, centre: centre.round() as i32, found: digits })
    }

    /// The time of the frame about to be read (ms, any clock that only goes forward), which paces
    /// the searches of the whole strip (`STRIP_SEARCH_MS`).
    pub fn set_clock(&mut self, now_ms: u64) {
        self.now_ms = Some(now_ms);
    }

    /// A place the readout was found at off the bar's rule since the last call (frame x of its
    /// anchor), kept and looked at from then on.
    pub fn take_new_place(&mut self) -> Option<i32> {
        self.new_place.take()
    }

    /// The readout's anchor from the places the bar's rule gives, as learnt here (`PLACE_SHIFT`).
    pub fn place_shift(&self) -> f32 {
        if self.shifts.is_empty() {
            return PLACE_SHIFT;
        }
        let mut s: Vec<f32> = self.shifts.iter().copied().collect();
        s.sort_by(f32::total_cmp);
        s[s.len() / 2]
    }

    /// The places (client x of the anchor) the readout is looked for at: beside centred bars of
    /// 1–9 cells moved by the learnt shift, then those it was read at off them.
    fn places(&self) -> Vec<f32> {
        let shift = self.place_shift();
        (1..=9).map(|n| crate::bar::centred_readout_anchor(n) as f32 + shift).chain(self.other_places.iter().copied()).collect()
    }

    pub fn read(&mut self, view: &FrameView, client_origin: (i32, i32)) -> AimResult {
        let (ox, oy) = client_origin;
        let (ax, ay, aw, ah) = (ox + AREA.0, oy + AREA.1, AREA.2, AREA.3);
        // The last place, already read again by `read_near`, plainly and with the forward model.
        let tried = self.last;
        if let Some(r) = self.read_near(view, client_origin) {
            return r;
        }
        let base = Area::from_view(view, ax, ay, aw as usize, ah as usize);
        let shadows = self.shadows_for_search(self.searches);
        let deep = self.now_ms.zip(self.deep_at_ms).is_none_or(|(now, at)| now.saturating_sub(at) >= DEEP_MS);
        if deep {
            self.deep_at_ms = self.now_ms;
            // Counted by the searches that use the shadows, so that each offset has its turn.
            self.searches = self.searches.wrapping_add(1);
        }
        let places = self.places();
        let mut sure = None;
        // The places whose labels look best (on bright sand the grey labels wash out of the lowest
        // channel and stand out of the sand's whiteness; on snow they are found by their drop shadow
        // in the lowest channel), each matched at full resolution and read: plainly, and in a deep
        // search through the forward shadow model and, failing that, with the rescue templates.
        for look in self.look_at_places(&base, ox, oy, &places).into_iter().take(PLACES_READ) {
            let area = if look.white { base.whiteness_labels() } else { base.clone() };
            let candidates = self.look_candidates(&area, oy, &look);
            if let Some(r) = self.read_candidates(&base, &area, oy, candidates, tried, deep.then_some(&shadows), look.white, &mut sure) {
                return self.read_at_place(r, ox);
            }
            if !deep {
                continue;
            }
            for (c, elev_sc, az_sc) in self.rescue_candidates(&base, oy, &look) {
                if debug_on() {
                    eprintln!("  rescue candidate x {} y {} elev {:.2} az {:.2}", c.x, c.y, elev_sc, az_sc);
                }
                if tried.is_some_and(|l| l.x == c.x && l.y == c.y) {
                    continue;
                }
                if let Some(r) = self.decode_at(&base.digits_on(false), &shadows, oy, c, true) {
                    if let Some(i) = shadows.hit.get() {
                        self.shadow_first = i;
                    }
                    self.last = Some(c);
                    self.last_corrected = shadows.hit.get().is_some();
                    (self.labels_on_whiteness, self.searches_unread, self.digits_on_whiteness) = (false, 0, false);
                    return self.read_at_place(r, ox);
                }
                if let Some(r) = self.decode_at(&base.digits_on(true), &Shadows::none(), oy, c, true) {
                    self.last = Some(c);
                    self.last_corrected = false;
                    (self.labels_on_whiteness, self.searches_unread, self.digits_on_whiteness) = (false, 0, true);
                    return self.read_at_place(r, ox);
                }
            }
        }
        // Now and then the whole strip: the labels on one plane (the other one every other time). A
        // sure label on white ground has its value lines read through the shadow model only.
        let due = self.now_ms.zip(self.strip_at_ms).is_none_or(|(now, at)| now.saturating_sub(at) >= STRIP_SEARCH_MS);
        if due {
            self.strip_at_ms = self.now_ms;
            let white = self.labels_on_whiteness != (self.searches_unread % 2 == 1);
            self.searches_unread += 1;
            let area = if white { base.whiteness_labels() } else { base.clone() };
            if let Some(r) = self.read_candidates(&base, &area, oy, self.candidates(&area, ox, oy), tried, Some(&shadows), white, &mut sure) {
                return self.read_at_place(r, ox);
            }
        }
        self.last = None;
        match sure {
            Some(c) => AimResult::Unreadable {
                anchor_x: self.centre(c).round() as i32,
                label_x: c.x,
            },
            None => AimResult::Absent,
        }
    }

    /// Label candidates `candidates` (found on the labels' plane `white`) read in turn: plainly on
    /// both digit planes, then, with `shadows`, through the forward shadow model when the labels are
    /// sure enough for it. Notes the first label sure enough to call the readout unreadable in
    /// `sure`.
    #[allow(clippy::too_many_arguments)]
    fn read_candidates(&mut self, base: &Area, area: &Area, oy: i32, candidates: Vec<Candidate>, tried: Option<Candidate>, shadows: Option<&Shadows>, white: bool, sure: &mut Option<Candidate>) -> Option<AimReading> {
        let mut shadow_tries = 0;
        for c in candidates {
            let tried_here = tried.is_some_and(|l| l.x == c.x && l.y == c.y);
            let cx = self.centre(c);
            let az = self.az_score(area, cx, c.y as f32);
            if debug_on() {
                eprintln!("  label candidate x {} y {} score {:.2}, azimuth label {az:.2}", c.x, c.y, c.score);
            }
            if az < AZ_MIN {
                continue;
            }
            if sure.is_none() && c.score >= UNREADABLE_LABEL && az >= UNREADABLE_AZ {
                *sure = Some(c);
            }
            if tried_here {
                continue;
            }
            // A label sure enough for the forward model: its plain decode leaves bright ground to it.
            // The first such labels are counted whether or not the model is tried, so the ones after
            // them get the whole plain decode.
            let shadow_fit = c.score >= SHADOW_LABEL && az >= SHADOW_AZ && c.score.max(az) >= SHADOW_PAIR_MAX && shadow_tries < SHADOW_CANDIDATES;
            if shadow_fit {
                shadow_tries += 1;
            }
            for digits_white in [self.digits_on_whiteness, !self.digits_on_whiteness] {
                if let Some(r) = self.decode_at(&area.digits_on(digits_white), &Shadows::none(), oy, c, shadow_fit) {
                    self.last = Some(c);
                    self.last_corrected = false;
                    (self.labels_on_whiteness, self.searches_unread, self.digits_on_whiteness) = (white, 0, digits_white);
                    return Some(r);
                }
            }
            // The label is likely there but plain digits did not decode: on bright white or snowy
            // ground or across brightness cliffs the forward shadow model carries them.
            if let Some(shadows) = shadows.filter(|_| shadow_fit) {
                if debug_on() {
                    eprintln!("  forward-model digits under the label at {}", c.x);
                }
                if let Some(r) = self.decode_at(&base.digits_on(false), shadows, oy, c, true) {
                    if let Some(i) = shadows.hit.get() {
                        self.shadow_first = i;
                    }
                    self.last = Some(c);
                    self.last_corrected = shadows.hit.get().is_some();
                    (self.labels_on_whiteness, self.searches_unread, self.digits_on_whiteness) = (white, 0, false);
                    return Some(r);
                }
            }
        }
        None
    }

    /// A reading a search found, its place learnt: near one of the bar's places its offset joins the
    /// shift; elsewhere the place is kept (`take_new_place`).
    fn read_at_place(&mut self, r: AimReading, ox: i32) -> AimResult {
        self.label_now = self.now_ms.map(|now| (r.label, now));
        let at = (r.anchor_x - ox) as f32;
        let nearest = (1..=9).map(|n| at - crate::bar::centred_readout_anchor(n) as f32).min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(f32::INFINITY);
        if (nearest - self.place_shift()).abs() <= PLACE_REACH as f32 {
            if self.shifts.len() == SHIFTS_KEPT {
                self.shifts.pop_front();
            }
            self.shifts.push_back(nearest);
        } else if self.other_places.iter().all(|p| (p - at).abs() > PLACE_REACH as f32) {
            if self.other_places.len() == OTHER_PLACES {
                self.other_places.remove(0);
            }
            self.other_places.push(at);
            self.new_place = Some(r.anchor_x);
        }
        AimResult::Read(r)
    }

    /// The shadow offsets to try (view px). Development: `MTC_AIM_SHADOW="x,y;x,y"` gives them
    /// (read once; ignored when it gives none).
    fn offsets(&self) -> Vec<(f32, f32)> {
        static FROM_ENV: std::sync::LazyLock<Vec<(f32, f32)>> = std::sync::LazyLock::new(|| {
            std::env::var("MTC_AIM_SHADOW").map_or_else(
                |_| Vec::new(),
                |v| {
                    v.split(';')
                        .filter_map(|pair| {
                            let f: Vec<f32> = pair.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                            (f.len() == 2).then(|| (f[0], f[1]))
                        })
                        .collect()
                },
            )
        });
        if !FROM_ENV.is_empty() {
            return FROM_ENV.clone();
        }
        if self.shadow_offsets.is_empty() {
            let (sx, sy) = self.scale.digits;
            return vec![(SHADOW_OFFSET * sx, SHADOW_OFFSET * sy)];
        }
        self.shadow_offsets.clone()
    }

    /// All shadow offsets in priority order (last-working offset first).
    fn shadows(&self) -> Shadows {
        let n = self.offsets().len();
        let first = if self.shadow_first < n { self.shadow_first } else { 0 };
        let order = std::iter::once(first).chain((0..n).filter(|&i| i != first)).collect();
        Shadows {
            order,
            hit: std::cell::Cell::new(None),
        }
    }

    /// Shadow offsets to try during a full-area search: the two primary offsets immediately
    /// (nearest rounded screen offsets) plus one rotating extra offset per search when more exist.
    fn shadows_for_search(&self, turn: usize) -> Shadows {
        let all = self.shadows();
        if all.order.len() <= 2 {
            return all;
        }
        let mut order = vec![all.order[0], all.order[1]];
        let extra = all.order[2 + turn % (all.order.len() - 2)];
        order.push(extra);
        Shadows {
            order,
            hit: std::cell::Cell::new(None),
        }
    }

    /// Frame x of a candidate label's centre.
    fn centre(&self, c: Candidate) -> f32 {
        c.x as f32 + self.label.0.width as f32 / 2.0
    }

    /// The label strip from frame (x0, y0), `w` wide: lowest channel, blurred, broad ramps removed.
    fn prepared_strip(&self, area: &Area, x0: i32, y0: i32, w: usize, half: bool) -> Plane {
        self.prepared_rows(area, x0, y0, w, (LABEL_STRIP.1 - LABEL_STRIP.0) as usize, half)
    }

    /// As `prepared_strip`, `h` rows tall.
    fn prepared_rows(&self, area: &Area, x0: i32, y0: i32, w: usize, h: usize, half: bool) -> Plane {
        let raw = area.crop(x0, y0, w, h);
        let (raw, k) = if half {
            (
                resize(&raw, raw.width.div_ceil(2), raw.height.div_ceil(2)),
                0.5,
            )
        } else {
            (raw, 1.0)
        };
        let b = blur(&raw, LABEL_BLUR * k);
        let ramp = blur(&b, LABEL_HIGHPASS * k);
        Plane {
            data: b.data.iter().zip(&ramp.data).map(|(a, r)| a - r).collect(),
            ..b
        }
    }

    /// Places the label may be, best first, at least `LABEL_APART` apart: the row searched at half
    /// resolution, the best places refined at full resolution.
    fn candidates(&self, area: &Area, ox: i32, oy: i32) -> Vec<Candidate> {
        let (x0, y0) = (ox + LABEL_SEARCH.0, oy + LABEL_TOP + LABEL_STRIP.0);
        let half = self.prepared_strip(
            area,
            x0,
            y0,
            (LABEL_SEARCH.1 - LABEL_SEARCH.0) as usize,
            true,
        );
        let (ht, htt) = &self.label_half;
        if ht.height > half.height || ht.width > half.width {
            return Vec::new();
        }
        let (res, sd) = match_template(&half, ht, *htt);
        // coarse peaks: (score, half x, half y)
        let mut coarse: Vec<(f32, usize, usize, f32)> = Vec::new();
        for sign in [1.0f32, -1.0] {
            for x in 0..res.width {
                let (mut best, mut row) = (-1.0f32, 0usize);
                for y in 0..res.height {
                    let v = if sd.at(x, y) < LABEL_MIN_STD * COARSE_STD {
                        -1.0
                    } else {
                        sign * res.at(x, y)
                    };
                    if v > best {
                        best = v;
                        row = y;
                    }
                }
                if best >= COARSE_MIN {
                    coarse.push((best, x, row, sign));
                }
            }
        }
        coarse.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
        let mut seeds: Vec<(f32, usize, usize, f32)> = Vec::new();
        for c in coarse {
            if seeds
                .iter()
                .all(|s| (c.1 as i32 - s.1 as i32).abs() >= COARSE_APART || s.3 != c.3)
            {
                seeds.push(c);
                if seeds.len() == COARSE_SEEDS {
                    break;
                }
            }
        }
        let mut peaks: Vec<Candidate> = seeds.into_iter().filter_map(|(_, hx, hy, sign)| self.refine(area, x0, y0, hx, hy, sign)).collect();
        peaks.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(b.x.cmp(&a.x))
                .then(b.y.cmp(&a.y))
        });
        let mut out: Vec<Candidate> = Vec::new();
        for p in peaks {
            if out.iter().all(|q| (p.x - q.x).abs() >= LABEL_APART) {
                out.push(p);
                if out.len() == LABEL_CANDIDATES {
                    break;
                }
            }
        }
        out
    }

    /// A coarse place (half-resolution column `hx`, row `hy` of a strip whose top-left is frame
    /// (`x0`, `y0`)) refined at full resolution, on a strip as tall as the label's from `y0`;
    /// `None` when no place near it scores.
    fn refine(&self, area: &Area, x0: i32, y0: i32, hx: usize, hy: usize, sign: f32) -> Option<Candidate> {
        let mut best: Option<Candidate> = None;
        let (t, tt, use_sign, range) = if sign < 0.0 {
            (&self.label_bright.0, self.label_bright.1, 1.0f32, -4i32..=2)
        } else {
            (&self.label.0, self.label.1, sign, -2i32..=2)
        };
        let lx0 = x0 + 2 * hx as i32 - REFINE_MARGIN;
        let local = self.prepared_strip(area, lx0, y0, t.width + 2 * REFINE_MARGIN as usize, false);
        for dy in range.clone() {
            for dx in range.clone() {
                let (x, y) = (REFINE_MARGIN + dx, 2 * hy as i32 + dy);
                if x < 0 || y < 0 || x as usize + t.width > local.width || y as usize + t.height > local.height {
                    continue;
                }
                let (v, s) = ncc_at(&local, x as usize, y as usize, t, tt);
                let v = use_sign * v;
                if s < LABEL_MIN_STD || v < LABEL_MIN {
                    continue;
                }
                if best.is_none_or(|b| v > b.score) {
                    best = Some(Candidate { score: v, x: lx0 + x, y: y0 + y });
                }
            }
        }
        best
    }

    /// Places the label may be over the label strip's rows and `reach` rows above and below them
    /// (`find_rows`), best first: the whole height matched once at half resolution, every local
    /// peak down each column a seed, the seeds apart from each other in columns or rows refined
    /// at full resolution on a strip placed round them as the label's strip is round the rule.
    fn candidates_over(&self, area: &Area, ox: i32, oy: i32, reach: i32) -> Vec<Candidate> {
        let strip = (LABEL_STRIP.1 - LABEL_STRIP.0) as usize;
        let (x0, y0) = (ox + LABEL_SEARCH.0, oy + LABEL_TOP + LABEL_STRIP.0 - reach);
        let half = self.prepared_rows(area, x0, y0, (LABEL_SEARCH.1 - LABEL_SEARCH.0) as usize, strip + 2 * reach as usize, true);
        let (ht, htt) = &self.label_half;
        if ht.height > half.height || ht.width > half.width {
            return Vec::new();
        }
        let (res, sd) = match_template(&half, ht, *htt);
        let mut coarse: Vec<(f32, usize, usize, f32)> = Vec::new();
        for sign in [1.0f32, -1.0] {
            let v = |x: usize, y: usize| if sd.at(x, y) < LABEL_MIN_STD * COARSE_STD { -1.0 } else { sign * res.at(x, y) };
            for x in 0..res.width {
                for y in 0..res.height {
                    let here = v(x, y);
                    if here >= COARSE_MIN && (y == 0 || v(x, y - 1) <= here) && (y + 1 == res.height || v(x, y + 1) < here) {
                        coarse.push((here, x, y, sign));
                    }
                }
            }
        }
        coarse.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)).then(b.2.cmp(&a.2)));
        let rows_apart = (ht.height / 2).max(2) as i32;
        let mut seeds: Vec<(f32, usize, usize, f32)> = Vec::new();
        for c in coarse {
            if seeds.iter().all(|s| (c.1 as i32 - s.1 as i32).abs() >= COARSE_APART || (c.2 as i32 - s.2 as i32).abs() >= rows_apart || s.3 != c.3) {
                seeds.push(c);
                if seeds.len() == COARSE_SEEDS * ROW_SEED_FACTOR {
                    break;
                }
            }
        }
        // Each seed refined on a strip whose top is as far above it as the rule's strip top is above
        // the label's rule row.
        let above = -LABEL_STRIP.0;
        let mut peaks: Vec<Candidate> =
            seeds.into_iter().filter_map(|(_, hx, hy, sign)| self.refine(area, x0, y0 + 2 * hy as i32 - above, hx, above as usize / 2, sign)).collect();
        peaks.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.x.cmp(&a.x)).then(b.y.cmp(&a.y)));
        let mut out: Vec<Candidate> = Vec::new();
        for p in peaks {
            if out.iter().all(|q| (p.x - q.x).abs() >= LABEL_APART || (p.y - q.y).abs() >= 2 * rows_apart) {
                out.push(p);
                if out.len() == ROW_CANDIDATES {
                    break;
                }
            }
        }
        out
    }

    /// Best NCC of a 3-template family (`plain ±1`, `mid +1`, `bright +1`) across a prepared window.
    fn best_label_match(win: &Plane, plain: &(Plane, f32), mid: &(Plane, f32), bright: &(Plane, f32), min_sd: f32) -> f32 {
        let mut best = -1.0f32;
        for (tmpl, abs_sign) in [(plain, true), (mid, false), (bright, false)] {
            if tmpl.0.width > win.width || tmpl.0.height > win.height {
                continue;
            }
            let (res, sd) = match_template(win, &tmpl.0, tmpl.1);
            for (v, s) in res.data.iter().zip(&sd.data) {
                if *s < min_sd {
                    continue;
                }
                let score = if abs_sign { v.abs() } else { *v };
                if score > best {
                    best = score;
                }
            }
        }
        best
    }

    /// The "Azimuth" label where it belongs under an "Elevation" label whose top is at `ly`,
    /// high-passed identically to the "Elevation" strip and scored across plain, mid-light dipole,
    /// and bright/white shadow templates.
    fn az_score(&self, area: &Area, cx: f32, ly: f32) -> f32 {
        self.az_score_inner(area, cx, ly, false)
    }

    fn az_score_inner(&self, area: &Area, cx: f32, ly: f32, soft_clip: bool) -> f32 {
        let t = &self.az.0;
        let top = ly + (AZIMUTH_TOP - ELEVATION_TOP) as f32;
        let (y0, x0) = (
            top.round() as i32 - 5,
            (cx - t.width as f32 / 2.0).round() as i32 - 6,
        );
        let mut win = self.prepared_rows(area, x0, y0, t.width + 12, t.height + 10, false);
        if soft_clip {
            win = soft_clip_plane(&win, LABEL_SOFT_CLIP);
        }
        Self::best_label_match(&win, &self.az, &self.az_mid, &self.az_bright, LABEL_MIN_STD * 0.5)
    }

    /// The best match of `templates` (half resolution, each with the signs its score counts with)
    /// whose left edge stands within `LOOK_REACH` columns of frame x `left`, in `half`: the label
    /// strip prepared at half resolution from frame (`x0`, `y0`). The score and the frame x, y of the
    /// template's top-left.
    fn coarse_near(half: &Plane, (x0, y0): (i32, i32), left: i32, templates: &[(&(Plane, f32), &[f32])]) -> Option<(f32, i32, i32)> {
        let c0 = ((left - LOOK_REACH - x0) / 2).max(0) as usize;
        let c1 = ((left + LOOK_REACH - x0) / 2).max(0) as usize;
        let mut best: Option<(f32, i32, i32)> = None;
        for &((t, tt), signs) in templates {
            if t.height > half.height || c0 + t.width > half.width {
                continue;
            }
            let sub = sub_plane(half, c0, 0, (c1 - c0 + t.width).min(half.width - c0), half.height);
            let (res, sd) = match_template(&sub, t, *tt);
            for y in 0..res.height {
                for x in 0..res.width {
                    if sd.at(x, y) < LABEL_MIN_STD * COARSE_STD * 0.6 {
                        continue;
                    }
                    for &sign in signs {
                        let v = sign * res.at(x, y);
                        if best.is_none_or(|b| v > b.0) {
                            best = Some((v, x0 + 2 * (c0 + x) as i32, y0 + 2 * y as i32));
                        }
                    }
                }
            }
        }
        best
    }

    /// The best full-resolution match of `templates` whose top-left stands within `reach` px of
    /// frame (`x`, `y`), on a strip `h` rows tall from frame row `y0` (soft-clamped with `clip`);
    /// `None` where none scores `min` with a spread of `min_sd`.
    #[allow(clippy::too_many_arguments)]
    fn fine_near(&self, area: &Area, (x, y): (i32, i32), reach: i32, y0: i32, h: usize, templates: &[(&(Plane, f32), &[f32])], clip: bool, min_sd: f32, min: f32) -> Option<Candidate> {
        let widest = templates.iter().map(|(t, _)| t.0.width).max()?;
        let x0 = x - reach - PLACE_PAD;
        let mut local = self.prepared_rows(area, x0, y0, widest + 2 * (reach + PLACE_PAD) as usize, h, false);
        if clip {
            local = soft_clip_plane(&local, LABEL_SOFT_CLIP);
        }
        let c0 = PLACE_PAD as usize;
        let mut best: Option<Candidate> = None;
        for &((t, tt), signs) in templates {
            if t.height > local.height || c0 + t.width > local.width {
                continue;
            }
            let r0 = (y - reach - y0).clamp(0, (local.height - t.height) as i32) as usize;
            let r1 = (y + reach - y0).clamp(0, (local.height - t.height) as i32) as usize;
            let sub = sub_plane(&local, c0, r0, (2 * reach as usize + t.width).min(local.width - c0), r1 - r0 + t.height);
            let (res, sd) = match_template(&sub, t, *tt);
            for ry in 0..res.height {
                for rx in 0..res.width {
                    if sd.at(rx, ry) < min_sd {
                        continue;
                    }
                    for &sign in signs {
                        let v = sign * res.at(rx, ry);
                        if v >= min && best.is_none_or(|b| v > b.score) {
                            best = Some(Candidate { score: v, x: x0 + (c0 + rx) as i32, y: y0 + (r0 + ry) as i32 });
                        }
                    }
                }
            }
        }
        best
    }

    /// Frame x of the left edge of a label `width` wide centred on the anchor `at` (client x).
    fn left_of(ox: i32, at: f32, width: usize) -> i32 {
        (ox as f32 + at - width as f32 / 2.0).round() as i32
    }

    /// The labels at each of the `places`, on both planes, at half resolution with the plain,
    /// mid-light and bright templates: best first, one look per place, each with the plane and the
    /// rough top-left of its "Elevation" label (from the "Azimuth" label where that matched better).
    fn look_at_places(&self, base: &Area, ox: i32, oy: i32, places: &[f32]) -> Vec<Look> {
        let strip = (LABEL_STRIP.1 - LABEL_STRIP.0) as usize;
        let elev_y0 = oy + LABEL_TOP + LABEL_STRIP.0;
        let az_dy = AZIMUTH_TOP - ELEVATION_TOP;
        let elev: [(&(Plane, f32), &[f32]); 3] = [(&self.label_half, &[1.0, -1.0]), (&self.label_mid_half, &[1.0]), (&self.label_bright_half, &[1.0])];
        let az: [(&(Plane, f32), &[f32]); 3] = [(&self.az_half, &[1.0, -1.0]), (&self.az_mid_half, &[1.0]), (&self.az_bright_half, &[1.0])];
        let (lw, aw) = (self.label.0.width as f32, self.az.0.width as f32);
        // Each strip prepared once over the columns the places span, each place matched in its own.
        let lefts = places.iter().map(|&at| Self::left_of(ox, at, self.label.0.width.max(self.az.0.width)));
        let (lo, hi) = lefts.fold((i32::MAX, i32::MIN), |(lo, hi), l| (lo.min(l), hi.max(l)));
        if lo > hi {
            return Vec::new();
        }
        let x0 = lo - LOOK_REACH - PLACE_PAD;
        let w = (hi - lo + 2 * (LOOK_REACH + PLACE_PAD)) as usize + self.label.0.width.max(self.az.0.width);
        let mut looks: Vec<Look> = Vec::new();
        for white in [self.labels_on_whiteness, !self.labels_on_whiteness] {
            let area = if white { base.whiteness_labels() } else { base.clone() };
            let elev_half = soft_clip_plane(&self.prepared_rows(&area, x0, elev_y0, w, strip, true), LABEL_SOFT_CLIP);
            let az_half = soft_clip_plane(&self.prepared_rows(&area, x0, elev_y0 + az_dy, w, strip, true), LABEL_SOFT_CLIP);
            for &at in places {
                let e = Self::coarse_near(&elev_half, (x0, elev_y0), Self::left_of(ox, at, self.label.0.width), &elev);
                let a = Self::coarse_near(&az_half, (x0, elev_y0 + az_dy), Self::left_of(ox, at, self.az.0.width), &az);
                let from_az = |a: (f32, i32, i32)| ((a.1 as f32 + aw / 2.0 - lw / 2.0).round() as i32, a.2 - az_dy);
                let at_xy = match (e, a) {
                    (Some(e), Some(a)) if a.0 > e.0 => from_az(a),
                    (Some(e), _) => (e.1, e.2),
                    (None, Some(a)) => from_az(a),
                    (None, None) => continue,
                };
                let score = e.map_or(0.0, |e| e.0.max(0.0)) + a.map_or(0.0, |a| a.0.max(0.0));
                if debug_on() {
                    eprintln!("  look at {at:.0} on {}: elevation {:.2} azimuth {:.2}", if white { "whiteness" } else { "lowest" }, e.map_or(-1.0, |e| e.0), a.map_or(-1.0, |a| a.0));
                }
                looks.push(Look { score, white, at: at_xy });
            }
        }
        looks.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut out: Vec<Look> = Vec::new();
        for l in looks {
            if out.iter().all(|o| (o.at.0 - l.at.0).abs() > LOOK_REACH) {
                out.push(l);
            }
        }
        out
    }

    fn elev_score_clamped(&self, area: &Area, c: Candidate) -> f32 {
        let t = &self.label.0;
        let win = soft_clip_plane(
            &self.prepared_rows(area, c.x - 4, c.y - 4, t.width + 8, t.height + 8, false),
            LABEL_SOFT_CLIP,
        );
        Self::best_label_match(&win, &self.label, &self.label_mid, &self.label_bright, LABEL_MIN_STD * 0.5)
    }

    /// The "Elevation" label at one look, matched at full resolution; where the "Azimuth" label
    /// under it matches clearly better (`AZ_PLACES_LABEL`), the label centred over that one first
    /// (both labels share the readout's centre, and a faint "Elevation" label is matched a few
    /// pixels off on rough ground).
    fn look_candidates(&self, area: &Area, oy: i32, look: &Look) -> Vec<Candidate> {
        let strip = (LABEL_STRIP.1 - LABEL_STRIP.0) as usize;
        let elev_y0 = oy + LABEL_TOP + LABEL_STRIP.0;
        let az_dy = AZIMUTH_TOP - ELEVATION_TOP;
        let elev: [(&(Plane, f32), &[f32]); 2] = [(&self.label, &[1.0]), (&self.label_bright, &[1.0])];
        let az: [(&(Plane, f32), &[f32]); 2] = [(&self.az, &[1.0]), (&self.az_bright, &[1.0])];
        let (lw, aw) = (self.label.0.width as f32, self.az.0.width as f32);
        let e = self.fine_near(area, look.at, FINE_REACH, elev_y0, strip, &elev, false, LABEL_MIN_STD, LABEL_MIN);
        let az_at = ((look.at.0 as f32 + lw / 2.0 - aw / 2.0).round() as i32, look.at.1 + az_dy);
        let a = self.fine_near(area, az_at, FINE_REACH, elev_y0 + az_dy, strip, &az, false, LABEL_MIN_STD, LABEL_MIN);
        let mut out = Vec::new();
        if let Some(a) = a.filter(|a| e.is_none_or(|e| a.score >= e.score + AZ_PLACES_LABEL)) {
            let at = ((a.x as f32 + aw / 2.0 - lw / 2.0).round() as i32, a.y - az_dy);
            if e.is_none_or(|e| (e.x, e.y) != at) {
                // The "Elevation" label's own score there, however low: the label a reading was
                // found under (`AimReading::label`).
                out.extend(self.fine_near(area, at, 0, elev_y0, strip, &elev, false, 0.0, -1.0));
            }
        }
        out.extend(e);
        out
    }

    /// Fallback label search at one look: soft-clamped "Elevation" and "Azimuth" matches across
    /// plain, mid-light dipole and bright/white shadow templates on the lowest channel, an "Azimuth"
    /// match standing for the "Elevation" label above it; kept where both labels score well enough.
    fn rescue_candidates(&self, area: &Area, oy: i32, look: &Look) -> Vec<(Candidate, f32, f32)> {
        let strip = (LABEL_STRIP.1 - LABEL_STRIP.0) as usize;
        let elev_y0 = oy + LABEL_TOP + LABEL_STRIP.0;
        let az_dy = AZIMUTH_TOP - ELEVATION_TOP;
        let (min_sd, min) = (LABEL_MIN_STD * 0.6, 0.42);
        let elev: [(&(Plane, f32), &[f32]); 3] = [(&self.label, &[1.0, -1.0]), (&self.label_mid, &[1.0]), (&self.label_bright, &[1.0])];
        let az: [(&(Plane, f32), &[f32]); 3] = [(&self.az, &[1.0, -1.0]), (&self.az_mid, &[1.0]), (&self.az_bright, &[1.0])];
        let (lw, aw) = (self.label.0.width as f32, self.az.0.width as f32);
        let mut raw: Vec<Candidate> = Vec::new();
        raw.extend(self.fine_near(area, look.at, FINE_REACH, elev_y0, strip, &elev, true, min_sd, min));
        let az_at = ((look.at.0 as f32 + lw / 2.0 - aw / 2.0).round() as i32, look.at.1 + az_dy);
        if let Some(a) = self.fine_near(area, az_at, FINE_REACH, elev_y0 + az_dy, strip, &az, true, min_sd, min) {
            raw.push(Candidate { score: a.score, x: (a.x as f32 + aw / 2.0 - lw / 2.0).round() as i32, y: a.y - az_dy });
        }
        raw.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.x.cmp(&a.x)));
        let mut dedup: Vec<Candidate> = Vec::new();
        for c in raw {
            if dedup.iter().all(|q| (c.x - q.x).abs() >= LABEL_APART / 2) {
                dedup.push(c);
            }
        }
        dedup
            .into_iter()
            .filter_map(|c| {
                let elev_sc = self.elev_score_clamped(area, c);
                let az_sc = self.az_score_inner(area, self.centre(c), c.y as f32, true);
                let hi = elev_sc.max(az_sc);
                let lo = elev_sc.min(az_sc);
                (hi >= 0.52 && (lo >= 0.22 || hi >= 0.65)).then_some((Candidate { score: elev_sc, ..c }, elev_sc, az_sc))
            })
            .collect()
    }

    /// Both lines decoded under candidate `c`, aligned under one label. With forward-model offsets
    /// `shadows`, a line that does not decode plainly is read through the forward shadow model for
    /// each offset in turn; and where neither passes strict margins alone, the same text decoded
    /// loosely from both is taken.
    fn decode_at(&self, area: &Area, shadows: &Shadows, oy: i32, c: Candidate, skip_bright_plain: bool) -> Option<AimReading> {
        self.decode_lines(area, shadows, oy, c, self.line_dy, skip_bright_plain)
    }

    /// `decode_at` with the value lines `line_dy` px below the reference rows.
    fn decode_lines(&self, area: &Area, shadows: &Shadows, oy: i32, c: Candidate, line_dy: i32, skip_bright_plain: bool) -> Option<AimReading> {
        shadows.hit.set(None);
        let cx = self.centre(c);
        let preferred = self.line_paths.get();
        let lowest = area.digits_on(false);
        let skip_bright_plain = skip_bright_plain || !shadows.is_empty();
        // Each line: the way it read last first, then plainly, through each forward shadow offset,
        // and loosely from both; the checks of each way are the same whatever the order.
        let line = |which: usize, base: f32, signed: bool| -> Option<((String, f32, f32), LinePath)> {
            let plain_loose = std::cell::OnceCell::new();
            let via = |path: LinePath| -> Option<(String, f32, f32)> {
                let r = match path {
                    LinePath::Plain => self.read_line(area, cx, base, signed, true, skip_bright_plain),
                    LinePath::Shadow(i) => self.read_line_forward(&lowest, cx, base, signed, true, i),
                    LinePath::Loose(i) => {
                        let plain = plain_loose.get_or_init(|| self.read_line(area, cx, base, signed, false, skip_bright_plain)).as_ref()?;
                        let corrected = self.read_line_forward(&lowest, cx, base, signed, false, i)?;
                        if debug_on() {
                            eprintln!("  loose reads: {} and {} from the forward model", plain.0, corrected.0);
                        }
                        (plain.0 == corrected.0).then(|| (plain.0.clone(), plain.1.max(corrected.1), plain.2))
                    }
                }?;
                if let LinePath::Shadow(i) | LinePath::Loose(i) = path {
                    shadows.hit.set(Some(i));
                }
                Some(r)
            };
            let standard = std::iter::once(LinePath::Plain).chain(shadows.order().map(LinePath::Shadow)).chain(shadows.order().map(LinePath::Loose));
            let first = preferred[which].filter(|p| *p == LinePath::Plain || !shadows.is_empty());
            first.into_iter().chain(standard.filter(move |p| Some(*p) != first)).find_map(|p| via(p).map(|r| (r, p)))
        };
        let ((e, ec, ex), pe) = line(0, (oy + ELEVATION_TOP + line_dy) as f32 + DIGIT_BOTTOM, true)?;
        let ((a, ac, ax), pa) = line(1, (oy + AZIMUTH_TOP + line_dy) as f32 + DIGIT_BOTTOM, false)?;
        self.line_paths.set([Some(pe), Some(pa)]);
        if (ex - ax).abs() > PAIR_TOL_X {
            return None;
        }
        let (elevation, azimuth): (f64, f64) = (e.parse().ok()?, a.parse().ok()?);
        if elevation.abs() > 90.0 || azimuth >= 360.0 {
            return None;
        }
        Some(AimReading {
            elevation_text: e,
            azimuth_text: a,
            elevation,
            azimuth,
            anchor_x: cx.round() as i32,
            label_x: c.x,
            cost: (ec + ac).round() as u32,
            label: c.score,
        })
    }

    /// One value line whose digits' bottom is frame row `base_in`, decoded: text without the degree
    /// sign, cost, and the glyph chain's centre relative to `cx`. Read level first; when that does
    /// not decode, a third of a pixel to either side (the cheaper reading that decodes).
    fn read_line(
        &self,
        area: &Area,
        cx: f32,
        base_in: f32,
        signed: bool,
        strict: bool,
        skip_bright: bool,
    ) -> Option<(String, f32, f32)> {
        if let Some(r) = self.read_line_at(area, cx, 0.0, base_in, signed, strict, skip_bright) {
            return Some(r);
        }
        PHASES
            .iter()
            .filter_map(|&dx| self.read_line_at(area, cx, dx, base_in, signed, strict, skip_bright))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The line sampled with its columns shifted by `dx` px (plain positive-only decoder).
    fn read_line_at(
        &self,
        area: &Area,
        cx: f32,
        dx: f32,
        base_in: f32,
        signed: bool,
        strict: bool,
        skip_bright: bool,
    ) -> Option<(String, f32, f32)> {
        let (sx, sy) = self.scale.digits;
        let w = 2 * HALF as usize;
        let rows = ROWS + 2 * MARGIN;
        // window (r, c) samples frame (cx + dx + sx·(c − HALF), base_in + sy·(r − base))
        let mut win = Plane::new(w, rows);
        for r in 0..rows {
            for col in 0..w {
                win.data[r * w + col] = area.bilinear(
                    cx + dx + sx * (col as f32 - HALF as f32),
                    base_in + sy * (r as f32 - self.base as f32),
                );
            }
        }
        let sample: Vec<f32> = (0..rows)
            .step_by(2)
            .flat_map(|r| (0..w).step_by(2).map(move |c| (r, c)))
            .map(|(r, c)| win.data[r * w + c])
            .collect();
        let g = median(sample);
        if skip_bright && g > PLAIN_MAX_GROUND {
            return None;
        }
        let den = (255.0 - g).max(8.0);
        win.data
            .iter_mut()
            .for_each(|v| *v = ((*v - g) / den).clamp(0.0, 1.0));
        let hi = percentile(win.data.clone(), 99.0);
        if hi >= 0.3 {
            win.data
                .iter_mut()
                .for_each(|v| *v = (*v / hi).clamp(0.0, 1.0));
        }

        let (text, cost, (x0, x1)) = self.decode(&win, signed, strict)?;
        let centre = cx + dx - HALF as f32 * sx + sx * (x0 + x1) as f32 / 2.0;
        if debug_on() {
            eprintln!("  line {text} cost {cost:.1} centre {:.1}", centre - cx);
        }
        (POS_X_RANGE.0..=POS_X_RANGE.1)
            .contains(&(centre - cx))
            .then_some((text, cost, centre - cx))
    }

    /// One value line decoded with the exact physical forward shadow model for offset `offset_idx`.
    /// When the line fails at `base_in` because the game shifted the readout rows by 2 px (e.g.
    /// expanded vs collapsed bar or window border offset), retries once at the detected vertical shift.
    fn read_line_forward(
        &self,
        area: &Area,
        cx: f32,
        base_in: f32,
        signed: bool,
        strict: bool,
        offset_idx: usize,
    ) -> Option<(String, f32, f32)> {
        let fset = self.forward_set(offset_idx)?;
        let try_base = |b: f32| -> (Option<(String, f32, f32)>, Option<i32>) {
            let (first, shift) = self.read_line_forward_at(area, cx, 0.0, b, signed, strict, &fset);
            if first.is_some() {
                return (first, None);
            }
            let best = PHASES
                .iter()
                .filter_map(|&dx| self.read_line_forward_at(area, cx, dx, b, signed, strict, &fset).0)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            (best, shift)
        };
        let (res, shift) = try_base(base_in);
        if res.is_some() {
            return res;
        }
        if let Some(dy) = shift {
            return try_base(base_in + dy as f32 * self.scale.digits.1).0;
        }
        None
    }

    fn read_line_forward_at(
        &self,
        area: &Area,
        cx: f32,
        dx: f32,
        base_in: f32,
        signed: bool,
        strict: bool,
        fset: &ForwardSet,
    ) -> (Option<(String, f32, f32)>, Option<i32>) {
        let (sx, sy) = self.scale.digits;
        let w = 2 * HALF as usize;
        let rows = ROWS + 2 * MARGIN;
        let rows_ext = rows + 2;
        let mut win_ext = Plane::new(w, rows_ext);
        for r in 0..rows_ext {
            for col in 0..w {
                win_ext.data[r * w + col] = area.bilinear(
                    cx + dx + sx * (col as f32 - HALF as f32),
                    base_in + sy * (r as f32 - self.base as f32),
                );
            }
        }
        let (bg, bg_mad, _) = estimate_line_bg(&win_ext);
        let mut seg = Plane::new(w, rows);
        let mut res = Plane::new(w, rows);
        let pos_floor = (3.5 * bg_mad).max(10.0);
        let sh_floor = (4.5 * bg_mad).max(24.0);
        let noise_dead = 2.2 * bg_mad;
        for r in 0..rows {
            for col in 0..w {
                let v = win_ext.data[r * w + col];
                let b = bg.data[r * w + col];
                res.data[r * w + col] = v - b;
                let pos_avail = (255.0 - b - noise_dead).max(0.0);
                let pos = ((v - b - noise_dead).max(0.0) / pos_avail.max(8.0)).clamp(0.0, 1.0);
                let rel_pos = (pos_avail / pos_floor).clamp(0.0, 1.0);
                let (sx_p, sy_p) = (col as f32 + fset.sdx, r as f32 + fset.sdy);
                let vs = sample_plane_clamped(&win_ext, sx_p, sy_p);
                let bs = sample_plane_clamped(&bg, sx_p, sy_p.min((rows - 1) as f32));
                // Subtract the local background noise floor before normalising shadow depth so
                // textured snow grain stays near zero while bilinearly softened 1-px vertical
                // stem shadows (e.g. '1' at 0.43 of full shadow) cross `SEG`.
                let sh = ((bs - vs - noise_dead).max(0.0) / (0.72 * SHADOW_ALPHA * bs).max(8.0)).clamp(0.0, 1.0);
                // Only pull drop-shadow darkening into the segmentation mask where the ground is
                // bright enough for the shadow to rival white ink; on dark/medium textured ground
                // (sand, grass, rocks) white ink already has >100 contrast and dark ground patches
                // would otherwise mimic drop shadows.
                let sh_need = ((bs - 150.0) / 50.0).clamp(0.0, 1.0);
                let rel_sh = sh_need * ((SHADOW_ALPHA * bs) / sh_floor).clamp(0.0, 1.0);
                seg.data[r * w + col] = (rel_pos * pos).max(rel_sh * sh);
            }
        }
        // Stretch segmentation coverage by its 99th percentile (just as the plain path does) so
        // 1-px drop shadows softened by bilinear upsampling at 100 %–125 % still cross `SEG`.
        let seg_hi = percentile(seg.data.clone(), 99.0);
        if seg_hi >= 0.35 && seg_hi < 0.98 {
            seg.data.iter_mut().for_each(|v| *v = (*v / seg_hi).clamp(0.0, 1.0));
        }
        if let Some((text, cost, (x0, x1))) = self.decode_forward(&seg, &res, &bg, fset, signed, strict) {
            let centre = cx + dx - HALF as f32 * sx + sx * (x0 + x1) as f32 / 2.0;
            if debug_on() {
                eprintln!("  fwd line {text} cost {cost:.1} centre {:.1}", centre - cx);
            }
            let ok = (POS_X_RANGE.0..=POS_X_RANGE.1)
                .contains(&(centre - cx))
                .then_some((text, cost, centre - cx));
            return (ok, None);
        }
        // Detect a systematic +/-2 px vertical shift of digit bottoms so caller can re-centre once.
        let dot_row = (self.base as f32 + 1.0 - DOT_ZONE * self.digit_h as f32).round() as usize;
        let runs = runs_of_inner(&seg, (dot_row, self.base + 3), (3, rows - 1), true);
        let mut bottoms: Vec<i32> = runs
            .iter()
            .filter(|r| (r.bottom - r.top + 1) >= (0.7 * self.digit_h as f32) as usize && r.w <= 2 * GW + 4)
            .map(|r| r.bottom as i32 - self.base as i32)
            .collect();
        let shift = if bottoms.len() >= 2 {
            bottoms.sort_unstable();
            let med = bottoms[bottoms.len() / 2];
            (med.abs() == 2).then_some(med)
        } else {
            None
        };
        (None, shift)
    }

    /// Each symbol's template slid along the run (and one row up or down): the best window counts,
    /// ink of the run outside it costs a little. Only the symbols `allowed` are slid (the shape
    /// rules exclude the rest: sliding all 14 was most of a read's time).
    fn slide_costs(&self, band: &Band, x: usize, w: usize, allowed: [bool; 14]) -> [f32; 14] {
        let run_ink = band.raw(x, x + w);
        let mut out = [INF; 14];
        for (i, g) in self.glyphs.iter().enumerate() {
            if !allowed[i] {
                continue;
            }
            for t in &g.widths {
                let width = t.width;
                // A run this much wider than the glyph holds more than it: a "+" with the "1" after
                // it merged into one run read "+11.32" as "+1.32".
                if w > width + RUN_SPARE {
                    continue;
                }
                let hi = x as isize + (w as isize - width as isize).max(0) + 2;
                let n = (band.rows * width) as f32;
                for o in (x as isize - 1)..hi {
                    if o < 0 || o as usize + width > band.width {
                        continue;
                    }
                    let o = o as usize;
                    let (a, b) = (o.max(x), (o + width).min(x + w));
                    let outside = run_ink - if b > a { band.raw(a, b) } else { 0.0 };
                    let extra = W_EXTRA * outside / self.digit_h as f32;
                    for d in 0..3 {
                        let (sum, sq) = band.blurred(d, o, o + width);
                        let var = sq - sum * sum / n;
                        if var < 1e-9 {
                            continue;
                        }
                        let mut dot = 0.0f32;
                        for r in 0..band.rows {
                            let row = &band.bb.data[(r + d) * band.width + o..][..width];
                            let trow = &t.data[r * width..][..width];
                            dot += row.iter().zip(trow).map(|(p, q)| p * q).sum::<f32>();
                        }
                        let c = W_SHAPE * (1.0 - dot / var.sqrt()) + extra;
                        if c < out[i] {
                            out[i] = c;
                        }
                    }
                }
            }
        }
        out
    }

    /// Forward-model template matching on the blurred residual `r_band` against exact rendered
    /// templates `T = (255 - B) * A + 0.35 * B * S`. Uses the O(1) scalar background formula on
    /// smooth runs and the exact per-pixel background formula whenever a brightness cliff crosses
    /// the glyph window. `limit_x` prevents right shadow padding from overlapping the next glyph.
    #[allow(clippy::too_many_arguments)]
    fn slide_costs_forward(
        &self,
        r_band: &Band,
        seg_band: &Band,
        seg: &Plane,
        bg: &Plane,
        bg_cols: &[[(f32, f32, f32); 3]],
        bg_lo: usize,
        fset: &ForwardSet,
        x: usize,
        w: usize,
        prev_end: usize,
        limit_x: usize,
        allowed: [bool; 14],
    ) -> [f32; 14] {
        let run_ink = seg_band.raw(x, x + w);
        let ph_fwd = r_band.rows;
        let bw = r_band.width;
        let sh_reach = fset.sdx.ceil() as usize + 1;
        let mut out = [INF; 14];
        for (i, variants) in fset.glyphs.iter().enumerate() {
            if !allowed[i] {
                continue;
            }
            for ft in variants {
                let width = ft.width;
                if w > width + RUN_SPARE {
                    continue;
                }
                let tw_ext = ft.a.width;
                // On pure white ground, self-occlusion can hide the left columns of a narrow glyph
                // (leaving only its right edge in `seg`), so slide left down to `x + w - width - 1`,
                // while staying strictly clear of the neighbouring runs (`prev_end`, `limit_x`) so
                // two runs can never match the same glyph twice.
                let min_o = prev_end.saturating_sub(1) as isize;
                let lo_o = (x as isize + w as isize - width as isize - 1).min(x as isize - 1).max(min_o);
                let hi_o = (x as isize + (w as isize - width as isize).max(0) + 2).max(x as isize + 2);
                for o in lo_o..hi_o {
                    if o < 0 || o as usize + width > bw || o as usize + width > limit_x + 1 {
                        continue;
                    }
                    let o = o as usize;
                    let extra_r = limit_x.saturating_sub(o + width).min(FWD_PAD_R);
                    let cw = width + extra_r;
                    if o + cw > bw {
                        continue;
                    }
                    let (a_ol, b_ol) = (o.max(x), (o + width).min(x + w));
                    let outside = run_ink - if b_ol > a_ol { seg_band.raw(a_ol, b_ol) } else { 0.0 };
                    let extra = W_EXTRA * outside / self.digit_h as f32;
                    let n = (ph_fwd * cw) as f32;
                    let near_prev = prev_end > 0 && o <= prev_end + 2;
                    for d in 0..3 {
                        let (sum_r, sq_r) = r_band.blurred(d, o, o + cw);
                        let var_r = sq_r - sum_r * sum_r / n;
                        if var_r < 1e-6 {
                            continue;
                        }
                        // Check whether local background is uniform enough for the O(1) scalar path.
                        let (mut b_min, mut b_max, mut b_sum) = (255.0f32, 0.0f32, 0.0f32);
                        for col_stat in &bg_cols[o..o + cw] {
                            let (cmin, cmax, csum) = col_stat[d];
                            b_min = b_min.min(cmin);
                            b_max = b_max.max(cmax);
                            b_sum += csum;
                        }
                        let has_prev_shadow = near_prev && b_max > 150.0;
                        let ncc = if b_max - b_min <= 30.0 && !has_prev_shadow {
                            let b_mid = (b_sum / n).clamp(0.0, 255.0);
                            let alpha = (255.0 - b_mid).max(0.0);
                            let beta = SHADOW_ALPHA * b_mid;
                            let [sa, ss, aa, s2, as_] = ft.stats[extra_r];
                            let mean_t = (alpha * sa + beta * ss) / n;
                            let norm2_t = alpha * alpha * aa + 2.0 * alpha * beta * as_ + beta * beta * s2 - n * mean_t * mean_t;
                            if norm2_t < 1e-6 {
                                continue;
                            }
                            let (mut dot_ra, mut dot_rs) = (0.0f32, 0.0f32);
                            for r in 0..ph_fwd {
                                let rrow = &r_band.bb.data[(r + d) * bw + o..][..cw];
                                let arow = &ft.a.data[r * tw_ext..][..cw];
                                let srow = &ft.s.data[r * tw_ext..][..cw];
                                for c in 0..cw {
                                    let rv = rrow[c];
                                    dot_ra += rv * arow[c];
                                    dot_rs += rv * srow[c];
                                }
                            }
                            let num = alpha * dot_ra + beta * dot_rs - sum_r * mean_t;
                            num / (var_r * norm2_t).sqrt()
                        } else {
                            let (mut sum_t, mut sq_t, mut dot_rt) = (0.0f32, 0.0f32, 0.0f32);
                            for r in 0..ph_fwd {
                                let y_img = bg_lo + d + r;
                                let rrow = &r_band.bb.data[(r + d) * bw + o..][..cw];
                                let brow = &bg.data[y_img * bw + o..][..cw];
                                let arow = &ft.a.data[r * tw_ext..][..cw];
                                let srow = &ft.s.data[r * tw_ext..][..cw];
                                for c in 0..cw {
                                    let bv = brow[c].clamp(0.0, 255.0);
                                    let mut sv = srow[c];
                                    if has_prev_shadow && o + c < prev_end + sh_reach {
                                        let sx = (o + c) as f32 - fset.sdx;
                                        if sx < (prev_end as f32).min(o as f32) {
                                            let sy = y_img as f32 - fset.sdy;
                                            let a_prev = sample_plane_clamped(seg, sx, sy);
                                            if a_prev > 0.05 {
                                                let occ = (1.0 - arow[c].clamp(0.0, 1.0)) * a_prev;
                                                sv = (sv - occ).max(-1.0);
                                            }
                                        }
                                    }
                                    let tv = (255.0 - bv) * arow[c] + SHADOW_ALPHA * bv * sv;
                                    sum_t += tv;
                                    sq_t += tv * tv;
                                    dot_rt += rrow[c] * tv;
                                }
                            }
                            let var_t = sq_t - sum_t * sum_t / n;
                            if var_t < 1e-6 {
                                continue;
                            }
                            (dot_rt - sum_r * sum_t / n) / (var_r * var_t).sqrt()
                        };
                        let c = W_SHAPE * (1.0 - ncc) + extra;
                        if c < out[i] {
                            out[i] = c;
                        }
                    }
                }
            }
        }
        out
    }

    fn decode(&self, cov: &Plane, signed: bool, strict: bool) -> Option<(String, f32, (usize, usize))> {
        let lo = self.base + 1 - self.digit_h - 4;
        let band = Band::new(&sub_plane(cov, 0, lo - 1, cov.width, self.base + 2 - lo + 2));
        self.decode_with(cov, signed, strict, false, |x, w, _prev_end, _limit_x, allowed| {
            self.slide_costs(&band, x, w, allowed)
        })
    }

    fn decode_forward(
        &self,
        seg: &Plane,
        res: &Plane,
        bg: &Plane,
        fset: &ForwardSet,
        signed: bool,
        strict: bool,
    ) -> Option<(String, f32, (usize, usize))> {
        let lo = self.base + 1 - self.digit_h - 4;
        let hi_fwd = self.base + 2 + FWD_EXTRA_ROWS;
        let r_band = Band::new(&sub_plane(res, 0, lo - 1, res.width, hi_fwd - lo + 2));
        let seg_band = Band::new(&sub_plane(seg, 0, lo - 1, seg.width, self.base + 2 - lo + 2));
        let ph_fwd = r_band.rows;
        let bw = bg.width;
        let bg_lo = lo - 1;
        let mut bg_cols = vec![[(255.0f32, 0.0f32, 0.0f32); 3]; bw];
        for col in 0..bw {
            for d in 0..3 {
                let (mut mn, mut mx, mut sm) = (255.0f32, 0.0f32, 0.0f32);
                for r in 0..ph_fwd {
                    let bv = bg.data[(bg_lo + d + r) * bw + col];
                    mn = mn.min(bv);
                    mx = mx.max(bv);
                    sm += bv;
                }
                bg_cols[col][d] = (mn, mx, sm);
            }
        }
        self.decode_with(seg, signed, strict, true, |x, w, prev_end, limit_x, allowed| {
            self.slide_costs_forward(&r_band, &seg_band, seg, bg, &bg_cols, bg_lo, fset, x, w, prev_end, limit_x, allowed)
        })
    }

    /// Text (without the degree sign), cost and the window columns the glyphs span of a line window,
    /// or `None` when it does not pass every check; not `strict`, without the margin each glyph must
    /// win by over its runner-up. The span leaves noise runs out: a speck in the chain moved a line's
    /// centre by 8 px and the two lines no longer paired.
    fn decode_with(
        &self,
        cov: &Plane,
        signed: bool,
        strict: bool,
        keep_in_band_gaps: bool,
        slide: impl Fn(usize, usize, usize, usize, [bool; 14]) -> [f32; 14],
    ) -> Option<(String, f32, (usize, usize))> {
        let dot_row = (self.base as f32 + 1.0 - DOT_ZONE * self.digit_h as f32).round() as usize;
        let band_rows = ((self.base + 1 - self.digit_h).saturating_sub(BAND_SPILL), self.base + BAND_SPILL);
        let mut runs = runs_of_inner(cov, (dot_row, self.base + 1), band_rows, keep_in_band_gaps);
        let (band_top, dh) = (self.base + 1 - self.digit_h, self.digit_h as f32);
        if keep_in_band_gaps {
            // Re-join a mid-band left fragment split from a glyph by self-occlusion on pure white
            // ground (e.g. the left arm of '+' or '4' separated by a 1-px column gap) while never
            // merging dots, minus signs, or degrees.
            let mut merged: Vec<Run> = Vec::with_capacity(runs.len());
            for r in runs {
                let is_first = merged.len() == 1;
                if let Some(p) = merged.last_mut()
                    && p.top > band_top + 1
                    && p.bottom + 1 < self.base
                    && r.x >= p.x + p.w
                    && ((p.w <= 2 && r.x - (p.x + p.w) <= 2) || (p.w <= 4 && r.x - (p.x + p.w) <= 1))
                    && r.x + r.w - p.x <= GW
                    && p.top >= r.top
                    && p.bottom <= r.bottom
                    && !(signed
                        && is_first
                        && p.bottom - p.top <= 3
                        && (r.bottom - r.top + 1) as f32 >= DIGIT_MIN_HEIGHT * dh)
                {
                    p.w = r.x + r.w - p.x;
                    p.top = p.top.min(r.top);
                    p.bottom = p.bottom.max(r.bottom);
                    continue;
                }
                merged.push(r);
            }
            runs = merged;
        }
        // which shapes the ink of columns x..x+w allows: (digit, plus, minus, dot, degree)
        let shape = |x: usize, w: usize| -> (bool, bool, bool, bool, bool) {
            let mut row_ink: Vec<f32> = (0..cov.height).map(|y| (x..x + w).map(|c| cov.at(c, y)).filter(|v| *v > SEG).sum()).collect();
            if keep_in_band_gaps {
                keep_text_segment_in_band(&mut row_ink, band_top, self.base);
            } else {
                keep_text_segment(&mut row_ink, band_top.saturating_sub(BAND_SPILL), self.base + BAND_SPILL);
            }
            let (Some(top), Some(bottom)) = (row_ink.iter().position(|v| *v > 0.0), row_ink.iter().rposition(|v| *v > 0.0)) else {
                return (false, false, false, false, false);
            };
            let total: f32 = row_ink.iter().sum::<f32>().max(1e-6);
            let share = |keep: &dyn Fn(usize) -> bool| row_ink.iter().enumerate().filter(|(y, _)| keep(*y)).map(|(_, v)| v).sum::<f32>() / total;
            let out_of_band = |y: usize| y + BAND_SPILL < band_top || y > self.base + BAND_SPILL;
            // a line or a blade across the text: much of its ink, or ink on many rows, off the digits
            let stray_rows = row_ink.iter().enumerate().filter(|(y, v)| out_of_band(*y) && **v >= 1.0).count();
            let within = share(&out_of_band) <= SPILL_INK && stray_rows < STRAY_ROWS;
            let dot_top = self.base as f32 + 1.0 - DOT_ZONE * dh;
            let degree_bottom = band_top as f32 + DEGREE_ZONE * dh;
            let h = (bottom + 1 - top) as f32;
            (
                within && h >= DIGIT_MIN_HEIGHT * dh,
                // A sign spans the middle of the digit band only; a "+" run with a digit's full height
                // has a digit merged into it, and "-" is a thin horizontal bar only.
                within && h <= SIGN_MAX_HEIGHT * dh,
                within && h <= MINUS_MAX_HEIGHT * dh,
                share(&|y| (y as f32) < dot_top) <= STRAY_INK && bottom + 1 >= self.base,
                share(&|y| (y as f32) > degree_bottom) <= STRAY_INK,
            )
        };
        // each symbol's cost for columns x..x+w (bounded by `prev_end` and `limit_x`), ruling out excluded shapes
        let memo: std::cell::RefCell<std::collections::HashMap<(usize, usize, usize, usize), [f32; 14]>> = Default::default();
        let glyph = |x: usize, w: usize, prev_end: usize, limit_x: usize| -> [f32; 14] {
            let key = if keep_in_band_gaps { (x, w, prev_end, limit_x) } else { (x, w, 0, 0) };
            if let Some(c) = memo.borrow().get(&key) {
                return *c;
            }
            let (digit, plus, minus, dot, degree) = shape(x, w);
            let allowed: [bool; 14] = std::array::from_fn(|i| match i {
                0..10 => digit,
                10 => plus,
                11 => minus,
                12 => dot,
                _ => degree,
            });
            let c = slide(x, w, prev_end, limit_x, allowed);
            memo.borrow_mut().insert(key, c);
            c
        };
        // the dot alone, for the middle piece of a digit-dot-digit split
        let dot_only = |x: usize, w: usize, prev_end: usize, limit_x: usize| -> f32 {
            if !shape(x, w).3 {
                return INF;
            }
            slide(x, w, prev_end, limit_x, std::array::from_fn(|i| i == 12))[12]
        };
        let costs: Vec<RunCosts> = runs
            .iter()
            .enumerate()
            .map(|(idx, r)| {
                let prev_end = idx.checked_sub(1).map_or(0, |p| runs[p].x + runs[p].w);
                let next_x = runs.get(idx + 1).map_or(cov.width, |nr| nr.x);
                // the run cut into two glyphs, both at most GW + 2 wide
                let pairs = || {
                    let mut pair = Box::new([[INF; 14]; 14]);
                    for cut in 3..r.w.saturating_sub(2) {
                        if cut > GW + 2 || r.w - cut > GW + 2 {
                            continue;
                        }
                        let (a, b) = (glyph(r.x, cut, prev_end, r.x + cut), glyph(r.x + cut, r.w - cut, r.x + cut, next_x));
                        for (i, ai) in a.iter().enumerate() {
                            for (j, bj) in b.iter().enumerate() {
                                pair[i][j] = pair[i][j].min(ai + bj);
                            }
                        }
                    }
                    pair
                };
                if r.w <= GW + 2 {
                    // Only a "1" is narrow enough to share one glyph's width with another.
                    let two = (r.w >= NARROW_PAIR).then(pairs);
                    return RunCosts { one: Some(glyph(r.x, r.w, prev_end, next_x)), two, three: None, narrow: true };
                }
                let pair = pairs();
                // a digit, a dot and a digit: the middle piece narrow
                let mut triple = Box::new([[INF; 10]; 10]);
                for c1 in 3..r.w.saturating_sub(4) {
                    for c2 in c1 + 1..(c1 + 6).min(r.w.saturating_sub(2)) {
                        if c1 > GW + 2 || r.w - c2 > GW + 2 {
                            continue;
                        }
                        let dot = dot_only(r.x + c1, c2 - c1, r.x + c1, r.x + c2);
                        if dot >= INF {
                            continue;
                        }
                        let (a, b) = (glyph(r.x, c1, prev_end, r.x + c1), glyph(r.x + c2, r.w - c2, r.x + c2, next_x));
                        for (i, ai) in a[..10].iter().enumerate() {
                            for (j, bj) in b[..10].iter().enumerate() {
                                triple[i][j] = triple[i][j].min(ai + dot + bj);
                            }
                        }
                    }
                }
                RunCosts { one: None, two: Some(pair), three: Some(triple), narrow: false }
            })
            .collect();
        let run_inks: Vec<f32> = runs
            .iter()
            .map(|r| (0..cov.height).map(|y| cov.data[y * cov.width + r.x..y * cov.width + r.x + r.w].iter().sum::<f32>()).sum())
            .collect();
        let noise: Vec<f32> = runs
            .iter()
            .zip(&run_inks)
            .map(|(r, &ink)| {
                let tall = (r.bottom - r.top + 1) as f32 >= 0.7 * dh;
                NOISE_PER_PX * ink * if tall { TALL_NOISE } else { 1.0 }
            })
            .collect();
        let digit_like: Vec<bool> = runs
            .iter()
            .zip(&run_inks)
            .map(|(r, &ink)| {
                if shape(r.x, r.w).0 {
                    return true;
                }
                // A run strictly inside the digit band that is tall enough and carries at least
                // half a narrow digit's ink must not be silently dropped as interior noise even if
                // shadow overlap fractured its vertical continuity.
                let in_band = r.top + BAND_SPILL >= band_top && r.bottom <= self.base + BAND_SPILL;
                in_band && (r.bottom - r.top + 1) as f32 >= 0.65 * dh && ink >= 0.55 * self.ink[1]
            })
            .collect();
        let formats: &[&[char]] = if signed {
            &[&['s', 'd', '.', 'd', 'd', '°'], &['s', 'n', 'd', '.', 'd', 'd', '°']]
        } else {
            &[&['d', 'd', 'd', '.', 'd', 'd', '°']]
        };
        let mut best: Option<(String, f32, Vec<Pick>)> = None;
        for f in formats {
            if let Some(r) = fit(&costs, &noise, &digit_like, f)
                && best.as_ref().is_none_or(|b| r.1 < b.1)
            {
                best = Some(r);
            }
        }
        let debug = debug_on();
        let show = |picks: &[Pick]| {
            for p in picks {
                let r = runs[p.run];
                let text: String = p.symbols.iter().map(|&s| SYMBOLS[s]).collect();
                eprintln!("    run x {} w {} rows {}..{} -> {text:?} cost {:.1}", r.x, r.w, r.top, r.bottom, costs[p.run].of(&p.symbols));
            }
            let used: Vec<usize> = picks.iter().map(|p| p.run).collect();
            for (i, r) in runs.iter().enumerate().filter(|(i, _)| !used.contains(i)) {
                eprintln!("    run x {} w {} rows {}..{} -> noise {:.1}", r.x, r.w, r.top, r.bottom, noise[i]);
            }
        };
        let Some((text, total, picks)) = best else {
            if debug {
                eprintln!("  decode: no format, runs {:?}", runs.iter().map(|r| (r.x, r.w, r.top, r.bottom)).collect::<Vec<_>>());
            }
            return None;
        };
        if total > MAX_COST {
            if debug {
                eprintln!("  decode: {text} total {total:.1}");
                show(&picks);
            }
            return None;
        }
        // Reject silent dropped-digit reads (e.g. a digit erased by a vertical background cliff,
        // leaving an empty gap >= MAX_ADJ_GAP between two consecutive format slots).
        let mut ordered: Vec<&Pick> = picks.iter().collect();
        ordered.sort_by_key(|p| p.slot);
        for pair in ordered.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a.slot + a.slots.len() == b.slot {
                let (ra, rb) = (runs[a.run], runs[b.run]);
                let gap = rb.x.saturating_sub(ra.x + ra.w);
                if gap >= MAX_ADJ_GAP {
                    if debug {
                        eprintln!("  decode: {text} gap {gap} between slots {} and {}", a.slot, b.slot);
                    }
                    return None;
                }
            }
        }
        for p in &picks {
            let mut cand = costs[p.run].readings(&p.slots);
            cand.sort_by(|a, b| a.1.total_cmp(&b.1));
            let mine = costs[p.run].of(&p.symbols);
            let cap: f32 = p
                .symbols
                .iter()
                .map(|&s| match s {
                    1 if keep_in_band_gaps => G_MAX_ONE_FWD,
                    0..10 if keep_in_band_gaps => G_MAX_DIGIT_FWD,
                    0..10 => G_MAX_DIGIT,
                    _ => G_MAX_OTHER,
                })
                .sum();
            let cap = if p.symbols.len() > 1 && p.slots.contains(&'s') { cap.min(G_MAX_SIGN_AND_DIGIT) } else { cap };
            if mine > cap {
                if debug {
                    eprintln!("  decode: {text} glyph {:?} cost {mine:.1} > {cap}", p.symbols);
                }
                return None;
            }
            // A narrow run read as one glyph or as two (`NARROW_PAIR`): the other way must cost clearly
            // more, or a wide glyph may be read as a "1" and a piece.
            if let (Some(one), Some(two)) = (&costs[p.run].one, &costs[p.run].two) {
                let best_one = one.iter().copied().fold(INF, f32::min);
                let best_two = (0..14).flat_map(|a| (0..14).map(move |b| (a, b))).filter(|&(a, b)| a == 1 || b == 1).map(|(a, b)| two[a][b]).fold(INF, f32::min);
                // read as a "1" and another glyph: any pair without a "1" must fit clearly worse too
                let without_one = (0..14).flat_map(|a| (0..14).map(move |b| (a, b))).filter(|&(a, b)| a != 1 && b != 1).map(|(a, b)| two[a][b]).fold(INF, f32::min);
                let other = if p.symbols.len() == 1 { best_two } else { best_one.min(without_one) };
                if other - mine < M_MIN {
                    if debug {
                        eprintln!("  decode: {text} glyph {:?} {mine:.1} vs one/two {other:.1}", p.symbols);
                    }
                    return None;
                }
            }
            if let Some((runner, second)) = cand.iter().find(|(s, _)| *s != p.symbols) {
                let ink = |s: &[usize]| s.iter().map(|&i| self.ink[i]).sum::<f32>();
                // only for the sign: "+" read for a "-" crossed by a speck flips the elevation
                let sign = p.slots.contains(&'s');
                // Under the forward shadow model on bright white ground, shared outer drop shadows
                // slightly compress pairwise NCC gaps (e.g. '6'/'5', '9'/'8', '3'/'2'), and on a
                // 2-glyph pair the single differing glyph's margin sits on top of two glyphs' cost.
                // Accept a clean non-sign match when per-glyph cost is low and the single-glyph
                // margin is at least half a glyph's cost.
                let per_glyph = mine / p.symbols.len() as f32;
                let need = if !strict {
                    M_LOOSE
                } else if sign && mine > SUPERSET_CLEAN && ink(&p.symbols) > SUPERSET_INK * ink(runner) {
                    M_SUPERSET
                } else if keep_in_band_gaps && !sign && per_glyph <= 4.0 && (*second - mine) >= 0.50 * per_glyph {
                    if per_glyph <= 2.5 { 1.6 } else { 1.8 }
                } else {
                    M_MIN
                };
                if second - mine < need {
                    if debug {
                        eprintln!("  decode: {text} glyph {:?} {mine:.1} vs {runner:?} {second:.1}", p.symbols);
                    }
                    return None;
                }
            }
        }
        if debug {
            show(&picks);
        }
        let x0 = picks.iter().map(|p| runs[p.run].x).min().expect("picks");
        let x1 = picks.iter().map(|p| runs[p.run].x + runs[p.run].w).max().expect("picks");
        // Reject truncated reads where a full-height digit immediately adjacent to the matched
        // span was dropped as leading/trailing noise (e.g. "+31.51" -> "+3.15" with missing dot
        // and degree), or under the forward model where a broken digit's stroke immediately
        // touches a run read as narrow "1".
        let used: Vec<bool> = (0..runs.len()).map(|i| picks.iter().any(|p| p.run == i)).collect();
        for (i, r) in runs.iter().enumerate() {
            if used[i] {
                continue;
            }
            if digit_like[i] && r.x + r.w + 5 >= x0 && r.x <= x1 + 5 {
                if debug {
                    eprintln!("  decode: {text} adjacent digit-like run x {} w {} dropped as noise", r.x, r.w);
                }
                return None;
            }
            if keep_in_band_gaps
                && noise[i] >= 4.0
                && r.top + BAND_SPILL >= band_top
                && r.bottom <= self.base + BAND_SPILL
            {
                let touches_one = picks.iter().any(|p| {
                    p.symbols == [1] && {
                        let pr = runs[p.run];
                        r.x + r.w + 1 >= pr.x && r.x <= pr.x + pr.w + 1
                    }
                });
                if touches_one {
                    if debug {
                        eprintln!("  decode: {text} in-band noise run x {} w {} ({:.1}) touches '1'", r.x, r.w, noise[i]);
                    }
                    return None;
                }
            }
        }
        // A dot not found is taken to be where the format puts it; a dot dropped between two other
        // digits says the digits are placed wrong ("+10.13" with its "3" washed out, read as "+1.01").
        if !picks.iter().any(|p| p.slots.contains(&'.')) {
            let dot_at = text.find('.').expect("every format has a dot");
            let ends = |p: &&Pick| (p.slot, runs[p.run].x, runs[p.run].x + runs[p.run].w);
            let before = picks.iter().filter(|p| p.slot < dot_at).max_by_key(|p| p.slot).as_ref().map(ends);
            let after = picks.iter().filter(|p| p.slot > dot_at).min_by_key(|p| p.slot).as_ref().map(ends);
            if let (Some((_, _, from)), Some((_, to, _))) = (before, after) {
                let astray = |i: usize| {
                    let r = runs[i];
                    !used[i] && r.x > x0 && r.x < x1 && (r.x + r.w <= from || r.x >= to) && shape(r.x, r.w).3
                };
                if let Some(i) = (0..runs.len()).find(|&i| astray(i)) {
                    if debug {
                        eprintln!("  decode: {text} dot at x {} dropped, its place taken as {from}..{to}", runs[i].x);
                    }
                    return None;
                }
            }
        }
        Some((text.trim_end_matches('°').to_owned(), total, (x0, x1)))
    }

    /// Development: every label candidate (score, x, y, "Azimuth" score) on the plain plane or the
    /// shadow-corrected one.
    #[doc(hidden)]
    pub fn probe_candidates(&self, view: &FrameView, client_origin: (i32, i32), corrected: bool) -> Vec<(f32, i32, i32, f32)> {
        let (ox, oy) = client_origin;
        let mut area = Area::from_view(view, ox + AREA.0, oy + AREA.1, AREA.2 as usize, AREA.3 as usize);
        if corrected {
            area = area.shadow_corrected(self.offsets()[0], (GROUND_RADIUS * self.scale.digits.0).round() as usize);
        }
        self.candidates(&area, ox, oy).into_iter().map(|c| (c.score, c.x, c.y, self.az_score(&area, self.centre(c), c.y as f32))).collect()
    }

    pub fn probe_label(&self, view: &FrameView, client_origin: (i32, i32)) -> Option<(f32, i32, i32, f32)> {
        let (ox, oy) = client_origin;
        let area = Area::from_view(view, ox + AREA.0, oy + AREA.1, AREA.2 as usize, AREA.3 as usize);
        let c = *self.candidates(&area, ox, oy).first()?;
        Some((c.score, c.x, c.y, self.az_score(&area, self.centre(c), c.y as f32)))
    }

    /// Development: both lines decoded under a label at frame (x, y), at this reader's scale.
    #[doc(hidden)]
    pub fn probe_lines(&self, view: &FrameView, client_origin: (i32, i32), x: i32, y: i32) -> Option<(String, String, u32)> {
        let (ox, oy) = client_origin;
        let area = Area::from_view(view, ox + AREA.0, oy + AREA.1, AREA.2 as usize, AREA.3 as usize);
        self.decode_at(&area, &self.shadows(), oy, Candidate { score: 1.0, x, y }, true).map(|r| (r.elevation_text, r.azimuth_text, r.cost))
    }

    /// Both lines' texts when the readout reads, for diagnostics.
    #[doc(hidden)]
    pub fn raw_lines(
        &mut self,
        view: &FrameView,
        client_origin: (i32, i32),
    ) -> Option<(String, String)> {
        match self.read(view, client_origin) {
            AimResult::Read(r) => Some((r.elevation_text, r.azimuth_text)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Placement, UiLayout};

    #[test]
    fn glyph_templates_keep_hinted_heights_and_reference_widths() {
        assert_eq!(digit_ink_height(22), REF_DIGIT_H);
        assert_eq!(digit_ink_height(21), 12);
        assert_eq!(digit_ink_height(15), 9);
        assert_eq!(digit_ink_height(14), 8);
        let (ref_glyphs, _, _) = build_glyphs(TextScale::REFERENCE.lines.1);
        let ref_widths: Vec<usize> = ref_glyphs.iter().map(|g| g.widths[g.widths.len() / 2].width).collect();
        for line in [14, 15, 16, 17, 21, 22] {
            let (glyphs, _, _) = build_glyphs(line);
            let widths: Vec<usize> = glyphs.iter().map(|g| g.widths[g.widths.len() / 2].width).collect();
            assert_eq!(widths, ref_widths, "line {line}");
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_with_shadow(
        buf: &mut [u8],
        w: u32,
        h: u32,
        weight: Weight,
        text: &str,
        line_px: i32,
        cx: f64,
        bottom_y: f64,
        ink_rgb: [f64; 3],
        sdx: i32,
        sdy: i32,
    ) {
        let drawn = GameFont::get().text(weight, text, line_px, 0).expect("text in font");
        let mut max_r = 0usize;
        for r in 0..drawn.height {
            if (0..drawn.width).any(|c| drawn.ink[r * drawn.width + c] > 0.05) {
                max_r = r;
            }
        }
        let x0 = (cx - drawn.width as f64 / 2.0).round() as i32;
        let y0 = (bottom_y - max_r as f64).round() as i32;
        for r in 0..drawn.height {
            let py = y0 + r as i32 + sdy;
            if py < 0 || py >= h as i32 {
                continue;
            }
            for c in 0..drawn.width {
                let a = f64::from(drawn.ink[r * drawn.width + c]);
                if a <= 0.0 {
                    continue;
                }
                let px = x0 + c as i32 + sdx;
                if px < 0 || px >= w as i32 {
                    continue;
                }
                let i = (py as usize * w as usize + px as usize) * 3;
                let k = 1.0 - f64::from(SHADOW_ALPHA) * a;
                for ch in 0..3 {
                    buf[i + ch] = (f64::from(buf[i + ch]) * k).clamp(0.0, 255.0).round() as u8;
                }
            }
        }
        for r in 0..drawn.height {
            let py = y0 + r as i32;
            if py < 0 || py >= h as i32 {
                continue;
            }
            for c in 0..drawn.width {
                let a = f64::from(drawn.ink[r * drawn.width + c]);
                if a <= 0.0 {
                    continue;
                }
                let px = x0 + c as i32;
                if px < 0 || px >= w as i32 {
                    continue;
                }
                let i = (py as usize * w as usize + px as usize) * 3;
                for ch in 0..3 {
                    let v = f64::from(buf[i + ch]) * (1.0 - a) + ink_rgb[ch] * a;
                    buf[i + ch] = v.clamp(0.0, 255.0).round() as u8;
                }
            }
        }
    }

    fn render_synthetic_frame(
        layout: UiLayout,
        ref_cx: f64,
        text: Option<(&str, &str)>,
        bg: impl Fn(f64, f64) -> [u8; 3],
    ) -> Vec<u8> {
        let placement = Placement::new((0, 0), layout);
        let bo = placement.bottom_origin();
        let (w, h) = (layout.width, layout.height);
        let mut buf = vec![0u8; (w * h * 3) as usize];
        let aim_rect = AimReader::whole_region(bo);
        let (sx, sy, sw, sh) = placement.bottom_source(aim_rect, (w, h));
        let sim = layout.bottom();
        for y in (sy - 8).max(0)..(sy + sh + 8).min(h as i32) {
            for x in (sx - 8).max(0)..(sx + sw + 8).min(w as i32) {
                let (rx, ry) = if layout.is_reference() {
                    (f64::from(x), f64::from(y))
                } else {
                    sim.to_reference((f64::from(x), f64::from(y)))
                };
                let i = (y as usize * w as usize + x as usize) * 3;
                buf[i..i + 3].copy_from_slice(&bg(rx, ry));
            }
        }
        if let Some((elev, az)) = text {
            let s = layout.hud_scale();
            let sd = (2.0 * s).round().max(1.0) as i32;
            let l10 = layout.text_line_px(10.0) as i32;
            let l14 = layout.text_line_px(14.0) as i32;
            let to_screen = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };
            let (scx, el_bot) = to_screen(ref_cx, LABEL_TOP as f64 + 11.0);
            let (_, ev_bot) = to_screen(ref_cx, ELEVATION_TOP as f64 + f64::from(DIGIT_BOTTOM));
            let (_, al_bot) = to_screen(ref_cx, (LABEL_TOP + AZIMUTH_TOP - ELEVATION_TOP) as f64 + 11.0);
            let (_, av_bot) = to_screen(ref_cx, AZIMUTH_TOP as f64 + f64::from(DIGIT_BOTTOM));
            draw_text_with_shadow(&mut buf, w, h, Weight::Regular, "Elevation", l10, scx, el_bot, [201.0, 208.0, 211.0], sd, sd);
            draw_text_with_shadow(&mut buf, w, h, Weight::Medium, &format!("{elev}°"), l14, scx, ev_bot, [255.0, 255.0, 255.0], sd, sd);
            draw_text_with_shadow(&mut buf, w, h, Weight::Regular, "Azimuth", l10, scx, al_bot, [201.0, 208.0, 211.0], sd, sd);
            draw_text_with_shadow(&mut buf, w, h, Weight::Medium, &format!("{az}°"), l14, scx, av_bot, [255.0, 255.0, 255.0], sd, sd);
        }
        buf
    }

    fn read_synthetic_frame(reader: &mut AimReader, layout: UiLayout, buf: &[u8]) -> AimResult {
        let placement = Placement::new((0, 0), layout);
        let bo = placement.bottom_origin();
        let raw = FrameView::rgb(buf, layout.width, layout.height);
        let aim_rect = reader.wanted_region(bo);
        let (sx, sy, sw, sh) = placement.bottom_source(aim_rect, (layout.width, layout.height));
        let rem = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(sx, sy, sw as u32, sh as u32), aim_rect));
        let view = rem.as_ref().map_or(raw, |r| r.view());
        if reader.knows_place() {
            if let Some(res) = reader.read_near(&view, bo) {
                return res;
            }
            let full_rect = reader.wanted_region(bo);
            let (fx, fy, fw, fh) = placement.bottom_source(full_rect, (layout.width, layout.height));
            let full_rem = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(fx, fy, fw as u32, fh as u32), full_rect));
            let fview = full_rem.as_ref().map_or(raw, |r| r.view());
            return reader.read(&fview, bo);
        }
        reader.read(&view, bo)
    }

    /// A readout anywhere along the strip is read in its own place, not beside it: the ammo bar and
    /// all it shows are found from there. A bar centred on weapon tabs wider than its cells stands
    /// between the places bars of whole cells have.
    #[test]
    fn a_readout_between_the_bars_places_is_read_where_it_stands() {
        let grounds: [[u8; 3]; 4] = [[42, 46, 40], [120, 118, 104], [226, 205, 163], [235, 240, 246]];
        let configs = [UiLayout::REFERENCE, UiLayout { width: 1920, height: 1080, dpi: 96 }, UiLayout { width: 2560, height: 1440, dpi: 120 }];
        for layout in configs {
            // The anchor beside a readout drawn at a place of its own.
            let anchor = |cx: f64, ground: [u8; 3]| {
                let frame = render_synthetic_frame(layout, cx, Some(("+12.34", "105.67")), |_, _| ground);
                let mut reader = AimReader::with_scale(layout.readout_text());
                reader.set_shadow_offsets(layout.readout_shadow());
                // Each search has other shadow offsets.
                (0..6).find_map(|_| match read_synthetic_frame(&mut reader, layout, &frame) {
                    AimResult::Read(r) => Some(f64::from(r.anchor_x)),
                    _ => None,
                })
            };
            let at_place = crate::bar::centred_readout_anchor(4) + f64::from(PLACE_SHIFT);
            let off = anchor(at_place, grounds[0]).expect("read at a place") - at_place;
            for ground in grounds {
                for step in 0..14 {
                    let cx = at_place + 4.0 * f64::from(step);
                    let read = anchor(cx, ground).unwrap_or_else(|| panic!("not read at {cx} on {ground:?} at {}x{}", layout.width, layout.height));
                    assert!((read - cx - off).abs() <= 3.0, "read {:+.0} px beside its place {cx} on {ground:?} at {}x{}", read - cx - off, layout.width, layout.height);
                }
            }
        }
    }

    /// Far from every place the bar's rule gives (a bar aligned to a side), on white ground too: read
    /// by the search of the whole strip, each time through other shadow offsets.
    #[test]
    fn a_readout_far_from_every_place_is_read_on_white_ground() {
        for layout in [UiLayout::REFERENCE, UiLayout { width: 1920, height: 1080, dpi: 96 }] {
            for cx in [450.0, 600.0, 1400.0] {
                for ground in [[60u8; 3], [235; 3], [252; 3]] {
                    let frame = render_synthetic_frame(layout, cx, Some(("+12.34", "105.67")), |_, _| ground);
                    let mut reader = AimReader::with_scale(layout.readout_text());
                    reader.set_shadow_offsets(layout.readout_shadow());
                    let read = (0..=60).any(|k| {
                        reader.set_clock(1_000 + 200 * k);
                        matches!(read_synthetic_frame(&mut reader, layout, &frame), AimResult::Read(r) if r.elevation_text == "+12.34" && r.azimuth_text == "105.67")
                    });
                    assert!(read, "not read in 12 s at {cx} on {ground:?} at {}x{}", layout.width, layout.height);
                }
            }
        }
    }

    /// The end of the elevation washed out by bright ground, wherever it starts: unread, never the
    /// digits left put one place off ("+10.13" read as "+1.01").
    #[test]
    fn an_elevation_without_its_end_is_not_read_as_a_shorter_one() {
        let ground = [226u8, 205, 163];
        let configs = [UiLayout::REFERENCE, UiLayout { width: 1920, height: 1080, dpi: 96 }, UiLayout { width: 2560, height: 1440, dpi: 120 }];
        let ref_cx = 900.0;
        for layout in configs {
            let sim = layout.bottom();
            let to_screen = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };
            for elevation in ["+10.13", "+31.51", "+24.61"] {
                let whole = render_synthetic_frame(layout, ref_cx, Some((elevation, "075.82")), |_, _| ground);
                let mut warm = AimReader::with_scale(layout.readout_text());
                warm.set_shadow_offsets(layout.readout_shadow());
                assert!(matches!(read_synthetic_frame(&mut warm, layout, &whole), AimResult::Read(_)), "{elevation} whole");
                for end in (0..40).step_by(2) {
                    let mut cut = whole.clone();
                    let (x0, y0) = to_screen(ref_cx + f64::from(end), f64::from(ELEVATION_TOP) - 4.0);
                    let (x1, y1) = to_screen(ref_cx + 64.0, f64::from(ELEVATION_TOP) + f64::from(DIGIT_BOTTOM) + 6.0);
                    for y in y0 as usize..y1 as usize {
                        for x in x0 as usize..x1 as usize {
                            let i = (y * layout.width as usize + x) * 3;
                            cut[i..i + 3].copy_from_slice(&ground);
                        }
                    }
                    let mut reader = AimReader::with_scale(layout.readout_text());
                    reader.set_shadow_offsets(layout.readout_shadow());
                    assert!(matches!(read_synthetic_frame(&mut reader, layout, &whole), AimResult::Read(_)));
                    if let AimResult::Read(r) = read_synthetic_frame(&mut reader, layout, &cut) {
                        assert_eq!(r.elevation_text, elevation, "cut {end} px right of the middle at {}x{}", layout.width, layout.height);
                    }
                }
            }
        }
    }

    #[test]
    fn readout_reads_bright_white_and_split_backgrounds_without_misreads() {
        let ref_cx = 933.0f64;
        let clamp = |v: f64| v.clamp(0.0, 255.0).round() as u8;
        let configs = [
            ("1280x720@100", UiLayout { width: 1280, height: 720, dpi: 96 }),
            ("1920x1009@100", UiLayout { width: 1920, height: 1009, dpi: 96 }),
            ("2560x1440@100", UiLayout { width: 2560, height: 1440, dpi: 96 }),
            ("1920x1080@125", UiLayout { width: 1920, height: 1080, dpi: 120 }),
            ("2560x1334@150", UiLayout { width: 2560, height: 1334, dpi: 144 }),
            ("2560x1440@175", UiLayout { width: 2560, height: 1440, dpi: 168 }),
            ("2880x1800@200", UiLayout { width: 2880, height: 1800, dpi: 192 }),
            ("3840x2160@250", UiLayout { width: 3840, height: 2160, dpi: 240 }),
        ];
        let angles = [
            ("+12.69", "230.18"),
            ("-8.74", "359.92"),
            ("+13.43", "219.23"),
            ("+31.51", "231.70"),
            ("+45.88", "180.00"),
        ];
        let bgs: Vec<(&str, Box<dyn Fn(f64, f64) -> [u8; 3]>)> = vec![
            ("grey_160", Box::new(|_, _| [160, 160, 160])),
            ("grey_230", Box::new(|_, _| [230, 230, 230])),
            ("white_250", Box::new(|_, _| [250, 250, 250])),
            ("pure_255", Box::new(|_, _| [255, 255, 255])),
            ("ice_248", Box::new(|_, _| [230, 245, 255])),
            ("sand_235", Box::new(|_, _| [240, 232, 200])),
            ("snow_grad_h", Box::new(move |x, _| {
                let t = ((x - (ref_cx - 70.0)) / 140.0).clamp(0.0, 1.0);
                [clamp(195.0 + 55.0 * t), clamp(210.0 + 42.0 * t), clamp(225.0 + 30.0 * t)]
            })),
            ("snow_ripples", Box::new(|x, y| {
                let w = ((x * 0.08 + y * 0.05).sin() * 14.0) + ((x * 0.17 - y * 0.09).cos() * 8.0);
                [clamp(218.0 + w), clamp(232.0 + w * 0.8), clamp(244.0 + w * 0.5)]
            })),
            ("split_track_r", Box::new(move |x, y| {
                if x > ref_cx - 2.0 && y < 1265.0 { [28, 32, 36] } else { [230, 244, 255] }
            })),
            ("split_elev_dark_az_snow", Box::new(|_, y| {
                if y < 1272.0 { [38, 42, 46] } else { [236, 248, 255] }
            })),
        ];

        // 1. Cold start across all bright/white/gradient/ripple/split backgrounds and display configs.
        let (mut total, mut ok) = (0usize, 0usize);
        for (bname, bg) in &bgs {
            for (cname, layout) in &configs {
                for (elev, az) in &angles {
                    total += 1;
                    let frame = render_synthetic_frame(*layout, ref_cx, Some((elev, az)), |x, y| bg(x, y));
                    let mut reader = AimReader::with_scale(layout.readout_text());
                    reader.set_shadow_offsets(layout.readout_shadow());
                    let mut res = AimResult::Absent;
                    for _ in 0..4 {
                        res = read_synthetic_frame(&mut reader, *layout, &frame);
                        if matches!(res, AimResult::Read(_)) {
                            break;
                        }
                    }
                    match res {
                        AimResult::Read(r) => {
                            assert_eq!(
                                (r.elevation_text.as_str(), r.azimuth_text.as_str()),
                                (*elev, *az),
                                "cold misread on {bname} {cname}"
                            );
                            ok += 1;
                        }
                        AimResult::Unreadable { .. } | AimResult::Absent => {}
                    }
                }
            }
        }
        assert!(ok * 100 >= total * 92, "bright/white cold pass rate {ok}/{total} below 92%");

        // 2. Warm start across a hard vertical white/dark split cliff: must never silently drop digits.
        for (cname, layout) in &configs {
            let dark = render_synthetic_frame(*layout, ref_cx, Some(("+12.69", "230.18")), |_, _| [42, 46, 52]);
            let mut reader = AimReader::with_scale(layout.readout_text());
            reader.set_shadow_offsets(layout.readout_shadow());
            assert!(matches!(read_synthetic_frame(&mut reader, *layout, &dark), AimResult::Read(_)));
            let cliff = render_synthetic_frame(*layout, ref_cx, Some(("+31.51", "231.70")), |x, _| {
                if x < ref_cx - 4.0 { [252, 252, 252] } else { [42, 46, 40] }
            });
            if let AimResult::Read(r) = read_synthetic_frame(&mut reader, *layout, &cliff) {
                assert_eq!(
                    (r.elevation_text.as_str(), r.azimuth_text.as_str()),
                    ("+31.51", "231.70"),
                    "warm cliff dropped-digit misread on {cname}"
                );
            }
        }

        // 3. Empty frames (no readout text) across all backgrounds and configs: zero false positives.
        for (bname, bg) in &bgs {
            for (cname, layout) in &configs {
                let blank = render_synthetic_frame(*layout, ref_cx, None, |x, y| bg(x, y));
                let mut reader = AimReader::with_scale(layout.readout_text());
                reader.set_shadow_offsets(layout.readout_shadow());
                    let res = read_synthetic_frame(&mut reader, *layout, &blank);
                assert!(
                    matches!(res, AimResult::Absent),
                    "false positive on blank {bname} {cname}: {res:?}"
                );
            }
        }
    }
}
