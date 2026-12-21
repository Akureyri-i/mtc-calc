//! Gunner ammo bar layout.
//!
//! The bar is a row of cells 110 px apart: the shell slots, each with its number in its header, then
//! the utilities the vehicle has (smoke, thermal sight, stabiliser, rangefinder, ...), each with its
//! key's letter. Above the cells stands a row of weapon tabs. The whole is as wide as the wider of
//! the two and centred on the client; the cells start at its left edge, so on a vehicle with long or
//! several weapon names over few cells they are not centred themselves.
//!
//! The angle readout hangs a fixed way left of the first cell, so its label gives the bar's left
//! edge; a centred bar's edge is taken from the cell count it fits instead, which is exact. From the
//! right, the first header that is no key's letter is the last shell slot's, whichever utilities the
//! vehicle has.

use std::cell::Cell;

use crate::text::{TextReader, TextStyle};
use crate::view::FrameView;

/// The client's centre line, which the bar is centred on.
const BAR_CENTRE_X: f64 = 1280.0;
/// Client px of the reference per unit of the game's gunner HUD.
const UNIT: f64 = 1.595_556;
/// Cell spacing and width.
const CELL_PITCH: i32 = 110;
const CELL_WIDTH: i32 = 106;
/// The first cell's left edge from the readout label's centre as `AimReading::anchor_x` gives it:
/// 48 units, less the 3.6 px that centre lies right of the label's (2.5-5.6 px at 60 display
/// configurations).
const LABEL_TO_CELLS: f64 = 48.0 * UNIT - 3.6;
/// A label this near where a centred bar of so many cells puts it belongs to one.
const CENTRED_PX: f64 = 4.0;
/// The narrowest the game makes the bar, in units of its gunner HUD.
const MIN_BAR_UNITS: f64 = 100.0;

/// Where the cells of the bar beside a readout anchored at `anchor_x` (frame x) start (client x of
/// the reference), how many there may be, and whether the bar is centred on its cells (then that
/// many exactly); a bar the weapon tabs make wider holds at most as many as fit it. `None` when
/// none fits.
pub fn cells_beside(client_origin: (i32, i32), anchor_x: i32) -> Option<(f64, usize, bool)> {
    let left = f64::from(anchor_x - client_origin.0) + LABEL_TO_CELLS;
    let width = |cells: usize| (69 * cells) as f64 * UNIT - 4.0 * UNIT;
    match (2..=MAX_CELLS).find(|&n| (BAR_CENTRE_X - width(n) / 2.0 - left).abs() <= CENTRED_PX) {
        Some(n) => Some((BAR_CENTRE_X - (CELL_PITCH * (n as i32 - 1) + CELL_WIDTH) as f64 / 2.0, n, true)),
        None => (1..=MAX_CELLS).rev().find(|&n| width(n) <= 2.0 * (BAR_CENTRE_X - left) + CENTRED_PX).map(|n| (left, n, false)),
    }
}

/// The cells beside a readout anchored at `anchor_x` with their headers unread (a folded bar's,
/// whose utilities' letters stand aside): every cell counted a shell slot.
pub fn unread_layout(client_origin: (i32, i32), anchor_x: i32) -> Option<BarLayout> {
    let (left, cells, _) = cells_beside(client_origin, anchor_x)?;
    Some(BarLayout { cells, shell_slots: cells, first_cell_x: client_origin.0 + left.round() as i32 })
}

/// The client x of the reference (`AimReading::anchor_x` less the client's x) where the readout's
/// anchor stands beside a bar of `cells` cells centred on the client as wide as its cells (or the
/// game's narrowest bar). A bar whose weapon tabs are wider than its cells stands elsewhere.
pub fn centred_readout_anchor(cells: usize) -> f64 {
    let width = ((69 * cells) as f64 - 4.0).max(MIN_BAR_UNITS) * UNIT;
    BAR_CENTRE_X - width / 2.0 - LABEL_TO_CELLS
}

/// The client x of the reference where the last cell of a centred bar of `cells` cells ends.
pub fn centred_bar_right(cells: usize) -> i32 {
    BAR_CENTRE_X as i32 + (CELL_PITCH * (cells as i32 - 1) + CELL_WIDTH) / 2
}

pub const MAX_CELLS: usize = 9;
/// Header box (client y and height); its text is centred on the cell and the box.
const HEADER_TOP: i32 = 1192;
const HEADER_HEIGHT: i32 = 24;
/// The text's centre is looked for this far (px) round the box's middle.
const SEARCH: (i32, i32) = (2, 2);
/// What a header's number has to score, and by how much to lead every other character.
const NUMBER_MIN: f32 = 0.6;
const NUMBER_LEAD: f32 = 0.05;
/// The same for a utility's key.
const LETTER_MIN: f32 = 0.6;
const LETTER_LEAD: f32 = 0.1;
/// Keys scoring this stand where the bar's rule puts them (0.84 and up; 0.4-0.75 with the bar caught
/// sliding in): a slot's number that does not read left of them is washed out, not a key missed.
const SURE: f32 = 0.79;
/// A last slot's header reading as a key this well is a key.
const KEY_AT_BOUNDARY: f32 = 0.5;
/// A key is drawn white: one whose brightest pixel is below this lies under the scoreboard (96 there,
/// 236 and up otherwise), where a lit slot is not told from an unlit one.
const KEY_BRIGHT: f32 = 160.0;
/// Text has to stand out of its box by at least this much (luma levels, standard deviation).
const MIN_SPREAD: f32 = 6.0;
/// A header box this much yellower than grey can be lit, its text dark on amber.
const LIT_YELLOW: f32 = 50.0;
/// The characters a header can show: the slots' numbers, the utilities' keys.
const CHARS: &str = "123456789VGKZHB";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarLayout {
    /// All cells, the utilities among them, as far as they were told.
    pub cells: usize,
    /// Shell slots.
    pub shell_slots: usize,
    /// Frame x of the first cell's left edge.
    pub first_cell_x: i32,
}

impl BarLayout {
    pub const PITCH: i32 = CELL_PITCH;
    pub const CELL_WIDTH: i32 = CELL_WIDTH;

    /// Frame x of cell `i`'s left edge.
    pub fn cell_x(&self, i: usize) -> i32 {
        self.first_cell_x + CELL_PITCH * i as i32
    }
}

/// A character in a box all of them share, mean removed.
struct HeaderChar {
    ch: char,
    values: Vec<f32>,
    norm: f32,
}

/// What a header box shows.
#[derive(Clone, Copy, Debug)]
struct Header {
    ch: char,
    score: f32,
    /// The best score of any other character.
    next: f32,
    /// The box's brightest pixel (luma).
    bright: f32,
}

impl Header {
    fn is_letter(&self) -> bool {
        !self.ch.is_ascii_digit() && self.score >= LETTER_MIN && self.score >= self.next + LETTER_LEAD
    }

    fn is_number(&self, n: usize) -> bool {
        self.ch.to_digit(10) == Some(n as u32) && self.score >= NUMBER_MIN && self.score >= self.next + NUMBER_LEAD
    }
}

pub struct BarReader {
    chars: Vec<HeaderChar>,
    /// The characters' box (px).
    size: (i32, i32),
    /// The label centre and layout last read, checked first when the label is still there.
    last: Cell<Option<(i32, BarLayout)>>,
}

impl Default for BarReader {
    fn default() -> Self {
        Self::new()
    }
}

impl BarReader {
    /// At the reference configuration.
    pub fn new() -> Self {
        Self::with_text(&TextReader::new())
    }

    /// With the header text's templates for the configuration on screen.
    pub fn with_text(text: &TextReader) -> Self {
        let drawn: Vec<(char, usize, usize, &[f32])> = CHARS.chars().flat_map(|ch| text.glyphs(TextStyle::Header, ch).map(move |(w, h, pixels)| (ch, w, h, pixels))).collect();
        // One box for all, with room for the ground round the widest.
        let (w, h) = (drawn.iter().map(|d| d.1).max().unwrap_or(1) + 4, drawn.iter().map(|d| d.2).max().unwrap_or(1) + 4);
        let chars = drawn
            .into_iter()
            .map(|(ch, gw, gh, pixels)| {
                let (x0, y0) = ((w - gw) / 2, (h - gh) / 2);
                let mut values = vec![0.0f32; w * h];
                for y in 0..gh {
                    for x in 0..gw {
                        values[(y0 + y) * w + x0 + x] = pixels[y * gw + x];
                    }
                }
                let mean = values.iter().sum::<f32>() / values.len() as f32;
                values.iter_mut().for_each(|v| *v -= mean);
                let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
                HeaderChar { ch, values, norm }
            })
            .collect();
        Self { chars, size: (w as i32, h as i32), last: Cell::new(None) }
    }

    /// Layout of the bar whose angle readout label is centred at `anchor_x` (frame coordinates,
    /// `AimReading::anchor_x`).
    pub fn layout(&self, view: &FrameView, client_origin: (i32, i32), anchor_x: i32) -> Option<BarLayout> {
        if let Some((x, l)) = self.last.get()
            && (x - anchor_x).abs() <= 1
            && self.still_there(view, client_origin, &l)
        {
            return Some(l);
        }
        let layout = self.find(view, client_origin, anchor_x);
        self.last.set(layout.map(|l| (anchor_x, l)));
        layout
    }

    fn find(&self, view: &FrameView, client_origin: (i32, i32), anchor_x: i32) -> Option<BarLayout> {
        let (left, most, centred) = cells_beside(client_origin, anchor_x)?;
        let at = |cells: usize, shell_slots: usize| BarLayout { cells, shell_slots, first_cell_x: client_origin.0 + left.round() as i32 };
        let all = at(most, 0);
        // The last cell with a key's letter, the utilities before it, then the last slot's number.
        let headers: Vec<Option<Header>> = (0..most).map(|i| self.header(view, client_origin, all.cell_x(i))).collect();
        let letter = |i: usize| headers[i].is_some_and(|h| h.is_letter());
        let number = |i: usize| headers[i].is_some_and(|h| h.is_number(i + 1));
        let cells = match centred {
            true => most,
            false => (0..most).rev().find(|&i| letter(i) || number(i))? + 1,
        };
        let shell_slots = (1..=cells).rev().find(|&n| !letter(n - 1))?;
        let keys = headers[shell_slots..cells].iter().flatten();
        let covered = keys.clone().any(|k| k.bright < KEY_BRIGHT);
        // Without its number read, the last slot's header must not read as a key either: a key read
        // weakly there is a key, and the slots end before it (washed-out numbers score under 0.45
        // as any key).
        let numberish = headers[shell_slots - 1].is_none_or(|h| h.ch.is_ascii_digit() || h.score < KEY_AT_BOUNDARY);
        let sure = shell_slots < cells && numberish && keys.clone().all(|k| k.score >= SURE);
        (!covered && (number(shell_slots - 1) || sure)).then(|| at(cells, shell_slots))
    }

    /// Whether the bar read last still shows: its last slot's number, and right of it a key's letter
    /// when it has utilities. Another vehicle's bar of as many cells ends its slots elsewhere.
    fn still_there(&self, view: &FrameView, client_origin: (i32, i32), l: &BarLayout) -> bool {
        let header = |i: usize| self.header(view, client_origin, l.cell_x(i));
        header(l.shell_slots - 1).is_some_and(|h| h.is_number(l.shell_slots)) && (l.shell_slots == l.cells || header(l.shell_slots).is_some_and(|h| h.is_letter() && h.bright >= KEY_BRIGHT))
    }

    /// The character in the header of the cell whose left edge is at `cell_x`: white on the dark
    /// box, or dark on a lit one. `None` where nothing stands out.
    fn header(&self, view: &FrameView, client_origin: (i32, i32), cell_x: i32) -> Option<Header> {
        let (w, h) = self.size;
        let (cx, cy) = (cell_x + CELL_WIDTH / 2, client_origin.1 + HEADER_TOP + HEADER_HEIGHT / 2);
        let (x0, y0) = (cx - w / 2 - SEARCH.0, cy - h / 2 - SEARCH.1);
        let (pw, ph) = (w + 2 * SEARCH.0, h + 2 * SEARCH.1);
        if !view.covers(x0, y0, pw, ph) {
            return None;
        }
        let mut luma = Vec::with_capacity((pw * ph) as usize);
        let mut yellow = 0.0f32;
        let colour = crate::ui_color::custom();
        for y in y0..y0 + ph {
            for x in x0..x0 + pw {
                let p = view.px(x, y);
                yellow += crate::ui_color::lean_for(colour.as_ref(), p);
                luma.push(0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2]));
            }
        }
        // Dark on amber when lit; a flash can turn the box as yellow with its text still white.
        let may_be_dark = yellow / luma.len() as f32 >= LIT_YELLOW;
        let n = (w * h) as f32;
        // Each character's best score, and its best either way round.
        let mut best = vec![(f32::MIN, f32::MIN); self.chars.len()];
        for dy in 0..=2 * SEARCH.1 {
            for dx in 0..=2 * SEARCH.0 {
                let row = |r: i32| &luma[((dy + r) * pw + dx) as usize..][..w as usize];
                let (mut sum, mut sum2) = (0.0f32, 0.0f32);
                for r in 0..h {
                    for &v in row(r) {
                        sum += v;
                        sum2 += v * v;
                    }
                }
                let var = sum2 - sum * sum / n;
                if var < MIN_SPREAD * MIN_SPREAD * n {
                    continue;
                }
                for (c, b) in self.chars.iter().zip(&mut best) {
                    let dot: f32 = (0..h).map(|r| row(r).iter().zip(&c.values[(r * w) as usize..]).map(|(a, t)| a * t).sum::<f32>()).sum();
                    let score = dot / (var.sqrt() * c.norm);
                    *b = (b.0.max(score), b.1.max(score.abs()));
                }
            }
        }
        // No white character, and the header evenly filled with a colour: the loaded slot's in an
        // action-bar colour not known yet, its text dark.
        let unlearnt = || best.iter().all(|b| b.0 < NUMBER_MIN) && crate::loading::header_fill(view, client_origin, cell_x).flatten().is_some();
        let dark = may_be_dark || unlearnt();
        let best: Vec<f32> = best.into_iter().map(|b| if dark { b.1 } else { b.0 }).collect();
        let (i, &score) = best.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
        let next = self.chars.iter().zip(&best).filter(|(c, _)| c.ch != self.chars[i].ch).map(|(_, &s)| s).fold(f32::MIN, f32::max);
        let bright = luma.iter().copied().fold(0.0, f32::max);
        (score > f32::MIN).then(|| Header { ch: self.chars[i].ch, score, next, bright })
    }

    /// Development: each cell's header as read, for the bar whose label is at `anchor_x`.
    pub fn headers(&self, view: &FrameView, client_origin: (i32, i32), anchor_x: i32) -> Vec<(char, f32, f32)> {
        let left = anchor_x + LABEL_TO_CELLS.round() as i32;
        (0..MAX_CELLS).map_while(|i| self.header(view, client_origin, left + CELL_PITCH * i as i32).map(|h| (h.ch, h.score, h.next))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_font::{GameFont, Weight};

    /// A client with a centred bar whose headers show `keys`, the `lit` one dark on amber.
    fn bar(keys: &str, lit: Option<usize>) -> Vec<u8> {
        bar_lit(keys, lit, [228.0, 176.0, 72.0])
    }

    fn bar_lit(keys: &str, lit: Option<usize>, colour: [f32; 3]) -> Vec<u8> {
        let (w, h) = (2560usize, 1334usize);
        let mut data = vec![30u8; w * h * 3];
        let first = BAR_CENTRE_X as i32 - (CELL_PITCH * (keys.len() as i32 - 1) + CELL_WIDTH) / 2;
        for (i, ch) in keys.chars().enumerate() {
            let x0 = first + CELL_PITCH * i as i32;
            let (ground, ink) = if lit == Some(i) { (colour, colour.map(|c| c * 0.1)) } else { ([20.0; 3], [220.0; 3]) };
            let glyph = GameFont::get().glyph(Weight::Regular, ch, 17, 0).expect("in the font");
            let (gx, gy) = (x0 + (CELL_WIDTH - glyph.width as i32) / 2, HEADER_TOP + (HEADER_HEIGHT - glyph.height as i32) / 2);
            for y in HEADER_TOP..HEADER_TOP + HEADER_HEIGHT {
                for x in x0..x0 + CELL_WIDTH {
                    let (u, v) = (x - gx, y - gy);
                    let a = if u >= 0 && v >= 0 && u < glyph.width as i32 && v < glyph.height as i32 { glyph.ink[v as usize * glyph.width + u as usize] } else { 0.0 };
                    for c in 0..3 {
                        data[(y as usize * w + x as usize) * 3 + c] = (ground[c] * (1.0 - a) + ink[c] * a) as u8;
                    }
                }
            }
        }
        data
    }

    /// The readout label's centre beside a centred bar of `cells`.
    fn label(cells: usize) -> i32 {
        (BAR_CENTRE_X - (69 * cells - 4) as f64 * UNIT / 2.0 - LABEL_TO_CELLS).round() as i32
    }

    fn read(reader: &BarReader, keys: &str, lit: Option<usize>) -> Option<(usize, usize)> {
        let data = bar(keys, lit);
        reader.layout(&FrameView::rgb(&data, 2560, 1334), (0, 0), label(keys.len())).map(|l| (l.shell_slots, l.cells))
    }

    #[test]
    fn any_set_of_slots_and_utilities_is_read() {
        for (keys, slots) in [("1234V", 4), ("123GV", 3), ("123ZV", 3), ("1GV", 1), ("1V", 1), ("12", 2), ("12345GV", 5)] {
            for lit in [None, Some(0), Some(slots - 1)] {
                assert_eq!(read(&BarReader::new(), keys, lit), Some((slots, keys.len())), "{keys}, lit {lit:?}");
            }
        }
    }

    /// The loaded slot in an action-bar colour not learnt yet is read whichever slot it is: a bar
    /// that ends with it, with no utilities, is what the colour is learnt from.
    #[test]
    fn a_last_slot_lit_in_an_unknown_colour_is_read() {
        for colour in [[0.0, 86.0, 247.0], [40.0, 200.0, 70.0], [230.0, 40.0, 220.0], [220.0, 40.0, 40.0]] {
            for (keys, slots) in [("1", 1), ("12", 2), ("123", 3), ("123GV", 3)] {
                let data = bar_lit(keys, Some(slots - 1), colour);
                let view = FrameView::rgb(&data, 2560, 1334);
                let l = BarReader::new().layout(&view, (0, 0), label(keys.len()));
                assert_eq!(l.map(|l| (l.shell_slots, l.cells)), Some((slots, keys.len())), "{keys} in {colour:?}");
            }
        }
    }

    #[test]
    fn no_bar_is_read_under_the_scoreboard() {
        let reader = BarReader::new();
        let mut data = bar("123GV", Some(1));
        assert!(reader.layout(&FrameView::rgb(&data, 2560, 1334), (0, 0), label(5)).is_some());
        data.iter_mut().for_each(|v| *v = (f32::from(*v) * 0.4) as u8);
        assert_eq!(reader.layout(&FrameView::rgb(&data, 2560, 1334), (0, 0), label(5)), None);
    }

    #[test]
    fn a_flash_leaves_white_text_on_yellow() {
        let mut data = bar("1V", None);
        for p in data.chunks_mut(3) {
            (p[0], p[1]) = (p[0].saturating_add(150), p[1].saturating_add(110));
        }
        assert_eq!(BarReader::new().layout(&FrameView::rgb(&data, 2560, 1334), (0, 0), label(2)).map(|l| (l.shell_slots, l.cells)), Some((1, 2)));
    }

    #[test]
    fn another_vehicles_bar_of_as_many_cells_is_read_anew() {
        let reader = BarReader::new();
        assert_eq!(read(&reader, "123GV", Some(1)), Some((3, 5)));
        assert_eq!(read(&reader, "1234V", Some(3)), Some((4, 5)));
        assert_eq!(read(&reader, "123GV", None), Some((3, 5)));
    }
}
