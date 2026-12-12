//! What a shell meets: the first part on a stretch of its path, the surface something falling comes
//! down on. The parts are filed by the cells of a grid seen from above, so a stretch is tried against
//! the few beside it.
//!
//! Map positions are normalised, heights metres, as `World` gives the ground's.

use crate::METRES_PER_STUD;
use crate::world::{Form, Model, Obstacles, Part, Shape, ThingKind, World};

/// Side of the grid's cells (studs): about as long as a shell's step between two looks.
const CELL: f32 = 32.0;

/// The parts by the cells they reach into, seen from above.
#[derive(Clone, Debug, Default)]
pub(crate) struct Grid {
    x0: f32,
    z0: f32,
    across: usize,
    down: usize,
    /// Where each cell's parts begin in `parts`, and one past the last cell's.
    starts: Vec<u32>,
    parts: Vec<u32>,
    /// Each part's lowest and highest point.
    heights: Vec<(f32, f32)>,
}

/// Half the part's extent along each of the world's axes.
pub(crate) fn extent(part: &Part) -> [f32; 3] {
    [0, 1, 2].map(|a| (0..3).map(|b| part.rotation[a][b].abs() * part.half[b]).sum())
}

impl Grid {
    pub(crate) fn of(parts: &[Part]) -> Self {
        let bounds: Vec<([f32; 3], [f32; 3])> = parts.iter().map(|p| (p.centre, extent(p))).collect();
        let low = |a: usize| bounds.iter().map(|(c, e)| c[a] - e[a]).fold(f32::INFINITY, f32::min);
        let high = |a: usize| bounds.iter().map(|(c, e)| c[a] + e[a]).fold(f32::NEG_INFINITY, f32::max);
        if parts.is_empty() {
            return Self::default();
        }
        let (x0, z0) = (low(0), low(2));
        let cells = |from: f32, to: f32| ((to - from) / CELL) as usize + 1;
        let (across, down) = (cells(x0, high(0)), cells(z0, high(2)));
        let mut grid = Self { x0, z0, across, down, starts: vec![0; across * down + 1], parts: Vec::new(), heights: bounds.iter().map(|(c, e)| (c[1] - e[1], c[1] + e[1])).collect() };
        // Counted, then filed.
        for (c, e) in &bounds {
            grid.cells(c[0] - e[0], c[0] + e[0], c[2] - e[2], c[2] + e[2]).for_each(|k| grid.starts[k + 1] += 1);
        }
        for k in 1..grid.starts.len() {
            grid.starts[k] += grid.starts[k - 1];
        }
        let mut next = grid.starts.clone();
        grid.parts = vec![0; *grid.starts.last().expect("a cell") as usize];
        for (i, (c, e)) in bounds.iter().enumerate() {
            for k in grid.cells(c[0] - e[0], c[0] + e[0], c[2] - e[2], c[2] + e[2]) {
                grid.parts[next[k] as usize] = i as u32;
                next[k] += 1;
            }
        }
        grid
    }

    /// The cells between two places, seen from above.
    fn cells(&self, x0: f32, x1: f32, z0: f32, z1: f32) -> impl Iterator<Item = usize> + use<> {
        let span = |from: f32, to: f32, first: f32, n: usize| {
            if n == 0 || !from.is_finite() || !to.is_finite() {
                return 0..0;
            }
            let at = |t: f32| ((t - first) / CELL).floor();
            let (a, b) = (at(from).max(0.0), at(to).min(n as f32 - 1.0));
            if b < a { 0..0 } else { a as usize..b as usize + 1 }
        };
        let (columns, across) = (span(x0, x1, self.x0, self.across), self.across);
        span(z0, z1, self.z0, self.down).flat_map(move |j| columns.clone().map(move |i| j * across + i))
    }

    /// The parts reaching into the cells between two places and the heights between `low` and
    /// `high`; a part in several of the cells comes once for each.
    pub(crate) fn near(&self, x0: f32, x1: f32, z0: f32, z1: f32, low: f32, high: f32) -> impl Iterator<Item = u32> + '_ {
        self.cells(x0, x1, z0, z1)
            .flat_map(|k| &self.parts[self.starts[k] as usize..self.starts[k + 1] as usize])
            .copied()
            .filter(move |&i| self.heights[i as usize].0 <= high && self.heights[i as usize].1 >= low)
    }
}

/// The part of the line `from` + t `way` (0 ≤ t ≤ 1) inside the box between two corners: where it
/// goes in and out.
fn through(from: [f64; 3], way: [f64; 3], low: [f64; 3], high: [f64; 3]) -> Option<(f64, f64)> {
    if !from.iter().chain(&way).all(|v| v.is_finite()) {
        return None;
    }
    let (mut into, mut out) = (f64::NEG_INFINITY, f64::INFINITY);
    for a in 0..3 {
        if way[a].abs() < 1e-12 {
            if from[a] < low[a] || from[a] > high[a] {
                return None;
            }
            continue;
        }
        let (s, t) = ((low[a] - from[a]) / way[a], (high[a] - from[a]) / way[a]);
        into = into.max(s.min(t));
        out = out.min(s.max(t));
    }
    (into <= out && out >= 0.0 && into <= 1.0).then_some((into, out))
}

/// Where the line `from` + t `way` (world studs) first goes into the part, 0 ≤ t ≤ 1; not when it
/// begins inside.
pub(crate) fn enters(part: &Part, shapes: &[Shape], from: [f64; 3], way: [f64; 3]) -> Option<f64> {
    // In the part's own axes.
    let own = |v: [f64; 3]| [0, 1, 2].map(|b| (0..3).map(|a| f64::from(part.rotation[a][b]) * v[a]).sum::<f64>());
    let from = own([0, 1, 2].map(|a| from[a] - f64::from(part.centre[a])));
    let way = own(way);
    let half = part.half.map(f64::from);
    let (into, out) = through(from, way, half.map(|h| -h), half)?;
    let first = |t: f64| (0.0..=1.0).contains(&t).then_some(t);
    match part.form {
        Form::Box => first(into),
        // The box's half under the slope from its top edge at +z down to its bottom edge at -z.
        Form::Wedge => {
            if half[1] <= 0.0 || half[2] <= 0.0 {
                return None;
            }
            let over = |t: f64| (from[1] + t * way[1]) / half[1] - (from[2] + t * way[2]) / half[2];
            let (a, b) = (over(into), over(out));
            if a <= 0.0 {
                first(into)
            } else if b < 0.0 {
                first(into + (out - into) * a / (a - b))
            } else {
                None
            }
        }
        Form::Shape(s) => shapes[usize::from(s)]
            .boxes
            .iter()
            .filter_map(|[low, high]| through(from, way, low.map(f64::from), high.map(f64::from)))
            .filter_map(|(into, _)| first(into))
            .min_by(f64::total_cmp),
    }
}

impl Obstacles {
    /// The first of the parts `counts` says count that the line from `from` to `to` (world studs)
    /// goes into, and how far along it.
    pub(crate) fn first(&self, from: [f64; 3], to: [f64; 3], counts: impl Fn(&Part, &Model) -> bool) -> Option<(u32, f64)> {
        if !from.iter().chain(&to).all(|v| v.is_finite()) {
            return None;
        }
        let way = [0, 1, 2].map(|a| to[a] - from[a]);
        let span = |a: usize| (from[a].min(to[a]) as f32, from[a].max(to[a]) as f32);
        let ((x0, x1), (y0, y1), (z0, z1)) = (span(0), span(1), span(2));
        if f64::from(y0) > self.top() {
            return None;
        }
        self.grid
            .near(x0, x1, z0, z1, y0, y1)
            .filter(|&i| counts(&self.parts[i as usize], self.model(&self.parts[i as usize])))
            .filter_map(|i| Some((i, enters(&self.parts[i as usize], &self.shapes, from, way)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// Whether a thing surely stops a shell: it cannot be destroyed. The walls around the map are no
/// thing a shell meets on its way to a target.
pub fn stops(model: &Model) -> bool {
    !model.destructible && model.kind != ThingKind::Border
}

/// A point of a shell's path: normalised map position and height (m).
pub type Point = (f64, f64, f64);

/// What a stretch of a shell's path meets first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Meeting {
    /// How far along the stretch, 0 to 1.
    pub at: f64,
    /// The object (`Obstacles::objects`).
    pub object: u32,
}

impl World {
    fn studs(&self, p: Point) -> [f64; 3] {
        let (x, z) = self.at(p.0, p.1);
        [x, p.2 / METRES_PER_STUD, z]
    }

    /// The first object `counts` says counts between two points of a shell's path; the ground is
    /// not among them (`ground_m`).
    pub fn meets(&self, from: Point, to: Point, counts: impl Fn(&Model) -> bool) -> Option<Meeting> {
        let (part, at) = self.obstacles.first(self.studs(from), self.studs(to), |_, m| counts(m))?;
        Some(Meeting { at, object: self.obstacles.parts[part as usize].object })
    }

    /// The height (m) of what something falling at normalised map position (`u`, `v`) comes down on:
    /// the ground (under water its bed), or the highest thing over it that cannot be destroyed (a
    /// road, a roof). `None` where the map has neither.
    pub fn surface_m(&self, u: f64, v: f64) -> Option<f64> {
        self.surface(u, v).map(|(h, _)| h)
    }

    /// `surface_m`, and the object when it is one's.
    pub fn surface(&self, u: f64, v: f64) -> Option<(f64, Option<u32>)> {
        let ground = self.ground_m(u, v);
        if self.obstacles.parts.is_empty() {
            return ground.map(|h| (h, None));
        }
        // From over everything on the map down to the ground.
        let top = self.obstacles.top() * METRES_PER_STUD + 1.0;
        let bottom = ground.unwrap_or(-f64::from(u16::MAX));
        let roof = self.meets((u, v, top), (u, v, bottom), stops).map(|m| (top + (bottom - top) * m.at, Some(m.object)));
        roof.or(ground.map(|h| (h, None)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::made_up;

    /// Whether a point is in the part, by the forms' own definitions.
    fn inside(o: &Obstacles, part: &Part, p: [f64; 3]) -> bool {
        let d = [0, 1, 2].map(|a| p[a] - f64::from(part.centre[a]));
        let q = [0, 1, 2].map(|b| (0..3).map(|a| f64::from(part.rotation[a][b]) * d[a]).sum::<f64>());
        let h = part.half.map(f64::from);
        let within = |low: [f64; 3], high: [f64; 3]| (0..3).all(|a| (low[a]..=high[a]).contains(&q[a]));
        match part.form {
            Form::Box => within(h.map(|v| -v), h),
            Form::Wedge => within(h.map(|v| -v), h) && q[1] / h[1] <= q[2] / h[2],
            Form::Shape(s) => o.shapes[usize::from(s)].boxes.iter().any(|[a, b]| within(a.map(f64::from), b.map(f64::from))),
        }
    }

    /// Lines every way past every form, against walking along them in steps of a hundredth.
    #[test]
    fn a_line_meets_what_walking_along_it_runs_into() {
        let world = made_up("small", "lines");
        let o = &world.obstacles;
        let mut seed = 7u64;
        let mut random = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as f64 / f64::from(1u32 << 31) * 2.0 - 1.0
        };
        let (mut met, mut missed) = (0, 0);
        for k in 0..3000 {
            // Through a point near one of the parts, 40 studs each way.
            let part = &o.parts[k % o.parts.len()];
            let reach = extent(part);
            let through: [f64; 3] = [0, 1, 2].map(|a| f64::from(part.centre[a]) + random() * 1.2 * f64::from(reach[a]));
            let way: [f64; 3] = [random(), random(), random()];
            let n = way.iter().map(|v| v * v).sum::<f64>().sqrt().max(0.1);
            let end = |s: f64| [0, 1, 2].map(|a| through[a] + s * 40.0 * way[a] / n);
            let (from, to) = (end(-1.0), end(1.0));
            let at = |t: f64| [0, 1, 2].map(|a| from[a] + t * (to[a] - from[a]));
            if o.parts.iter().any(|p| inside(o, p, from)) {
                continue;
            }
            let walked = (0..=8000).map(|i| f64::from(i) / 8000.0).find_map(|t| o.parts.iter().position(|p| inside(o, p, at(t))).map(|p| (p, t)));
            match (o.first(from, to, |_, _| true), walked) {
                (Some((part, t)), Some((walked, w))) => {
                    assert!((t - w).abs() <= 1.0 / 7000.0, "{t} {w}");
                    assert_eq!(o.parts[part as usize].form, o.parts[walked].form);
                    met += 1;
                }
                (None, None) => missed += 1,
                // A corner cut by less than a step of the walk.
                (Some((part, t)), None) => {
                    assert!(inside(o, &o.parts[part as usize], at(t + 1e-7)) || inside(o, &o.parts[part as usize], at(t)), "{t}");
                }
                (None, walked) => panic!("walked into {walked:?}"),
            }
        }
        assert!(met > 1000 && missed > 300, "{met} met, {missed} missed");
    }

    #[test]
    fn what_falls_comes_down_on_the_ground_or_a_roof_but_not_on_a_tree() {
        let world = made_up("small", "falls");
        let at = |x: f64, z: f64| ((x - world.frame.x) / world.frame.size, (z - world.frame.z) / world.frame.size);
        // The house's ridge side: a 30 x 20 x 18 box at 40 studs with a wedge on it.
        let (u, v) = at(0.0, 100.0);
        assert!((world.surface_m(u, v).unwrap() / METRES_PER_STUD - 55.0).abs() < 0.01, "half way up the wedge's slope");
        // Over the tree's trunk the ground, as beside it.
        let (u, v) = at(100.0, 150.0);
        assert_eq!(world.surface_m(u, v), world.ground_m(u, v));
        assert!(world.meets((u, v, 60.0), (u, v, 5.0), |m| m.destructible).is_some());
        // Level past the tree through its trunk, and past it 3 studs beside.
        let y = 50.0 * METRES_PER_STUD;
        let line = |z: f64| { let (a, b) = (at(80.0, z), at(120.0, z)); world.meets((a.0, a.1, y), (b.0, b.1, y), |_| true) };
        let hit = line(150.0).expect("the trunk");
        assert_eq!(world.obstacles.models[usize::from(world.obstacles.objects[hit.object as usize])].kind, ThingKind::Tree);
        assert!((hit.at * 40.0 - (20.0 - 1.3)).abs() < 0.02, "{}", hit.at);
        assert_eq!(line(153.0), None);
        // In the hole without ground or anything else: nothing.
        assert_eq!(world.surface_m(20.0 / 300.0, 10.0 / 300.0), None);
    }

    /// A map without terrain, its floor a part: the floor is what things come down on.
    #[test]
    fn a_floor_of_parts_stands_in_for_the_ground() {
        let world = made_up("flat", "floor");
        assert_eq!((world.ground_m(0.5, 0.5), world.water_m(0.5, 0.5), world.has_water()), (None, None, false));
        assert!((world.surface_m(0.5, 0.5).unwrap() / METRES_PER_STUD - 11.0).abs() < 1e-6);
        assert!((world.surface_m(0.7, 0.5).unwrap() / METRES_PER_STUD - 21.0).abs() < 1e-6, "on the sign");
        assert_eq!(world.surface_m(1.1, 0.5), None);
    }

    #[test]
    fn wedge_crossing_past_segment_end_is_ignored() {
        let wedge = Part {
            object: 0,
            form: Form::Wedge,
            centre: [0.0, 0.0, 0.0],
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            half: [5.0, 5.0, 5.0],
        };
        // Enters the upper-empty half at y=5, z=-3 (above the slope) and stops at y=2 before reaching y=z=-3.
        assert_eq!(enters(&wedge, &[], [0.0, 6.0, -3.0], [0.0, -4.0, 0.0]), None);
        // Continues past y=-3: hits the slope at y=-3 -> t = 9 / 10 = 0.9.
        let hit = enters(&wedge, &[], [0.0, 6.0, -3.0], [0.0, -10.0, 0.0]).unwrap();
        assert!((hit - 0.9).abs() < 1e-9);
        assert_eq!(enters(&wedge, &[], [f64::NAN, 6.0, -3.0], [0.0, -10.0, 0.0]), None);
    }
}
