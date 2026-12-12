//! The game's text as Roblox draws it: Montserrat through FreeType's light auto-hinter, which keeps
//! the characters' widths and fits their heights to whole pixel rows, differently at every size.
//!
//! The hinted outlines of every line height a screen can show are in `assets/game_font.bin`
//! (`tools/vision/make_game_font.py`); here they are filled. A string's characters stand at the sum
//! of the unrounded advances and kerning before them, rounded to a quarter of a pixel; its baseline
//! is on a whole row.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::layout::LINE_HEIGHT;

/// Outline coordinates are in font units times this.
const OUTLINE_UNITS: f32 = 4.0;
const UNITS_PER_EM: f32 = 1000.0;
/// The baseline under the middle of the line, in em (ascent 0.968, descent 0.251).
const BASELINE_BELOW_MIDDLE: f64 = (0.968 - 0.251) / 2.0;
/// Straight pieces a curve is drawn as.
const CURVE_STEPS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    /// The game's Gotham.
    Regular,
    /// The game's GothamMedium.
    Medium,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Move,
    Line,
    Control,
    CurveEnd,
}

struct Point {
    kind: Kind,
    x: i16,
    y: i16,
    /// Where this point's shifts start in `GameFont::shifts`, one per line height.
    shifts: usize,
}

struct Outline {
    /// Font units.
    advance: f32,
    points: Vec<Point>,
}

#[derive(Default)]
struct Face {
    outlines: HashMap<char, Outline>,
    /// Font units, between two characters.
    kerning: HashMap<(char, char), f32>,
}

pub struct GameFont {
    /// Line heights (px) with hinted outlines.
    lines: (i32, i32),
    faces: [Face; 2],
    shifts: &'static [u8],
}

/// Text as drawn: how much of each pixel is inked, 0-1, row by row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawn {
    /// Px from the pen's whole pixel to the first column, and from the baseline down to the first
    /// row (negative: above).
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub height: usize,
    pub ink: Vec<f32>,
}

impl GameFont {
    pub fn get() -> &'static Self {
        static FONT: OnceLock<GameFont> = OnceLock::new();
        FONT.get_or_init(|| Self::parse(include_bytes!("../assets/game_font.bin")))
    }

    fn parse(data: &'static [u8]) -> Self {
        let mut at = 0usize;
        let mut take = |n: usize| {
            at += n;
            &data[at - n..at]
        };
        let i16_of = |b: &[u8]| i16::from_le_bytes([b[0], b[1]]);
        let u16_of = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]);
        let lines = (i32::from(take(1)[0]), i32::from(take(1)[0]));
        let heights = (lines.1 - lines.0 + 1) as usize;
        let weights = take(1)[0];
        let mut faces: [Face; 2] = Default::default();
        for face in faces.iter_mut().take(usize::from(weights)) {
            let mut chars = Vec::new();
            for _ in 0..u16_of(take(2)) {
                let code = take(4);
                let ch = char::from_u32(u32::from_le_bytes([code[0], code[1], code[2], code[3]])).expect("font asset character");
                let advance = f32::from(i16_of(take(2)));
                let points = (0..u16_of(take(2)))
                    .map(|_| {
                        let kind = match take(1)[0] {
                            0 => Kind::Move,
                            1 => Kind::Line,
                            2 => Kind::Control,
                            _ => Kind::CurveEnd,
                        };
                        let (x, y) = (i16_of(take(2)), i16_of(take(2)));
                        let shifts = take(heights).as_ptr() as usize - data.as_ptr() as usize;
                        Point { kind, x, y, shifts }
                    })
                    .collect();
                chars.push(ch);
                face.outlines.insert(ch, Outline { advance, points });
            }
            for _ in 0..u16_of(take(2)) {
                let (a, b, by) = (u16_of(take(2)), u16_of(take(2)), i16_of(take(2)));
                face.kerning.insert((chars[usize::from(a)], chars[usize::from(b)]), f32::from(by));
            }
        }
        Self { lines, faces, shifts: data }
    }

    fn face(&self, weight: Weight) -> &Face {
        &self.faces[weight as usize]
    }

    /// The em (px) of text whose line is `line` px high, as FreeType is asked for it.
    pub(crate) fn em(line: i32) -> f32 {
        (64.0 * line as f32 / LINE_HEIGHT as f32).round() / 64.0
    }

    /// `line` within the heights there are outlines for.
    fn line(&self, line: i32) -> i32 {
        line.clamp(self.lines.0, self.lines.1)
    }

    /// How far (px) the baseline lies under the middle of a line `line` px high.
    pub fn baseline_below_middle(line: i32) -> f64 {
        BASELINE_BELOW_MIDDLE * f64::from(Self::em(line))
    }

    /// Where each character's pen stands (px from the string's start) and the string's end.
    pub fn pens(&self, weight: Weight, text: &str, line: i32) -> (Vec<f32>, f32) {
        let face = self.face(weight);
        let unit = Self::em(self.line(line)) / UNITS_PER_EM;
        let (mut pen, mut before) = (0.0f32, None);
        let pens = text
            .chars()
            .map(|ch| {
                if let Some(b) = before.replace(ch) {
                    pen += face.kerning.get(&(b, ch)).copied().unwrap_or(0.0) * unit;
                }
                let here = pen;
                pen += face.outlines.get(&ch).map_or(0.0, |o| o.advance) * unit;
                here
            })
            .collect();
        (pens, pen)
    }

    /// One character with its pen `quarters` quarters of a pixel right of a whole one; `None` for
    /// one without ink or not in the font.
    pub fn glyph(&self, weight: Weight, ch: char, line: i32, quarters: i32) -> Option<Drawn> {
        self.fill(weight, line, &[(ch, quarters as f32 / 4.0)])
    }

    /// A whole string, its first pen `quarters` quarters of a pixel right of a whole one.
    pub fn text(&self, weight: Weight, text: &str, line: i32, quarters: i32) -> Option<Drawn> {
        let start = quarters as f32 / 4.0;
        let placed: Vec<(char, f32)> = text.chars().zip(self.pens(weight, text, line).0).map(|(ch, pen)| (ch, ((start + pen) * 4.0 + 0.5).floor() / 4.0)).collect();
        self.fill(weight, line, &placed)
    }

    /// The characters' outlines filled, each with its pen at the given px.
    fn fill(&self, weight: Weight, line: i32, placed: &[(char, f32)]) -> Option<Drawn> {
        let line = self.line(line);
        let em = Self::em(line);
        let size = (line - self.lines.0) as usize;
        let face = self.face(weight);
        // Straight pieces, y up from the baseline.
        let mut pieces: Vec<[(f32, f32); 2]> = Vec::new();
        for &(ch, pen) in placed {
            let Some(outline) = face.outlines.get(&ch) else { continue };
            let at = |p: &Point| {
                let unit = em / (OUTLINE_UNITS * UNITS_PER_EM);
                let y = (f32::from(p.y) * unit * 64.0 + 0.5).floor() + f32::from(self.shifts[p.shifts + size] as i8);
                (pen + f32::from(p.x) * unit, y / 64.0)
            };
            let (mut start, mut last, mut control) = ((0.0, 0.0), (0.0, 0.0), (0.0, 0.0));
            for p in &outline.points {
                let here = at(p);
                match p.kind {
                    Kind::Move => {
                        pieces.push([last, start]);
                        start = here;
                    }
                    Kind::Line => pieces.push([last, here]),
                    Kind::Control => {
                        control = here;
                        continue;
                    }
                    Kind::CurveEnd => {
                        let mut from = last;
                        for i in 1..=CURVE_STEPS {
                            let t = i as f32 / CURVE_STEPS as f32;
                            let mix = |a: f32, b: f32, c: f32| (1.0 - t) * (1.0 - t) * a + 2.0 * t * (1.0 - t) * b + t * t * c;
                            let to = (mix(last.0, control.0, here.0), mix(last.1, control.1, here.1));
                            pieces.push([from, to]);
                            from = to;
                        }
                    }
                }
                last = here;
            }
            pieces.push([last, start]);
        }
        pieces.retain(|[a, b]| a.1 != b.1);
        let over = |f: &dyn Fn(&(f32, f32)) -> f32, pick: &dyn Fn(f32, f32) -> f32, from: f32| pieces.iter().flatten().map(f).fold(from, pick);
        let (x0, x1) = (over(&|p| p.0, &f32::min, f32::MAX), over(&|p| p.0, &f32::max, f32::MIN));
        let (y0, y1) = (over(&|p| p.1, &f32::min, f32::MAX), over(&|p| p.1, &f32::max, f32::MIN));
        if pieces.is_empty() {
            return None;
        }
        let (left, top) = (x0.floor() as i32, -y1.ceil() as i32);
        let (width, height) = ((x1.ceil() as i32 - left).max(1) as usize, (-(y0.floor()) as i32 - top).max(1) as usize);
        let ink = cover(&pieces.iter().map(|[a, b]| [(a.0 - left as f32, -a.1 - top as f32), (b.0 - left as f32, -b.1 - top as f32)]).collect::<Vec<_>>(), width, height);
        Some(Drawn { left, top, width, height, ink })
    }
}

/// How much of each pixel lies inside the closed outlines made of `pieces` (px, y down): each piece
/// adds the area to its right, summed along the rows.
fn cover(pieces: &[[(f32, f32); 2]], width: usize, height: usize) -> Vec<f32> {
    let stride = width + 2;
    let mut turns = vec![0.0f32; stride * height];
    for &[a, b] in pieces {
        let (sign, a, b) = if a.1 < b.1 { (1.0, a, b) } else { (-1.0, b, a) };
        let slope = (b.0 - a.0) / (b.1 - a.1);
        for row in a.1.floor().max(0.0) as usize..(b.1.ceil() as usize).min(height) {
            let (y0, y1) = (a.1.max(row as f32), b.1.min(row as f32 + 1.0));
            if y1 <= y0 {
                continue;
            }
            let (xa, xb) = (a.0 + slope * (y0 - a.1), a.0 + slope * (y1 - a.1));
            let (lo, hi) = (xa.min(xb).max(0.0), xa.max(xb).min(width as f32));
            let height_here = sign * (y1 - y0);
            // Each column's share of the piece's height, and of that the part right of the piece.
            for col in lo.floor() as usize..=(hi.floor() as usize).min(width) {
                let (c0, c1) = (lo.max(col as f32), hi.min(col as f32 + 1.0));
                let share = if hi > lo { ((c1 - c0) / (hi - lo)).max(0.0) } else { 1.0 };
                let right = col as f32 + 1.0 - (c0 + c1.max(c0)) / 2.0;
                let d = height_here * share;
                turns[row * stride + col] += d * right;
                turns[row * stride + col + 1] += d * (1.0 - right);
            }
        }
    }
    let mut ink = Vec::with_capacity(width * height);
    for row in turns.chunks(stride) {
        let mut sum = 0.0f32;
        ink.extend(row[..width].iter().map(|&t| {
            sum += t;
            sum.abs().min(1.0)
        }));
    }
    ink
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A digit as the engine drew it (Gotham 11 at 150 %: a line of 17 px), levels 0-255.
    const TWO: [[u8; 9]; 11] = [
        [6, 121, 218, 252, 236, 153, 11, 0, 0],
        [129, 174, 42, 4, 32, 186, 152, 0, 0],
        [8, 3, 0, 0, 0, 45, 230, 0, 0],
        [0, 0, 0, 0, 0, 36, 226, 0, 0],
        [0, 0, 0, 0, 0, 121, 159, 0, 0],
        [0, 0, 0, 0, 54, 229, 31, 0, 0],
        [0, 0, 0, 38, 227, 64, 0, 0, 0],
        [0, 0, 27, 221, 81, 0, 0, 0, 0],
        [0, 16, 209, 102, 0, 0, 0, 0, 0],
        [8, 194, 126, 0, 0, 0, 0, 0, 0],
        [110, 255, 248, 248, 248, 248, 248, 97, 0],
    ];

    #[test]
    fn a_digit_is_drawn_as_the_engine_draws_it() {
        let two = GameFont::get().glyph(Weight::Regular, '2', 17, 0).expect("in the font");
        assert_eq!((two.height, two.top), (11, -11), "fitted to whole rows on the baseline");
        for (y, row) in TWO.iter().enumerate() {
            for (x, &want) in row.iter().enumerate().take(two.width) {
                let got = two.ink[y * two.width + x] * 255.0;
                assert!((got - f32::from(want)).abs() <= 6.0, "row {y} column {x}: {got} for {want}");
            }
        }
    }

    #[test]
    fn a_string_is_its_characters_at_quarter_pixels() {
        let font = GameFont::get();
        let (pens, end) = font.pens(Weight::Regular, "AV", 33);
        assert!(pens[1] < font.pens(Weight::Regular, "A", 33).1, "kerned together");
        assert!(end > pens[1]);
        let one = font.glyph(Weight::Medium, 'H', 20, 1).expect("in the font");
        assert_eq!(font.text(Weight::Medium, "H", 20, 1), Some(one));
        assert_eq!(font.text(Weight::Medium, " ", 20, 0), None);
    }
}
