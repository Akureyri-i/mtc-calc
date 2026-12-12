//! A cluster shell's bomblets: each puts down a yellow X of its own, a hundred and more of them
//! over a few seconds along the line of fire, overlapping, so they are read as the X colour that
//! turns up where and when they are due rather than as single Xs. The first Xs are the near ones;
//! the far ones come up to about 3.6 s later. Where they come down along the line of fire varies
//! from map to map, so only what the frames show is kept: the yellow's centre, how it spreads, and
//! when each part of it first showed.
//!
//! Each frame pixel counts once, when it first turns X colour in a view held still (same view,
//! zoom and position), for as long as any shell is due, so shells landing one after another share
//! the pixels instead of counting them again; a pixel already yellow before the bomblets are due is
//! something else on the map. A pixel first read after they are due cannot tell an X from a
//! yellow patch of the map that way: its yellow counts only once it is seen to fade as an X does
//! (in about 2 s).

use std::collections::HashMap;

use super::{MapTransform, MapView};
use crate::FrameView;

/// How far along the line of fire (m, either way from the predicted landing) bomblets are looked
/// for: on the zoomed big map they came down from about 470 m short to past the map's edge 480 m
/// beyond it.
const ALONG_M: f64 = 900.0;
/// How far beyond the bomblets' lateral half-width (m) an X's centre may lie.
const ACROSS_MARGIN_M: f64 = 30.0;
/// Yellow this long (ms) before the predicted landing still counts: the prediction's flight time
/// is off by a few tenths of a second.
const EARLY_MS: u64 = 800;
/// A pixel turning yellow belongs to the shot that landed last before it, give or take this (ms).
const SAME_TIME_MS: u64 = 300;
/// An X fades out in about 2 s: yellow still there this long (ms) after it was first read is part
/// of the map.
const STILL_THERE_MS: u64 = 2_500;
/// A pixel this near the edge of the view (px) may belong to an X partly out of view.
const EDGE_PX: f64 = 3.0;
/// Cells of the area tally (m), and of the record: finer while there are not too many of them.
const TALLY_CELL_M: f64 = 10.0;
const RECORD_CELL_M: [f64; 3] = [20.0, 40.0, 80.0];
const RECORD_CELLS_MAX: usize = 300;

/// A pixel of a fresh X: its colour (255, 217, 0) at half its opacity or more over a dark map. Each pixel is counted when it
/// first turns X colour, so a fading X need not be read.
pub fn fresh_x(p: [u8; 3]) -> bool {
    let (r, g, b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
    r >= 160 && g * 4 >= r * 3 && g * 20 <= r * 19 && b <= 70
}

/// A cluster shell on its way: when its bomblets are due, from where and where to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwarmSpec {
    /// The shot's key (its slot's lit time, ms).
    pub key: u64,
    /// The frames' clock (ms): when to start looking, the predicted landing, when to stop.
    pub from_ms: u64,
    pub lands_ms: u64,
    pub until_ms: u64,
    /// The gun (normalised map coordinates), the line of fire (degrees), the predicted landing's
    /// distance (m) and the bomblets' lateral half-width there (m).
    pub gun: (f64, f64),
    pub azimuth: f64,
    pub distance_m: f64,
    pub half_width_m: f64,
    /// The screen confirmed the shot (a press not yet confirmed may have fired nothing): yellow
    /// goes to confirmed shells before any other.
    pub confirmed: bool,
}

/// What the frames showed of one shot's bomblets.
#[derive(Clone, Debug, PartialEq)]
pub struct Swarm {
    pub key: u64,
    /// Yellow seen (m² of map: a pixel counts its own area on the view it was seen on).
    pub area_m2: f64,
    /// The yellow's centre from the predicted landing, along the line of fire (beyond positive)
    /// and across it (right positive), m.
    pub along_m: f64,
    pub across_m: f64,
    /// Its 5, 25, 50, 75 and 95 % points along, and 5, 50 and 95 % across (m; the X's own size is
    /// in them).
    pub along_q: [f64; 5],
    pub across_q: [f64; 3],
    /// When the first and the last of it showed, from the predicted landing (s).
    pub first_s: f64,
    pub last_s: f64,
    /// Where it showed, in cells `cell_m` wide: [along cell, across cell, when it first showed in
    /// tenths of a second from the predicted landing, area m²]; cell k spans k·cell_m to
    /// (k + 1)·cell_m.
    pub cell_m: f64,
    pub cells: Vec<[i32; 4]>,
    /// Frames read while it was due, the views they were on, the finest view's metres per pixel
    /// and the X's side on it (m).
    pub frames: u32,
    pub views: Vec<MapView>,
    pub m_per_px: f64,
    pub glyph_m: f64,
    /// Share of the area seen at the edge of the view (an X partly out of view).
    pub clipped: f64,
}

#[derive(Default)]
struct Tally {
    area: f64,
    sum_along: f64,
    sum_across: f64,
    edge_area: f64,
    /// 10 m cells: area and the first time (ms from the predicted landing) yellow showed in it.
    cells: HashMap<(i32, i32), (f64, i64)>,
    first_ms: Option<i64>,
    last_ms: Option<i64>,
    frames: u32,
    views: Vec<MapView>,
    finest: Option<(f64, f64)>,
}

impl Tally {
    fn add(&mut self, along: f64, across: f64, at_ms: i64, area: f64, edge: bool) {
        self.area += area;
        self.sum_along += along * area;
        self.sum_across += across * area;
        if edge {
            self.edge_area += area;
        }
        let cell = ((along / TALLY_CELL_M).floor() as i32, (across / TALLY_CELL_M).floor() as i32);
        let e = self.cells.entry(cell).or_insert((0.0, at_ms));
        e.0 += area;
        e.1 = e.1.min(at_ms);
        self.first_ms = Some(self.first_ms.map_or(at_ms, |f| f.min(at_ms)));
        self.last_ms = Some(self.last_ms.map_or(at_ms, |l| l.max(at_ms)));
    }
}

/// The q-quantiles of values weighted by area.
fn weighted_quantiles<const N: usize>(mut items: Vec<(f64, f64)>, qs: [f64; N]) -> [f64; N] {
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = items.iter().map(|i| i.1).sum();
    qs.map(|q| {
        let mut acc = 0.0;
        for &(v, w) in &items {
            acc += w;
            if acc >= q * total {
                return v;
            }
        }
        items.last().map_or(0.0, |i| i.0)
    })
}

impl Tally {
    fn swarm(&self, key: u64) -> Swarm {
        let cell_centre = |k: i32| (f64::from(k) + 0.5) * TALLY_CELL_M;
        let (along_q, across_q) = if self.area > 0.0 {
            (
                weighted_quantiles(self.cells.iter().map(|(&(a, _), &(w, _))| (cell_centre(a), w)).collect(), [0.05, 0.25, 0.5, 0.75, 0.95]),
                weighted_quantiles(self.cells.iter().map(|(&(_, c), &(w, _))| (cell_centre(c), w)).collect(), [0.05, 0.5, 0.95]),
            )
        } else {
            ([0.0; 5], [0.0; 3])
        };
        // The record's cells: as fine as their number allows.
        let mut cell_m = RECORD_CELL_M[RECORD_CELL_M.len() - 1];
        let mut cells = Vec::new();
        for size in RECORD_CELL_M {
            let k = (size / TALLY_CELL_M).round() as i32;
            let mut merged: HashMap<(i32, i32), (f64, i64)> = HashMap::new();
            for (&(a, c), &(w, t)) in &self.cells {
                let e = merged.entry((a.div_euclid(k), c.div_euclid(k))).or_insert((0.0, t));
                e.0 += w;
                e.1 = e.1.min(t);
            }
            if merged.len() <= RECORD_CELLS_MAX || size == RECORD_CELL_M[RECORD_CELL_M.len() - 1] {
                cell_m = size;
                cells = merged.into_iter().map(|((a, c), (w, t))| [a, c, (t as f64 / 100.0).round() as i32, w.round().max(1.0) as i32]).collect();
                break;
            }
        }
        cells.sort();
        let (m_per_px, glyph_m) = self.finest.unwrap_or((0.0, 0.0));
        Swarm {
            key,
            area_m2: self.area,
            along_m: if self.area > 0.0 { self.sum_along / self.area } else { 0.0 },
            across_m: if self.area > 0.0 { self.sum_across / self.area } else { 0.0 },
            along_q,
            across_q,
            first_s: self.first_ms.map_or(0.0, |t| t as f64 / 1000.0),
            last_s: self.last_ms.map_or(0.0, |t| t as f64 / 1000.0),
            cell_m,
            cells,
            frames: self.frames,
            views: self.views.clone(),
            m_per_px,
            glyph_m,
            clipped: if self.area > 0.0 { self.edge_area / self.area } else { 0.0 },
        }
    }
}

/// Pixel states in a view held still: not read yet in it...
const UNSEEN: u8 = 0;
/// ...not yellow (never, or since its X faded: a new X there counts again)...
const NOT_YELLOW: u8 = 1;
/// ...yellow before any bomblet was due there, or not when one was: part of the map...
const FOREIGN: u8 = 2;
/// ...an X counted, still showing...
const COUNTED: u8 = 3;
/// ...yellow when first read after bomblets were due: an X or the map.
const PENDING: u8 = 4;

/// One view held still: its pixels' states over the whole view, kept while bomblets are due so
/// that an X still showing never counts twice (one that faded and shows again is a new bomblet:
/// shells fired one after another at one spot land on each other's faded Xs).
struct Still {
    key: (MapView, [i64; 6]),
    rect: (i32, i32, i32, i32),
    flags: Vec<u8>,
    last_ms: u64,
    pending: HashMap<usize, Pending>,
    area: f64,
}

/// A pixel yellow when first read after bomblets were due: the shot it fell to, where (along and
/// across for that shot), whether at the view's edge, and when it was first read.
#[derive(Clone, Copy)]
struct Pending {
    key: u64,
    along: f64,
    across: f64,
    edge: bool,
    seen_ms: u64,
}

/// Along and across (m) of a frame pixel for one shot: linear in the frame coordinates.
#[derive(Clone, Copy)]
struct Axes {
    along: (f64, f64, f64),
    across: (f64, f64, f64),
    reach_along: f64,
    reach_across: f64,
}

impl Axes {
    fn of(spec: &SwarmSpec, t: &MapTransform, size_m: f64, glyph_half_m: f64) -> Self {
        let (fx, fy) = (spec.azimuth.to_radians().sin(), -spec.azimuth.to_radians().cos());
        let (rx, ry) = (-fy, fx);
        // Map metres from the gun of frame pixel (x, y): ((origin + (x − left)/s) − gun)·size.
        let s = t.scale();
        let k = size_m / s;
        let (bx, by) = ((t.origin.0 - spec.gun.0) * size_m - t.left * k, (t.origin.1 - spec.gun.1) * size_m - t.top * k);
        Self {
            along: (bx * fx + by * fy - spec.distance_m, k * fx, k * fy),
            across: (bx * rx + by * ry, k * rx, k * ry),
            reach_along: ALONG_M + glyph_half_m,
            reach_across: spec.half_width_m + ACROSS_MARGIN_M + glyph_half_m,
        }
    }

    fn at(&self, x: f64, y: f64) -> (f64, f64) {
        (self.along.0 + self.along.1 * x + self.along.2 * y, self.across.0 + self.across.1 * x + self.across.2 * y)
    }

    fn inside(&self, (along, across): (f64, f64)) -> bool {
        along.abs() <= self.reach_along && across.abs() <= self.reach_across
    }

    /// The frame box around the region looked in.
    fn frame_box(&self, spec: &SwarmSpec, t: &MapTransform, size_m: f64) -> (f64, f64, f64, f64) {
        let (fx, fy) = (spec.azimuth.to_radians().sin(), -spec.azimuth.to_radians().cos());
        let (rx, ry) = (-fy, fx);
        let mut b = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (sa, sc) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
            let along = spec.distance_m + sa * self.reach_along;
            let across = sc * self.reach_across;
            let u = spec.gun.0 + (along * fx + across * rx) / size_m;
            let v = spec.gun.1 + (along * fy + across * ry) / size_m;
            let (x, y) = t.to_frame(u, v);
            b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
        }
        b
    }
}

/// The cluster shells due to land, and their bomblets read off the map views as they come down.
#[derive(Default)]
pub struct SwarmWatch {
    shots: Vec<(SwarmSpec, Tally)>,
    still: Option<Still>,
    done: Vec<Swarm>,
    /// Keys whose time is up (the latest few), not watched again.
    finished: Vec<u64>,
}

/// How many finished keys are remembered.
const FINISHED_KEPT: usize = 64;

impl SwarmWatch {
    /// The cluster shells now on their way: new ones are watched; those already watched go on
    /// until their time is up.
    pub fn expect(&mut self, specs: &[SwarmSpec]) {
        for spec in specs {
            match self.shots.iter_mut().find(|(s, _)| s.key == spec.key) {
                // A press confirmed since: it keeps what it has read.
                Some((s, _)) => s.confirmed |= spec.confirmed,
                None if !self.finished.contains(&spec.key) => self.shots.push((*spec, Tally::default())),
                None => {}
            }
        }
    }

    /// Whether bomblets are due at `now_ms` (the views showing them are read often then).
    pub fn due(&self, now_ms: u64) -> bool {
        self.shots.iter().any(|(s, _)| (s.from_ms..=s.until_ms).contains(&now_ms))
    }

    /// The shells whose time is up by `now_ms`, with what was seen of them (nothing seen: an area
    /// of 0).
    pub fn tick(&mut self, now_ms: u64) {
        if !self.shots.iter().any(|(s, _)| now_ms > s.until_ms) {
            return;
        }
        let mut k = 0;
        while k < self.shots.len() {
            if now_ms > self.shots[k].0.until_ms {
                // Its pixels still pending (not faded) in the view held: not told from the map, left out.
                if let Some(still) = self.still.as_mut() {
                    let key = self.shots[k].0.key;
                    let mine: Vec<usize> = still.pending.iter().filter(|(_, p)| p.key == key).map(|(&i, _)| i).collect();
                    for i in mine {
                        still.pending.remove(&i);
                        still.flags[i] = FOREIGN;
                    }
                }
                let (spec, tally) = self.shots.remove(k);
                self.done.push(tally.swarm(spec.key));
                self.finished.push(spec.key);
                if self.finished.len() > FINISHED_KEPT {
                    self.finished.remove(0);
                }
            } else {
                k += 1;
            }
        }
    }

    /// What was seen of the shells whose time is up, since the last call.
    pub fn take_done(&mut self) -> Vec<Swarm> {
        std::mem::take(&mut self.done)
    }

    /// A view no longer read: its pending pixels (yellow when first read, not seen to fade) are
    /// not told from the map and are left out; those that faded have been counted already.
    fn settle(&mut self, still: Still) {
        drop(still);
    }

    /// Reads the frame at `now_ms`, a view of a map `size_m` wide through `t`, its X `x_side_px`
    /// across.
    pub fn observe(&mut self, now_ms: u64, frame: &FrameView, t: &MapTransform, size_m: f64, x_side_px: f64) {
        self.tick(now_ms);
        let active: Vec<usize> = (0..self.shots.len()).filter(|&k| (self.shots[k].0.from_ms..=self.shots[k].0.until_ms).contains(&now_ms)).collect();
        if active.is_empty() {
            if let Some(still) = self.still.take() {
                self.settle(still);
            }
            return;
        }
        let m_per_px = t.metres_per_px(size_m);
        let glyph_m = x_side_px * m_per_px;
        let axes: Vec<Axes> = active.iter().map(|&k| Axes::of(&self.shots[k].0, t, size_m, glyph_m / 2.0)).collect();
        // The box read: the regions' boxes within the view and the frame.
        let mut b = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (a, &k) in axes.iter().zip(&active) {
            let r = a.frame_box(&self.shots[k].0, t, size_m);
            b = (b.0.min(r.0), b.1.min(r.1), b.2.max(r.2), b.3.max(r.3));
        }
        // The view's own box within the frame (what the states cover), and the part of it read.
        let vx0 = t.left.max(f64::from(frame.origin.0)).floor() as i32;
        let vy0 = t.top.max(f64::from(frame.origin.1)).floor() as i32;
        let vx1 = (t.left + t.size).min(f64::from(frame.origin.0) + f64::from(frame.width)).ceil() as i32;
        let vy1 = (t.top + t.size).min(f64::from(frame.origin.1) + f64::from(frame.height)).ceil() as i32;
        let x0 = (b.0.floor() as i32).max(vx0);
        let y0 = (b.1.floor() as i32).max(vy0);
        let x1 = (b.2.ceil() as i32).min(vx1);
        let y1 = (b.3.ceil() as i32).min(vy1);
        for &k in &active {
            let tally = &mut self.shots[k].1;
            tally.frames += 1;
            if !tally.views.contains(&t.view) {
                tally.views.push(t.view);
            }
            if tally.finest.is_none_or(|(m, _)| m_per_px < m) {
                tally.finest = Some((m_per_px, glyph_m));
            }
        }
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let rect = (vx0, vy0, vx1 - vx0, vy1 - vy0);
        let q = |v: f64| (v * 1e6).round() as i64;
        let key = (t.view, [q(t.left), q(t.top), q(t.size), q(t.zoom), q(t.origin.0), q(t.origin.1)]);
        if self.still.as_ref().is_some_and(|s| s.key != key || s.rect != rect) {
            let old = self.still.take().expect("a view held");
            self.settle(old);
        }
        let still = self.still.get_or_insert_with(|| Still { key, rect, flags: vec![UNSEEN; (rect.2 * rect.3) as usize], last_ms: now_ms, pending: HashMap::new(), area: m_per_px * m_per_px });
        still.last_ms = now_ms;
        let area = still.area;
        let (left, top, right, bottom) = (t.left + EDGE_PX, t.top + EDGE_PX, t.left + t.size - EDGE_PX, t.top + t.size - EDGE_PX);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y - rect.1) * rect.2 + (x - rect.0)) as usize;
                let flag = still.flags[i];
                if flag == FOREIGN {
                    continue;
                }
                let yellow = fresh_x(frame.px(x, y));
                if flag == COUNTED {
                    if !yellow {
                        still.flags[i] = NOT_YELLOW;
                    }
                    continue;
                }
                if !yellow && flag != PENDING {
                    still.flags[i] = NOT_YELLOW;
                    continue;
                }
                if flag == PENDING {
                    if !yellow && let Some(p) = still.pending.remove(&i) {
                        // It faded as an X does: counted from when it was first read.
                        if let Some((spec, tally)) = self.shots.iter_mut().find(|(s, _)| s.key == p.key) {
                            tally.add(p.along, p.across, p.seen_ms as i64 - spec.lands_ms as i64, area, p.edge);
                        }
                        still.flags[i] = NOT_YELLOW;
                    }
                    continue;
                }
                // Turned yellow, or yellow when first read.
                let (cx, cy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                // The shot it falls to: of those whose region holds it and that are due, the one that
                // landed last before it.
                let mut owner: Option<(usize, (f64, f64))> = None;
                for (j, &k) in active.iter().enumerate() {
                    let spec = &self.shots[k].0;
                    let p = axes[j].at(cx, cy);
                    if !axes[j].inside(p) || now_ms + EARLY_MS < spec.lands_ms {
                        continue;
                    }
                    let better = match owner {
                        None => true,
                        Some((o, _)) => {
                            let other = &self.shots[active[o]].0;
                            let (landed, other_landed) = (spec.lands_ms <= now_ms + SAME_TIME_MS, other.lands_ms <= now_ms + SAME_TIME_MS);
                            if spec.confirmed != other.confirmed {
                                spec.confirmed
                            } else {
                                match (landed, other_landed) {
                                (true, false) => true,
                                (false, true) => false,
                                    (true, true) => spec.lands_ms > other.lands_ms,
                                    (false, false) => spec.lands_ms < other.lands_ms,
                                }
                            }
                        }
                    };
                    if better {
                        owner = Some((j, p));
                    }
                }
                let Some((j, (along, across))) = owner else {
                    still.flags[i] = FOREIGN;
                    continue;
                };
                let edge = cx < left || cy < top || cx > right || cy > bottom;
                let k = active[j];
                if flag == UNSEEN {
                    still.flags[i] = PENDING;
                    still.pending.insert(i, Pending { key: self.shots[k].0.key, along, across, edge, seen_ms: now_ms });
                } else {
                    let lands = self.shots[k].0.lands_ms as i64;
                    self.shots[k].1.add(along, across, now_ms as i64 - lands, area, edge);
                    still.flags[i] = COUNTED;
                }
            }
        }
        // Pending pixels still yellow this long after they were first read are the map's.
        let stale: Vec<usize> = still.pending.iter().filter(|(_, p)| now_ms.saturating_sub(p.seen_ms) >= STILL_THERE_MS).map(|(&i, _)| i).collect();
        for i in stale {
            still.pending.remove(&i);
            still.flags[i] = FOREIGN;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 400;
    const SIZE_M: f64 = 4000.0;

    /// A 400 px view showing a 4000 m map whole (10 m per px), gun at the left middle.
    fn view() -> MapTransform {
        MapTransform { view: MapView::Mini, left: 0.0, top: 0.0, size: 400.0, zoom: 1.0, origin: (0.0, 0.0) }
    }

    fn spec(key: u64, lands_ms: u64) -> SwarmSpec {
        // Firing east 2000 m from (500 m, 2000 m).
        SwarmSpec { key, from_ms: lands_ms - 1500, lands_ms, until_ms: lands_ms + 4500, gun: (0.125, 0.5), azimuth: 90.0, distance_m: 2000.0, half_width_m: 60.0, confirmed: true }
    }

    struct Picture(Vec<u8>);

    impl Picture {
        fn new() -> Self {
            Self(vec![60; (W * W * 3) as usize])
        }
        fn put(&mut self, x: i32, y: i32, c: [u8; 3]) {
            let i = ((y as u32 * W + x as u32) * 3) as usize;
            self.0[i..i + 3].copy_from_slice(&c);
        }
        /// A 3 px X colour square centred on map metres (east, south).
        fn x_at(&mut self, (e, s): (f64, f64), c: [u8; 3]) {
            let (x, y) = ((e / 10.0) as i32, (s / 10.0) as i32);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    self.put(x + dx, y + dy, c);
                }
            }
        }
        fn frame(&self) -> FrameView<'_> {
            FrameView::rgb(&self.0, W, W)
        }
    }

    const X: [u8; 3] = [210, 180, 5];
    const PATCH: [u8; 3] = [220, 190, 30];
    const GROUND: [u8; 3] = [60, 60, 60];

    #[test]
    fn the_colour_test_takes_a_fresh_x_and_not_an_objective_or_grass() {
        assert!(fresh_x(X));
        assert!(!fresh_x([240, 160, 20]), "amber objective");
        assert!(!fresh_x([150, 170, 60]), "bright grass");
        assert!(!fresh_x([135, 120, 40]), "half faded");
    }

    #[test]
    fn bomblets_coming_down_near_to_far_are_read_as_one_swarm() {
        let mut w = SwarmWatch::default();
        w.expect(&[spec(1, 10_000)]);
        let mut pic = Picture::new();
        // A yellow patch of the map in the region from the start: not a bomblet.
        pic.x_at((2600.0, 2050.0), PATCH);
        w.observe(9_000, &pic.frame(), &view(), SIZE_M, 3.0);
        // Near ones first, far ones later; 2500 m out (500 m from the gun) is the predicted landing.
        pic.x_at((2400.0, 2000.0), X);
        w.observe(10_000, &pic.frame(), &view(), SIZE_M, 3.0);
        pic.x_at((2500.0, 2030.0), X);
        w.observe(10_500, &pic.frame(), &view(), SIZE_M, 3.0);
        pic.x_at((2700.0, 1970.0), X);
        w.observe(11_500, &pic.frame(), &view(), SIZE_M, 3.0);
        w.observe(16_000, &pic.frame(), &view(), SIZE_M, 3.0);
        let done = w.take_done();
        assert_eq!(done.len(), 1);
        let s = &done[0];
        // Three 3×3 squares of 100 m² pixels.
        assert!((s.area_m2 - 2700.0).abs() < 1e-6, "{}", s.area_m2);
        // Centre: mean of −100, 0, +200 m along (pixel centres +5 m), 0, +30, −30 m across... right of
        // east is south: across = +south.
        assert!((s.along_m - (100.0 / 3.0 + 5.0)).abs() < 1.0, "{}", s.along_m);
        assert!((s.across_m - 5.0).abs() < 1.0, "{}", s.across_m);
        assert_eq!((s.first_s, s.last_s), (0.0, 1.5));
        assert_eq!(s.frames, 4);
        assert!(s.clipped == 0.0);
    }

    #[test]
    fn a_view_opened_after_the_landing_counts_what_fades_and_not_what_stays() {
        let mut w = SwarmWatch::default();
        w.expect(&[spec(1, 10_000)]);
        let mut pic = Picture::new();
        pic.x_at((2600.0, 2050.0), PATCH);
        pic.x_at((2450.0, 2000.0), X);
        // First seen 0.5 s after the landing: both yellow.
        w.observe(10_500, &pic.frame(), &view(), SIZE_M, 3.0);
        // The X fades; the patch stays; a later bomblet comes down.
        pic.x_at((2450.0, 2000.0), GROUND);
        pic.x_at((2550.0, 2000.0), X);
        w.observe(12_000, &pic.frame(), &view(), SIZE_M, 3.0);
        w.observe(13_500, &pic.frame(), &view(), SIZE_M, 3.0);
        w.observe(16_000, &pic.frame(), &view(), SIZE_M, 3.0);
        let s = &w.take_done()[0];
        assert!((s.area_m2 - 1800.0).abs() < 1e-6, "{}", s.area_m2);
        assert!((s.along_m - 5.0).abs() < 1.0, "{}", s.along_m);
        assert_eq!((s.first_s, s.last_s), (0.5, 2.0));
    }

    #[test]
    fn two_shells_due_together_share_the_yellow_by_landing_time() {
        let mut w = SwarmWatch::default();
        w.expect(&[spec(1, 10_000), spec(2, 12_000)]);
        let mut pic = Picture::new();
        w.observe(9_000, &pic.frame(), &view(), SIZE_M, 3.0);
        pic.x_at((2400.0, 2000.0), X);
        w.observe(10_100, &pic.frame(), &view(), SIZE_M, 3.0);
        pic.x_at((2600.0, 2000.0), X);
        w.observe(12_100, &pic.frame(), &view(), SIZE_M, 3.0);
        w.observe(18_000, &pic.frame(), &view(), SIZE_M, 3.0);
        let mut done = w.take_done();
        done.sort_by_key(|s| s.key);
        assert!((done[0].along_m + 95.0).abs() < 1.0, "{}", done[0].along_m);
        assert!((done[1].along_m - 105.0).abs() < 1.0, "{}", done[1].along_m);
    }

    #[test]
    fn an_x_still_showing_when_one_shell_is_done_does_not_count_again_for_the_next() {
        let mut w = SwarmWatch::default();
        w.expect(&[spec(1, 10_000), spec(2, 13_000)]);
        let mut pic = Picture::new();
        w.observe(9_000, &pic.frame(), &view(), SIZE_M, 3.0);
        pic.x_at((2400.0, 2000.0), X);
        w.observe(10_100, &pic.frame(), &view(), SIZE_M, 3.0);
        pic.x_at((2600.0, 2000.0), X);
        w.observe(13_100, &pic.frame(), &view(), SIZE_M, 3.0);
        // The first shell's time is up while both Xs still show.
        w.observe(14_600, &pic.frame(), &view(), SIZE_M, 3.0);
        w.observe(15_600, &pic.frame(), &view(), SIZE_M, 3.0);
        w.observe(18_000, &pic.frame(), &view(), SIZE_M, 3.0);
        let mut done = w.take_done();
        done.sort_by_key(|s| s.key);
        assert!((done[0].area_m2 - 900.0).abs() < 1e-6, "{}", done[0].area_m2);
        assert!((done[1].area_m2 - 900.0).abs() < 1e-6, "{}", done[1].area_m2);
        assert!((done[1].along_m - 105.0).abs() < 1.0, "{}", done[1].along_m);
    }

    #[test]
    fn shells_fired_one_after_another_at_one_spot_each_count_their_bomblets() {
        let mut w = SwarmWatch::default();
        w.expect(&[spec(1, 10_000), spec(2, 13_400)]);
        let mut pic = Picture::new();
        w.observe(9_000, &pic.frame(), &view(), SIZE_M, 3.0);
        pic.x_at((2500.0, 2000.0), X);
        w.observe(10_100, &pic.frame(), &view(), SIZE_M, 3.0);
        // The first shell's X fades; the second one's comes down on the same spot.
        pic.x_at((2500.0, 2000.0), GROUND);
        w.observe(12_200, &pic.frame(), &view(), SIZE_M, 3.0);
        pic.x_at((2500.0, 2000.0), X);
        w.observe(13_500, &pic.frame(), &view(), SIZE_M, 3.0);
        w.observe(14_500, &pic.frame(), &view(), SIZE_M, 3.0);
        w.observe(18_000, &pic.frame(), &view(), SIZE_M, 3.0);
        let mut done = w.take_done();
        done.sort_by_key(|s| s.key);
        assert!((done[0].area_m2 - 900.0).abs() < 1e-6, "{}", done[0].area_m2);
        assert!((done[1].area_m2 - 900.0).abs() < 1e-6, "{}", done[1].area_m2);
        assert_eq!(done[1].first_s, 0.1);
    }

    #[test]
    fn a_press_not_confirmed_does_not_take_a_confirmed_shells_bomblets() {
        let mut w = SwarmWatch::default();
        // The press landed later, so by time alone it would take the yellow.
        w.expect(&[spec(1, 10_000), SwarmSpec { confirmed: false, ..spec(2, 10_200) }]);
        let mut pic = Picture::new();
        w.observe(9_000, &pic.frame(), &view(), SIZE_M, 3.0);
        pic.x_at((2500.0, 2000.0), X);
        w.observe(10_400, &pic.frame(), &view(), SIZE_M, 3.0);
        w.observe(16_000, &pic.frame(), &view(), SIZE_M, 3.0);
        let mut done = w.take_done();
        done.sort_by_key(|s| s.key);
        assert!((done[0].area_m2 - 900.0).abs() < 1e-6, "{}", done[0].area_m2);
        assert_eq!(done[1].area_m2, 0.0);
    }

    #[test]
    fn nothing_seen_is_still_reported_when_the_time_is_up() {
        let mut w = SwarmWatch::default();
        w.expect(&[spec(1, 10_000)]);
        w.tick(20_000);
        let done = w.take_done();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].area_m2, 0.0);
        assert!(done[0].cells.is_empty());
    }
}
