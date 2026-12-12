//! A line of fire over a map of ours: from the gun straight at what it fires at, seen from above.
//! Along it, distances are metres from the gun and heights metres above the gun's floor, as the
//! ballistics have them. It says where a shell's path ends, what it may meet before that, and what
//! stands on the line.

use crate::METRES_PER_STUD;
use crate::hits::{extent, stops};
use crate::world::{Model, Part, ThingKind, World};

/// The ground is looked at this often (m) along a path: a little under the spacing of its finest
/// points (2 studs).
const LOOK_M: f64 = 0.7;
/// A stretch of the path is tried from a little before its start (m), so that nothing slips between
/// two stretches.
const OVERLAP_M: f64 = 0.02;

/// A line of fire.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    pub world: &'a World,
    /// The gun's normalised map position.
    gun: (f64, f64),
    /// Normalised map coordinates a metre along the line.
    way: (f64, f64),
    /// The height (m) distances up and down are counted from: the floor under the gun.
    pub base_m: f64,
}

/// Where a path meets something.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    /// Metres from the gun, and above its floor.
    pub x_m: f64,
    pub y_m: f64,
    /// Which stretch of the path and how far along it: the point's index before it plus a share.
    pub step: f64,
    /// What was met: an object, or the ground.
    pub object: Option<u32>,
}

impl World {
    /// The line of fire from `gun` (normalised map position) at `azimuth` (0° up the map, 90° to its
    /// right) on a map `size_m` across.
    pub fn line(&self, gun: (f64, f64), azimuth: f64, size_m: f64) -> Line<'_> {
        let (sin, cos) = azimuth.to_radians().sin_cos();
        Line { world: self, gun, way: (sin / size_m, -cos / size_m), base_m: self.floor_m(gun.0, gun.1).unwrap_or(0.0) }
    }

    /// The model of an object.
    pub fn model(&self, object: u32) -> &Model {
        &self.obstacles.models[usize::from(self.obstacles.objects[object as usize])]
    }

    /// The height (m) a vehicle at normalised map position (`u`, `v`) stands at: a road, or anything
    /// else that cannot be destroyed no more than `FLOOR_M` over the ground (a base's paving), else
    /// the ground.
    pub fn floor_m(&self, u: f64, v: f64) -> Option<f64> {
        let Some(ground) = self.ground_m(u, v) else { return self.surface_m(u, v) };
        let top = ground + FLOOR_M;
        let road = |m: &Model| m.kind == ThingKind::Road;
        let sky = self.obstacles.top() * METRES_PER_STUD + 1.0;
        let on_road = self.meets((u, v, sky), (u, v, ground), road).map(|m| sky + (ground - sky) * m.at);
        let paving = self.meets((u, v, top), (u, v, ground), stops).map(|m| top + (ground - top) * m.at);
        Some(on_road.or(paving).unwrap_or(ground))
    }
}

/// Something standing this little over the ground (m) is a floor a vehicle drives on.
const FLOOR_M: f64 = 1.5;

impl Line<'_> {
    /// The normalised map position `x` m along the line.
    pub fn at(&self, x: f64) -> (f64, f64) {
        (self.gun.0 + self.way.0 * x, self.gun.1 + self.way.1 * x)
    }

    /// How far along the line leaves the square the map shows.
    pub fn leaves_m(&self) -> f64 {
        let out = |at: f64, way: f64| match way {
            w if w > 0.0 => (1.0 - at) / w,
            w if w < 0.0 => -at / w,
            _ => f64::INFINITY,
        };
        out(self.gun.0, self.way.0).min(out(self.gun.1, self.way.1))
    }

    /// The ground `x` m along, above the gun's floor; infinitely low where the map has none.
    pub fn ground(&self, x: f64) -> f64 {
        let (u, v) = self.at(x);
        self.world.ground_m(u, v).map_or(f64::NEG_INFINITY, |h| h - self.base_m)
    }

    fn point(&self, x: f64, y: f64) -> crate::hits::Point {
        let (u, v) = self.at(x);
        (u, v, y + self.base_m)
    }

    /// Where a path (points in the line's plane, m from the gun and above its floor) ends: on the
    /// ground, not before `ground_from` m, or on something that cannot be destroyed, not before
    /// `things_from` m. `under` m lower counts as clear of the ground. A path that begins under the
    /// ground (the gun's place is known to a few metres, and its muzzle may be in a slope there) ends
    /// on it once it has come out, as the game's does. `None` when it meets neither.
    pub fn stop(&self, path: &[(f64, f64)], ground_from: f64, things_from: f64, under: f64) -> Option<Contact> {
        let &(x, y) = path.first()?;
        // The last look at the ground: distance, height over it; and whether it has been over it.
        let mut last = (x, y - (self.ground(x) - under));
        let mut out = last.1 >= 0.0;
        let highest = self.world.highest_ground_m() - self.base_m - under;
        for (i, w) in path.windows(2).enumerate() {
            let ((x0, y0), (x1, y1)) = (w[0], w[1]);
            let thing = (x1 >= things_from).then(|| self.enters(w[0], w[1], things_from, stops)).flatten();
            let looks = ((x1 - x0).abs() / LOOK_M).ceil().max(1.0);
            let mut ground = None;
            // Over the highest ground there is nothing to look at but where the stretch ends.
            let first = if y0.min(y1) > highest { looks as u32 } else { 1 };
            for j in first..=looks as u32 {
                let k = f64::from(j) / looks;
                let x = x0 + (x1 - x0) * k;
                let over = y0 + (y1 - y0) * k - (self.ground(x) - under);
                out |= over >= 0.0;
                if over < 0.0 && out && x >= ground_from {
                    // Between the last look and this one; here where it went in before it counted, or
                    // where the last look saw no ground.
                    let share = if last.1 >= 0.0 && last.1.is_finite() { last.1 / (last.1 - over) } else { 1.0 };
                    let x = last.0 + (x - last.0) * share;
                    ground = Some(if x1 == x0 { k } else { ((x - x0) / (x1 - x0)).clamp(0.0, 1.0) });
                    break;
                }
                last = (x, over);
            }
            let first = match (thing, ground) {
                (Some((t, object)), Some(g)) if t <= g => Some((t, Some(object))),
                (_, Some(g)) => Some((g, None)),
                (thing, None) => thing.map(|(t, object)| (t, Some(object))),
            };
            if let Some((t, object)) = first {
                return Some(Contact { x_m: x0 + (x1 - x0) * t, y_m: y0 + (y1 - y0) * t, step: i as f64 + t, object });
            }
        }
        None
    }

    /// The first object between two points of the path that counts, not before `from` m along, and
    /// how far between them.
    fn enters(&self, a: (f64, f64), b: (f64, f64), from: f64, counts: impl Fn(&Model) -> bool) -> Option<(f64, u32)> {
        let (cut, a) = if a.0 < from {
            if b.0 < from || b.0 <= a.0 {
                return None;
            }
            let c = (from - a.0) / (b.0 - a.0);
            (c, (from, a.1 + (b.1 - a.1) * c))
        } else {
            (0.0, a)
        };
        let length = (b.0 - a.0).hypot(b.1 - a.1);
        if length <= 0.0 {
            return None;
        }
        let back = if cut == 0.0 { OVERLAP_M / length } else { 0.0 };
        let start = (a.0 - (b.0 - a.0) * back, a.1 - (b.1 - a.1) * back);
        let met = self.world.meets(self.point(start.0, start.1), self.point(b.0, b.1), counts)?;
        let t = (met.at * (1.0 + back) - back).max(0.0);
        let share = cut + t * (1.0 - cut);
        (a.0 + (b.0 - a.0) * t >= from).then_some((share, met.object))
    }

    /// The objects that count (the destructible ones, say) the path goes into before point `until`
    /// of it (`Contact::step`), each where it first does, not before `from` m along.
    pub fn through(&self, path: &[(f64, f64)], from: f64, until: f64, counts: impl Fn(&Model) -> bool) -> Vec<Contact> {
        let mut met: Vec<Contact> = Vec::new();
        for (i, w) in path.windows(2).enumerate().take_while(|(i, _)| (*i as f64) < until) {
            if w[1].0 < from {
                continue;
            }
            // Again from just past each, since a stretch may go through several.
            let mut a = w[0];
            let mut done = 0.0;
            while let Some((t, object)) = self.enters(a, w[1], from, &counts) {
                let share = done + t * (1.0 - done);
                let at = (w[0].0 + (w[1].0 - w[0].0) * share, w[0].1 + (w[1].1 - w[0].1) * share);
                let step = i as f64 + share;
                if step < until && !met.iter().any(|m| m.object == Some(object)) {
                    met.push(Contact { x_m: at.0, y_m: at.1, step, object: Some(object) });
                }
                let length = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
                done = share + 2.0 * OVERLAP_M / length;
                if done >= 1.0 {
                    break;
                }
                a = (w[0].0 + (w[1].0 - w[0].0) * done, w[0].1 + (w[1].1 - w[0].1) * done);
            }
        }
        met
    }

    /// The destructible things whose collision box, seen from above, is within `reach(x)` m of the
    /// line where they stand, `x` m along, from `from` to `to` m, in their order along it.
    pub fn beside(&self, from: f64, to: f64, reach: impl Fn(f64) -> f64) -> Vec<Beside> {
        let mut found: Vec<Beside> = Vec::new();
        self.each_part(from, to, reach(from).max(reach(to)), |m| m.destructible, |part| {
            let (gap, run, across) = self.cut(part);
            if !run.0.is_finite() || !run.1.is_finite() || run.0 > run.1 {
                return;
            }
            let along = (run.0 + run.1) / 2.0;
            if gap > reach(along) || along < from || along > to {
                return;
            }
            let tall = f64::from(extent(part)[1]) * METRES_PER_STUD;
            let middle = f64::from(part.centre[1]) * METRES_PER_STUD - self.base_m;
            let one = Beside { object: part.object, along, across, gap, run, foot: middle - tall, top: middle + tall };
            // A thing of several parts (a wreck) as one.
            match found.iter_mut().find(|b| b.object == one.object) {
                Some(b) => {
                    if one.gap < b.gap {
                        (b.gap, b.across) = (one.gap, one.across);
                    }
                    b.run = (b.run.0.min(one.run.0), b.run.1.max(one.run.1));
                    (b.foot, b.top) = (b.foot.min(one.foot), b.top.max(one.top));
                    b.along = (b.run.0 + b.run.1) / 2.0;
                }
                None => found.push(one),
            }
        });
        found.sort_by(|a, b| a.along.total_cmp(&b.along));
        found
    }

    /// What the line cuts that cannot be destroyed and stands on the ground (a house, a trench's
    /// wall, a truck; not roads and floors), object by object: its outline from above along the
    /// line, every `SECTION_M`.
    pub fn sections(&self, from: f64, to: f64) -> Vec<Section> {
        let standing = |m: &Model| stops(m) && !matches!(m.kind, ThingKind::Road | ThingKind::Plant);
        // The stretches with anything to cut.
        let mut spans: Vec<(f64, f64)> = Vec::new();
        self.each_part(from, to, 0.0, standing, |part| {
            let (gap, run, _) = self.cut(part);
            if gap <= 0.0 && run.0.is_finite() && run.1.is_finite() && run.0 <= run.1 {
                spans.push((run.0.max(from), run.1.min(to)));
            }
        });
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let sky = self.world.obstacles.top() * METRES_PER_STUD + 1.0;
        let mut sections: Vec<Section> = Vec::new();
        let mut next = f64::NEG_INFINITY;
        for (a, b) in spans {
            let mut k = (a.max(next) / SECTION_M).ceil();
            while k * SECTION_M <= b {
                let x = k * SECTION_M;
                let ground = self.ground(x);
                let (u, v) = self.at(x);
                let low = if ground.is_finite() { ground + self.base_m } else { self.base_m - 100.0 };
                if let Some(m) = self.world.meets((u, v, sky), (u, v, low), standing) {
                    let top = sky + (low - sky) * m.at - self.base_m;
                    let floor = if ground.is_finite() { ground } else { 0.0 };
                    if top - floor >= STANDS_M {
                        match sections.last_mut().filter(|s| s.object == m.object && x - s.tops.last().expect("a point").0 < 2.5 * SECTION_M) {
                            Some(s) => s.tops.push((x, top)),
                            None => sections.push(Section { object: m.object, tops: vec![(x, top)] }),
                        }
                    }
                }
                k += 1.0;
                next = k * SECTION_M;
            }
        }
        sections
    }

    /// Calls `each` with every part that counts and may come within `reach` m of the line between
    /// `from` and `to` m along it.
    fn each_part(&self, from: f64, to: f64, reach: f64, counts: impl Fn(&Model) -> bool, mut each: impl FnMut(&Part)) {
        let obstacles = &self.world.obstacles;
        let mut seen = std::collections::HashSet::new();
        // Cell by cell along the line.
        let stride = 8.0;
        let pad = (reach / METRES_PER_STUD) as f32 + 1.0;
        let mut x = from;
        while x < to {
            let studs = |x: f64| {
                let (u, v) = self.at(x);
                let (x, z) = self.world.at(u, v);
                (x as f32, z as f32)
            };
            let ((ax, az), (bx, bz)) = (studs(x), studs((x + stride).min(to)));
            for i in obstacles.grid.near(ax.min(bx) - pad, ax.max(bx) + pad, az.min(bz) - pad, az.max(bz) + pad, f32::NEG_INFINITY, f32::INFINITY) {
                let part = &obstacles.parts[i as usize];
                if counts(obstacles.model(part)) && seen.insert(i) {
                    each(part);
                }
            }
            x += stride;
        }
    }

    /// Where the line meets the part's box seen from above: how far the box is from the line (0 when
    /// the line crosses it), the stretch of the line inside it (for one beside the line, that of the
    /// parallel through its middle), and how far to the right of the line its middle is.
    fn cut(&self, part: &Part) -> (f64, (f64, f64), f64) {
        let scale = self.world.frame.size;
        let length = self.way.0.hypot(self.way.1);
        let ahead = (self.way.0 / length, self.way.1 / length);
        let (gx, gz) = self.world.at(self.gun.0, self.gun.1);
        // Metres of the line a stud.
        let metre = 1.0 / (length * scale);
        let place = |x: f64, z: f64| {
            let (dx, dz) = (x - gx, z - gz);
            ((dx * ahead.0 + dz * ahead.1) * metre, (dz * ahead.0 - dx * ahead.1) * metre)
        };
        // The box's outline: its corners for an upright one, else the rectangle around them.
        let [hx, hy, hz] = part.half.map(f64::from);
        let axis = |b: usize| (f64::from(part.rotation[0][b]), f64::from(part.rotation[2][b]));
        let (a, up, c) = (axis(0), axis(1), axis(2));
        let (cx, cz) = (f64::from(part.centre[0]), f64::from(part.centre[2]));
        let corners: Vec<(f64, f64)> = if up.0.hypot(up.1) < 0.05 {
            [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().map(|(i, k)| place(cx + i * hx * a.0 + k * hz * c.0, cz + i * hx * a.1 + k * hz * c.1)).collect()
        } else {
            let all: Vec<(f64, f64)> = (0..8)
                .map(|n| {
                    let sign = |bit: u32| if n & bit == 0 { -1.0 } else { 1.0 };
                    let (i, j, k) = (sign(1) * hx, sign(2) * hy, sign(4) * hz);
                    place(cx + i * a.0 + j * up.0 + k * c.0, cz + i * a.1 + j * up.1 + k * c.1)
                })
                .collect();
            let edge = |f: fn(f64, f64) -> f64, from: f64| all.iter().fold((from, from), |m, p| (f(m.0, p.0), f(m.1, p.1)));
            let (low, high) = (edge(f64::min, f64::INFINITY), edge(f64::max, f64::NEG_INFINITY));
            vec![low, (high.0, low.1), high, (low.0, high.1)]
        };
        let middle = place(cx, cz).1;
        let (low, high) = corners.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |m, c| (m.0.min(c.1), m.1.max(c.1)));
        let gap = if low <= 0.0 && high >= 0.0 { 0.0 } else { low.abs().min(high.abs()) };
        let level = if gap == 0.0 { 0.0 } else { middle };
        let mut run = (f64::INFINITY, f64::NEG_INFINITY);
        for k in 0..4 {
            let ((x0, y0), (x1, y1)) = (corners[k], corners[(k + 1) % 4]);
            if y0 != y1 && (y0 - level) * (y1 - level) <= 0.0 {
                let x = x0 + (x1 - x0) * (level - y0) / (y1 - y0);
                run = (run.0.min(x), run.1.max(x));
            }
        }
        (gap, run, middle)
    }
}

/// The outline of what the line cuts is taken this often (m).
const SECTION_M: f64 = 0.25;
/// Lower than this over the ground (m), a thing is a floor, not something standing on it.
const STANDS_M: f64 = 0.5;

/// A destructible thing on the line or close beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beside {
    pub object: u32,
    /// Where it stands, metres from the gun, and how far to the right of the line its middle is.
    pub along: f64,
    pub across: f64,
    /// How far its box is from the line, 0 when the line crosses it.
    pub gap: f64,
    /// The stretch of the line inside its box.
    pub run: (f64, f64),
    /// Its collision box's foot and top, metres above the gun's floor.
    pub foot: f64,
    pub top: f64,
}

/// What the line cuts of one thing that cannot be destroyed.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub object: u32,
    /// Its outline from above: metres from the gun, and above its floor.
    pub tops: Vec<(f64, f64)>,
}
