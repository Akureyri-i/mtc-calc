//! The seat menu in the bottom-left corner: which seats the vehicle has, which are taken, and
//! which one is the player's own.
//!
//! Each seat is a row: a round icon (steering wheel: driver, cross-hair: gunner, cap: commander,
//! three shells: loader, seat: passenger, a ball mount: bow gunner, twin barrels: anti-aircraft
//! gunner) in a ring, and the occupant's name or "Empty". The rows stack up from the bottom at
//! places the game's layout rules give (`GameUi::seat_menu`): one of four columns, by what the
//! player's seat shows beside the menu, and a step higher when a passenger group (overlapping
//! small icons and a count, not a row) lies under them.
//!
//! - Rows: each place is compared with the seven icons, drawn at the display configuration's size
//!   from large masks (`assets/seat_icons.gray`), within a pixel of the rule. The driver's menu
//!   sways with the vehicle: its rows are looked for together over the sway's reach. So are the
//!   others' when nothing is at the rule's places (a picture drawn off its window's geometry, the
//!   menu sliding in).
//! - Taken: an empty seat is drawn in grey, a taken one in the colour of the occupant's health
//!   (green through amber to red). The ring's bright arc is as long as the health, next to nothing
//!   for an occupant near death, so it is the disc behind the icon that tells: it takes the colour
//!   whatever the health.
//! - Own seat: by the player's name, compared as an image (high-passed grey, so a bright
//!   background does not wash it out) with the name in the row the HUD knows is the player's
//!   (`SeatReader::learn`, when the ammo bar shows the gunner's or loader's layout). The name is
//!   kept in memory only; nothing about it is written anywhere. Labelled frames: own rows 0.80
//!   and above, other players' names 0.23 and below.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use crate::FrameView;
use crate::game_ui::{SeatColumn, SeatMenuPlace};
use crate::layout::Placement;

/// Rows looked for above each other.
const MAX_ROWS: usize = 8;
/// Match score a row needs, one between two others, and that at least one row of the menu needs.
const ROW_MIN: f32 = 0.6;
const ROW_BETWEEN: f32 = 0.4;
const MENU_MIN: f32 = 0.8;
/// How bright (luma) an icon's white has to be.
const WHITE_MIN: f32 = 200.0;
/// The menu shows only for vehicles with more than one seat.
const MIN_ROWS: usize = 2;
/// How far (px) round its place a row's icon is looked for.
const REACH: i32 = 1;
/// How far (logical px) the whole menu is looked for round its places when it is not there, or its
/// rows score less than `SURE` on average or mostly fit best at the edge of `REACH` (a displaced menu
/// can half match a step off), and by how much its rows together have to fit better displaced.
const DISPLACED: f64 = 12.0;
const SURE: f32 = 0.75;
const DISPLACED_LEAD: f32 = 0.3;
/// Places of a swaying or displaced menu's bottom row tried at full size.
const SWAY_TRIES: usize = 3;
/// What the reduced picture's match needs for a place to be tried at full size.
const COARSE_MIN: f32 = 0.5;
/// The least spread (standard deviation, luma levels) of a patch that can hold an icon.
const ICON_SPREAD: f32 = 8.0;
/// The disc's saturation from which a seat is taken: an empty one's grey has 0.1, the health
/// colours 0.52-0.68. Of 22 600 seats on recorded frames one measured between 0.3 and 0.4.
const TAKEN_MIN: f32 = 0.33;
/// Name comparison score that makes a row the player's own.
const OWN_MIN: f32 = 0.5;

/// The icon masks: `SPAN` menu units square about the ring's centre, `MASK_UNIT` px a unit.
const SPAN: f64 = 22.0;
const MASK_UNIT: usize = 3;
const MASK_SIDE: usize = 66;
static MASKS: &[u8; 7 * MASK_SIDE * MASK_SIDE] = include_bytes!("../assets/seat_icons.gray");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SeatKind {
    Driver,
    Gunner,
    Commander,
    Loader,
    Passenger,
    BowGunner,
    AaGunner,
}

impl SeatKind {
    /// In the masks' order.
    const ALL: [Self; 7] = [Self::Driver, Self::Gunner, Self::Commander, Self::Loader, Self::Passenger, Self::BowGunner, Self::AaGunner];
}

#[derive(Clone, Debug, PartialEq)]
pub struct SeatRow {
    pub kind: SeatKind,
    /// The ring's centre, frame px.
    pub center: (f64, f64),
    pub taken: bool,
    /// The player's own seat (only when the name is known, `SeatMenu::own_known`).
    pub mine: bool,
    pub score: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SeatMenu {
    pub column: SeatColumn,
    /// Frame px per unit of the menu (`SeatMenuPlace`).
    pub unit: f64,
    /// Top to bottom.
    pub rows: Vec<SeatRow>,
    /// Whether the player's name is known, so that `mine` tells.
    pub own_known: bool,
}

impl SeatMenu {
    /// The player's own seat, when the name is known and found.
    pub fn mine(&self) -> Option<SeatKind> {
        self.rows.iter().find(|r| r.mine).map(|r| r.kind)
    }

    /// Whether someone other than the player sits in a seat of `kind`.
    pub fn taken_by_other(&self, kind: SeatKind) -> bool {
        self.rows.iter().any(|r| r.kind == kind && r.taken && !r.mine)
    }

    /// Whether a frame point is on the menu's rows: icons and names.
    pub fn contains(&self, (x, y): (f64, f64)) -> bool {
        let (Some(first), Some(last)) = (self.rows.first(), self.rows.last()) else { return false };
        let half = SeatMenuPlace::PITCH / 2.0 * self.unit;
        x >= first.center.0 - half && x <= first.center.0 + SeatMenuPlace::NAME_END * self.unit && y >= first.center.1 - half && y <= last.center.1 + half
    }
}

/// A zero-mean grey template.
#[derive(Clone)]
struct Template {
    w: usize,
    h: usize,
    data: Vec<f32>,
    norm: f32,
}

impl Template {
    fn new(w: usize, h: usize, mut data: Vec<f32>) -> Self {
        let mean = data.iter().sum::<f32>() / data.len() as f32;
        data.iter_mut().for_each(|v| *v -= mean);
        let norm = data.iter().map(|v| v * v).sum::<f32>().sqrt();
        Self { w, h, data, norm }
    }

    /// Bilinearly resized by `f`.
    fn resized(&self, f: f32) -> Self {
        let (w, h) = (((self.w as f32) * f).round() as usize, ((self.h as f32) * f).round() as usize);
        let mut out = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                let sx = ((x as f32 + 0.5) / f - 0.5).clamp(0.0, (self.w - 1) as f32);
                let sy = ((y as f32 + 0.5) / f - 0.5).clamp(0.0, (self.h - 1) as f32);
                let (x0, y0) = (sx as usize, sy as usize);
                let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
                let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
                let at = |xx: usize, yy: usize| self.data[yy * self.w + xx];
                out[y * w + x] = (at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx) * (1.0 - fy) + (at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx) * fy;
            }
        }
        Self::new(w, h, out)
    }
}

/// The seven icons drawn `unit` px a menu unit, the ring's centre at (`fx`, `fy`) past the middle of
/// a square of whole pixels: each pixel the mean of the mask it covers.
fn draw_icons(unit: f64, offset: (f64, f64)) -> Vec<(SeatKind, Template)> {
    draw_icons_in(icon_side(unit), unit, offset)
}

/// `draw_icons` in a square of `side` px.
fn draw_icons_in(side: usize, unit: f64, (fx, fy): (f64, f64)) -> Vec<(SeatKind, Template)> {
    let to_mask = |v: f64, f: f64| (((v - side as f64 / 2.0 - f) / unit + SPAN / 2.0) * MASK_UNIT as f64).clamp(0.0, MASK_SIDE as f64);
    // Each pixel's share of every mask column (row) it covers.
    let spans = |f: f64| -> Vec<Vec<(usize, f64)>> {
        (0..side)
            .map(|i| {
                let (a, b) = (to_mask(i as f64, f), to_mask(i as f64 + 1.0, f));
                (a as usize..(b.ceil() as usize).min(MASK_SIDE)).map(|m| (m, (b.min(m as f64 + 1.0) - a.max(m as f64)).max(0.0))).collect()
            })
            .collect()
    };
    let (columns, rows) = (spans(fx), spans(fy));
    let area = (MASK_UNIT as f64 / unit).powi(2);
    SeatKind::ALL
        .iter()
        .enumerate()
        .map(|(k, &kind)| {
            let mask = &MASKS[k * MASK_SIDE * MASK_SIDE..];
            let data = rows
                .iter()
                .flat_map(|r| {
                    columns.iter().map(move |c| {
                        let sum: f64 = r.iter().map(|&(my, wy)| wy * c.iter().map(|&(mx, wx)| wx * f64::from(mask[my * MASK_SIDE + mx])).sum::<f64>()).sum();
                        (sum / area) as f32
                    })
                })
                .collect();
            (kind, Template::new(side, side, data))
        })
        .collect()
}

fn icon_side(unit: f64) -> usize {
    (SPAN * unit).round() as usize
}

/// Sums kept in eight lanes, so that they vectorise.
fn lanes(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = [0.0f32; 8];
    let (ca, cb) = (a.chunks_exact(8), b.chunks_exact(8));
    let rest: f32 = ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| x * y).sum();
    for (x, y) in ca.zip(cb) {
        for i in 0..8 {
            sum[i] += x[i] * y[i];
        }
    }
    sum.iter().sum::<f32>() + rest
}

/// The values' sum and the sum of their squares.
fn moments(a: &[f32]) -> (f32, f32) {
    let (mut s, mut q) = ([0.0f32; 8], [0.0f32; 8]);
    let chunks = a.chunks_exact(8);
    let rest = chunks.remainder().iter().fold((0.0, 0.0), |(s, q), v| (s + v, q + v * v));
    for x in chunks {
        for i in 0..8 {
            s[i] += x[i];
            q[i] += x[i] * x[i];
        }
    }
    (s.iter().sum::<f32>() + rest.0, q.iter().sum::<f32>() + rest.1)
}

/// A grey image for windowed normalised correlation.
struct Gray {
    w: usize,
    h: usize,
    px: Vec<f32>,
}

impl Gray {
    /// Box-reduced `by` times (the sides are multiples of it).
    fn reduced(&self, by: usize) -> Self {
        let (w, h) = (self.w / by, self.h / by);
        let px = (0..w * h).map(|i| (0..by).map(|dy| self.px[((i / w) * by + dy) * self.w + (i % w) * by..][..by].iter().sum::<f32>()).sum::<f32>() / (by * by) as f32).collect();
        Self { w, h, px }
    }

    /// For every place same-sized templates fit in (their top-left), the one that fits best and its
    /// score: (kind, score, x, y). Places too even to hold a white icon on its disc are left out.
    fn fits<'a>(&'a self, templates: &'a [(SeatKind, Template)]) -> impl Iterator<Item = (SeatKind, f32, usize, usize)> + 'a {
        let side = templates.first().map_or(usize::MAX, |t| t.1.w);
        let n = (side as f32).powi(2);
        let (across, down) = (self.w.checked_sub(side).map_or(0, |v| v + 1), self.h.checked_sub(side).map_or(0, |v| v + 1));
        (0..across * down).map(move |i| (i % across, i / across)).filter_map(move |(x, y)| {
            let rows = || (0..side).map(move |ty| &self.px[(y + ty) * self.w + x..][..side]);
            let (s, q) = rows().map(moments).fold((0.0, 0.0), |a, m| (a.0 + m.0, a.1 + m.1));
            let sd = (q - s * s / n).max(0.0).sqrt();
            if sd < ICON_SPREAD * n.sqrt() {
                return None;
            }
            templates
                .iter()
                .map(|(kind, t)| (*kind, rows().zip(t.data.chunks_exact(side)).map(|(a, b)| lanes(a, b)).sum::<f32>() / (sd * t.norm)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(kind, score)| (kind, score, x, y))
        })
    }

    /// Normalised correlation of `t` with the window at (x, y), -1..1.
    fn ncc(&self, t: &Template, x: usize, y: usize) -> f32 {
        let (mut num, mut s, mut q) = (0.0f32, 0.0f32, 0.0f32);
        for ty in 0..t.h {
            let row = &self.px[(y + ty) * self.w + x..][..t.w];
            let m = moments(row);
            num += lanes(row, &t.data[ty * t.w..][..t.w]);
            (s, q) = (s + m.0, q + m.1);
        }
        let var = q - s * s / (t.w * t.h) as f32;
        if var <= 1e-3 || t.norm <= 1e-6 {
            return 0.0;
        }
        num / (var.sqrt() * t.norm)
    }
}

/// The player's name as last seen in the seat menu: high-passed grey, trimmed to the text.
struct OwnName {
    template: Template,
    unit: f64,
}

/// Icons drawn for a size (1/1000 px a unit) and a centre's place within its pixel (quarters), or
/// `REDUCED` and by how much.
type IconKey = (u32, u8, u8);
const REDUCED: u8 = u8::MAX;

#[derive(Default)]
pub struct SeatReader {
    icons: RefCell<HashMap<IconKey, Vec<(SeatKind, Template)>>>,
    /// How far (px) off the rule's place a menu that does not sway was last found.
    displaced: Cell<(f64, f64)>,
    own: Option<OwnName>,
}

/// One row's best match.
#[derive(Clone, Copy)]
struct Hit {
    kind: SeatKind,
    score: f32,
    center: (f64, f64),
    /// Found as far from where it was looked for as was looked: it may fit better further on.
    at_edge: bool,
    /// The brightest luma in its square.
    white: f32,
}

impl SeatReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// The frame rectangle (x, y, w, h) the menu can take up in `columns`, names included, inside a
    /// frame of `size`.
    pub fn region(placement: &Placement, columns: &[SeatColumn], size: (u32, u32)) -> (i32, i32, i32, i32) {
        let game = placement.layout.game();
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for &c in columns {
            let p = game.seat_menu(c);
            let room = p.sway.max(DISPLACED * placement.layout.d());
            let ring = (SeatMenuPlace::RING + 3.0) * p.unit + room;
            let top = p.above_passengers().ring(MAX_ROWS - 1).1;
            (x0, y0) = (x0.min(p.x - ring), y0.min(top - ring));
            x1 = x1.max(p.x + (SeatMenuPlace::NAME_END + 6.0) * p.unit + room);
        }
        y1 = y1.max(f64::from(placement.layout.height));
        let (ox, oy) = placement.origin;
        let (x0, y0) = ((x0.floor() as i32 + ox).clamp(0, size.0 as i32), (y0.floor() as i32 + oy).clamp(0, size.1 as i32));
        let (x1, y1) = ((x1.ceil() as i32 + ox).clamp(0, size.0 as i32), (y1.ceil() as i32 + oy).clamp(0, size.1 as i32));
        (x0, y0, x1 - x0, y1 - y0)
    }

    /// Where names start at the earliest, px from the client's left edge (what a picture of the
    /// corner may show).
    pub fn names_from(placement: &Placement) -> u32 {
        let p = placement.layout.game().seat_menu(SeatColumn::Plain);
        (p.x + (SeatMenuPlace::RING + 2.0) * p.unit).round() as u32
    }

    /// Whether the player's name is known.
    pub fn own_known(&self) -> bool {
        self.own.is_some()
    }

    /// Reads the seat menu in one of `columns`; `None` when none is shown there (map views, menus,
    /// on foot away from a vehicle). The view covers `region` of the same columns.
    pub fn read(&self, view: &FrameView, placement: &Placement, columns: &[SeatColumn]) -> Option<SeatMenu> {
        let total = |found: &Option<(SeatMenuPlace, Vec<Hit>)>| found.as_ref().map_or(0.0, |(_, rows)| rows.iter().map(|h| h.score).sum::<f32>());
        let mut found = self.best(view, placement, columns, false);
        let unsure = |rows: &[Hit]| total(&found) < SURE * rows.len() as f32 || 2 * rows.iter().filter(|h| h.at_edge).count() > rows.len();
        if found.as_ref().is_none_or(|(_, rows)| unsure(rows)) {
            let was = self.displaced.get();
            let near = self.best(view, placement, columns, true);
            if total(&near) > total(&found) + DISPLACED_LEAD {
                found = near;
            } else {
                self.displaced.set(was);
            }
        }
        // Under Roblox's menu or the scoreboard the whole screen is dimmed: the menu counts as away.
        let (place, rows) = found.filter(|(_, rows)| 2 * rows.iter().filter(|h| h.white >= WHITE_MIN).count() >= rows.len())?;
        let rows = rows
            .into_iter()
            .rev()
            .map(|h| SeatRow { kind: h.kind, center: h.center, taken: seat_saturation(view, h.center, place.unit) >= TAKEN_MIN, mine: false, score: h.score })
            .collect();
        let mut menu = SeatMenu { column: place.column, unit: place.unit, rows, own_known: false };
        self.mark_own(view, &mut menu);
        Some(menu)
    }

    /// The menu that fits best in `columns`, its rows bottom up: where it was last, or
    /// (`displaced`) anywhere near its places.
    fn best(&self, view: &FrameView, placement: &Placement, columns: &[SeatColumn], displaced: bool) -> Option<(SeatMenuPlace, Vec<Hit>)> {
        let game = placement.layout.game();
        let mut best: Option<(f32, SeatMenuPlace, Vec<Hit>)> = None;
        for &c in columns {
            let mut place = game.seat_menu(c);
            let sways = place.sway > 0.0;
            if sways && displaced {
                continue;
            }
            if displaced {
                place.sway = DISPLACED * placement.layout.d();
            } else if !sways {
                let (dx, dy) = self.displaced.get();
                (place.x, place.y) = (place.x + dx, place.y + dy);
            }
            for p in [place, place.above_passengers()] {
                let rows = self.rows(view, placement.origin, &p);
                let total: f32 = rows.iter().map(|h| h.score).sum();
                if rows.len() >= MIN_ROWS && rows.iter().any(|h| h.score >= MENU_MIN) && best.as_ref().is_none_or(|b| total > b.0) {
                    if displaced {
                        let (x, y) = p.ring(0);
                        self.displaced.set((rows[0].center.0 - f64::from(placement.origin.0) - x, rows[0].center.1 - f64::from(placement.origin.1) - y));
                    }
                    best = Some((total, p, rows));
                }
            }
        }
        best.map(|(_, place, rows)| (place, rows))
    }

    /// The rows found at `place`, bottom up.
    fn rows(&self, view: &FrameView, origin: (i32, i32), place: &SeatMenuPlace) -> Vec<Hit> {
        let at = |row: usize, (dx, dy): (f64, f64)| {
            let (x, y) = place.ring(row);
            (x + f64::from(origin.0) + dx, y + f64::from(origin.1) + dy)
        };
        // A swaying menu moves as a whole: where its bottom row is found, the others are.
        let mut off = (0.0, 0.0);
        if place.sway > 0.0 {
            match self.swayed(view, at(0, off), place) {
                Some(o) => off = o,
                None => return Vec::new(),
            }
        }
        let mut out: Vec<Hit> = Vec::new();
        let mut faint: Option<Option<Hit>> = None;
        for row in 0..MAX_ROWS {
            match self.icon(view, at(row, off), place.unit, REACH) {
                Some(h) if h.score >= ROW_MIN => {
                    // With rows found on both sides there is one between them: told by less.
                    out.extend(faint.take().flatten().filter(|f| f.score >= ROW_BETWEEN && !out.is_empty()));
                    out.push(h);
                }
                // One row can be washed out or covered; past two the menu has ended.
                _ if faint.is_some() => break,
                h => faint = Some(h),
            }
        }
        // A menu drawn lower than its places can match a step up, its bottom row left out.
        while let Some(&lowest) = out.first() {
            let below = (lowest.center.0, lowest.center.1 + SeatMenuPlace::PITCH * place.unit);
            match self.icon(view, below, place.unit, REACH).filter(|h| h.score >= ROW_MIN) {
                Some(h) => out.insert(0, h),
                None => break,
            }
        }
        out
    }

    /// How far from `center` a swaying menu's bottom row is: its best places on a reduced picture,
    /// then each at full size.
    fn swayed(&self, view: &FrameView, center: (f64, f64), place: &SeatMenuPlace) -> Option<(f64, f64)> {
        let by = ((2.0 * place.unit).round() as usize).max(1);
        let (side, reach) = (icon_side(place.unit).div_ceil(by) * by, (place.sway / by as f64).ceil() as usize * by);
        let full = side + 2 * reach;
        let corner = |c: f64| (c - full as f64 / 2.0).round() as i32;
        let (x, y) = (corner(center.0), corner(center.1));
        if !view.covers(x, y, full as i32, full as i32) {
            return None;
        }
        let small = gray_of(view, x, y, full, full).reduced(by);
        let key = ((place.unit * 1000.0).round() as u32, REDUCED, by as u8);
        let mut icons = self.icons.borrow_mut();
        let templates = icons.entry(key).or_insert_with(|| {
            draw_icons_in(side, place.unit, (0.0, 0.0)).into_iter().map(|(k, t)| (k, Gray { w: t.w, h: t.h, px: t.data }.reduced(by))).map(|(k, g)| (k, Template::new(g.w, g.h, g.px))).collect()
        });
        let mut places: Vec<(f32, f64, f64)> = small.fits(templates).filter(|f| f.1 >= COARSE_MIN).map(|(_, s, gx, gy)| (s, (gx * by) as f64 - reach as f64, (gy * by) as f64 - reach as f64)).collect();
        drop(icons);
        places.sort_by(|a, b| b.0.total_cmp(&a.0));
        places
            .iter()
            .take(SWAY_TRIES)
            .filter_map(|&(_, dx, dy)| self.icon(view, (center.0 + dx, center.1 + dy), place.unit, by as i32))
            .filter(|h| h.score >= ROW_MIN)
            .max_by(|a, b| a.score.total_cmp(&b.score))
            .map(|h| (h.center.0 - center.0, h.center.1 - center.1))
    }

    /// The icon that fits best with its ring's centre within `reach` px of `center`.
    fn icon(&self, view: &FrameView, center: (f64, f64), unit: f64, reach: i32) -> Option<Hit> {
        let side = icon_side(unit) as i32;
        let start = |c: f64| {
            let s = (c - f64::from(side) / 2.0).round();
            (s as i32, c - f64::from(side) / 2.0 - s)
        };
        let ((x, fx), (y, fy)) = (start(center.0), start(center.1));
        let full = side + 2 * reach;
        if !view.covers(x - reach, y - reach, full, full) {
            return None;
        }
        let gray = gray_of(view, x - reach, y - reach, full as usize, full as usize);
        let quarter = |f: f64| ((f * 4.0).round() as i32 + 2) as u8;
        let key = ((unit * 1000.0).round() as u32, quarter(fx), quarter(fy));
        let mut icons = self.icons.borrow_mut();
        let templates = icons.entry(key).or_insert_with(|| draw_icons(unit, (f64::from(key.1) / 4.0 - 0.5, f64::from(key.2) / 4.0 - 0.5)));
        let (kind, score, gx, gy) = gray.fits(templates).max_by(|a, b| a.1.total_cmp(&b.1))?;
        let (dx, dy) = (gx as i32 - reach, gy as i32 - reach);
        Some(Hit { kind, score, center: (center.0 + f64::from(dx), center.1 + f64::from(dy)), at_edge: dx.abs().max(dy.abs()) == reach, white: gray.px.iter().copied().fold(0.0, f32::max) })
    }

    /// Drops what holds for the display configuration so far.
    pub fn configuration_changed(&mut self) {
        self.icons.get_mut().clear();
        self.displaced.set((0.0, 0.0));
    }

    /// Marks the player's own row in `menu` by the remembered name (none when not known).
    pub fn mark_own(&self, view: &FrameView, menu: &mut SeatMenu) {
        menu.rows.iter_mut().for_each(|r| r.mine = false);
        menu.own_known = self.own.is_some();
        let Some(own) = &self.own else { return };
        let unit = menu.unit;
        let best = menu.rows.iter().enumerate().filter(|(_, r)| r.taken).map(|(i, r)| (i, name_score(view, r.center, unit, own))).max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, s)) = best
            && s >= OWN_MIN
        {
            menu.rows[i].mine = true;
        }
    }

    /// Remembers the player's name from the taken row of `kind` (the seat the HUD knows the
    /// player is in); `false` when there is not exactly one such row. In memory only.
    pub fn learn(&mut self, view: &FrameView, menu: &SeatMenu, kind: SeatKind) -> bool {
        let mut taken = menu.rows.iter().filter(|r| r.kind == kind && r.taken);
        let (Some(row), None) = (taken.next(), taken.next()) else {
            return false;
        };
        let u = menu.unit;
        let (x0, y0) = ((row.center.0 + NAME_LEFT * u).round() as i32, (row.center.1 - NAME_HALF * u).round() as i32);
        let (w, h) = ((NAME_WIDTH * u).round() as i32, (2.0 * NAME_HALF * u).round() as i32);
        let Some(hp) = high_pass(view, x0, y0, w, h, u) else { return false };
        // Trim to the text: columns with a stroke edge in them.
        let col_energy: Vec<f32> = (0..w as usize).map(|x| (0..h as usize).map(|y| hp[y * w as usize + x].abs()).fold(0.0, f32::max)).collect();
        let text: Vec<usize> = (0..col_energy.len()).filter(|&x| col_energy[x] > 30.0).collect();
        let (Some(&first), Some(&last)) = (text.first(), text.last()) else { return false };
        let (a, b) = (first.saturating_sub(3), (last + 4).min(w as usize));
        let tw = b - a;
        let data: Vec<f32> = (0..h as usize).flat_map(|y| (a..b).map(move |x| (y, x))).map(|(y, x)| hp[y * w as usize + x]).collect();
        self.own = Some(OwnName { template: Template::new(tw, h as usize, data), unit: u });
        true
    }

    /// Forgets the player's name.
    pub fn forget(&mut self) {
        self.own = None;
    }
}

/// The strip a name is learnt from, menu units right of the ring's centre and above and below it.
const NAME_LEFT: f64 = 26.4;
const NAME_WIDTH: f64 = 125.0;
const NAME_HALF: f64 = 10.43;

/// BT.601 grey of a frame rectangle.
fn gray_of(view: &FrameView, x0: i32, y0: i32, w: usize, h: usize) -> Gray {
    let mut px = Vec::with_capacity(w * h);
    let (bytes, r, b) = match view.format {
        crate::PixelFormat::Rgb => (3, 0, 2),
        crate::PixelFormat::Bgra | crate::PixelFormat::BgraPeak => (4, 2, 0),
    };
    for y in 0..h {
        let start = (y0 - view.origin.1 + y as i32) as usize * view.stride + (x0 - view.origin.0) as usize * bytes;
        let row = &view.data[start..start + w * bytes];
        px.extend(row.chunks_exact(bytes).map(|p| 0.299 * f32::from(p[r]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[b])));
    }
    Gray { w, h, px }
}

/// The colour a seat is drawn in, as a saturation (0 grey, 1 a pure colour), from the disc behind
/// its icon. The disc is the colour at 0.65 of its brightness over the ground, 55 % opaque; the ground
/// just outside the ring in the same direction stands for what is behind it. The median over the
/// directions, channel by channel.
pub fn seat_saturation(view: &FrameView, center: (f64, f64), unit: f64) -> f32 {
    const DIRECTIONS: usize = 72;
    // Menu units from the centre: the disc between the icon and the ring, the ground past it.
    const DISC: [f64; 3] = [12.0, 12.75, 13.5];
    const GROUND: [f64; 3] = [18.5, 19.25, 20.0];
    let mean = |(dx, dy): (f64, f64), radii: &[f64; 3]| -> Option<[f32; 3]> {
        let mut sum = [0.0f32; 3];
        for r in radii {
            let (x, y) = ((center.0 + r * unit * dx).floor() as i32, (center.1 + r * unit * dy).floor() as i32);
            if !view.covers(x, y, 1, 1) {
                return None;
            }
            let p = view.px(x, y);
            for c in 0..3 {
                sum[c] += f32::from(p[c]) / radii.len() as f32;
            }
        }
        Some(sum)
    };
    let mut channels: [Vec<f32>; 3] = Default::default();
    for i in 0..DIRECTIONS {
        let a = i as f64 * std::f64::consts::TAU / DIRECTIONS as f64;
        if let (Some(disc), Some(ground)) = (mean((a.cos(), a.sin()), &DISC), mean((a.cos(), a.sin()), &GROUND)) {
            for c in 0..3 {
                channels[c].push((disc[c] - 0.45 * ground[c]) / (0.55 * 0.65));
            }
        }
    }
    if channels[0].is_empty() {
        return 0.0;
    }
    let colour = channels.map(|mut v| {
        let middle = v.len() / 2;
        *v.select_nth_unstable_by(middle, f32::total_cmp).1
    });
    let (max, min) = (colour.iter().copied().fold(f32::MIN, f32::max), colour.iter().copied().fold(f32::MAX, f32::min));
    if max <= 1.0 { 0.0 } else { ((max - min) / max).clamp(0.0, 1.0) }
}

/// Grey minus its Gaussian blur (sigma 2.1 menu units, `unit` px each) over a frame rectangle,
/// row-major; `None` when the rectangle is outside the view.
fn high_pass(view: &FrameView, x0: i32, y0: i32, w: i32, h: i32, unit: f64) -> Option<Vec<f32>> {
    if !view.covers(x0, y0, w, h) {
        return None;
    }
    let sigma = (2.086 * unit) as f32;
    let reach = (3.0 * sigma).round() as i32;
    let kernel: Vec<f32> = {
        let k: Vec<f32> = (-reach..=reach).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
        let s: f32 = k.iter().sum();
        k.into_iter().map(|v| v / s).collect()
    };
    // Grey with a margin of `reach`, clamped to the view.
    let (pw, ph) = (w + 2 * reach, h + 2 * reach);
    let (vx0, vy0) = view.origin;
    let (vx1, vy1) = (vx0 + view.width as i32 - 1, vy0 + view.height as i32 - 1);
    let mut g = vec![0.0f32; (pw * ph) as usize];
    for y in 0..ph {
        for x in 0..pw {
            let fx = (x0 - reach + x).clamp(vx0, vx1);
            let fy = (y0 - reach + y).clamp(vy0, vy1);
            g[(y * pw + x) as usize] = view.luma(fx, fy);
        }
    }
    let mut tmp = vec![0.0f32; (pw * ph) as usize];
    for y in 0..ph {
        for x in reach..pw - reach {
            tmp[(y * pw + x) as usize] = (-reach..=reach).map(|k| g[(y * pw + x + k) as usize] * kernel[(k + reach) as usize]).sum();
        }
    }
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in reach..ph - reach {
        for x in reach..pw - reach {
            let blur: f32 = (-reach..=reach).map(|k| tmp[((y + k) * pw + x) as usize] * kernel[(k + reach) as usize]).sum();
            out.push(g[(y * pw + x) as usize] - blur);
        }
    }
    Some(out)
}

/// How well the name right of a row's icon matches the player's (best over a small window and,
/// at another menu size than it was learnt at, a little scale search).
fn name_score(view: &FrameView, center: (f64, f64), unit: f64, own: &OwnName) -> f32 {
    let ratio = (unit / own.unit) as f32;
    let factors: &[f32] = if (ratio - 1.0).abs() < 1e-3 { &[1.0] } else { &[0.985, 1.0, 1.015] };
    // The strip it was learnt from with some room round it.
    let room = |u: f64| (u * unit).round() as i32;
    let (x0, y0) = ((center.0 + (NAME_LEFT - 5.5) * unit).round() as i32, (center.1 - (NAME_HALF + 3.5) * unit).round() as i32);
    let mut best = -1.0f32;
    for &f in factors {
        let t = if (ratio * f - 1.0).abs() < 1e-3 { own.template.clone() } else { own.template.resized(ratio * f) };
        let (ww, wh) = (t.w as i32 + room(11.0), t.h as i32 + room(7.0));
        let Some(hp) = high_pass(view, x0, y0, ww, wh, unit) else { continue };
        let win = Gray { w: ww as usize, h: wh as usize, px: hp };
        for y in 0..=(wh as usize - t.h) {
            for x in 0..=(ww as usize - t.w) {
                best = best.max(win.ncc(&t, x, y));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::UiLayout;

    /// A row's occupant: health, or an empty seat.
    type Occupant = Option<f64>;

    /// An RGB frame of `layout`'s client with a seat menu drawn by the game's rules, over ground of
    /// one colour.
    fn frame(layout: UiLayout, place: &SeatMenuPlace, rows: &[(SeatKind, Occupant)], ground: [f64; 3]) -> Vec<u8> {
        let (w, h) = (layout.width as usize, layout.height as usize);
        let mut px: Vec<u8> = (0..w * h).flat_map(|_| ground.map(|v| v as u8)).collect();
        let mix = |a: [f64; 3], b: [f64; 3], t: f64| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
        for (row, &(kind, occupant)) in rows.iter().rev().enumerate() {
            let (cx, cy) = place.ring(row);
            let colour = match occupant {
                None => [138.0, 144.0, 153.0],
                Some(v) if v >= 0.5 => mix([226.0, 168.0, 74.0], [96.0, 200.0, 112.0], (v - 0.5) * 2.0),
                Some(v) => mix([214.0, 78.0, 68.0], [226.0, 168.0, 74.0], v * 2.0),
            };
            let track = mix(colour, [0.0; 3], if occupant.is_none() { 0.52 } else { 0.78 });
            let mask = &MASKS[SeatKind::ALL.iter().position(|&k| k == kind).expect("kind") * MASK_SIDE * MASK_SIDE..];
            let reach = (18.0 * place.unit) as i32;
            for y in cy as i32 - reach..=cy as i32 + reach {
                for x in cx as i32 - reach..=cx as i32 + reach {
                    let (ux, uy) = ((f64::from(x) + 0.5 - cx) / place.unit, (f64::from(y) + 0.5 - cy) / place.unit);
                    let r = ux.hypot(uy);
                    let i = (y as usize * w + x as usize) * 3;
                    let under = [0, 1, 2].map(|c| f64::from(px[i + c]));
                    let out = if (r - 16.0).abs() <= 1.0 {
                        let turn = ux.atan2(-uy).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU;
                        if occupant.is_some_and(|v| turn < v) { colour } else { track }
                    } else if r < 15.0 {
                        let disc = mix(under, colour.map(|v| v * 0.65), 0.55);
                        let m = |v: f64| ((v + SPAN / 2.0) * MASK_UNIT as f64) as usize;
                        let lit = if ux.abs() < 11.0 && uy.abs() < 11.0 { f64::from(mask[m(uy) * MASK_SIDE + m(ux)]) / 255.0 } else { 0.0 };
                        mix(disc, [255.0; 3], lit)
                    } else {
                        continue;
                    };
                    for c in 0..3 {
                        px[i + c] = out[c] as u8;
                    }
                }
            }
        }
        px
    }

    fn read(layout: UiLayout, data: &[u8]) -> Option<(SeatColumn, Vec<(SeatKind, bool)>)> {
        let view = FrameView::rgb(data, layout.width, layout.height);
        let menu = SeatReader::new().read(&view, &Placement::new((0, 0), layout), &SeatColumn::ALL)?;
        Some((menu.column, menu.rows.iter().map(|r| (r.kind, r.taken)).collect()))
    }

    const CONFIGS: [UiLayout; 7] = [
        UiLayout { width: 1280, height: 720, dpi: 96 },
        UiLayout { width: 1920, height: 1017, dpi: 96 },
        UiLayout { width: 1920, height: 1001, dpi: 120 },
        UiLayout::REFERENCE,
        UiLayout { width: 2560, height: 1600, dpi: 144 },
        UiLayout { width: 2880, height: 1800, dpi: 192 },
        UiLayout { width: 3840, height: 2160, dpi: 144 },
    ];

    /// Every icon at display configurations from small to large, in each column, over a passenger
    /// group and not.
    #[test]
    fn every_icon_is_told_at_every_size() {
        let rows: Vec<(SeatKind, Occupant)> = SeatKind::ALL.iter().enumerate().map(|(i, &k)| (k, (i % 2 == 0).then_some(1.0))).collect();
        let want: Vec<(SeatKind, bool)> = rows.iter().map(|&(k, o)| (k, o.is_some())).collect();
        for layout in CONFIGS {
            for column in SeatColumn::ALL {
                let place = layout.game().seat_menu(column);
                for p in [place, place.above_passengers()] {
                    let data = frame(layout, &p, &rows, [70.0, 90.0, 55.0]);
                    assert_eq!(read(layout, &data), Some((column, want.clone())), "{layout:?} {column:?}");
                }
            }
        }
    }

    /// Whatever is left of an occupant's health the seat is taken; an empty one is not, over
    /// coloured ground either.
    #[test]
    fn a_dying_occupant_still_takes_the_seat() {
        let rows = [(SeatKind::Driver, Some(0.0)), (SeatKind::Gunner, Some(0.02)), (SeatKind::Commander, Some(0.07)), (SeatKind::Loader, None), (SeatKind::Passenger, Some(0.5))];
        for layout in CONFIGS {
            for ground in [[70.0, 90.0, 55.0], [214.0, 160.0, 96.0], [245.0, 247.0, 250.0], [12.0, 14.0, 18.0], [190.0, 40.0, 30.0]] {
                let data = frame(layout, &layout.game().seat_menu(SeatColumn::BesideStatus), &rows, ground);
                let taken: Vec<bool> = read(layout, &data).expect("menu").1.iter().map(|r| r.1).collect();
                assert_eq!(taken, [true, true, true, false, true], "{layout:?} on {ground:?}");
            }
        }
    }

    /// A menu seen through a dimming overlay does not count.
    #[test]
    fn a_dimmed_menu_is_away() {
        let layout = UiLayout::REFERENCE;
        let rows = [(SeatKind::Driver, None), (SeatKind::Gunner, Some(1.0)), (SeatKind::Loader, None)];
        let mut data = frame(layout, &layout.game().seat_menu(SeatColumn::BesideStatus), &rows, [70.0, 90.0, 55.0]);
        assert_eq!(read(layout, &data).map(|m| m.1.len()), Some(3));
        data.iter_mut().for_each(|v| *v = (f32::from(*v) * 0.5) as u8);
        assert_eq!(read(layout, &data), None);
    }

    /// The driver's menu is found where the vehicle's movement has shifted it.
    #[test]
    fn a_swaying_menu_is_followed() {
        let rows = [(SeatKind::Driver, Some(1.0)), (SeatKind::Gunner, None), (SeatKind::Loader, None)];
        for layout in CONFIGS {
            let place = layout.game().seat_menu(SeatColumn::BesideGauges);
            let shifted = SeatMenuPlace { x: place.x + 9.0 * layout.d(), y: place.y - 7.0 * layout.d(), ..place };
            let data = frame(layout, &shifted, &rows, [70.0, 90.0, 55.0]);
            assert_eq!(read(layout, &data).map(|m| m.1.len()), Some(3), "{layout:?}");
        }
    }

    /// The whole picture drawn off its window's geometry: the menu is found with every row, and from
    /// then on at that place.
    #[test]
    fn a_displaced_menu_is_found_whole() {
        let rows = [(SeatKind::Driver, None), (SeatKind::Gunner, Some(1.0)), (SeatKind::Commander, None), (SeatKind::Loader, None)];
        for layout in CONFIGS {
            for (dx, dy) in [(0.0, 8.0), (1.0, 6.4), (-2.0, -11.0), (0.0, 10.0), (-8.0, 0.0)] {
                let place = layout.game().seat_menu(SeatColumn::BesideStatus);
                let data = frame(layout, &SeatMenuPlace { x: place.x + dx, y: place.y + dy, ..place }, &rows, [70.0, 90.0, 55.0]);
                let view = FrameView::rgb(&data, layout.width, layout.height);
                let (reader, placement) = (SeatReader::new(), Placement::new((0, 0), layout));
                for _ in 0..2 {
                    let menu = reader.read(&view, &placement, &SeatColumn::ALL).expect("menu");
                    assert_eq!((menu.column, menu.rows.len()), (SeatColumn::BesideStatus, 4), "{layout:?} off by ({dx}, {dy})");
                    let off = menu.rows[3].center.1 - place.ring(0).1 - dy;
                    assert!(off.abs() <= 1.5, "{layout:?} off by ({dx}, {dy}): the bottom row {off} px from there");
                }
            }
        }
    }

    /// A client reaching past the frame (the display configuration changing) reads nothing instead
    /// of indexing past the pixels.
    #[test]
    fn a_client_past_the_frame_reads_nothing() {
        let (w, h) = (640u32, 360u32);
        let data = vec![0u8; (w * h * 3) as usize];
        let view = FrameView::rgb(&data, w, h);
        let placement = Placement::new((0, 34), UiLayout { width: 1280, height: 1316, dpi: 96 });
        assert!(SeatReader::new().read(&view, &placement, &SeatColumn::ALL).is_none());
        let (x, y, rw, rh) = SeatReader::region(&placement, &SeatColumn::ALL, (w, h));
        assert!(x >= 0 && y >= 0 && x + rw <= w as i32 && y + rh <= h as i32);
    }
}
