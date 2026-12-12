//! A square of the map seen from above: what stands over each of its pixels, and the trees.

use std::collections::HashMap;

use crate::METRES_PER_STUD;
use crate::hits::{enters, extent};
use crate::world::{Form, Part, ThingKind, World};

/// A square seen from above, `side` × `side` pixels, row by row from its north-west corner.
#[derive(Clone, Debug)]
pub struct Above {
    /// The highest thing over each pixel that is not a tree, a plant or a wall of the map: its top
    /// (m) and what it is.
    pub things: Vec<Option<(f32, ThingKind)>>,
    /// The trees whose crown may reach into the square.
    pub trees: Vec<TreeAbove>,
}

/// A tree seen from above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TreeAbove {
    /// Where its trunk stands (normalised map position).
    pub at: (f64, f64),
    /// Its trunk's height and its crown's width (m).
    pub height_m: f64,
    pub crown_m: f64,
    pub conifer: bool,
}

/// A crown reaches no further than this (m) from its trunk.
const CROWN_M: f64 = 13.0;

impl World {
    /// The square of `side` pixels each way, `step` of the map's side a pixel, its middle at
    /// `centre` (normalised map position).
    pub fn above(&self, centre: (f64, f64), step: f64, side: usize) -> Above {
        let pixel = step * self.frame.size;
        let (cx, cz) = self.at(centre.0, centre.1);
        let half = side as f64 / 2.0 * pixel;
        let reach = (half + CROWN_M / METRES_PER_STUD) as f32;
        let (x, z) = (cx as f32, cz as f32);
        let mut near: Vec<u32> = self.obstacles.grid.near(x - reach, x + reach, z - reach, z + reach, f32::NEG_INFINITY, f32::INFINITY).collect();
        near.sort_unstable();
        near.dedup();
        let mut things = vec![None; side * side];
        // Each tree's trunk: where it stands (sums), how many parts, its foot and top.
        let mut trunks: HashMap<u32, ([f64; 2], u32, f64, f64)> = HashMap::new();
        let square = Square { x0: cx - half, z0: cz - half, pixel, side };
        for i in near {
            let part = &self.obstacles.parts[i as usize];
            let kind = self.obstacles.model(part).kind;
            match kind {
                ThingKind::Tree => {
                    let up = f64::from(extent(part)[1]);
                    let (low, high) = (f64::from(part.centre[1]) - up, f64::from(part.centre[1]) + up);
                    let t = trunks.entry(part.object).or_insert(([0.0, 0.0], 0, f64::INFINITY, f64::NEG_INFINITY));
                    *t = ([t.0[0] + f64::from(part.centre[0]), t.0[1] + f64::from(part.centre[2])], t.1 + 1, t.2.min(low), t.3.max(high));
                }
                ThingKind::Plant | ThingKind::Border => {}
                kind => self.paint(part, &square, &mut |k, top| {
                    let top = (top * METRES_PER_STUD) as f32;
                    if things[k].is_none_or(|(t, _)| top > t) {
                        things[k] = Some((top, kind));
                    }
                }),
            }
        }
        let mut objects: Vec<_> = trunks.into_iter().collect();
        objects.sort_unstable_by_key(|(o, _)| *o);
        let trees = objects
            .into_iter()
            .map(|(object, (sum, n, low, high))| {
                let model = self.model(object);
                let height = (high - low) * METRES_PER_STUD;
                let (x, z) = (sum[0] / f64::from(n), sum[1] / f64::from(n));
                TreeAbove {
                    at: ((x - self.frame.x) / self.frame.size, (z - self.frame.z) / self.frame.size),
                    height_m: height,
                    crown_m: model.crown.map_or(0.0, |c| c.width_m + c.width_of_h * height),
                    conifer: model.look.as_deref().is_some_and(|l| l.starts_with("pine")),
                }
            })
            .collect();
        Above { things, trees }
    }

    /// Calls `at` with each pixel of the square the part stands over and its top there (studs).
    fn paint(&self, part: &Part, square: &Square, at: &mut dyn FnMut(usize, f64)) {
        let [cx, cy, cz] = part.centre.map(f64::from);
        let r = part.rotation.map(|row| row.map(f64::from));
        let upright = r[0][1].hypot(r[2][1]) < 0.05;
        // Parts thinner than a pixel are taken a pixel thick, so that a fence is not lost between
        // the pixels' middles.
        let [hx, hy, hz] = part.half.map(f64::from);
        let (hx, hz) = (hx.max(square.pixel / 2.0), hz.max(square.pixel / 2.0));
        // A rectangle of the part's own x and z (from its centre), its top at `top`: world studs.
        let rectangle = |(x0, x1): (f64, f64), (z0, z1): (f64, f64), top: &dyn Fn(f64) -> f64, at: &mut dyn FnMut(usize, f64)| {
            let (ax, az) = ((r[0][0], r[2][0]), (r[0][2], r[2][2]));
            let corners = [(x0, z0), (x1, z0), (x1, z1), (x0, z1)].map(|(i, k)| (cx + i * ax.0 + k * az.0, cz + i * ax.1 + k * az.1));
            let bounds = corners.iter().fold(((f64::INFINITY, f64::NEG_INFINITY), (f64::INFINITY, f64::NEG_INFINITY)), |b, c| (((b.0.0).min(c.0), (b.0.1).max(c.0)), ((b.1.0).min(c.1), (b.1.1).max(c.1))));
            square.each(bounds.0, bounds.1, &mut |k, x, z| {
                let (dx, dz) = (x - cx, z - cz);
                let (lx, lz) = (dx * ax.0 + dz * ax.1, dx * az.0 + dz * az.1);
                if (x0..=x1).contains(&lx) && (z0..=z1).contains(&lz) {
                    at(k, top(lz));
                }
            });
        };
        let up = r[1][1] >= 0.0;
        match part.form {
            Form::Box if upright => rectangle((-hx, hx), (-hz, hz), &|_| cy + hy, at),
            // Under its slope, which rises towards its own +z; upside down its flat face is on top.
            Form::Wedge if upright => rectangle((-hx, hx), (-hz, hz), &|lz| if up { cy + hy * (lz / f64::from(part.half[2])).clamp(-1.0, 1.0) } else { cy + hy }, at),
            Form::Shape(s) if upright => {
                for [low, high] in &self.obstacles.shapes[usize::from(s)].boxes {
                    let ([x0, y0, z0], [x1, y1, z1]) = (low.map(f64::from), high.map(f64::from));
                    // Widened as the whole part when thinner than a pixel.
                    let widen = |a: f64, b: f64| if b - a < square.pixel { ((a + b - square.pixel) / 2.0, (a + b + square.pixel) / 2.0) } else { (a, b) };
                    let top = cy + if up { y1 } else { -y0 };
                    rectangle(widen(x0, x1), widen(z0, z1), &|_| top, at);
                }
            }
            // Tilted: tried with a line from above.
            _ => {
                let reach = extent(part);
                let span = |c: f64, e: f32| (c - f64::from(e), c + f64::from(e));
                let (high, low) = (cy + f64::from(reach[1]) + 1.0, cy - f64::from(reach[1]) - 1.0);
                square.each(span(cx, reach[0]), span(cz, reach[2]), &mut |k, x, z| {
                    if let Some(t) = enters(part, &self.obstacles.shapes, [x, high, z], [0.0, low - high, 0.0]) {
                        at(k, high + (low - high) * t);
                    }
                });
            }
        }
    }
}

/// The pixels of a square: its north-west corner and their size (studs).
struct Square {
    x0: f64,
    z0: f64,
    pixel: f64,
    side: usize,
}

impl Square {
    /// Calls `each` with every pixel whose middle is between `x` and `z`.
    fn each(&self, x: (f64, f64), z: (f64, f64), each: &mut dyn FnMut(usize, f64, f64)) {
        let span = |(a, b): (f64, f64), first: f64| {
            if self.side == 0 || !(self.pixel > 0.0) || !a.is_finite() || !b.is_finite() {
                return 0..0;
            }
            let from = ((a - first) / self.pixel - 0.5).ceil().max(0.0);
            let to = ((b - first) / self.pixel - 0.5).floor().min(self.side as f64 - 1.0);
            if to < from { 0..0 } else { from as usize..to as usize + 1 }
        };
        let columns = span(x, self.x0);
        for j in span(z, self.z0) {
            let z = self.z0 + (j as f64 + 0.5) * self.pixel;
            for i in columns.clone() {
                each(j * self.side + i, self.x0 + (i as f64 + 0.5) * self.pixel, z);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::made_up;

    #[test]
    fn seen_from_above_the_things_stand_where_falling_ones_come_down() {
        let world = made_up("small", "above");
        // 64 pixels of 4 studs around the house, the scanned shape, the tree and the fence.
        let centre = (60.0, 150.0);
        let (u, v) = ((centre.0 - world.frame.x) / world.frame.size, (centre.1 - world.frame.z) / world.frame.size);
        let step = 4.0 / world.frame.size;
        let above = world.above((u, v), step, 64);
        let (mut checked, mut roofs, mut missed) = (0, 0, 0);
        for j in 0..64 {
            for i in 0..64 {
                let at = (u + (i as f64 + 0.5 - 32.0) * step, v + (j as f64 + 0.5 - 32.0) * step);
                let Some((top, kind)) = above.things[j * 64 + i] else { continue };
                // Things thinner than a pixel are widened here, which a falling thing is not.
                if matches!(kind, ThingKind::Fence) {
                    continue;
                }
                match world.surface(at.0, at.1) {
                    Some((h, Some(_))) => {
                        assert!((h - f64::from(top)).abs() < 0.2, "{kind:?} at {i},{j}: {h} {top}");
                        checked += 1;
                    }
                    // A shape's box widened to a pixel may stand over ground only.
                    _ => missed += 1,
                }
                roofs += usize::from(matches!(kind, ThingKind::House));
            }
        }
        // The house is 30 × 18 studs, 34 pixels.
        assert!(checked >= 30 && roofs >= 28, "{checked} checked, {roofs} roofs");
        assert!(missed * 10 <= checked, "{missed} of {checked}");
        // The fence is thinner than a pixel and still seen.
        assert!(above.things.iter().flatten().any(|(_, k)| *k == ThingKind::Fence));
        // The tree is no thing, and listed with its crown.
        let tree = above.trees.iter().find(|t| (t.at.0 * world.frame.size + world.frame.x - 100.0).abs() < 1.0).expect("the tree");
        assert!(tree.conifer && tree.crown_m > 0.0 && tree.height_m > 15.0, "{tree:?}");
    }
}
