//! Loading UI: the ammo cards with their charge selection, the loading countdown, and the loaded
//! slot (the gunner's bar header filled yellow, or the loader's simplified bar with a
//! yellow-framed box). Geometry measured on eight vehicles.
//!
//! The cards are centred on screen, one per shell, `CARD_PITCH` apart. They are found by the
//! light frame lines of their number row; the largest card count whose every card shows the
//! lines wins (fewer centred cards line up with the middle ones of more). The loader's menu is
//! the gunner's moved down `LOADER_SHIFT`; loading on foot beside the gun (towed guns, or a
//! dismounted crew member) moves it down `DISMOUNTED_SHIFT`.
//!
//! Hovering a card opens a detail box (mass, fuze setting, …) centred on that card just above
//! its number row; it covers the charge panels of that card and its neighbours, whose charge is
//! then reported as hidden.

use crate::bar::BarLayout;
use crate::layout::Screen;
use crate::text::{Edge, TextReader, TextStyle};
use crate::view::FrameView;

/// Card midline of a single card (frame x; cards are centred on screen) and card pitch.
const CARD_CENTRE_X: f64 = 1279.5;
pub const CARD_PITCH: f64 = 146.67;
/// Card frame half width (frame px from the midline to the border lines).
const CARD_HALF_WIDTH: f64 = 70.75;
/// Client y of the number row's top and bottom frame lines (gunner seat).
const NUMBER_ROW: (i32, i32) = (873, 899);
/// Client y of the cards' bottom line (gunner seat).
const CARD_BOTTOM: i32 = 1131;
/// Between two cards the ground shows through a gap about 5 px wide, each card's side line about
/// 2 px from its middle; a card's middle is its translucent dark fill, with a glyph or icon across
/// some rows. A side line is brighter than the card this many px further in by `LINE_CONTRAST`;
/// one at a place read as a card's middle, down this share of the rows from the number row to the
/// cards' bottom, puts the place between two cards or just outside one (on recordings a card's
/// side line shows down at least 0.9 of them, and a card's middle at most 0.57 on one side).
const GAP_SIDE: [i32; 3] = [1, 2, 3];
const GAP_INSIDE: i32 = 3;
const MIN_SIDE_ROWS: f64 = 0.8;
/// Client y of the charge panel's top line and the height of one charge row (gunner seat).
const CHARGE_TOP: f64 = 751.0;
const CHARGE_ROW: f64 = 38.5;
/// The loader's menu sits this much lower (no bar or angle readout below it), the menu on foot
/// lower still (the on-foot hotbar below it).
pub const LOADER_SHIFT: i32 = 150;
pub const DISMOUNTED_SHIFT: i32 = 191;
/// The gunner's menu over a folded bar (the game's "Keep action bar expanded while loading" off,
/// or the bar collapsed with its button): the bar's cells shrink to their headers, 65 of the game's
/// units (103.7 px at the reference), and everything above them comes down as much; the rows land on
/// either whole pixel.
pub const FOLDED_SHIFTS: [i32; 2] = [104, 103];
/// A frame line is this much brighter (channel mean) than the pixels two rows away.
const LINE_CONTRAST: i32 = 12;
/// Bright ground behind the UI: each channel at least this (the snow on Arctic Airbase is about
/// (221, 247, 252); ordinary ground far darker).
const BRIGHT_GROUND: u8 = 150;
/// Share of a card's width the line must cover.
const LINE_COVER: f64 = 0.6;
/// Selected charge row fill, about (226, 174, 70).
const MIN_SELECTED_SHARE: f64 = 0.5;
/// Countdown bar interior (frame x, client y). The bar is pure black; its fill is a flat colour
/// whose stripes and edges keep two channels equal: grey, green (done), red, grey-white or cyan
/// stripes (the loader's seat: red while counting, cyan after the quick reload key); the text is
/// white.
const COUNTDOWN: (i32, i32, i32, i32) = (1058, 996, 1502, 1019);
/// A column is the bar's when this share of its pixels are; this share of columns must be (the
/// loader's quick-reload marks are full-height columns).
const MIN_BAR_COLUMN_SHARE: f64 = 0.9;
const MIN_BAR_COLUMNS: f64 = 0.85;
/// Columns just inside and outside the bar's left and right ends (frame x).
const COUNTDOWN_EDGES: [(i32, i32); 2] = [(1057, 1052), (1502, 1508)];
/// How far into the bar the second column checked at each end lies, and the brightness step that
/// marks an end where the ground outside looks like the bar's colours.
const COUNTDOWN_EDGE_DEEPER: i32 = 3;
const COUNTDOWN_EDGE_STEP: i32 = 40;
const MIN_EDGE_SHARE: f64 = 0.6;
/// The countdown's unfilled part is pure black; anything brighter is its fill (or the seconds).
const COUNTDOWN_BLACK_MAX: u8 = 12;

/// The countdown bar: its interior (x0, y0, x1, y1; client px, ends exclusive) and the columns
/// just inside and outside its left and right ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CountdownBox {
    pub interior: (i32, i32, i32, i32),
    pub edges: [(i32, i32); 2],
    /// The key cap left of the bar (left, top, right, bottom), where one shows.
    pub key: (i32, i32, i32, i32),
}

impl CountdownBox {
    /// The same box `dx`, `dy` px over.
    pub fn moved(&self, (dx, dy): (i32, i32)) -> Self {
        let (x0, y0, x1, y1) = self.interior;
        let (k0, k1, k2, k3) = self.key;
        Self { interior: (x0 + dx, y0 + dy, x1 + dx, y1 + dy), edges: self.edges.map(|(i, o)| (i + dx, o + dx)), key: (k0 + dx, k1 + dy, k2 + dx, k3 + dy) }
    }
}

/// Where the countdown bar is at the reference configuration.
pub const COUNTDOWN_BOX: CountdownBox = CountdownBox { interior: COUNTDOWN, edges: COUNTDOWN_EDGES, key: COUNTDOWN_KEY };
/// The key cap at the reference: 45 px square, its right edge 15 px left of the bar's box, centred
/// on its rows.
const COUNTDOWN_KEY: (i32, i32, i32, i32) = (995, 985, 1040, 1030);

/// The key shown left of the countdown's bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CountdownKey {
    /// X: ammo moved between racks. Its bar looks like a loading's but is none.
    Move,
    /// E: the quick-reload window on the loader's seat.
    QuickReload,
}

/// Key cap templates at the reference scale (`tools/vision/make_key_caps.py`): luma over black
/// and opacity, X then E.
const KEY_CAPS: &[u8] = include_bytes!("../assets/key_caps.gray");
const KEY_CAP_SIDE: usize = 45;
/// A cap has to correlate this well with its template, and better than with the other's by this.
const KEY_MIN_SCORE: f32 = 0.7;
const KEY_LEAD: f32 = 0.05;
/// Px the cap is looked for round its place.
const KEY_REACH: i32 = 2;

/// The key cap left of the countdown bar at `bar`, if one shows.
pub fn countdown_key(view: &FrameView, client_origin: (i32, i32), bar: &CountdownBox) -> Option<CountdownKey> {
    let (l, t, r, _) = bar.key;
    let side = (r - l).max(4);
    let (x0, y0) = (l + client_origin.0 - KEY_REACH, t + client_origin.1 - KEY_REACH);
    let span = side + 2 * KEY_REACH;
    if !view.covers(x0, y0, span, span) {
        return None;
    }
    // Each template resampled to the cap's size, over the black a cap's corners show.
    let template = |k: usize| -> Vec<f32> {
        let plane = |i: usize| &KEY_CAPS[(2 * k + i) * KEY_CAP_SIDE * KEY_CAP_SIDE..][..KEY_CAP_SIDE * KEY_CAP_SIDE];
        let luma = plane(0);
        let at = |x: usize, y: usize| f32::from(luma[y * KEY_CAP_SIDE + x]);
        let scale = KEY_CAP_SIDE as f32 / side as f32;
        (0..side * side)
            .map(|i| {
                let (sx, sy) = ((((i as i32 % side) as f32 + 0.5) * scale - 0.5).clamp(0.0, 44.0), (((i as i32 / side) as f32 + 0.5) * scale - 0.5).clamp(0.0, 44.0));
                let (x, y) = (sx.floor() as usize, sy.floor() as usize);
                let (fx, fy) = (sx - x as f32, sy - y as f32);
                let (x1, y1) = ((x + 1).min(44), (y + 1).min(44));
                at(x, y) * (1.0 - fx) * (1.0 - fy) + at(x1, y) * fx * (1.0 - fy) + at(x, y1) * (1.0 - fx) * fy + at(x1, y1) * fx * fy
            })
            .collect()
    };
    let luma: Vec<f32> = (0..span * span).map(|i| view.luma(x0 + i % span, y0 + i / span)).collect();
    let score = |t: &[f32]| {
        let n = t.len() as f32;
        let (ts, ts2) = t.iter().fold((0.0f32, 0.0f32), |(a, b), &v| (a + v, b + v * v));
        let tvar = ts2 - ts * ts / n;
        let mut best = f32::MIN;
        for dy in 0..=2 * KEY_REACH {
            for dx in 0..=2 * KEY_REACH {
                let (mut s, mut s2, mut st) = (0.0f32, 0.0f32, 0.0f32);
                for y in 0..side {
                    for x in 0..side {
                        let v = luma[((dy + y) * span + dx + x) as usize];
                        s += v;
                        s2 += v * v;
                        st += v * t[(y * side + x) as usize];
                    }
                }
                let var = s2 - s * s / n;
                if var > 0.0 && tvar > 0.0 {
                    best = best.max((st - s * ts / n) / (var * tvar).sqrt());
                }
            }
        }
        best
    };
    let (x, e) = (score(&template(0)), score(&template(1)));
    if x >= KEY_MIN_SCORE && x >= e + KEY_LEAD {
        Some(CountdownKey::Move)
    } else if e >= KEY_MIN_SCORE && e >= x + KEY_LEAD {
        Some(CountdownKey::QuickReload)
    } else {
        None
    }
}

/// Hover detail box: about 381 px wide, centred on the hovered card, bottom just above the
/// number row; dark and nearly neutral, about (12, 16, 20). Checked band above the number row.
const DETAIL_HALF_WIDTH: f64 = 191.0;
const DETAIL_BAND: (i32, i32) = (-110, -20);
const DETAIL_MAX_SPREAD: u8 = 10;
const DETAIL_MAX_MEAN: i32 = 24;
const MIN_DETAIL_SHARE: f64 = 0.5;
/// The box's left and right edges (frame px from the hovered card's midline): the box is darker
/// inside by 58–93 (channel mean, band average) on the recorded boxes.
const DETAIL_EDGES: (f64, f64) = (-191.0, 190.0);
const MIN_DETAIL_EDGE_STEP: f64 = 30.0;

/// Charge bag capsule at a card's top-left (gunner seat): a cap, then one white segment per bag,
/// segments 8–14 px long with grey dividers up to 6 px. Centre row (client y), search rows, the
/// window's offset from the card midline and width, where the first segment may start, and the
/// segments' brightness (lowest channel).
const BAG_ROW: i32 = 914;
const BAG_ROW_SEARCH: i32 = 3;
const BAG_WINDOW: (f64, i32) = (-69.0, 76);
const BAG_SEGMENT: (i32, i32) = (8, 14);
const BAG_FIRST_START: (i32, i32) = (5, 20);
const BAG_MAX_GAP: i32 = 6;
/// A segment's lowest channel is at least this (segments are opaque white, 241–255 at their edges);
/// the dividers between them show the ground through, up to 233 over snow (157–229 over grass).
const BAG_MIN_BRIGHT: u8 = 240;
/// On a keyed rocket bar cell (under an R key box), bilinear resampling at non-reference display
/// scalings softens the outer pixels of thin white segments past the box slightly below
/// `BAG_MIN_BRIGHT`, while the highlighted cell's dark fill keeps dividers well below 120.
const KEYED_BAG_MIN_BRIGHT: u8 = 210;
/// Minimum run length (px) for a keyed bag segment past the R key box: bilinear resampling at
/// 1920x1000 (100 %) trims a 9 px segment's >=210 core to 7 px on most rows.
const KEYED_BAG_MIN_LEN: i32 = 7;
/// The same capsule on the gunner's bar, above each slot's shell icon: centre row (client y,
/// rows 1222–1235 on the recorded bars) and where its first segment may start from the cell's
/// left edge. White on the dark fill of the loaded (highlighted) slot; dim on the others.
const BAR_BAG_ROW: i32 = 1229;
const BAR_BAG_FIRST_START: (i32, i32) = (5, 30);
/// Card text boxes (frame px from the card midline, client y, gunner seat): shell name, and the
/// value column of the VEL row (muzzle velocity at the selected charge).
const NAME_BOX: (f64, f64, i32, i32) = (-66.0, 68.0, 1006, 1034);
const VALUE_BOX: (f64, f64, i32, i32) = (-16.0, 68.0, 1063, 1092);
/// Light text: lowest channel from this on can be ink (the reader adapts above it).
const TEXT_MIN_INK: u8 = 90;
/// Gunner's weapon label: a yellow-framed box above the bar (top frame line at client y 1149,
/// bottom 1185), searched across this frame x range.
const WEAPON_BOX_TOP: i32 = 1149;
/// Rows above and below `WEAPON_BOX_TOP` searched for the frame line: mapped from 100 % with the
/// ammo bar's transform the box sits up to 2 px higher, its own position being set apart from
/// the bar's.
const WEAPON_BOX_REACH: i32 = 3;
const WEAPON_BOX_HEIGHT: i32 = 36;
/// Under the full map the ammo bar collapses and the weapon box sits this many rows lower (its top
/// frame line at client y 1252, the collapsed bar under it at `STRIP_ROWS`).
pub const FULL_MAP_WEAPON_SHIFT: i32 = 103;
const WEAPON_BOX_SEARCH: (i32, i32) = (860, 1720);
const MIN_WEAPON_BOX_WIDTH: i32 = 60;
/// Rows above and below its rule the weapon box is looked for when it is not near it
/// (`find_weapon_box_row`): the whole bottom group drawn higher or lower than its rule.
pub const WEAPON_BOX_FIND_REACH: i32 = 40;
/// The box's bottom frame line this many rows from `WEAPON_BOX_HEIGHT` below its top line, over at
/// least this share of the top line's span.
const WEAPON_BOX_BOTTOM_SLACK: i32 = 2;
const WEAPON_BOX_BOTTOM_SPAN: f32 = 0.8;
/// With the game's "Weapon selection layout" set to Vertical the weapon box stands in a column
/// right of the bar instead: its left frame line `COLUMN_GAP` px right of the last cell's right
/// edge (4 units), within `COLUMN_GAP_SLACK`; its top frame line at the first of `COLUMN_BOX_TOPS`
/// with one weapon, at the second with several (the next one's box under it, level with the cells'
/// bottom); `COLUMN_BOX_HEIGHT` high (26 units against the bar's 22); names up to
/// `COLUMN_BOX_WIDEST` wide. It does not move with the bar's fold or under the full map.
pub const COLUMN_GAP: i32 = 6;
const COLUMN_GAP_SLACK: i32 = 4;
const COLUMN_BOX_TOPS: [i32; 2] = [1280, 1232];
const COLUMN_BOX_HEIGHT: i32 = 42;
pub const COLUMN_BOX_WIDEST: i32 = 480;
/// The name starts 9 units (14 px) in from the box's left frame line: the text rect starts this
/// far in, clear of the frame, which a bright backdrop under a thick high-scaling stroke otherwise
/// reads as a leading "i".
const COLUMN_TEXT_INSET: i32 = 8;
/// Loader's weapon label: centred in the strip under the cards or the simplified bar (client y);
/// dimmer under the simplified bar. On foot the strip is `DISMOUNTED_SHIFT - LOADER_SHIFT` lower.
const LOADER_LABEL: (i32, i32, i32, i32) = (1000, 1294, 1560, 1314);
const LOADER_LABEL_MIN_INK: u8 = 90;
/// The gunner's weapon box matched against the data's labels (`read_weapon_label_among`) takes the
/// best when it scores this and leads the next by this much. On every recording the label shown
/// scored 0.66–1.0 (lowest on the soft 125 % text under 900 px high) and no other label fitted,
/// but for the Centurion AVRE's "165 mm L9A1", where "105 mm L7A1" scored 0.88 against 0.98: a
/// lead of 0.106 at 150 %; under half of that the box is read glyph by glyph instead.
const WEAPON_MATCH_MIN_SCORE: f32 = 0.5;
const WEAPON_MATCH_MIN_LEAD: f32 = 0.05;
/// Gunner's bar: header band of a cell (client y) and its inset from the cell edges (frame px).
const BAR_HEADER: (i32, i32) = (1195, 1213);
const BAR_HEADER_INSET: i32 = 6;
/// The bar collapsed under the full map: one row of cells in the open bar's columns, the loaded
/// slot's number on an amber fill at client y 1294–1322 (on a 2S19 recording: slot 2 at frame x
/// 1117–1222, amber share 0.99; every cell 0.00 once the shell was fired). The band read
/// keeps 2 px off its top and bottom edges.
const STRIP_ROWS: (i32, i32) = (1296, 1320);
/// A collapsed cell without the amber fill is the bar's translucent dark: medians (27–48, 29–49,
/// 32–53) over the grey test ground, up to (61, 84, 28) over grass: no channel of the median
/// above this.
const STRIP_DARK_MAX: u8 = 110;
/// Loader's simplified bar after loading: one box per shell, centred on screen, 110 px apart;
/// box frame half width and the client y of its top and bottom frame lines.
const LOADER_BAR_PITCH: f64 = 110.0;
const LOADER_BAR_HALF_WIDTH: f64 = 53.0;
const LOADER_BAR_ROWS: (i32, i32) = (1222, 1281);
/// Most cards (and loader bar boxes) a menu has.
const MAX_SLOTS: usize = 4;

/// The client region (x, y, width, height) the HUD reads back for all of the loading UI: the
/// cards with the detail box's edges, the countdown, both bars and the weapon labels. Every
/// reader here works on a view of just this region.
pub const LOADING_REGION: (i32, i32, i32, i32) = (860, 740, 860, 590);
/// The loaded box's frame is translucent yellow, (147, 120, 56) over grass to (184, 150, 80) over
/// sand; the others are light grey. A frame pixel counts as yellow when it is this much yellower
/// ((r + g) / 2 − b) than the box inside three rows in.
const MIN_FRAME_YELLOWING: i32 = 30;
const MIN_FRAME_YELLOW_SHARE: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charge {
    Low,
    Medium,
    High,
}

const CHARGES: [Charge; 3] = [Charge::Low, Charge::Medium, Charge::High];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSeat {
    Gunner,
    Loader,
    /// On foot beside the gun.
    Dismounted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardCharge {
    /// No charge panel: the shell is loaded without charges.
    None,
    Selected(Charge),
    /// The panel is under the hover detail box.
    Hidden,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// Frame x of the card's midline.
    pub centre_x: f64,
    pub charge: CardCharge,
    /// Segments of the charge bag capsule (0 without one). Not covered by the hover detail box;
    /// rockets show a one-segment capsule without a charge panel.
    pub bags: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub seat: MenuSeat,
    pub cards: Vec<Card>,
    /// Rows (reference px) the menu stands below the gunner's over the open bar: the seat's
    /// (`LOADER_SHIFT`, `DISMOUNTED_SHIFT`) or a folded bar's (`FOLDED_SHIFTS`).
    pub shift: i32,
}

/// Frame x of the midline of card `i` of `n`.
pub fn card_centre(i: usize, n: usize) -> f64 {
    CARD_CENTRE_X + CARD_PITCH * (i as f64 - (n as f64 - 1.0) / 2.0)
}

/// Client y of the middle of the `charge` row on the cards of a menu `shift` rows below the
/// gunner's (`Menu::shift`).
pub fn charge_row_centre(shift: i32, charge: Charge) -> f64 {
    let k = CHARGES.iter().position(|&c| c == charge).unwrap_or(0) as f64;
    f64::from(shift) + CHARGE_TOP + CHARGE_ROW * (k + 0.5)
}

/// Frame px from a card's midline to its side border lines.
pub const CARD_HALF: f64 = CARD_HALF_WIDTH;

/// Client x of the left edge of a menu of `n` cards (the loader's simplified bar is narrower).
pub fn menu_left(n: usize) -> f64 {
    card_centre(0, n) - CARD_HALF_WIDTH
}

/// Client y of the bottom of the loader's weapon strip under the cards or the simplified bar; the
/// dismounted menu's cards end on the same line.
pub const LOADER_STRIP_BOTTOM: i32 = 1322;

fn mean(p: [u8; 3]) -> i32 {
    (i32::from(p[0]) + i32::from(p[1]) + i32::from(p[2])) / 3
}

/// Share of `x0..x1` that is a light line on frame row `y` (±1): brighter than two rows away on
/// the card's side (`inside`: +1 below the line, -1 above it), and on the other side too unless
/// the scene there is bright ground (snow, sky: a card's line over it is darker than it; without
/// this the mortar's cards on Arctic Airbase were counted as one).
fn line_share(view: &FrameView, x0: i32, x1: i32, y: i32, inside: i32) -> f64 {
    let share = |y: i32| {
        let lit = (x0..x1).filter(|&x| {
            let v = mean(view.px(x, y));
            let outside = view.px(x, y - 2 * inside);
            // Outside the card the ground may show through brighter than the line: snow under the
            // translucent icon panel (about 161 against the line's 146).
            v > mean(view.px(x, y + 2 * inside)) + LINE_CONTRAST && (v > mean(outside) + LINE_CONTRAST || bright_ground(outside) || mean(outside) >= v)
        });
        lit.count() as f64 / f64::from((x1 - x0).max(1))
    };
    share(y - 1).max(share(y)).max(share(y + 1))
}

/// Share of `x0..x1` on frame row `y` (±1) brighter than two rows away on the card's side,
/// whatever the ground on the other side: `line_share` without its test there, which misses a line
/// over ground a little darker than it, for boxes known to be there.
fn edge_share(view: &FrameView, x0: i32, x1: i32, y: i32, inside: i32) -> f64 {
    let share = |y: i32| (x0..x1).filter(|&x| mean(view.px(x, y)) > mean(view.px(x, y + 2 * inside)) + LINE_CONTRAST).count() as f64 / f64::from((x1 - x0).max(1));
    share(y - 1).max(share(y)).max(share(y + 1))
}

/// A pixel of bright ground behind the UI (snow, sky): its lowest channel above this.
fn bright_ground(p: [u8; 3]) -> bool {
    p[0].min(p[1]).min(p[2]) >= BRIGHT_GROUND
}

/// A pixel of the action-bar colour's fill (the selected charge row, the loaded slot's header):
/// amber, about (228, 176, 72). Bright and warm rather than a narrow band of levels, so a picture
/// made brighter still counts: Windows HDR captured as 8 bits lifts it to (255, 255, 106).
/// Another "Action bar color" (`ui_color`): that colour.
fn is_selected_fill(colour: Option<&crate::ui_color::Custom>, p: [u8; 3]) -> bool {
    match colour {
        Some(c) => c.is_fill(p),
        None => crate::ui_color::amber_fill(p),
    }
}

/// Countdown bar pixel: neutral (black, grey, white), green (r = b) or red and cyan (g = b) fill.
fn bar_pixel(p: [u8; 3]) -> bool {
    let [r, g, b] = p;
    let eq = |a: u8, c: u8| a.abs_diff(c) <= 1;
    (eq(r, g) && eq(g, b)) || (eq(r, b) && g > r) || eq(g, b)
}

/// The ammo cards, if a loading menu is open.
pub fn read_menu(view: &FrameView, client_origin: (i32, i32)) -> Option<Menu> {
    read_menu_at(view, client_origin, &[(MenuSeat::Gunner, 0), (MenuSeat::Loader, LOADER_SHIFT), (MenuSeat::Dismounted, DISMOUNTED_SHIFT)])
}

/// The gunner's menu over the bar folded to its headers (`FOLDED_SHIFTS` lower): looked for only
/// with the bar seen folded, as a vehicle's level edges there can pass for a card's number row.
pub fn read_folded_menu(view: &FrameView, client_origin: (i32, i32)) -> Option<Menu> {
    read_menu_at(view, client_origin, &[(MenuSeat::Gunner, FOLDED_SHIFTS[0]), (MenuSeat::Gunner, FOLDED_SHIFTS[1])])
}

fn read_menu_at(view: &FrameView, client_origin: (i32, i32), places: &[(MenuSeat, i32)]) -> Option<Menu> {
    // The place whose cards show their number rows best: another seat's cards stand higher or
    // lower, and the top of a lower menu can pass for a card's number row at the place above.
    let mut best: Option<(f64, MenuSeat, i32, (i32, i32), usize)> = None;
    for &(seat, shift) in places {
        let Some(rows) = number_rows(view, client_origin, shift) else { continue };
        if let Some((n, shown)) = cards_at(view, client_origin, shift, rows)
            && best.is_none_or(|b| shown > b.0)
        {
            best = Some((shown, seat, shift, rows, n));
        }
    }
    let (_, seat, shift, rows, n) = best?;
    let centres: Vec<f64> = (0..n).map(|i| f64::from(client_origin.0) + card_centre(i, n)).collect();
    Some(menu_of(view, client_origin.1, seat, shift, rows, &centres))
}

/// The cards at a menu's place (`shift` rows below the gunner's, number row lines at frame rows
/// `rows`): how many, and how well their number rows show (mean line share). The largest count
/// whose every card shows both lines; a card's middle at each of its places, not a card's side
/// line: the places of `n` cards are the gaps of `n + 1` and lie just outside the outer cards of
/// `n - 1`, read when the lines of some cards are lost or the ground beside a narrower menu
/// passes for more cards. Half a card off, the count one fewer, or one more whose lines show also
/// where the ground just outside them is a little darker (`edge_share`); none when neither fits.
fn cards_at(view: &FrameView, (ox, oy): (i32, i32), shift: i32, rows: (i32, i32)) -> Option<(usize, f64)> {
    type Share = fn(&FrameView, i32, i32, i32, i32) -> f64;
    let centre = |i: usize, n: usize| f64::from(ox) + card_centre(i, n);
    let shown = |i: usize, n: usize, share: Share| {
        let (top, bottom) = card_lines(view, centre(i, n), rows, share);
        (top + bottom) / 2.0
    };
    let fits = |n: usize, share: Share| (0..n).all(|i| shown(i, n, share) >= LINE_COVER);
    let average = |n: usize, share: Share| (0..n).map(|i| shown(i, n, share)).sum::<f64>() / n as f64;
    let span = (oy + NUMBER_ROW.0 + shift, oy + CARD_BOTTOM + shift);
    let off = |n: usize| (0..n).any(|i| {
        let [left, right, _] = side_line_shares(view, centre(i, n), span);
        left.max(right) >= MIN_SIDE_ROWS
    });
    let n = (1..=MAX_SLOTS).rev().find(|&n| fits(n, line_share))?;
    if !off(n) {
        return Some((n, average(n, line_share)));
    }
    if n > 1 && fits(n - 1, line_share) && !off(n - 1) {
        return Some((n - 1, average(n - 1, line_share)));
    }
    if n < MAX_SLOTS && fits(n + 1, edge_share) && !off(n + 1) {
        return Some((n + 1, average(n + 1, edge_share)));
    }
    None
}

/// Frame rows of the number row's top and bottom lines of a menu `shift` rows below the gunner's,
/// when the view holds the widest menu's (a read-back region holds just the menu).
fn number_rows(view: &FrameView, (ox, oy): (i32, i32), shift: i32) -> Option<(i32, i32)> {
    let rows = (oy + NUMBER_ROW.0 + shift, oy + NUMBER_ROW.1 + shift);
    let (left, right) = (ox + menu_left(MAX_SLOTS) as i32, ox + (card_centre(MAX_SLOTS - 1, MAX_SLOTS) + CARD_HALF_WIDTH) as i32 + 1);
    view.covers(left, rows.0 - 3, right - left, rows.1 - rows.0 + 7).then_some(rows)
}

/// Shares of the rows `span` with a card's side line just left of frame x `x`, just right of it,
/// and on both sides.
fn side_line_shares(view: &FrameView, x: f64, (top, bottom): (i32, i32)) -> [f64; 3] {
    let g = x.round() as i32;
    let reach = GAP_SIDE[GAP_SIDE.len() - 1] + GAP_INSIDE;
    if bottom <= top || !view.covers(g - reach, top, 2 * reach + 1, bottom - top) {
        return [0.0; 3];
    }
    let side = |y: i32, dir: i32| GAP_SIDE.iter().any(|&d| mean(view.px(g + dir * d, y)) > mean(view.px(g + dir * (d + GAP_INSIDE), y)) + LINE_CONTRAST);
    let mut counts = [0usize; 3];
    for y in top..bottom {
        let (l, r) = (side(y, -1), side(y, 1));
        counts[0] += usize::from(l);
        counts[1] += usize::from(r);
        counts[2] += usize::from(l && r);
    }
    counts.map(|c| c as f64 / f64::from(bottom - top))
}

/// Shares of rows with a card's side line (left, right, both: `side_line_shares`) at the middle
/// of each of `slots` cards and at each gap between them, for a menu `shift` rows below the
/// gunner's (development: tuning `MIN_SIDE_ROWS`).
pub fn menu_gap_shares(view: &FrameView, client_origin: (i32, i32), shift: i32, slots: usize) -> (Vec<[f64; 3]>, Vec<[f64; 3]>) {
    let (ox, oy) = client_origin;
    let span = (oy + NUMBER_ROW.0 + shift, oy + CARD_BOTTOM + shift);
    let middles = (0..slots).map(|i| side_line_shares(view, f64::from(ox) + card_centre(i, slots), span)).collect();
    let gaps = (1..slots).map(|i| side_line_shares(view, f64::from(ox) + (card_centre(i - 1, slots) + card_centre(i, slots)) / 2.0, span)).collect();
    (middles, gaps)
}

/// Shares of the number row's top and bottom lines (frame rows `rows`) of the card at `centre_x`
/// that show as lines by `share`.
fn card_lines(view: &FrameView, centre_x: f64, rows: (i32, i32), share: fn(&FrameView, i32, i32, i32, i32) -> f64) -> (f64, f64) {
    let (x0, x1) = ((centre_x - CARD_HALF_WIDTH) as i32 + 6, (centre_x + CARD_HALF_WIDTH) as i32 - 6);
    (share(view, x0, x1, rows.0, 1), share(view, x0, x1, rows.1, -1))
}

/// The menu whose cards stand at `centres`: each card's charge and bags, a card under the hover
/// detail box hidden.
fn menu_of(view: &FrameView, oy: i32, seat: MenuSeat, shift: i32, rows: (i32, i32), centres: &[f64]) -> Menu {
    // The box is centred on the hovered card: dark above it, with the box's edges where they
    // belong (a dark vehicle behind the cards has no such edges).
    let detail = centres
        .iter()
        .map(|&c| (c, detail_box_share(view, c, rows.0)))
        .filter(|&(c, share)| share >= MIN_DETAIL_SHARE && detail_box_edge_step(view, c, rows.0) >= MIN_DETAIL_EDGE_STEP)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(c, _)| c);
    let cards = centres
        .iter()
        .map(|&c| {
            let hidden = detail.is_some_and(|d| (c - d).abs() < DETAIL_HALF_WIDTH + CARD_HALF_WIDTH);
            Card {
                centre_x: c,
                charge: if hidden { CardCharge::Hidden } else { read_charge(view, c, oy + shift) },
                bags: read_bags(view, c, oy + shift),
            }
        })
        .collect();
    Menu { seat, cards, shift }
}

/// A menu `read_menu` (or `read_folded_menu`) found, checked against the weapon's shell slot count
/// (`slots`, one card each, as its gunner's bar shows them): cards whose lines are lost in the
/// ground behind them leave fewer counted, and a narrower menu's places are the middle ones of one
/// two cards wider. With the count known, a menu counted short is read again as that many
/// (`menu_as`) and dropped when they do not show (a vehicle's edges counted as a card, a frame with
/// the menu a couple of rows off its place); with it unknown, a menu that also shows as two cards
/// wider is dropped.
pub fn checked_menu(view: &FrameView, client_origin: (i32, i32), menu: Option<Menu>, slots: Option<usize>) -> Option<Menu> {
    let menu = menu?;
    let n = menu.cards.len();
    match slots {
        Some(k) if n < k => menu_as(view, client_origin, &menu, k),
        None if n + 2 <= MAX_SLOTS && menu_as(view, client_origin, &menu, n + 2).is_some() => None,
        _ => Some(menu),
    }
}

/// The menu read as `slots` cards at its place: each card must show its number row's lines, here
/// also where the ground just outside a line is a little darker than it (`edge_share`); none when
/// one does not.
fn menu_as(view: &FrameView, client_origin: (i32, i32), menu: &Menu, slots: usize) -> Option<Menu> {
    if menu.cards.len() == slots {
        return Some(menu.clone());
    }
    if !(1..=MAX_SLOTS).contains(&slots) {
        return None;
    }
    let rows = number_rows(view, client_origin, menu.shift)?;
    let centres: Vec<f64> = (0..slots).map(|i| f64::from(client_origin.0) + card_centre(i, slots)).collect();
    let shows = |c: f64| {
        let (top, bottom) = card_lines(view, c, rows, edge_share);
        (top + bottom) / 2.0 >= LINE_COVER
    };
    centres.iter().all(|&c| shows(c)).then(|| menu_of(view, client_origin.1, menu.seat, menu.shift, rows, &centres))
}

/// Top and bottom number-row line shares of each of `slots` cards at a menu `shift` rows below the
/// gunner's, as `read_menu` and `menu_as` see them (development: tuning the two).
pub fn menu_line_shares(view: &FrameView, client_origin: (i32, i32), shift: i32, slots: usize) -> Vec<[f64; 4]> {
    let Some(rows) = number_rows(view, client_origin, shift) else { return Vec::new() };
    (0..slots)
        .map(|i| {
            let c = f64::from(client_origin.0) + card_centre(i, slots);
            let (t, b) = card_lines(view, c, rows, line_share);
            let (te, be) = card_lines(view, c, rows, edge_share);
            [t, b, te, be]
        })
        .collect()
}

/// Share of detail-box pixels in the band where the hover detail box of the card at `centre_x`
/// would be (number row top at frame y `row`).
fn detail_box_share(view: &FrameView, centre_x: f64, row: i32) -> f64 {
    let (x0, x1) = ((centre_x - DETAIL_HALF_WIDTH) as i32 + 10, (centre_x + DETAIL_HALF_WIDTH) as i32 - 10);
    let (y0, y1) = (row + DETAIL_BAND.0, row + DETAIL_BAND.1);
    if !view.covers(x0, y0, x1 - x0, y1 - y0) {
        return 0.0;
    }
    let dark = (y0..y1)
        .step_by(2)
        .flat_map(|y| (x0..x1).step_by(2).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let p = view.px(x, y);
            p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) <= DETAIL_MAX_SPREAD && mean(p) < DETAIL_MAX_MEAN
        })
        .count();
    let total = ((y1 - y0 + 1) / 2) * ((x1 - x0 + 1) / 2);
    dark as f64 / f64::from(total.max(1))
}

/// The stronger of the steps (outside minus inside, channel mean over the band) at the box's left
/// and right edges, each the best within ±2 px of where it belongs.
fn detail_box_edge_step(view: &FrameView, centre_x: f64, row: i32) -> f64 {
    let (y0, y1) = (row + DETAIL_BAND.0, row + DETAIL_BAND.1);
    let column = |x: i32| (y0..y1).map(|y| f64::from(mean(view.px(x, y)))).sum::<f64>() / f64::from(y1 - y0);
    let around = |x: i32, from: i32, to: i32| (from..=to).map(|d| column(x + d)).sum::<f64>() / f64::from(to - from + 1);
    let left = (centre_x + DETAIL_EDGES.0).round() as i32;
    let right = (centre_x + DETAIL_EDGES.1).round() as i32;
    if !view.covers(left - 8, y0, right - left + 16, y1 - y0) {
        return 0.0;
    }
    let best = |edge: i32, inside: (i32, i32), outside: (i32, i32)| {
        (-2..=2).map(|d| around(edge + d, outside.0, outside.1) - around(edge + d, inside.0, inside.1)).fold(f64::MIN, f64::max)
    };
    best(left, (1, 3), (-4, -2)).max(best(right, (-4, -2), (1, 3)))
}

/// Charge bags on the card at `centre_x`: the most common segment count over the search rows.
fn read_bags(view: &FrameView, centre_x: f64, top_y: i32) -> u32 {
    bag_segments(view, (centre_x + BAG_WINDOW.0).round() as i32, BAG_WINDOW.1, top_y + BAG_ROW, BAG_FIRST_START, BAG_MIN_BRIGHT)
}

/// Charge bags on slot `slot` of the gunner's bar: read on the loaded slot, the one highlighted
/// (`gunner_bar_highlight`). Bags are the charge: 1 Low, 2 Medium, 3 High on every recorded
/// card; a teammate's loading shows here, with no menu on the gunner's screen.
pub fn gunner_bar_bags(view: &FrameView, client_origin: (i32, i32), layout: &BarLayout, slot: usize) -> u32 {
    bag_segments(view, layout.cell_x(slot), BarLayout::CELL_WIDTH, client_origin.1 + BAR_BAG_ROW, BAR_BAG_FIRST_START, BAG_MIN_BRIGHT)
}

/// The R key box on a bar slot of a rocket whose charge is switched with R (one load fires
/// several, and the shells come in charges): a white-edged square, its fill dark and half see-through,
/// over the capsule's cap and first bag. Its edges' offsets from the cell's left edge, its top and
/// bottom rows (client y), how far its place is searched (px), and how bright an edge is (lowest
/// channel; native edges read 207–255, resampled from non-reference scalings 175–220, while the
/// dimmed interior reads at most ~125).
const KEY_BOX_X: (i32, i32) = (5, 31);
const KEY_BOX_Y: (i32, i32) = (1221, 1247);
const KEY_BOX_SEARCH: i32 = 3;
const KEY_EDGE_BRIGHT: u8 = 150;
/// An edge pixel must also stand clearly brighter than the dark box interior beside it.
const KEY_EDGE_STEP: i32 = 45;
/// The box's dark interior (excluding the R glyph) stays below this brightness (lowest channel).
const KEY_INTERIOR_MAX: u8 = 140;
/// Share of an edge's rows (or columns) that must be bright.
const KEY_EDGE_SHARE: f64 = 0.75;
/// The R card that opens above the slot while the charge is switched: rows Low, Medium, High from
/// this client y, each `CHARGE_ROW` high like the cards' charge panel, the selected one filled.
const KEY_CARD_TOP: f64 = 1070.0;
/// The card's unselected rows: dark grey (channel spread under this, brightest channel under this),
/// at least this share of each row, and hardly any fill.
const KEY_CARD_GREY: (u8, u8) = (20, 120);
const KEY_CARD_MIN_GREY: f64 = 0.3;
const KEY_CARD_MAX_FILL: f64 = 0.1;

/// The R key box on slot `slot`: its left and right edges' frame x, or none. The edges sit a
/// pixel nearer or farther apart from slot to slot (25–26 px on the recorded bars).
fn key_box(view: &FrameView, client_origin: (i32, i32), layout: &BarLayout, slot: usize) -> Option<(i32, i32)> {
    let (top, bottom) = (client_origin.1 + KEY_BOX_Y.0, client_origin.1 + KEY_BOX_Y.1);
    let min_ch = |x: i32, y: i32| -> Option<u8> {
        view.covers(x, y, 1, 1).then(|| {
            let p = view.px(x, y);
            p[0].min(p[1]).min(p[2])
        })
    };
    let edge_px = |x: i32, y: i32, interior_max: u8| -> bool {
        if !view.covers(x, y, 1, 1) {
            return false;
        }
        let p = view.px(x, y);
        let lo = p[0].min(p[1]).min(p[2]);
        let hi = p[0].max(p[1]).max(p[2]);
        if lo >= KEY_EDGE_BRIGHT && i32::from(lo) >= i32::from(interior_max) + KEY_EDGE_STEP {
            return true;
        }
        // Thin white strokes lose bilinear peak when downsampled from larger scales: accept
        // desaturated pixels whose source 2x2 peak stands out over the box interior.
        hi - lo <= 40
            && view.format == crate::view::PixelFormat::BgraPeak
            && {
                let peak = view.peak_luma(x, y).round() as i32;
                peak >= i32::from(KEY_EDGE_BRIGHT) && peak >= i32::from(interior_max) + KEY_EDGE_STEP
            }
    };
    let x0 = layout.cell_x(slot);
    let width = KEY_BOX_X.1 - KEY_BOX_X.0;
    // Measure median brightness of the dark box fill away from the R glyph (lower band inside).
    let interior = |left: i32, right: i32| -> Option<u8> {
        let mut vals = Vec::new();
        for y in (bottom - 5)..(bottom - 1) {
            for x in (left + 3)..=(right - 3) {
                if let Some(v) = min_ch(x, y) {
                    vals.push(v);
                }
            }
        }
        if vals.is_empty() {
            return None;
        }
        vals.sort_unstable();
        let med = vals[vals.len() / 2];
        (med <= KEY_INTERIOR_MAX).then_some(med)
    };
    // Pick the candidate with strongest direct edge support on `left` and `right`, breaking ties
    // by closeness to the nominal box position so resampled 2-px edge spreads do not pull `right`
    // inward away from the capsule segments beside it.
    let mut best: Option<((usize, i32), (i32, i32))> = None;
    let nom_left = x0 + KEY_BOX_X.0;
    let nom_right = x0 + KEY_BOX_X.1;
    for left in nom_left - KEY_BOX_SEARCH..=nom_left + KEY_BOX_SEARCH {
        for right in left + width - 1..=left + width + 1 {
            let Some(inside) = interior(left, right) else {
                continue;
            };
            // Vertical edge: two columns, either bright, over the rows below the capsule's top.
            let column = |x: i32| {
                let rows = (top + 2..bottom - 1).filter(|&y| edge_px(x, y, inside) || edge_px(x + 1, y, inside)).count();
                rows as f64 / f64::from(bottom - top - 3) >= KEY_EDGE_SHARE
            };
            if !column(left) || !column(right) {
                continue;
            }
            // Bottom edge: two adjacent rows, either bright (matching bilinear vertical spread).
            let base = (-1..=1).any(|dy| {
                let cols = (left..=right).filter(|&x| edge_px(x, bottom + dy, inside) || edge_px(x, bottom + dy + 1, inside)).count();
                cols as f64 / f64::from(right - left + 1) >= KEY_EDGE_SHARE
            });
            if !base {
                continue;
            }
            let direct = (top + 2..bottom - 1).filter(|&y| edge_px(left, y, inside)).count()
                + (top + 2..bottom - 1).filter(|&y| edge_px(right, y, inside)).count();
            let dist = (left - nom_left).abs() + (right - nom_right).abs();
            let key = (direct, -dist);
            if best.is_none_or(|(bk, _)| key > bk) {
                best = Some((key, (left, right)));
            }
        }
    }
    best.map(|(_, lr)| lr)
}

/// Charge bags on slot `slot` of the gunner's bar under an R key box (a rocket whose charge is
/// switched with R): the box covers the cap and the first bag, so the bags are one more than the
/// white segments running on from its right edge. None without the box.
pub fn gunner_bar_keyed_bags(view: &FrameView, client_origin: (i32, i32), layout: &BarLayout, slot: usize) -> Option<u32> {
    let (_, right) = key_box(view, client_origin, layout, slot)?;
    let row = client_origin.1 + BAR_BAG_ROW;
    // From the right edge: the edge itself is 2 px; a segment past it starts on it or right after.
    let beyond = bag_segments_min(view, right - 1, BarLayout::CELL_WIDTH - (right - 1 - layout.cell_x(slot)), row, (0, 5), KEYED_BAG_MIN_BRIGHT, KEYED_BAG_MIN_LEN);
    Some(1 + beyond)
}

/// The charge selected on the R card open above slot `slot`, or none when it is not open: one row
/// filled, the other two the card's dark grey (a rocket's launch flame behind the bar turns two
/// rows yellow at once, with no grey: 0.72–0.87 yellow, at most 0.03 grey, against a card's one
/// row 0.88–0.96 and the others 0.46–0.93 grey).
pub fn gunner_bar_key_card(view: &FrameView, client_origin: (i32, i32), layout: &BarLayout, slot: usize) -> Option<Charge> {
    let (x0, x1) = (layout.cell_x(slot) + 4, layout.cell_x(slot) + BarLayout::CELL_WIDTH - 4);
    // Each row's share of filled pixels and of the card's grey.
    let shares = |k: usize| -> Option<(f64, f64)> {
        let y0 = client_origin.1 + (KEY_CARD_TOP + CHARGE_ROW * k as f64) as i32 + 4;
        let y1 = client_origin.1 + (KEY_CARD_TOP + CHARGE_ROW * (k + 1) as f64) as i32 - 4;
        if !view.covers(x0, y0, x1 - x0, y1 - y0) {
            return None;
        }
        let total = f64::from(((x1 - x0) * (y1 - y0)).max(1));
        let (mut filled, mut grey) = (0usize, 0usize);
        let colour = crate::ui_color::custom();
        for y in y0..y1 {
            for x in x0..x1 {
                let p = view.px(x, y);
                if is_selected_fill(colour.as_ref(), p) {
                    filled += 1;
                }
                let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
                if hi - lo < KEY_CARD_GREY.0 && hi < KEY_CARD_GREY.1 {
                    grey += 1;
                }
            }
        }
        Some((filled as f64 / total, grey as f64 / total))
    };
    let rows = [shares(0)?, shares(1)?, shares(2)?];
    let selected: Vec<usize> = (0..3).filter(|&k| rows[k].0 >= MIN_SELECTED_SHARE).collect();
    let [k] = selected[..] else { return None };
    (0..3).filter(|&j| j != k).all(|j| rows[j].1 >= KEY_CARD_MIN_GREY && rows[j].0 < KEY_CARD_MAX_FILL).then_some(CHARGES[k])
}

/// White capsule segments in a window `width` px from `x0` around row `row`: the most common
/// count over the search rows.
fn bag_segments(view: &FrameView, x0: i32, width: i32, row: i32, first_start: (i32, i32), min_bright: u8) -> u32 {
    bag_segments_min(view, x0, width, row, first_start, min_bright, BAG_SEGMENT.0)
}

fn bag_segments_min(view: &FrameView, x0: i32, width: i32, row: i32, first_start: (i32, i32), min_bright: u8, min_len: i32) -> u32 {
    if !view.covers(x0, row - BAG_ROW_SEARCH, width, 2 * BAG_ROW_SEARCH + 1) {
        return 0;
    }
    let mut counts = [0u32; 8];
    for y in row - BAG_ROW_SEARCH..=row + BAG_ROW_SEARCH {
        let bright = |x: i32| {
            let p = view.px(x0 + x, y);
            p[0].min(p[1]).min(p[2]) >= min_bright
        };
        let mut runs = Vec::new();
        let mut start = None;
        for x in 0..=width {
            match (x < width && bright(x), start) {
                (true, None) => start = Some(x),
                (false, Some(a)) => {
                    runs.push((a, x));
                    start = None;
                }
                _ => {}
            }
        }
        // Segments chained by short gaps; specks inside a divider are skipped, a long run ends it.
        let mut segments = 0;
        let mut last_end = None;
        for (a, b) in runs {
            if b - a < min_len {
                continue;
            }
            let max_len = if last_end.is_none() && first_start.0 == 0 && a == 0 {
                BAG_SEGMENT.1 + 2
            } else {
                BAG_SEGMENT.1
            };
            let fits = b - a <= max_len && last_end.map_or((first_start.0..=first_start.1).contains(&a), |e| a - e <= BAG_MAX_GAP);
            if !fits {
                break;
            }
            segments += 1;
            last_end = Some(b);
        }
        counts[segments.min(7)] += 1;
    }
    (0..8).max_by_key(|&k| (counts[k], std::cmp::Reverse(k))).map_or(0, |k| k as u32)
}

fn read_charge(view: &FrameView, centre_x: f64, top_y: i32) -> CardCharge {
    let (x0, x1) = ((centre_x - CARD_HALF_WIDTH) as i32 + 4, (centre_x + CARD_HALF_WIDTH) as i32 - 4);
    let panel_top = top_y + CHARGE_TOP as i32;
    let has_line = view.covers(x0, panel_top - 3, x1 - x0, 7) && line_share(view, x0 + 2, x1 - 2, panel_top, 1) >= LINE_COVER;
    let filled = |k: usize| {
        let y0 = top_y + (CHARGE_TOP + CHARGE_ROW * k as f64) as i32 + 4;
        let y1 = top_y + (CHARGE_TOP + CHARGE_ROW * (k + 1) as f64) as i32 - 4;
        if x1 <= x0 || y1 <= y0 || !view.covers(x0, y0, x1 - x0, y1 - y0) {
            return 0.0;
        }
        let total = (x1 - x0) * (y1 - y0);
        let colour = crate::ui_color::custom();
        let yellow = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| is_selected_fill(colour.as_ref(), view.px(x, y))).count();
        yellow as f64 / f64::from(total)
    };
    let charge = (0..3).map(|k| (k, filled(k))).filter(|&(_, s)| s >= MIN_SELECTED_SHARE).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| CHARGES[k]);
    match charge {
        Some(c) => CardCharge::Selected(c),
        // A panel with no row filled: not seen yet (menu opening); report it hidden.
        None if has_line => CardCharge::Hidden,
        None => CardCharge::None,
    }
}

fn yellowness(colour: Option<&crate::ui_color::Custom>, p: [u8; 3]) -> i32 {
    crate::ui_color::yellowness_for(colour, p)
}

/// Shell slot (0-based) whose header in the gunner's bar is filled yellow: the loaded slot (or
/// the one loading).
pub fn gunner_bar_highlight(view: &FrameView, client_origin: (i32, i32), layout: &BarLayout) -> Option<usize> {
    (0..layout.shell_slots).find(|&i| amber_share(view, layout, i, (client_origin.1 + BAR_HEADER.0, client_origin.1 + BAR_HEADER.1)) >= MIN_SELECTED_SHARE)
}

/// Share of a cell's band (frame rows `y0..y1`, inset from the cell's sides) in the amber fill;
/// 0 when the band is outside the view.
fn amber_share(view: &FrameView, layout: &BarLayout, i: usize, (y0, y1): (i32, i32)) -> f64 {
    let x0 = layout.cell_x(i) + BAR_HEADER_INSET;
    let x1 = layout.cell_x(i) + BarLayout::CELL_WIDTH - BAR_HEADER_INSET;
    if !view.covers(x0, y0, x1 - x0, y1 - y0) {
        return 0.0;
    }
    let colour = crate::ui_color::custom();
    let yellow = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| is_selected_fill(colour.as_ref(), view.px(x, y))).count();
    yellow as f64 / f64::from((x1 - x0) * (y1 - y0))
}

/// A filled header: this share of its band within `FILL_EVEN` of its median in every channel (the
/// slot's number, drawn dark on the fill, takes a few percent).
const FILLED_EVEN: f64 = 0.7;
const FILL_EVEN: i32 = 24;

/// The "Action bar color" as the gunner's open bar shows it, which fills the loaded (or loading)
/// slot's header: the median colour of the one shell slot header filled evenly with a colour told
/// from grey (`ui_color::usable`); the unlit headers are the bar's translucent dark. `None` when no
/// header or more than one is so filled (nothing loaded, a flash) or the bar is not all in view.
pub fn measure_action_color(view: &FrameView, client_origin: (i32, i32), layout: &BarLayout) -> Option<[u8; 3]> {
    let mut filled = None;
    for i in 0..layout.shell_slots {
        if let Some(rgb) = header_fill(view, client_origin, layout.cell_x(i))? {
            if filled.is_some() {
                return None;
            }
            filled = Some(rgb);
        }
    }
    filled
}

/// The colour that evenly fills the header of the cell whose left edge is at `cell_x`, one told
/// from grey (`ui_color::usable`); the outer `None` when the header is not in view.
pub(crate) fn header_fill(view: &FrameView, client_origin: (i32, i32), cell_x: i32) -> Option<Option<[u8; 3]>> {
    let (y0, y1) = (client_origin.1 + BAR_HEADER.0, client_origin.1 + BAR_HEADER.1);
    let (x0, x1) = (cell_x + BAR_HEADER_INSET, cell_x + BarLayout::CELL_WIDTH - BAR_HEADER_INSET);
    if !view.covers(x0, y0, x1 - x0, y1 - y0) {
        return None;
    }
    let px: Vec<[u8; 3]> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| view.px(x, y)).collect();
    let median: [u8; 3] = std::array::from_fn(|k| {
        let mut c: Vec<u8> = px.iter().map(|p| p[k]).collect();
        c.sort_unstable();
        c[c.len() / 2]
    });
    let even = px.iter().filter(|p| (0..3).all(|k| (i32::from(p[k]) - i32::from(median[k])).abs() <= FILL_EVEN)).count();
    Some((even as f64 >= FILLED_EVEN * px.len() as f64 && crate::ui_color::usable(median)).then_some(median))
}

/// Under the full map, the collapsed bar of the open bar's `layout`: `Some(Some(slot))` with
/// the loaded slot lit, `Some(None)` when every cell shows the bar's translucent dark (nothing
/// loaded: the shell was fired), `None` when a cell is too bright to tell (covered, or bright
/// ground through the bar).
pub fn gunner_strip_highlight(view: &FrameView, client_origin: (i32, i32), layout: &BarLayout) -> Option<Option<usize>> {
    let rows = (client_origin.1 + STRIP_ROWS.0, client_origin.1 + STRIP_ROWS.1);
    let mut lit = None;
    for i in 0..layout.shell_slots {
        if amber_share(view, layout, i, rows) >= MIN_SELECTED_SHARE {
            lit = Some(i);
            continue;
        }
        let (x0, x1) = (layout.cell_x(i) + BAR_HEADER_INSET, layout.cell_x(i) + BarLayout::CELL_WIDTH - BAR_HEADER_INSET);
        if !view.covers(x0, rows.0, x1 - x0, rows.1 - rows.0) {
            return None;
        }
        let mut pixels: Vec<[u8; 3]> = (rows.0..rows.1).step_by(2).flat_map(|y| (x0..x1).step_by(2).map(move |x| (x, y))).map(|(x, y)| view.px(x, y)).collect();
        pixels.sort_by_key(|p| p.iter().map(|&c| u32::from(c)).sum::<u32>());
        if pixels[pixels.len() / 2].iter().any(|&c| c > STRIP_DARK_MAX) {
            return None;
        }
    }
    Some(lit)
}

/// Shell type icons of the gunner's bar (keyed by shell data type). In a loaded cell the icon fills a
/// square `ICON_SIDE` px wide, `ICON_LEFT` px in from the left end of the yellow header, top at
/// client y `ICON_TOP` (fitted on a crew-loading recording: HE 0.96, proximity fuze 0.87, time
/// fuze 0.77, smoke 0.96 against at most 0.65 for any other icon). The loaded slot's icon and its
/// charge bags tell the shell without the menu, which the gunner does not see while a teammate
/// loads.
pub struct ShellIcons {
    side: usize,
    /// Icon file name, luma premultiplied by alpha (0–255) and alpha (0–1), row-major.
    icons: Vec<(String, Vec<f32>, Vec<f32>)>,
}

const ICON_TOP: i32 = 1219;
const ICON_LEFT: i32 = 3;
/// Where the cell's background is sampled (client y, px right of the header's left end): left of
/// the icon, below the capsule.
const ICON_BACKGROUND_ROWS: (i32, i32) = (1240, 1250);
const ICON_BACKGROUND_COLUMNS: (i32, i32) = (3, 10);
/// Top of a loading card's shell icon (client y, gunner seat; shifts with the menu's seat).
const CARD_ICON_TOP: i32 = 901;
/// Where a loading card's background is sampled relative to the icon's top-left corner: inside the
/// card's left margin, below the charge capsule and clear of the icon and card border.
const CARD_ICON_BACKGROUND_ROWS: (i32, i32) = (25, 45);
const CARD_ICON_BACKGROUND_COLUMNS: (i32, i32) = (-14, -4);
/// A match needs this correlation and this lead over the next icon.
const ICON_MIN_SCORE: f32 = 0.6;
const ICON_MIN_MARGIN: f32 = 0.1;
/// Among a weapon's types, an icon of another type may score at most this much higher (a look-alike).
const ICON_LOOKALIKE: f32 = 0.05;

/// The loaded slot's icon: the shell data's type it stands for, and the match.
#[derive(Clone, Debug, PartialEq)]
pub struct IconMatch {
    pub icon: String,
    /// The `type` of the shells this icon is drawn for ("HE", "TIME FUZE", ...).
    pub kind: &'static str,
    pub score: f32,
    pub margin: f32,
}

/// The shell data's `type` for an icon file of the library.
pub fn icon_kind(icon: &str) -> &'static str {
    match icon {
        "he" => "HE",
        "time-fuze" => "TIME FUZE",
        "proximity-fuze" => "PROXIMITY FUZE",
        "smoke-shell" | "smoke" => "SMOKE",
        "cluster" => "CLUSTER",
        "rocket" => "ROCKET",
        "heat" => "HEAT",
        "heat-fs" => "HEAT-FS",
        "hesh" => "HESH",
        "saphe" => "SAPHE",
        "thermobaric" => "THERMOBARIC",
        "incendiary" => "INCENDIARY",
        "top-attack-shell" => "Top Attack Shell",
        _ => "",
    }
}

impl Default for ShellIcons {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellIcons {
    pub fn new() -> Self {
        let bytes: &[u8] = include_bytes!("../assets/shell_icons.bin");
        assert_eq!(&bytes[..4], b"MTCI", "shell icon asset");
        let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
        let side = usize::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let mut at = 8;
        let icons = (0..count)
            .map(|_| {
                let len = usize::from(bytes[at]);
                let name = String::from_utf8(bytes[at + 1..at + 1 + len].to_vec()).expect("icon name");
                at += 1 + len;
                let premul = bytes[at..at + side * side].iter().map(|&v| f32::from(v)).collect();
                at += side * side;
                let alpha = bytes[at..at + side * side].iter().map(|&v| f32::from(v) / 255.0).collect();
                at += side * side;
                (name, premul, alpha)
            })
            .collect();
        Self { side, icons }
    }

    /// Width and height of each icon in the library (reference px).
    pub fn side(&self) -> usize {
        self.side
    }

    /// Premultiplied luma (0–255) and opacity (0–1) of icon `name` in the library.
    pub fn icon_layer(&self, name: &str) -> Option<(&[f32], &[f32])> {
        self.icons.iter().find(|(n, _, _)| n == name).map(|(_, p, a)| (p.as_slice(), a.as_slice()))
    }

    /// The icon on slot `slot` of the gunner's bar, when the slot is the loaded (highlighted) one.
    pub fn read(&self, view: &FrameView, client_origin: (i32, i32), layout: &BarLayout, slot: usize) -> Option<IconMatch> {
        self.read_among(view, client_origin, layout, slot, None)
    }

    /// `read` among the icons of the shell types in `kinds` (a weapon's shells): look-alike icons
    /// of other types (cluster and incendiary differ only in a small symbol) do not count against
    /// the match, but one of another type scoring clearly higher rejects it (an icon missing from
    /// the library, such as a rocket's own).
    pub fn read_among(&self, view: &FrameView, client_origin: (i32, i32), layout: &BarLayout, slot: usize, kinds: Option<&[&str]>) -> Option<IconMatch> {
        let scores = self.scores(view, client_origin, layout, slot)?;
        Self::pick_among(&scores, kinds)
    }

    /// The icon on card `card_index` of the loading menu (`MenuSeat::Gunner`, `Loader` or
    /// `Dismounted`).
    pub fn read_card(&self, view: &FrameView, client_origin: (i32, i32), menu: &Menu, card_index: usize) -> Option<IconMatch> {
        self.read_card_among(view, client_origin, menu, card_index, None)
    }

    /// `read_card` among the icons of the shell types in `kinds`.
    pub fn read_card_among(&self, view: &FrameView, client_origin: (i32, i32), menu: &Menu, card_index: usize, kinds: Option<&[&str]>) -> Option<IconMatch> {
        let scores = self.card_scores(view, client_origin, menu, card_index)?;
        Self::pick_among(&scores, kinds)
    }

    fn pick_among(scores: &[(f32, String)], kinds: Option<&[&str]>) -> Option<IconMatch> {
        let allowed = |name: &str| kinds.is_none_or(|k| k.contains(&icon_kind(name)));
        let overall = scores.first()?.0;
        let mut among = scores.iter().filter(|(_, n)| allowed(n));
        let &(best, ref name) = among.next()?;
        let margin = best - among.next().map_or(0.0, |s| s.0);
        (best >= ICON_MIN_SCORE && margin >= ICON_MIN_MARGIN && overall - best <= ICON_LOOKALIKE)
            .then(|| IconMatch { icon: name.clone(), kind: icon_kind(name), score: best, margin })
    }

    /// Correlation of the loaded slot's icon with every icon of the library, best first.
    pub fn scores(&self, view: &FrameView, client_origin: (i32, i32), layout: &BarLayout, slot: usize) -> Option<Vec<(f32, String)>> {
        let header_y = client_origin.1 + (BAR_HEADER.0 + BAR_HEADER.1) / 2;
        let cell = layout.cell_x(slot);
        let colour = crate::ui_color::custom();
        let x0 = (cell - 6..cell + 12).find(|&x| view.covers(x, header_y, 1, 1) && is_selected_fill(colour.as_ref(), view.px(x, header_y)))?;
        let n = self.side as i32;
        let (left, top) = (x0 + ICON_LEFT, client_origin.1 + ICON_TOP);
        if !view.covers(left, top, n, n) {
            return None;
        }
        let mut background: Vec<f32> = (ICON_BACKGROUND_ROWS.0..ICON_BACKGROUND_ROWS.1)
            .flat_map(|y| (ICON_BACKGROUND_COLUMNS.0..ICON_BACKGROUND_COLUMNS.1).map(move |dx| (x0 + dx, client_origin.1 + y)))
            .filter(|&(x, y)| view.covers(x, y, 1, 1))
            .map(|(x, y)| Self::luma(view, x, y))
            .collect();
        background.sort_by(f32::total_cmp);
        let bg = *background.get(background.len() / 2)?;
        Some(self.score_box(view, left, top, bg))
    }

    /// Correlation of loading card `card_index`'s icon with every icon of the library, best first.
    pub fn card_scores(&self, view: &FrameView, client_origin: (i32, i32), menu: &Menu, card_index: usize) -> Option<Vec<(f32, String)>> {
        let card = menu.cards.get(card_index)?;
        let shift = menu.shift;
        let n = self.side as i32;
        let left = card.centre_x.round() as i32 - n / 2;
        let top = client_origin.1 + shift + CARD_ICON_TOP;
        if !view.covers(left, top, n, n) {
            return None;
        }
        let mut background: Vec<f32> = (CARD_ICON_BACKGROUND_ROWS.0..CARD_ICON_BACKGROUND_ROWS.1)
            .flat_map(|dy| (CARD_ICON_BACKGROUND_COLUMNS.0..CARD_ICON_BACKGROUND_COLUMNS.1).map(move |dx| (left + dx, top + dy)))
            .filter(|&(x, y)| view.covers(x, y, 1, 1))
            .map(|(x, y)| Self::luma(view, x, y))
            .collect();
        background.sort_by(f32::total_cmp);
        let bg = *background.get(background.len() / 2)?;
        Some(self.score_box(view, left, top, bg))
    }

    fn luma(view: &FrameView, x: i32, y: i32) -> f32 {
        let [r, g, b] = view.px(x, y);
        0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)
    }

    fn score_box(&self, view: &FrameView, left: i32, top: i32, bg: f32) -> Vec<(f32, String)> {
        let n = self.side as i32;
        // The middle three fifths of the rows: the charge capsule sits above, the count below.
        let rows = self.side / 5..self.side * 4 / 5;
        let cell_values: Vec<f32> = rows.clone().flat_map(|y| (0..n).map(move |x| (x, y))).map(|(x, y)| Self::luma(view, left + x, top + y as i32)).collect();
        let mut scores: Vec<(f32, String)> = self
            .icons
            .iter()
            .map(|(name, premul, alpha)| {
                let template: Vec<f32> = rows.clone().flat_map(|y| (0..self.side).map(move |x| y * self.side + x)).map(|i| premul[i] + bg * (1.0 - alpha[i])).collect();
                (correlation(&cell_values, &template), name.clone())
            })
            .collect();
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        scores
    }
}

/// Normalised cross-correlation of two equally long value lists.
fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len() as f32;
    let (ma, mb) = (a.iter().sum::<f32>() / n, b.iter().sum::<f32>() / n);
    let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        let (dx, dy) = (x - ma, y - mb);
        ab += dx * dy;
        aa += dx * dx;
        bb += dy * dy;
    }
    if aa <= 0.0 || bb <= 0.0 { 0.0 } else { ab / (aa * bb).sqrt() }
}

/// The loader's simplified bar after loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoaderBar {
    pub slots: usize,
    /// The loaded slot (0-based), framed yellow.
    pub loaded: Option<usize>,
}

/// The loader's simplified bar, found like the cards: the largest box count whose every box shows
/// its top and bottom frame lines. Boxes over ground about as light as their lines are lost, and a
/// narrower bar's places are the middle ones of one two boxes wider: a bar that also shows as two
/// boxes wider (`loader_bar_as`) names no loaded box.
pub fn read_loader_bar(view: &FrameView, client_origin: (i32, i32)) -> Option<LoaderBar> {
    let (ox, oy) = client_origin;
    let rows = (oy + LOADER_BAR_ROWS.0, oy + LOADER_BAR_ROWS.1);
    let centre = |i: usize, n: usize| f64::from(ox) + CARD_CENTRE_X + LOADER_BAR_PITCH * (i as f64 - (n as f64 - 1.0) / 2.0);
    // The widest bar's rows (a read-back region holds just the bar).
    let (left, right) = ((centre(0, MAX_SLOTS) - LOADER_BAR_HALF_WIDTH) as i32, (centre(MAX_SLOTS - 1, MAX_SLOTS) + LOADER_BAR_HALF_WIDTH) as i32 + 1);
    if !view.covers(left, rows.0 - 3, right - left, rows.1 - rows.0 + 7) {
        return None;
    }
    let span = |c: f64| ((c - LOADER_BAR_HALF_WIDTH) as i32 + 6, (c + LOADER_BAR_HALF_WIDTH) as i32 - 6);
    let colour = crate::ui_color::custom();
    let framed = |c: f64| loader_box_framed(view, colour.as_ref(), span(c), rows);
    // A box shows by its light frame lines; the loaded one in a colour darker than amber (blue,
    // green, red) is no lighter than mid-bright ground around it, and shows by its colour, beside
    // at least one box with light lines: alone it may be the middle box of a wider bar whose outer
    // boxes are lost in bright sky.
    let lined = |c: f64| {
        let (x0, x1) = span(c);
        (line_share(view, x0, x1, rows.0, 1) + line_share(view, x0, x1, rows.1, -1)) / 2.0 >= LINE_COVER
    };
    let fits = |n: usize| {
        let by_lines = (0..n).filter(|&i| lined(centre(i, n))).count();
        by_lines == n || (colour.is_some() && by_lines >= 1 && by_lines + 1 == n && (0..n).any(|i| !lined(centre(i, n)) && framed(centre(i, n))))
    };
    let n = (1..=MAX_SLOTS).rev().find(|&n| fits(n))?;
    let loaded = (0..n).find(|&i| framed(centre(i, n)));
    let wider = n + 2 <= MAX_SLOTS && loader_bar_as(view, client_origin, n + 2).is_some();
    Some(LoaderBar { slots: n, loaded: loaded.filter(|_| !wider) })
}

/// The loader's bar read as `slots` boxes: each box must show its frame lines, here also where the
/// ground just outside a line is a little darker than it, or its loaded frame; none when one does
/// not.
fn loader_bar_as(view: &FrameView, client_origin: (i32, i32), slots: usize) -> Option<LoaderBar> {
    if !(1..=MAX_SLOTS).contains(&slots) {
        return None;
    }
    let (ox, oy) = client_origin;
    let rows = (oy + LOADER_BAR_ROWS.0, oy + LOADER_BAR_ROWS.1);
    let centre = |i: usize| f64::from(ox) + CARD_CENTRE_X + LOADER_BAR_PITCH * (i as f64 - (slots as f64 - 1.0) / 2.0);
    let (left, right) = ((centre(0) - LOADER_BAR_HALF_WIDTH) as i32, (centre(slots - 1) + LOADER_BAR_HALF_WIDTH) as i32 + 1);
    if !view.covers(left, rows.0 - 3, right - left, rows.1 - rows.0 + 7) {
        return None;
    }
    let colour = crate::ui_color::custom();
    let span = |c: f64| ((c - LOADER_BAR_HALF_WIDTH) as i32 + 6, (c + LOADER_BAR_HALF_WIDTH) as i32 - 6);
    let framed = |c: f64| loader_box_framed(view, colour.as_ref(), span(c), rows);
    let lined = |c: f64| {
        let (x0, x1) = span(c);
        (edge_share(view, x0, x1, rows.0, 1) + edge_share(view, x0, x1, rows.1, -1)) / 2.0 >= LINE_COVER
    };
    (0..slots).all(|i| lined(centre(i)) || framed(centre(i))).then(|| LoaderBar { slots, loaded: (0..slots).find(|&i| framed(centre(i))) })
}

/// A loader's bar box (inset frame x span, top and bottom frame rows) framed in the action-bar
/// colour: the loaded one.
fn loader_box_framed(view: &FrameView, colour: Option<&crate::ui_color::Custom>, (x0, x1): (i32, i32), rows: (i32, i32)) -> bool {
    // `inward`: +1 below the top line, −1 above the bottom line.
    let yellow = |y: i32, inward: i32| {
        (y - 1..=y + 1)
            .map(|y| (x0..x1).filter(|&x| yellowness(colour, view.px(x, y)) - yellowness(colour, view.px(x, y + 3 * inward)) >= MIN_FRAME_YELLOWING).count())
            .max()
            .unwrap_or(0)
    };
    (yellow(rows.0, 1) + yellow(rows.1, -1)) as f64 >= MIN_FRAME_YELLOW_SHARE * 2.0 * f64::from(x1 - x0)
}

/// What a card's text says: the shell name (often cut, "M107 High..."; look-alike glyphs may be
/// confused, see `text`) and the muzzle velocity in the VEL row (m/s, at the selected charge).
#[derive(Clone, Debug, PartialEq)]
pub struct CardText {
    pub name: Option<String>,
    pub velocity: Option<u32>,
    /// The name is the candidate string that matched (`read_card_texts_among`), with its score
    /// and the runner-up's; `None` when read glyph by glyph.
    pub matched: Option<(f32, f32)>,
}

/// A weapon label drawn as the engine draws it (`TextReader::match_drawn`) needs this correlation
/// and lead over the runner-up.
const DRAWN_WEAPON: (f32, f32) = (0.72, 0.06);
/// A card name matched against whole strings needs this mean glyph score (measured on the
/// labelled menus, `examples/card_texts.rs`).
const MATCH_MIN_SCORE: f32 = 0.5;
/// Card text on the screen (bottom group px from the card's midline, client rows, gunner seat):
/// the name's left edge and its line's middle, the field it is compared over; the velocity's
/// right edge, middle and field.
const NAME_AT: (f64, f64) = (-59.0, 1024.0);
const NAME_SPAN: (f64, f64) = (-62.0, 66.0);
/// The name's label is 76 units of the gunner HUD wide (121 px at the reference).
const NAME_WIDTH: f64 = 76.0 * 1.595_556;
const VALUE_AT: (f64, f64) = (59.0, 1078.0);
const VALUE_SPAN: (f64, f64) = (-20.0, 65.0);
/// A name drawn as the engine draws it correlating this well with the screen is the card's (the
/// right one 0.84-0.96 on 6 374 recorded cards).
const DRAWN_NAME_MIN: f32 = 0.7;
/// A velocity: its correlation, and its lead over the next value when the free reading does not
/// agree ("684" and "864" are close).
const DRAWN_VALUE: (f32, f32) = (0.6, 0.05);
/// A VEL value read as a number the shells do not fly at is replaced by the best of theirs only
/// when that scores this (a true value scores about 0.9; one wrong digit of three costs about a
/// third) and leads the next by this much.
const VELOCITY_MATCH_MIN_SCORE: f32 = 0.8;
const VELOCITY_MATCH_MIN_LEAD: f32 = 0.05;
/// The same for the whole value with its unit, whose thin slash and small letters score less: on a
/// card where the digits ran into the unit the right one scored 0.66 and no other fitted.
const VELOCITY_LINE: (f32, f32) = (0.6, 0.1);

/// The name and VEL value of every card of `menu` (a few milliseconds per card; read when the
/// cards change rather than every frame).
pub fn read_card_texts(view: &FrameView, client_origin: (i32, i32), menu: &Menu, reader: &TextReader) -> Vec<CardText> {
    let top = client_origin.1 + menu.shift;
    let text_box = |c: f64, (l, r, y0, y1): (f64, f64, i32, i32)| ((c + l) as i32, top + y0, (c + r) as i32, top + y1);
    menu.cards
        .iter()
        .map(|card| CardText {
            name: reader.read(view, TextStyle::Name, text_box(card.centre_x, NAME_BOX), TEXT_MIN_INK),
            velocity: reader.read_number(view, TextStyle::Value, text_box(card.centre_x, VALUE_BOX), TEXT_MIN_INK),
            matched: None,
        })
        .collect()
}

/// As `read_card_texts`, against the data, each line first compared whole on `screen` with the
/// strings it can show drawn as the engine draws them (`TextReader::match_drawn`): the velocities
/// the weapons' shells fly at, then the names a card can show at that velocity and its width.
/// Where that does not decide, as before: the VEL value, when the number read is not one the
/// weapons' shells fly at, compared with those (`velocities`, e.g. `mtc_ammo::AmmoData::
/// card_velocities`) and taken when one scores `VELOCITY_MATCH_MIN_SCORE` and leads the next by
/// `VELOCITY_MATCH_MIN_LEAD` ("259" read "239" on the Centurion AVRE's card), else unread; the name compared with
/// the whole strings a card can show at that velocity (`candidates`, e.g. `mtc_ammo::AmmoData::
/// card_texts`), the best when it scores `MATCH_MIN_SCORE` or more, else read glyph by glyph.
pub fn read_card_texts_among(
    view: &FrameView,
    client_origin: (i32, i32),
    menu: &Menu,
    reader: &TextReader,
    velocities: &dyn Fn() -> Vec<u32>,
    candidates: &dyn Fn(Option<u32>) -> Vec<String>,
    screen: &Screen,
) -> Vec<CardText> {
    let top = client_origin.1 + menu.shift;
    let text_box = |c: f64, (l, r, y0, y1): (f64, f64, i32, i32)| ((c + l) as i32, top + y0, (c + r) as i32, top + y1);
    let known = velocities();
    // On the screen: an edge, the line's middle row and the field's span.
    let field = |c: f64, (edge, middle): (f64, f64), (l, r): (f64, f64)| {
        let at = |x: f64| screen.at((c + x, f64::from(top) + middle));
        (at(edge), (at(l).0, at(r).0))
    };
    let lead = |scored: &[(usize, f32)], (min, lead): (f32, f32)| scored.first().filter(|&&(_, s)| s >= min && scored.get(1).is_none_or(|n| s - n.1 >= lead)).map(|&(i, _)| i);
    menu.cards
        .iter()
        .map(|card| {
            let value_box = text_box(card.centre_x, VALUE_BOX);
            let mut velocity = reader.read_number(view, TextStyle::Value, value_box, TEXT_MIN_INK);
            // Compared whole when the free reading is none of the shells' values.
            if !known.is_empty() && velocity.is_none_or(|v| !known.contains(&v)) {
                let lines: Vec<String> = known.iter().map(|v| format!("{v} m/s")).collect();
                let ((x, y), span) = field(card.centre_x, VALUE_AT, VALUE_SPAN);
                let scored = reader.match_drawn(&screen.view, TextStyle::Value, Edge::Right(x), y, span, &lines);
                // A value the free reading agrees with, or one well ahead of the rest.
                if let Some(&(i, _)) = scored.first().filter(|&&(_, s)| s >= DRAWN_VALUE.0)
                    && (velocity == Some(known[i]) || lead(&scored, DRAWN_VALUE).is_some())
                {
                    velocity = Some(known[i]);
                }
            }
            if !known.is_empty() && velocity.is_none_or(|v| !known.contains(&v)) {
                let best = |scored: Vec<(usize, f32)>, (min, lead): (f32, f32)| {
                    let &(i, score) = scored.first()?;
                    (score >= min && scored.get(1).is_none_or(|next| score - next.1 >= lead)).then(|| known[i])
                };
                let words: Vec<String> = known.iter().map(u32::to_string).collect();
                let lines: Vec<String> = known.iter().map(|v| format!("{v} m/s")).collect();
                // A number the data does not have is none: better unread than misread.
                velocity = best(reader.match_leading(view, TextStyle::Value, value_box, TEXT_MIN_INK, &words), (VELOCITY_MATCH_MIN_SCORE, VELOCITY_MATCH_MIN_LEAD))
                    // Its unit drawn close up to it.
                    .or_else(|| best(reader.match_line(view, TextStyle::Value, value_box, TEXT_MIN_INK, &lines), VELOCITY_LINE));
            }
            let all = candidates(velocity);
            let ((x, y), span) = field(card.centre_x, NAME_AT, NAME_SPAN);
            // The card shows a name whole when it fits its label, else cut short with "..." where
            // the next character would not fit: a trailing space is dropped, and the game's
            // kerning/advances can lay text out slightly wider than font advances alone.
            let label = screen.at((card.centre_x + NAME_AT.0 + NAME_WIDTH, 0.0)).0 - x;
            let em = reader.drawn_width(TextStyle::Name, "W");
            let shown: Vec<String> = all
                .iter()
                .filter(|n| {
                    let w = reader.drawn_width(TextStyle::Name, n);
                    w <= label + 1.0 && (!n.ends_with("...") || w >= label - 2.0 * em)
                })
                .cloned()
                .collect();
            let drawn = reader.match_drawn(&screen.view, TextStyle::Name, Edge::Left(x), y, span, &shown);
            if let Some(&(i, score)) = drawn.first().filter(|&&(_, s)| s >= DRAWN_NAME_MIN) {
                return CardText { name: Some(shown[i].clone()), velocity, matched: Some((score, drawn.get(1).map_or(f32::NAN, |s| s.1))) };
            }
            let scored = reader.match_line(view, TextStyle::Name, text_box(card.centre_x, NAME_BOX), TEXT_MIN_INK, &all);
            match scored.first() {
                Some(&(i, score)) if score >= MATCH_MIN_SCORE => {
                    CardText { name: Some(all[i].clone()), velocity, matched: Some((score, scored.get(1).map_or(f32::NAN, |s| s.1))) }
                }
                _ => CardText { name: reader.read(view, TextStyle::Name, text_box(card.centre_x, NAME_BOX), TEXT_MIN_INK), velocity, matched: None },
            }
        })
        .collect()
}

/// A label's calibre (the number it starts with, "155 mm M284") read with digit templates only
/// (`number`) where the free reading put a letter into it ("1E5"), the rest kept.
fn digit_calibre(text: String, number: impl FnOnce() -> Option<u32>) -> String {
    let int_len = text.find(|c: char| c == '.' || c == ' ' || c == 'm').unwrap_or(text.len());
    let int_part = &text[..int_len];
    if int_part.is_empty() || int_part.chars().all(|c| c.is_ascii_digit()) {
        return text;
    }
    match number() {
        Some(n) if n.to_string().len() == int_part.chars().count() => format!("{n}{}", &text[int_len..]),
        _ => text,
    }
}

/// The weapon box's frame colour. Amber, saturated: at the reference (150 % on 2560x1334) the 1 px
/// border is (226, 174, 70), HDR lifts it toward (255, 255, 106) with red >= green. Under bilinear
/// resampling at non-reference display scalings (100 %–250 %) a 1 px border landing at half-pixel
/// row phase mixes with the dark box interior (down to ~(111, 90, 47), red minus blue ~64, high
/// saturation ~58 %) or bright snow (~(230, 204, 152), red minus blue ~78). Requiring either
/// `r - b > 72` or high saturation (`(r - b) / r >= 38 %`) with amber hue (`g - b >= 0.5*(r - b)`
/// and `g <= r + 8`) separates resampled amber from bright desaturated desert sand (`r - b` ~58–68,
/// saturation ~25–31 %), rusty brown terrain (`g - b` small), and greenish-yellow notice pills
/// (`g` well above `r`).
/// Another "Action bar color": a pixel of that colour's hue at least `CUSTOM_FRAME_TINT` of its way
/// from grey.
fn is_weapon_frame(colour: Option<&crate::ui_color::Custom>, p: [u8; 3]) -> bool {
    if let Some(c) = colour {
        return c.is_frame(p, CUSTOM_FRAME_TINT);
    }
    let (r, g, b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
    let rb = r - b;
    let gb = g - b;
    r > 105 && g <= r + 8 && gb * 2 >= rb && (rb > 72 || (rb > 55 && rb * 100 >= r * 38))
}

/// Another "Action bar color"'s weapon box frame: a pixel this share of the colour's way from grey
/// (the amber test's red minus blue of 55–72 against the colour's 166).
const CUSTOM_FRAME_TINT: f32 = 0.35;
/// A pixel of the weapon box's grey interior leans the action-bar colour's way less than this, on
/// the amber scale (red minus blue).
const NEUTRAL_LEAN: f32 = 45.0;

/// Reject solid yellow/sand background patches: the weapon box interior is neutral dark grey, so
/// rows just inside the top and bottom borders must not be amber.
fn has_neutral_weapon_box_interior(view: &FrameView, l: i32, r: i32, y: i32, by: i32) -> bool {
    let inner_rows = [y + 5, by - 5];
    let (mut checked, mut non_amber) = (0usize, 0usize);
    let colour = crate::ui_color::custom();
    for iy in inner_rows {
        if !view.covers(l, iy, r - l, 1) {
            return false;
        }
        for x in (l + 4..r - 4).step_by(4) {
            let p = view.px(x, iy);
            checked += 1;
            if crate::ui_color::lean_for(colour.as_ref(), p) < NEUTRAL_LEAN {
                non_amber += 1;
            }
        }
    }
    checked > 0 && non_amber * 10 >= checked * 6
}

/// Returns the neutral-interior sub-span of an amber frame run `(l, r)`: trims any solid sunlit
/// amber/sand wing (>= 12 px) attached to either outer edge when the run is already mostly neutral,
/// or scans for the longest contiguous neutral-interior span when a wide sand merge drops overall
/// neutrality below 60%.
fn neutral_weapon_box_span(view: &FrameView, l: i32, r: i32, y: i32, by: i32) -> Option<(i32, i32)> {
    let (iy0, iy1) = (y + 5, by - 5);
    if !view.covers(l, iy0, r - l, 1) || !view.covers(l, iy1, r - l, 1) {
        return None;
    }
    let colour = crate::ui_color::custom();
    let is_neutral = |x: i32| {
        let a = view.px(x, iy0);
        let b = view.px(x, iy1);
        crate::ui_color::lean_for(colour.as_ref(), a) < NEUTRAL_LEAN && crate::ui_color::lean_for(colour.as_ref(), b) < NEUTRAL_LEAN
    };
    if has_neutral_weapon_box_interior(view, l, r, y, by) {
        let mut nl = l;
        let mut nr = r;
        if r - l > 6 {
            let left_amber = (l + 3..r - 3).take_while(|&x| !is_neutral(x)).count() as i32;
            if left_amber >= 12 {
                nl = (l + 3 + left_amber - 1).max(l);
            }
            let right_amber = (l + 3..r - 3).rev().take_while(|&x| !is_neutral(x)).count() as i32;
            if right_amber >= 12 {
                nr = (r - 3 - right_amber + 1).min(r);
            }
        }
        if nr - nl >= MIN_WEAPON_BOX_WIDTH && has_neutral_weapon_box_interior(view, nl, nr, y, by) {
            return Some((nl, nr));
        }
        return Some((l, r));
    }
    let mut best: Option<(i32, i32)> = None;
    let mut start: Option<i32> = None;
    let mut gap = 0;
    for x in l..r {
        if is_neutral(x) {
            if start.is_none() {
                start = Some(x);
            }
            gap = 0;
        } else if let Some(s) = start {
            gap += 1;
            if gap > 3 {
                let end = x - gap + 1;
                if end - s >= MIN_WEAPON_BOX_WIDTH && best.is_none_or(|(bl, br)| end - s > br - bl) {
                    best = Some((s, end));
                }
                start = None;
                gap = 0;
            }
        }
    }
    if let Some(s) = start {
        let end = r - gap;
        if end - s >= MIN_WEAPON_BOX_WIDTH && best.is_none_or(|(bl, br)| end - s > br - bl) {
            best = Some((s, end));
        }
    }
    let (nl, nr) = best?;
    // Expand by 1 px on each side to include the left/right vertical amber borders.
    let (nl, nr) = ((nl - 1).max(l), (nr + 1).min(r));
    has_neutral_weapon_box_interior(view, nl, nr, y, by).then_some((nl, nr))
}

/// All runs of frame colour at least `MIN_WEAPON_BOX_WIDTH` long on row `y` between `x0` and `x1`.
fn frame_runs(view: &FrameView, y: i32, x0: i32, x1: i32) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    if !view.covers(x0, y, x1 - x0, 1) {
        return out;
    }
    let mut start = None;
    let colour = crate::ui_color::custom();
    for x in x0..=x1 {
        match (x < x1 && is_weapon_frame(colour.as_ref(), view.px(x, y)), start) {
            (true, None) => start = Some(x),
            (false, Some(a)) => {
                if x - a >= MIN_WEAPON_BOX_WIDTH {
                    out.push((a, x));
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// The longest run of frame colour at least `MIN_WEAPON_BOX_WIDTH` long on row `y` between `x0`
/// and `x1` (left, right).
fn frame_run(view: &FrameView, y: i32, x0: i32, x1: i32) -> Option<(i32, i32)> {
    frame_runs(view, y, x0, x1).into_iter().max_by_key(|&(l, r)| r - l)
}

/// The text rect inside the gunner's yellow-framed weapon box above the bar, when it shows.
/// Requires the matching bottom frame line `WEAPON_BOX_HEIGHT` below so taller bottom-centre game
/// notice pills at the same row are not taken for the weapon box.
pub fn weapon_box(view: &FrameView, client_origin: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (ox, oy) = client_origin;
    let rows = (oy + WEAPON_BOX_TOP - WEAPON_BOX_REACH, oy + WEAPON_BOX_TOP + WEAPON_BOX_REACH);
    let (left, right) = if crate::ui_color::custom().is_some() { CUSTOM_TEXT_INSET } else { (3, 2) };
    framed_box(view, rows, WEAPON_BOX_HEIGHT, (WEAPON_BOX_SEARCH.0 + ox, WEAPON_BOX_SEARCH.1 + ox)).map(|(y, l, r)| (l + left, y + 3, r - right, y + WEAPON_BOX_HEIGHT - 2))
}

/// With another action-bar colour the text rect keeps this far inside the frame (left, right): a
/// saturated frame blended with bright ground beside it (blue over a sunset sky) is light enough to
/// read as a leading "(" or "?"; the name is centred 6 units (10 px) in from either side.
const CUSTOM_TEXT_INSET: (i32, i32) = (6, 5);

/// The text rect inside the weapon box in its column right of the bar (`COLUMN_GAP`), the bar's
/// last cell ending at frame x `bar_right`: one weapon's place first, then several's.
pub fn weapon_column_box(view: &FrameView, client_origin: (i32, i32), bar_right: i32) -> Option<(i32, i32, i32, i32)> {
    let left = bar_right + COLUMN_GAP;
    let right = (left + COLUMN_BOX_WIDEST).min(view.origin.0 + view.width as i32 - 1);
    COLUMN_BOX_TOPS.iter().find_map(|&top| {
        let y = client_origin.1 + top;
        framed_box(view, (y - WEAPON_BOX_REACH, y + WEAPON_BOX_REACH), COLUMN_BOX_HEIGHT, (left - COLUMN_GAP_SLACK, right))
            .filter(|&(_, l, _)| l <= left + COLUMN_GAP_SLACK)
            .map(|(y, l, r)| (l + COLUMN_TEXT_INSET, y + 3, r - 4, y + COLUMN_BOX_HEIGHT - 2))
    })
}

/// Whether the weapon box stands in the column right of a centred bar of any number of cells, for a
/// vehicle with no readout to tell where its bar ends (`weapon_column_box`). Looked for only where
/// `view` reaches past the usual region (`LOADING_REGION`).
pub fn weapon_column_box_beside_any(view: &FrameView, client_origin: (i32, i32)) -> bool {
    view.origin.0 + view.width as i32 > client_origin.0 + LOADING_REGION.0 + LOADING_REGION.2
        && (1..=crate::bar::MAX_CELLS).any(|n| weapon_column_box(view, client_origin, client_origin.0 + crate::bar::centred_bar_right(n)).is_some())
}

/// The client x of the reference the region has to reach to for the column beside a tank's bar.
pub const COLUMN_REACH: i32 = 2160;

/// The widest box framed in the action-bar colour with its top frame line on rows `rows` (first,
/// last) between frame x `span`, its bottom line `height` lower over the same span and a neutral
/// inside: (top row, left, right).
fn framed_box(view: &FrameView, rows: (i32, i32), height: i32, span: (i32, i32)) -> Option<(i32, i32, i32)> {
    let (sx0, sx1) = span;
    // The box's top frame line: the longest amber run with a matching bottom frame line.
    let mut best: Option<(i32, i32, i32)> = None;
    for y in rows.0..=rows.1 {
        for (l, r) in frame_runs(view, y, sx0, sx1) {
            let bx0 = (l - 4).max(sx0);
            let bx1 = (r + 4).min(sx1);
            let matched = (y + height - WEAPON_BOX_BOTTOM_SLACK..=y + height + WEAPON_BOX_BOTTOM_SLACK).find_map(|by| {
                let (nl, nr) = neutral_weapon_box_span(view, l, r, y, by)?;
                let (bl, br) = frame_run(view, by, (nl - 4).max(bx0), (nr + 4).min(bx1))?;
                (((br.min(nr) - bl.max(nl)) as f32) >= WEAPON_BOX_BOTTOM_SPAN * (nr - nl) as f32).then_some((nl, nr))
            });
            if let Some((nl, nr)) = matched
                && best.is_none_or(|(_, bl, br)| nr - nl > br - bl)
            {
                best = Some((y, nl, nr));
            }
        }
    }
    best
}

/// How many rows the gunner's weapon box sits below (positive) or above where `client_origin`
/// puts it, looked for within `WEAPON_BOX_FIND_REACH`: a top frame line with the bottom one
/// `WEAPON_BOX_HEIGHT` under it over the same span (the loaded slot's yellow frame on the loader's
/// bar is 59 rows high). The longest such box; `None` when none shows.
pub fn find_weapon_box_row(view: &FrameView, client_origin: (i32, i32)) -> Option<i32> {
    let (ox, oy) = client_origin;
    let (sx0, sx1) = (WEAPON_BOX_SEARCH.0 + ox, WEAPON_BOX_SEARCH.1 + ox);
    let rule = oy + WEAPON_BOX_TOP;
    let mut best: Option<(i32, i32)> = None;
    for y in rule - WEAPON_BOX_FIND_REACH..=rule + WEAPON_BOX_FIND_REACH {
        for (l, r) in frame_runs(view, y, sx0, sx1) {
            let bx0 = (l - 4).max(sx0);
            let bx1 = (r + 4).min(sx1);
            let matched = (y + WEAPON_BOX_HEIGHT - WEAPON_BOX_BOTTOM_SLACK..=y + WEAPON_BOX_HEIGHT + WEAPON_BOX_BOTTOM_SLACK).find_map(|by| {
                let (nl, nr) = neutral_weapon_box_span(view, l, r, y, by)?;
                let (bl, br) = frame_run(view, by, (nl - 4).max(bx0), (nr + 4).min(bx1))?;
                (((br.min(nr) - bl.max(nl)) as f32) >= WEAPON_BOX_BOTTOM_SPAN * (nr - nl) as f32).then_some((nl, nr))
            });
            if let Some((nl, nr)) = matched
                && best.is_none_or(|(_, width)| nr - nl > width)
            {
                best = Some((y - rule, nr - nl));
            }
        }
    }
    best.map(|(dy, _)| dy)
}

/// The gunner's weapon box compared whole with each of `candidates` (`TextReader::match_label`):
/// best first, (candidate index, score); empty when no box shows or no candidate fits its ink.
pub fn weapon_box_scores(view: &FrameView, client_origin: (i32, i32), reader: &TextReader, candidates: &[String]) -> Vec<(usize, f32)> {
    weapon_box(view, client_origin).map_or_else(Vec::new, |rect| reader.match_label(view, TextStyle::Weapon, rect, TEXT_MIN_INK, candidates))
}

/// The weapon label: the gunner's yellow-framed box above the bar, or the loader's strip.
pub fn read_weapon_label(view: &FrameView, client_origin: (i32, i32), reader: &TextReader) -> Option<String> {
    read_weapon_label_among(view, client_origin, reader, &[])
}

/// The one candidate a glyph-by-glyph reading names once both are normalised: spaces dropped and
/// "rn" taken for "m" (at some sizes "155 mm M185" reads "155 rnrnM185"). None unless exactly one
/// candidate matches.
pub fn label_by_normalised<'a>(text: &str, candidates: &'a [String]) -> Option<&'a String> {
    let normalised = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>().replace("rn", "m");
    let want = normalised(text);
    let mut found = candidates.iter().filter(|c| normalised(c) == want);
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// Horizontal ink span (left, right, exclusive; screen px) of the light text inside the box
/// `(sx0..sx1, sy0..sy1)` on `view`, using the same adaptive floor as the text reader.
fn screen_ink_span(view: &FrameView, sx0: f64, sy0: f64, sx1: f64, sy1: f64) -> Option<(f64, f64)> {
    let x0 = (sx0 + 1.0).ceil() as i32;
    let x1 = (sx1 - 1.0).floor() as i32;
    let y0 = (sy0 + 1.0).ceil() as i32;
    let y1 = (sy1 - 1.0).floor() as i32;
    if x1 <= x0 || y1 <= y0 || !view.covers(x0, y0, x1 - x0, y1 - y0) {
        return None;
    }
    let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut grey = Vec::with_capacity(w * h);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = view.px(x, y);
            grey.push(p[0].min(p[1]).min(p[2]));
        }
    }
    let mut sorted = grey.clone();
    sorted.sort_unstable();
    let bg = f32::from(sorted[sorted.len() / 2]);
    let hi = f32::from(sorted[sorted.len() * 98 / 100]);
    let floor = f32::from(TEXT_MIN_INK).max(bg + 0.45 * (hi - bg));
    let inked = |col: usize| (0..h).any(|row| f32::from(grey[row * w + col]) >= floor);
    let first = (0..w).find(|&c| inked(c))?;
    let last = (0..w).rfind(|&c| inked(c))?;
    Some((f64::from(x0) + first as f64, f64::from(x0) + (last + 1) as f64))
}

/// Matches the gunner's weapon box `rect` (in reference geometry) whole against width-compatible
/// `candidates` directly on raw `screen` pixels with `TextReader::match_drawn`.
fn match_weapon_box_drawn(rect: (i32, i32, i32, i32), screen: &Screen, reader: &TextReader, candidates: &[String]) -> Option<String> {
    if candidates.is_empty() {
        return None;
    }
    let (sx0, sy0) = screen.at((f64::from(rect.0), f64::from(rect.1)));
    let (sx1, sy1) = screen.at((f64::from(rect.2), f64::from(rect.3)));
    if sx1 - sx0 <= 8.0 || sy1 - sy0 <= 4.0 {
        return None;
    }
    let (ink_l, ink_r) = screen_ink_span(&screen.view, sx0, sy0, sx1, sy1)?;
    let ink_w = ink_r - ink_l;
    let s = screen.placement.layout.hud_scale();
    let slack = (6.0 * s).max(ink_w * 0.12);
    let shown: Vec<String> = candidates
        .iter()
        .filter(|c| (reader.drawn_width(TextStyle::Weapon, c) - ink_w).abs() <= slack)
        .cloned()
        .collect();
    if shown.is_empty() {
        return None;
    }
    let sy = (sy0 + sy1) / 2.0;
    let cx = (ink_l + ink_r) / 2.0;
    let scored = reader.match_drawn(&screen.view, TextStyle::Weapon, Edge::Centre(cx), sy, (sx0, sx1), &shown);
    scored
        .first()
        .filter(|&&(_, score)| score >= DRAWN_WEAPON.0 && scored.get(1).is_none_or(|next| score - next.1 >= DRAWN_WEAPON.1))
        .map(|&(i, _)| shown[i].clone())
}

/// As `read_weapon_label`, the gunner's box first compared whole with the labels the data's weapons
/// show (`candidates`, `mtc_ammo::AmmoData::label_texts`): the best when it scores
/// `WEAPON_MATCH_MIN_SCORE` and leads the next by `WEAPON_MATCH_MIN_LEAD`, else read glyph by
/// glyph. Small text drawn soft has only the data's names to choose from; a label the data lacks
/// or one a game notice covers fits none and is read glyph by glyph. The loader's strip likewise.
pub fn read_weapon_label_among(view: &FrameView, client_origin: (i32, i32), reader: &TextReader, candidates: &[String]) -> Option<String> {
    read_weapon_label_among_on_screen(view, None, client_origin, reader, candidates)
}

/// As `read_weapon_label_among`, first matching the gunner's weapon box whole on raw `screen`
/// pixels with the engine font (`TextReader::match_drawn`) when `screen` is given.
pub fn read_weapon_label_among_on_screen(
    view: &FrameView,
    screen: Option<&Screen>,
    client_origin: (i32, i32),
    reader: &TextReader,
    candidates: &[String],
) -> Option<String> {
    let (ox, oy) = client_origin;
    if let Some(label) = read_weapon_box_among_on_screen(view, screen, client_origin, reader, candidates) {
        return Some(label);
    }
    // Only the loader's seat has the strip: loading on foot shows none.
    let (x0, y0, x1, y1) = LOADER_LABEL;
    let rect = (x0 + ox, y0 + oy, x1 + ox, y1 + oy);
    if !candidates.is_empty() {
        let scored = reader.match_label(view, TextStyle::Weapon, rect, LOADER_LABEL_MIN_INK, candidates);
        if let Some(&(i, score)) = scored.first()
            && score >= WEAPON_MATCH_MIN_SCORE
            && scored.get(1).is_none_or(|next| score - next.1 >= WEAPON_MATCH_MIN_LEAD)
        {
            return Some(candidates[i].clone());
        }
    }
    let text = reader.read_centred(view, TextStyle::Weapon, rect, LOADER_LABEL_MIN_INK)?;
    text.contains("mm").then(|| digit_calibre(text, || reader.read_number_centred(view, TextStyle::Weapon, rect, LOADER_LABEL_MIN_INK)))
}

/// The gunner's weapon box alone (`read_weapon_label_among` without the loader's strip): under the
/// full map, read with the origin `FULL_MAP_WEAPON_SHIFT` lower.
pub fn read_weapon_box_among(view: &FrameView, client_origin: (i32, i32), reader: &TextReader, candidates: &[String]) -> Option<String> {
    read_weapon_box_among_on_screen(view, None, client_origin, reader, candidates)
}

/// As `read_weapon_box_among`, matching whole candidates on raw `screen` pixels first when
/// `screen` is given.
pub fn read_weapon_box_among_on_screen(
    view: &FrameView,
    screen: Option<&Screen>,
    client_origin: (i32, i32),
    reader: &TextReader,
    candidates: &[String],
) -> Option<String> {
    read_weapon_rect_among_on_screen(view, screen, weapon_box(view, client_origin)?, reader, candidates)
}

/// As `read_weapon_box_among_on_screen`, for the box in its column right of the bar
/// (`weapon_column_box`).
pub fn read_weapon_column_among_on_screen(
    view: &FrameView,
    screen: Option<&Screen>,
    client_origin: (i32, i32),
    bar_right: i32,
    reader: &TextReader,
    candidates: &[String],
) -> Option<String> {
    read_weapon_rect_among_on_screen(view, screen, weapon_column_box(view, client_origin, bar_right)?, reader, candidates)
}

/// The weapon name in the text rect `rect` of a weapon box.
fn read_weapon_rect_among_on_screen(view: &FrameView, screen: Option<&Screen>, rect: (i32, i32, i32, i32), reader: &TextReader, candidates: &[String]) -> Option<String> {
    if let Some(screen) = screen
        && let Some(label) = match_weapon_box_drawn(rect, screen, reader, candidates)
    {
        return Some(label);
    }
    if !candidates.is_empty() {
        let scored = reader.match_label(view, TextStyle::Weapon, rect, TEXT_MIN_INK, candidates);
        if let Some(&(i, score)) = scored.first()
            && score >= WEAPON_MATCH_MIN_SCORE
            && scored.get(1).is_none_or(|next| score - next.1 >= WEAPON_MATCH_MIN_LEAD)
        {
            return Some(candidates[i].clone());
        }
    }
    let text = reader.read(view, TextStyle::Weapon, rect, TEXT_MIN_INK)?;
    let text = digit_calibre(text, || reader.read_number(view, TextStyle::Weapon, rect, TEXT_MIN_INK));
    Some(label_by_normalised(&text, candidates).cloned().unwrap_or(text))
}

/// How far the loading countdown has run, 0–1: the share of the bar's columns filled (its fill
/// grows from the left over a pure black bar; the seconds written on it sit inside the fill).
/// Read where `countdown_shown` holds.
pub fn countdown_progress(view: &FrameView, client_origin: (i32, i32)) -> Option<f64> {
    countdown_progress_in(view, client_origin, &COUNTDOWN_BOX)
}

/// As `countdown_progress`, for the bar at `bar`.
pub fn countdown_progress_in(view: &FrameView, client_origin: (i32, i32), bar: &CountdownBox) -> Option<f64> {
    let (x0, y0, x1, y1) = bar.interior;
    let (x0, x1, y0, y1) = (x0 + client_origin.0, x1 + client_origin.0, y0 + client_origin.1, y1 + client_origin.1);
    if x1 <= x0 || y1 <= y0 || !view.covers(x0, y0, x1 - x0, y1 - y0) {
        return None;
    }
    let filled = (x0..x1)
        .filter(|&x| {
            let lit = (y0..y1).filter(|&y| view.px(x, y).iter().copied().max().unwrap_or(0) > COUNTDOWN_BLACK_MAX).count();
            lit as f64 >= 0.5 * f64::from(y1 - y0)
        })
        .count();
    Some(filled as f64 / f64::from(x1 - x0))
}

/// Whether the loading countdown bar is shown.
pub fn countdown_shown(view: &FrameView, client_origin: (i32, i32)) -> bool {
    countdown_shown_in(view, client_origin, &COUNTDOWN_BOX)
}

/// As `countdown_shown`, for the bar at `bar`.
pub fn countdown_shown_in(view: &FrameView, client_origin: (i32, i32), bar: &CountdownBox) -> bool {
    let (x0, y0, x1, y1) = bar.interior;
    let (x0, x1, y0, y1) = (x0 + client_origin.0, x1 + client_origin.0, y0 + client_origin.1, y1 + client_origin.1);
    if !view.covers(x0, y0, x1 - x0, y1 - y0) {
        return false;
    }
    let bar_columns = (x0..x1)
        .filter(|&x| (y0..y1).filter(|&y| bar_pixel(view.px(x, y))).count() as f64 >= MIN_BAR_COLUMN_SHARE * f64::from(y1 - y0))
        .count();
    if (bar_columns as f64) < MIN_BAR_COLUMNS * f64::from(x1 - x0) {
        return false;
    }
    // Its ends stand out from what is around it (a uniform grey screen has no such ends). Inside,
    // the loader's green progress mark may sit on the end column as loading starts, so a column
    // further in counts too; outside, snow clipped to (237, 255, 255) passes for the cyan fill, so
    // a clear step in brightness counts as an end too.
    bar.edges.iter().all(|&(inside, outside)| {
        let deeper = inside + COUNTDOWN_EDGE_DEEPER * (inside - outside).signum();
        let (inside, deeper, outside) = (inside + client_origin.0, deeper + client_origin.0, outside + client_origin.0);
        let sharp = (y0..y1)
            .filter(|&y| {
                let (i, d, o) = (view.px(inside, y), view.px(deeper, y), view.px(outside, y));
                let edge_ok = |b: [u8; 3]| {
                    if !bar_pixel(b) {
                        return false;
                    }
                    if !bar_pixel(o) {
                        return true;
                    }
                    let max_diff = b[0].abs_diff(o[0]).max(b[1].abs_diff(o[1])).max(b[2].abs_diff(o[2]));
                    if i32::from(max_diff) >= COUNTDOWN_EDGE_STEP {
                        return true;
                    }
                    // Pure black unfilled bar against dark dusk trees or shadow: outside is visibly
                    // brighter or tinted green/brown even when mean contrast stays below 40.
                    let b_black = b[0].max(b[1]).max(b[2]) <= COUNTDOWN_BLACK_MAX;
                    let o_chroma = o[0].max(o[1]).max(o[2]) - o[0].min(o[1]).min(o[2]);
                    b_black && (o_chroma >= 12 || mean(o) - mean(b) >= 20)
                };
                edge_ok(i) || edge_ok(d)
            })
            .count();
        sharp as f64 >= MIN_EDGE_SHARE * f64::from(y1 - y0)
    })
}

#[cfg(test)]
mod label_tests {
    use super::label_by_normalised;

    #[test]
    fn a_misread_label_names_the_one_weapon_it_normalises_to() {
        let labels: Vec<String> = ["155 mm M185", "155 mm M284", "152.4 mm 2A64", "12.7 mm QJC88A"].map(String::from).to_vec();
        assert_eq!(label_by_normalised("155 rnrnM185", &labels).map(String::as_str), Some("155 mm M185"));
        assert_eq!(label_by_normalised("12.7mm QJC88A", &labels).map(String::as_str), Some("12.7 mm QJC88A"));
        assert_eq!(label_by_normalised("155 roroM185", &labels), None);
        assert_eq!(label_by_normalised("5 onnn2A4CM-1", &labels), None);
    }

    #[test]
    fn weapon_box_reads_whole_on_100pct_screen() {
        use crate::game_font::{GameFont, Weight};
        use crate::layout::{Placement, Screen, UiLayout};
        use crate::text::TextReader;
        use crate::view::FrameView;
        use super::{WEAPON_BOX_HEIGHT, WEAPON_BOX_TOP, read_weapon_box_among_on_screen};

        let layout = UiLayout { width: 1920, height: 1080, dpi: 96 };
        let placement = Placement::new((0, 0), layout);
        let reader = TextReader::for_layout(&layout, 1.0);
        let line = layout.text_line_px(12.0) as i32;
        let font = GameFont::get();
        let candidates: Vec<String> = [
            "155 mm M185",
            "155 mm M284",
            "152.4 mm 2A64",
            "152 mm 2A33",
            "227mm M269",
            "M8 Rocket Launcher",
            "420mm Rocket Launcher",
        ]
        .map(String::from)
        .to_vec();

        for target in ["155 mm M185", "M8 Rocket Launcher", "420mm Rocket Launcher"] {
            let mut img = vec![24u8; (layout.width * layout.height * 3) as usize];
            let drawn = font.text(Weight::Regular, target, line, 0).expect("label in font");
            let s = layout.hud_scale();
            let (ox, oy) = placement.bottom_origin();
            let box_w_ref = (f64::from(drawn.width as i32) / s + 28.0).round() as i32;
            let (l_ref, t_ref) = (ox + 1002, oy + WEAPON_BOX_TOP);
            let (r_ref, b_ref) = (l_ref + box_w_ref, t_ref + WEAPON_BOX_HEIGHT);
            let (fl, ft) = placement.bottom_to_frame((f64::from(l_ref), f64::from(t_ref)));
            let (fr, fb) = placement.bottom_to_frame((f64::from(r_ref), f64::from(b_ref)));
            let (x0, y0, x1, y1) = (fl.round() as i32, ft.round() as i32, fr.round() as i32, fb.round() as i32);
            let mut put = |x: i32, y: i32, rgb: [u8; 3]| {
                if x >= 0 && y >= 0 && x < layout.width as i32 && y < layout.height as i32 {
                    let i = (y as usize * layout.width as usize + x as usize) * 3;
                    img[i..i + 3].copy_from_slice(&rgb);
                }
            };
            // Yellow frame top/bottom/sides.
            for x in x0..=x1 {
                put(x, y0, [226, 174, 70]);
                put(x, y1, [226, 174, 70]);
            }
            for y in y0..=y1 {
                put(x0, y, [226, 174, 70]);
                put(x1, y, [226, 174, 70]);
            }
            // Centred white text inside the box.
            let tx0 = (x0 + x1 - drawn.width as i32) / 2;
            let mid_y = f64::from(y0 + y1) / 2.0;
            let base_y = (mid_y + GameFont::baseline_below_middle(line)).round() as i32;
            let ty0 = base_y + drawn.top;
            for r in 0..drawn.height {
                for c in 0..drawn.width {
                    let a = drawn.ink[r * drawn.width + c];
                    let v = (24.0 * (1.0 - a) + 245.0 * a).round() as u8;
                    put(tx0 + c as i32, ty0 + r as i32, [v, v, v]);
                }
            }
            let raw = FrameView::rgb(&img, layout.width, layout.height);
            let remapped = placement.bottom_remap(&raw, (ox + 850, oy + WEAPON_BOX_TOP - 10, 880, WEAPON_BOX_HEIGHT + 20));
            let screen = Screen { view: raw, placement };
            let got = read_weapon_box_among_on_screen(&remapped.view(), Some(&screen), (ox, oy), &reader, &candidates);
            assert_eq!(got.as_deref(), Some(target), "target {target}");
        }
    }

    #[test]
    fn card_icons_distinguish_vt_he_pf_and_smoke() {
        use super::{CARD_ICON_TOP, Card, CardCharge, Charge, DISMOUNTED_SHIFT, LOADER_SHIFT, Menu, MenuSeat, ShellIcons, card_centre};
        use crate::view::FrameView;

        let icons = ShellIcons::new();
        let side = icons.side();
        let slots = [
            ("time-fuze", "TIME FUZE"),
            ("he", "HE"),
            ("proximity-fuze", "PROXIMITY FUZE"),
            ("smoke-shell", "SMOKE"),
        ];
        let kinds = ["TIME FUZE", "HE", "PROXIMITY FUZE", "SMOKE"];
        let (w, h) = (2560usize, 1368usize);
        let origin = (0i32, 34i32);

        for (seat, shift) in [(MenuSeat::Gunner, 0), (MenuSeat::Loader, LOADER_SHIFT), (MenuSeat::Dismounted, DISMOUNTED_SHIFT)] {
            let mut img = vec![42u8; w * h * 3];
            let cards: Vec<Card> = (0..slots.len())
                .map(|i| Card { centre_x: card_centre(i, slots.len()), charge: CardCharge::Selected(Charge::High), bags: 3 })
                .collect();
            let menu = Menu { seat, cards, shift };
            for (i, (icon_name, _)) in slots.iter().enumerate() {
                let (premul, alpha) = icons.icon_layer(icon_name).expect("icon in library");
                let left = menu.cards[i].centre_x.round() as i32 - (side / 2) as i32;
                let top = origin.1 + shift + CARD_ICON_TOP;
                for y in 0..side {
                    for x in 0..side {
                        let idx = y * side + x;
                        let v = (premul[idx] + 42.0 * (1.0 - alpha[idx])).clamp(0.0, 255.0).round() as u8;
                        let px = ((top + y as i32) as usize * w + (left + x as i32) as usize) * 3;
                        img[px..px + 3].copy_from_slice(&[v, v, v]);
                    }
                }
            }
            let view = FrameView::rgb(&img, w as u32, h as u32);
            for (i, (_, want_kind)) in slots.iter().enumerate() {
                let matched = icons.read_card_among(&view, origin, &menu, i, Some(&kinds)).expect("card icon read");
                assert_eq!(matched.kind, *want_kind, "seat {seat:?} slot {}", i + 1);
            }
        }
    }

    #[test]
    fn weapon_box_rejects_notice_pills_and_accepts_hdr_amber() {
        use super::{LOADING_REGION, WEAPON_BOX_HEIGHT, WEAPON_BOX_TOP, find_weapon_box_row, weapon_box};
        use crate::layout::{Placement, UiLayout};
        use crate::view::FrameView;

        let configs = [
            UiLayout { width: 1280, height: 720, dpi: 96 },
            UiLayout { width: 1920, height: 1009, dpi: 96 },
            UiLayout { width: 1920, height: 1080, dpi: 96 },
            UiLayout { width: 2560, height: 1440, dpi: 96 },
            UiLayout { width: 1920, height: 991, dpi: 120 },
            UiLayout { width: 1920, height: 1080, dpi: 120 },
            UiLayout { width: 2560, height: 1440, dpi: 120 },
            UiLayout { width: 2560, height: 1334, dpi: 144 },
            UiLayout { width: 2560, height: 1494, dpi: 144 },
            UiLayout { width: 2560, height: 1600, dpi: 144 },
            UiLayout { width: 3840, height: 2160, dpi: 144 },
            UiLayout { width: 2560, height: 1440, dpi: 168 },
            UiLayout { width: 2880, height: 1800, dpi: 192 },
            UiLayout { width: 3840, height: 2160, dpi: 192 },
            UiLayout { width: 3840, height: 2160, dpi: 240 },
        ];
        for layout in configs {
            let placement = Placement::new((0, 0), layout);
            let bo = placement.bottom_origin();
            let sim = layout.bottom();
            let s = layout.hud_scale();
            let to_s = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };
            // Roblox UIStroke(Thickness=1) is at least floor(dpi/96) physical px (1 px at 100%–175%,
            // 2 px at 200%–250%); also test a 1-px border on dark ground at every config.
            let min_stroke = (layout.dpi / 96).max(1) as i32;
            let cases: &[(&str, f64, f64, i32, [u8; 3], [u8; 3], i32, [u8; 3], bool)] = &[
                ("amber_1px_dark", 1117.0, 1250.0, WEAPON_BOX_HEIGHT, [226, 174, 70], [32, 34, 38], 1, [32, 32, 32], true),
                ("amber_snow", 1117.0, 1250.0, WEAPON_BOX_HEIGHT, [226, 174, 70], [54, 58, 62], min_stroke, [235, 235, 235], true),
                ("amber_desert", 1117.0, 1250.0, WEAPON_BOX_HEIGHT, [226, 174, 70], [74, 69, 59], min_stroke, [231, 207, 170], true),
                ("amber_scaled", 1117.0, 1250.0, WEAPON_BOX_HEIGHT, [226, 174, 70], [32, 34, 38], (s.round() as i32).max(1), [32, 32, 32], true),
                ("hdr_amber", 1117.0, 1250.0, WEAPON_BOX_HEIGHT, [255, 255, 106], [32, 34, 38], min_stroke, [32, 32, 32], true),
                ("green_notice", 1100.0, 1460.0, 42, [208, 230, 110], [45, 50, 55], min_stroke, [235, 235, 235], false),
                ("yellow_tall_notice", 1100.0, 1460.0, 42, [220, 220, 40], [45, 50, 55], min_stroke, [32, 32, 32], false),
                ("solid_sand_patch", 1117.0, 1250.0, WEAPON_BOX_HEIGHT, [226, 174, 70], [226, 174, 70], min_stroke, [220, 220, 220], false),
            ];
            for &(name, rl, rr, h_ref, rgb, fill, stroke, bg, want) in cases {
                let mut img = Vec::with_capacity((layout.width * layout.height * 3) as usize);
                for _ in 0..(layout.width * layout.height) {
                    img.extend_from_slice(&bg);
                }
                let mut put = |x: i32, y: i32, c: [u8; 3]| {
                    if x >= 0 && y >= 0 && x < layout.width as i32 && y < layout.height as i32 {
                        let i = (y as usize * layout.width as usize + x as usize) * 3;
                        img[i..i + 3].copy_from_slice(&c);
                    }
                };
                let (fl, ft) = to_s(rl, f64::from(WEAPON_BOX_TOP));
                let (fr, fb) = to_s(rr, f64::from(WEAPON_BOX_TOP + h_ref));
                let (x0, y0, x1, y1) = (fl.round() as i32, ft.round() as i32, fr.round() as i32, fb.round() as i32);
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        put(x, y, fill);
                    }
                }
                for d in 0..stroke {
                    for x in x0..=x1 {
                        put(x, y0 + d, rgb);
                        put(x, y1 - d, rgb);
                    }
                    for y in y0..=y1 {
                        put(x0 + d, y, rgb);
                        put(x1 - d, y, rgb);
                    }
                }
                let raw = FrameView::rgb(&img, layout.width, layout.height);
                let rect = (bo.0 + LOADING_REGION.0, bo.1 + LOADING_REGION.1, LOADING_REGION.2, LOADING_REGION.3);
                let (sx, sy, sw, sh) = placement.bottom_source(rect, (layout.width, layout.height));
                let rem = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(sx, sy, sw as u32, sh as u32), rect));
                let view = rem.as_ref().map_or(raw, |r| r.view());
                assert_eq!(weapon_box(&view, bo).is_some(), want, "weapon_box {layout:?} {name}");
                if name == "solid_sand_patch" {
                    assert_eq!(find_weapon_box_row(&view, bo), None, "find_weapon_box_row {layout:?} {name}");
                }
            }
        }
    }

    #[test]
    fn keyed_rocket_r_box_reads_all_charges_across_display_configs() {
        use super::{BAR_BAG_ROW, KEY_BOX_X, KEY_BOX_Y, gunner_bar_keyed_bags};
        use crate::bar::BarLayout;
        use crate::layout::{Placement, UiLayout};
        use crate::view::FrameView;

        let configs = [
            UiLayout { width: 1280, height: 720, dpi: 96 },
            UiLayout { width: 1920, height: 1080, dpi: 96 },
            UiLayout { width: 2560, height: 1440, dpi: 96 },
            UiLayout { width: 1920, height: 1080, dpi: 120 },
            UiLayout { width: 2560, height: 1440, dpi: 120 },
            UiLayout { width: 2560, height: 1334, dpi: 144 },
            UiLayout { width: 2560, height: 1494, dpi: 144 },
            UiLayout { width: 2560, height: 1600, dpi: 144 },
            UiLayout { width: 3840, height: 2160, dpi: 144 },
            UiLayout { width: 2560, height: 1440, dpi: 168 },
            UiLayout { width: 2880, height: 1800, dpi: 192 },
            UiLayout { width: 3840, height: 2160, dpi: 192 },
            UiLayout { width: 3840, height: 2160, dpi: 240 },
        ];
        let bar = BarLayout { cells: 3, shell_slots: 2, first_cell_x: 1117 };
        for layout in configs {
            let placement = Placement::new((0, 0), layout);
            let bo = placement.bottom_origin();
            let sim = layout.bottom();
            let s = layout.hud_scale();
            let to_s = |rx: f64, ry: f64| if layout.is_reference() { (rx, ry) } else { sim.to_client((rx, ry)) };
            let cell_x = bar.cell_x(1);
            let scaled_stroke = (s.round() as i32).max(1);
            let strokes: &[i32] = if scaled_stroke == 1 { &[1] } else { &[1, scaled_stroke] };
            for &stroke in strokes {
                for bags in 1u32..=3 {
                    for bg in [32u8, 88u8, 235u8] {
                        let mut img = vec![bg; (layout.width * layout.height * 3) as usize];
                        let mut put = |x: i32, y: i32, rgb: [u8; 3]| {
                            if x >= 0 && y >= 0 && x < layout.width as i32 && y < layout.height as i32 {
                                let i = (y as usize * layout.width as usize + x as usize) * 3;
                                img[i..i + 3].copy_from_slice(&rgb);
                            }
                        };
                        // Semi-transparent dark cell backdrop of the gunner's bar (~55 % dark over ground).
                        let cell_bg = (f64::from(bg) * 0.45 + 24.0 * 0.55).round() as u8;
                        let (cl, ct) = to_s(f64::from(cell_x), f64::from(KEY_BOX_Y.0 - 4));
                        let (cr, cb) = to_s(f64::from(cell_x + BarLayout::CELL_WIDTH), f64::from(KEY_BOX_Y.1 + 20));
                        for y in (ct.round() as i32)..=(cb.round() as i32) {
                            for x in (cl.round() as i32)..=(cr.round() as i32) {
                                put(x, y, [cell_bg, cell_bg, cell_bg]);
                            }
                        }
                        let (fl, ft) = to_s(f64::from(cell_x + KEY_BOX_X.0), f64::from(KEY_BOX_Y.0));
                        let (fr, fb) = to_s(f64::from(cell_x + KEY_BOX_X.1), f64::from(KEY_BOX_Y.1));
                        let (x0, y0, x1, y1) = (fl.round() as i32, ft.round() as i32, fr.round() as i32, fb.round() as i32);
                        for y in y0..=y1 {
                            for x in x0..=x1 {
                                put(x, y, [45, 45, 45]);
                            }
                        }
                        for d in 0..stroke {
                            for x in x0..=x1 {
                                put(x, y0 + d, [238, 238, 238]);
                                put(x, y1 - d, [238, 238, 238]);
                            }
                            for y in y0..=y1 {
                                put(x0 + d, y, [238, 238, 238]);
                                put(x1 - d, y, [238, 238, 238]);
                            }
                        }
                        for seg in 0..(bags - 1) {
                            let rx0 = f64::from(cell_x + KEY_BOX_X.1 + 1 + seg as i32 * 14);
                            let rx1 = rx0 + 10.0;
                            let (sl, st) = to_s(rx0, f64::from(BAR_BAG_ROW - 4));
                            let (sr, sb) = to_s(rx1, f64::from(BAR_BAG_ROW + 4));
                            for y in (st.round() as i32)..=(sb.round() as i32) {
                                for x in (sl.round() as i32)..=(sr.round() as i32) {
                                    put(x, y, [248, 248, 248]);
                                }
                            }
                        }
                        let raw = FrameView::rgb(&img, layout.width, layout.height);
                        let rect = (bo.0 + 1000, bo.1 + 1180, 500, 140);
                        let (sx, sy, sw, sh) = placement.bottom_source(rect, (layout.width, layout.height));
                        let rem = (!placement.is_reference()).then(|| placement.bottom_remap(&raw.sub(sx, sy, sw as u32, sh as u32), rect));
                        let view = rem.as_ref().map_or(raw, |r| r.view());
                        let got = gunner_bar_keyed_bags(&view, bo, &bar, 1);
                        assert_eq!(got, Some(bags), "layout {layout:?} stroke {stroke} bg {bg} bags {bags}");
                    }
                }
            }
        }
    }

    #[test]
    fn weapon_box_trims_medium_amber_sand_wing() {
        use super::{WEAPON_BOX_HEIGHT, WEAPON_BOX_TOP, find_weapon_box_row, weapon_box};
        use crate::FrameView;
        let (w, h) = (2560u32, 1334u32);
        let mut img = vec![40u8; (w * h * 3) as usize];
        let mut put = |x: i32, y: i32, c: [u8; 3]| {
            let i = (y as usize * w as usize + x as usize) * 3;
            img[i..i + 3].copy_from_slice(&c);
        };
        let (l, r, top, bot) = (1117, 1250, WEAPON_BOX_TOP, WEAPON_BOX_TOP + WEAPON_BOX_HEIGHT);
        // Dark neutral weapon box interior + amber frame.
        for y in top..=bot {
            for x in l..=r {
                put(x, y, [38, 40, 44]);
            }
        }
        // Attach a 55-px sunlit amber sand wing right onto the right side (combined run ~70% neutral).
        for y in top..=bot {
            for x in (r + 1)..=(r + 55) {
                put(x, y, [226, 174, 70]);
            }
        }
        for x in l..=r {
            put(x, top, [226, 174, 70]);
            put(x, top + 1, [226, 174, 70]);
            put(x, bot, [226, 174, 70]);
            put(x, bot - 1, [226, 174, 70]);
        }
        for y in top..=bot {
            put(l, y, [226, 174, 70]);
            put(r, y, [226, 174, 70]);
        }
        let view = FrameView::rgb(&img, w, h);
        let rect = weapon_box(&view, (0, 0)).expect("box with sand wing found");
        assert!((rect.2 - rect.0 - (r - l - 5)).abs() <= 4, "sand wing must be trimmed: got rect {rect:?}, expected width ~{}", r - l - 5);
        assert_eq!(find_weapon_box_row(&view, (0, 0)), Some(0));
    }
}
