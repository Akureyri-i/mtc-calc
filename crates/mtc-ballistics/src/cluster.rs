//! Where a cluster shell's bomblets come down, as the game spreads them: the shell splits after a
//! share of the time its flight would take without drag; each bomblet starts where the shell is
//! (a fraction of a stud off) with the shell's speed, its direction turned by an angle spread
//! evenly over ± half the spread angle about an axis that lies in the world's east-up plane
//! (the direction of a point spread evenly over a square there), and flies as the shell does until
//! it meets the ground or the shell's lifetime ends. Because the axis never points north, shots to
//! the east or west spread mostly sideways and shots to the north or south draw out along the line
//! of fire.
//!
//! The bomblets are sampled over the axis and the angle on an even grid, not at random, so the same
//! shot always gives the same footprint. The footprint is described by the outlines of the densest
//! regions that hold nine tenths and half of them.

use super::{FRAME_STEP, Flight, LaunchPoint, Projectile, launch, magnitude, step_frame};

/// Axis directions and turning angles sampled (`AXES` x `ANGLES` bomblets).
const AXES: usize = 20;
const ANGLES: usize = 20;
/// Shares of the bomblets the two outlines hold.
const OUTER_SHARE: f64 = 0.9;
const INNER_SHARE: f64 = 0.5;
/// The density is smoothed with this share of the bomblets' 5-95 % extent on each axis, and at
/// least `BANDWIDTH_MIN_M`.
const BANDWIDTH_SHARE: f64 = 1.0 / 12.0;
const BANDWIDTH_MIN_M: f64 = 4.0;
/// Grid cells per bandwidth of the density, and at most this many cells a side.
const CELLS_PER_BANDWIDTH: f64 = 2.5;
const CELLS_MAX: usize = 160;
/// An outline of less than this share of the largest's area is a stray bomblet.
const SPECK_SHARE: f64 = 0.03;

/// Closed outlines (the first point not repeated), in metres along the line of fire from the gun
/// and to its right.
pub type Outlines = Vec<Vec<(f64, f64)>>;

/// Where a cluster shell's bomblets come down, in metres from the gun (the player's arrow): along
/// the line of fire and to its right.
#[derive(Clone, Debug, PartialEq)]
pub struct Footprint {
    /// The mean of where the bomblets come down.
    pub centre: (f64, f64),
    /// The densest regions holding nine tenths and half of the bomblets.
    pub outer: Outlines,
    pub inner: Outlines,
    /// The outer outline's extent along the line of fire and across it (m).
    pub length_m: f64,
    pub width_m: f64,
    /// The farthest a bomblet comes down to either side of the line of fire (m).
    pub reach_across_m: f64,
}

impl Projectile {
    /// How the shell splits into bomblets, as (the share of the flight time without drag after which
    /// it does, the full spread angle in degrees); `None` for a shell that does not spread.
    pub fn split(&self) -> Option<(f64, f64)> {
        let dispersion = self.submunition_angular_dispersion.unwrap_or(0.0);
        (self.submunitions.unwrap_or(0.0) > 1.0 && dispersion > 0.0).then(|| (self.submunition_deploy_factor.unwrap_or(0.5), dispersion))
    }

    /// Seconds from launch until a cluster shell splits into bomblets at `elevation` (degrees);
    /// `None` for a shell that does not spread. Because the delay is a share of the drag-free
    /// level-ground flight time, zero or depressed elevations yield a non-positive delay (the shell
    /// splits on the first frame).
    pub fn split_delay(&self, elevation: f64) -> Option<f64> {
        let (deploy, _) = self.split()?;
        Some(2.0 * self.velocity * elevation.to_radians().sin() / self.gravity.unwrap_or(super::G) * deploy)
    }

    /// Whether a cluster shell fired at `elevation` (degrees) splits before a flight ending after
    /// `flight_time_s` seconds (on the target or an obstacle) and within its lifetime; `None` for
    /// a shell that does not spread.
    pub fn disperses(&self, elevation: f64, flight_time_s: f64) -> Option<bool> {
        let delay = self.split_delay(elevation)?;
        Some(delay <= self.lifetime.unwrap_or(f64::INFINITY) && flight_time_s > delay.max(0.0))
    }
}

/// A bomblet's step (s): two of the game's frames.
const BOMBLET_STEP: f64 = 2.0 * FRAME_STEP;

/// A bomblet's frame: as `step_frame`, the drag's decay `exp(-a)` taken to the third order (a frame
/// takes away a small share of the speed, so it is off by under one part in a million) and without
/// sub-steps (they matter to a shell at its fastest; the bomblets are only a distribution), which
/// makes it several times cheaper.
fn bomblet_frame(f: &mut Flight, gravity: f64, drag: f64) {
    f.vy -= gravity * BOMBLET_STEP;
    let a = drag * magnitude(f.vx, f.vy, f.vz) * BOMBLET_STEP;
    let scale = if a > 0.2 { (-a).exp() } else { 1.0 - a * (1.0 - a * (0.5 - a / 6.0)) };
    f.vx *= scale;
    f.vy *= scale;
    f.vz *= scale;
    f.x += f.vx * BOMBLET_STEP;
    f.y += f.vy * BOMBLET_STEP;
    f.z += f.vz * BOMBLET_STEP;
    f.time += BOMBLET_STEP;
}

/// The turning axis of the `k`th of `AXES` equal shares, as (east, up): the points spread evenly
/// over a square have the same share of its area per length of its edge, so the axis walks the
/// upper half of that edge from east over up to west (an axis and its opposite turn the same way
/// with opposite angles, so the half is enough).
fn axis(k: usize) -> (f64, f64) {
    let s = 4.0 * (k as f64 + 0.5) / AXES as f64;
    let (x, y): (f64, f64) = if s < 1.0 {
        (1.0, s)
    } else if s < 3.0 {
        (2.0 - s, 1.0)
    } else {
        (-1.0, 4.0 - s)
    };
    let length = (x * x + y * y).sqrt();
    (x / length, y / length)
}

/// Where each bomblet of a shell fired from `launch_point` at `elevation` and `azimuth` (degrees,
/// clockwise from north) comes down: along the line of fire from the gun and to its right (m).
/// `ground(along, right)` is the ground's height at that point, relative to the ground under the
/// gun. `None` when the shell does not spread: it lands, or is gone, before it splits.
pub fn scatter(p: &Projectile, launch_point: &LaunchPoint, elevation: f64, azimuth: f64, ground: impl Fn(f64, f64) -> f64) -> Option<Vec<(f64, f64)>> {
    p.split()?;
    let impact_s = launch_point.impact(p, elevation, |x| ground(x, launch_point.right_m)).map(|(_, t)| t);
    scatter_with_impact(p, launch_point, elevation, azimuth, impact_s, ground)
}

/// `scatter` with the mother shell's impact time `impact_s` already checked (for 3D collision data
/// where a flat shell can pass under a roof that `ground` reports at roof height); `None` for
/// `impact_s` means the mother shell hits nothing before its lifetime ends.
pub fn scatter_with_impact(p: &Projectile, launch_point: &LaunchPoint, elevation: f64, azimuth: f64, impact_s: Option<f64>, ground: impl Fn(f64, f64) -> f64) -> Option<Vec<(f64, f64)>> {
    let (_, dispersion) = p.split()?;
    let delay = p.split_delay(elevation)?;
    if !p.disperses(elevation, impact_s.unwrap_or(f64::INFINITY))? {
        return None;
    }
    let gravity = p.gravity.unwrap_or(super::G);
    let lifetime = p.lifetime.unwrap_or(f64::INFINITY);
    let mut mother = launch(p.velocity, elevation);
    let (ahead, up) = launch_point.muzzle(elevation);
    (mother.x, mother.y, mother.z) = (ahead, up, launch_point.right_m);
    while mother.time < delay {
        step_frame(&mut mother, p);
    }
    if mother.time > lifetime || mother.y <= super::MIN_HEIGHT || impact_s.is_some_and(|t| mother.time >= t) || mother.y < ground(mother.x, mother.z) {
        return None;
    }
    let (sin_az, cos_az) = azimuth.to_radians().sin_cos();
    let spread = dispersion.to_radians();
    let drag = p.drag_constant.unwrap_or(0.0);
    let mut points = Vec::with_capacity(AXES * ANGLES);
    for i in 0..AXES {
        let (east, up) = axis(i);
        // The axis in the line of fire's frame: along, up, right.
        let (ka, ku, kr) = (east * sin_az, up, east * cos_az);
        for j in 0..ANGLES {
            let angle = spread * ((j as f64 + 0.5) / ANGLES as f64 - 0.5);
            let (sin, cos) = angle.sin_cos();
            let (vx, vy, vz) = (mother.vx, mother.vy, mother.vz);
            let dot = (ka * vx + ku * vy + kr * vz) * (1.0 - cos);
            let mut f = mother;
            f.vx = vx * cos + (ku * vz - kr * vy) * sin + ka * dot;
            f.vy = vy * cos + (kr * vx - ka * vz) * sin + ku * dot;
            f.vz = vz * cos + (ka * vy - ku * vx) * sin + kr * dot;
            let mut above = f.y - ground(f.x, f.z);
            while f.time <= lifetime && f.y > super::MIN_HEIGHT {
                let (x, z) = (f.x, f.z);
                bomblet_frame(&mut f, gravity, drag);
                let now = f.y - ground(f.x, f.z);
                if now < 0.0 {
                    // Between the two points; at this one where the one before had no ground
                    // under it (`ground` infinitely low there: a caller's unchecked stretch).
                    let k = match above {
                        a if a.is_infinite() => 1.0,
                        a if a > 0.0 => a / (a - now),
                        _ => 0.0,
                    };
                    points.push((x + (f.x - x) * k, z + (f.z - z) * k));
                    break;
                }
                above = now;
            }
        }
    }
    (!points.is_empty()).then_some(points)
}

/// `scatter`, described by the outlines of where the bomblets are densest.
pub fn footprint(p: &Projectile, launch_point: &LaunchPoint, elevation: f64, azimuth: f64, ground: impl Fn(f64, f64) -> f64) -> Option<Footprint> {
    scatter(p, launch_point, elevation, azimuth, ground).map(|points| Footprint::of(&points)).filter(|f| !f.outer.is_empty())
}

/// `scatter_with_impact`, described by the outlines of where the bomblets are densest.
pub fn footprint_with_impact(p: &Projectile, launch_point: &LaunchPoint, elevation: f64, azimuth: f64, impact_s: Option<f64>, ground: impl Fn(f64, f64) -> f64) -> Option<Footprint> {
    scatter_with_impact(p, launch_point, elevation, azimuth, impact_s, ground).map(|points| Footprint::of(&points)).filter(|f| !f.outer.is_empty())
}

impl Footprint {
    /// The footprint of bomblets that came down at `points` (at least one).
    pub fn of(points: &[(f64, f64)]) -> Footprint {
        let n = points.len() as f64;
        let centre = (points.iter().map(|p| p.0).sum::<f64>() / n, points.iter().map(|p| p.1).sum::<f64>() / n);
        let density = Density::of(points);
        let [outer, inner] = [OUTER_SHARE, INNER_SHARE].map(|share| density.outlines(density.level(share)));
        let extent = |pick: fn(&(f64, f64)) -> f64| {
            let (lo, hi) = outer.iter().flatten().map(pick).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
            (hi - lo).max(0.0)
        };
        let (length_m, width_m) = (extent(|p| p.0), extent(|p| p.1));
        let reach_across_m = points.iter().map(|p| p.1.abs()).fold(0.0, f64::max);
        Footprint { centre, outer, inner, length_m, width_m, reach_across_m }
    }
}

/// A smoothed count of the points on a grid, and the count at each point.
struct Density {
    /// The grid's first node and the nodes' spacing, per axis.
    origin: (f64, f64),
    cell: (f64, f64),
    size: (usize, usize),
    values: Vec<f64>,
    at_points: Vec<f64>,
}

/// The value at the share `q` of `values` (sorted here).
fn quantile(values: &mut [f64], q: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * q).round() as usize]
}

impl Density {
    fn of(points: &[(f64, f64)]) -> Self {
        let axis = |pick: fn(&(f64, f64)) -> f64| {
            let mut v: Vec<f64> = points.iter().map(pick).collect();
            let (low, high) = (quantile(&mut v, 0.05), quantile(&mut v, 0.95));
            let sigma = ((high - low) * BANDWIDTH_SHARE).max(BANDWIDTH_MIN_M);
            // Three bandwidths of nothing around the points: the outlines close inside the grid.
            let (lo, hi) = (v[0] - 4.0 * sigma, v[v.len() - 1] + 4.0 * sigma);
            let cell = (sigma / CELLS_PER_BANDWIDTH).max((hi - lo) / (CELLS_MAX - 1) as f64);
            (lo, cell, ((hi - lo) / cell).ceil() as usize + 1, sigma)
        };
        let (x, y) = (axis(|p| p.0), axis(|p| p.1));
        let size = (x.2, y.2);
        let mut values = vec![0.0; size.0 * size.1];
        // The Gaussian of one point on one axis: from the first node within three bandwidths on,
        // the weight at each node.
        let weights = |at: f64, (origin, cell, count, sigma): (f64, f64, usize, f64)| {
            let first = (((at - 3.0 * sigma - origin) / cell).ceil().max(0.0)) as usize;
            let last = ((((at + 3.0 * sigma - origin) / cell).floor()) as usize).min(count - 1);
            let w: Vec<f64> = (first..=last).map(|i| (-0.5 * ((origin + cell * i as f64 - at) / sigma).powi(2)).exp()).collect();
            (first, w)
        };
        for p in points {
            let ((i0, wx), (j0, wy)) = (weights(p.0, x), weights(p.1, y));
            for (j, &b) in wy.iter().enumerate() {
                let row = (j0 + j) * size.0 + i0;
                for (v, &a) in values[row..row + wx.len()].iter_mut().zip(&wx) {
                    *v += a * b;
                }
            }
        }
        let mut density = Self { origin: (x.0, y.0), cell: (x.1, y.1), size, values, at_points: Vec::new() };
        density.at_points = points.iter().map(|&p| density.sample(p)).collect();
        density
    }

    /// The density at a point, interpolated between the nodes.
    fn sample(&self, (x, y): (f64, f64)) -> f64 {
        let (gx, gy) = ((x - self.origin.0) / self.cell.0, (y - self.origin.1) / self.cell.1);
        let (i, j) = ((gx.floor().max(0.0) as usize).min(self.size.0 - 2), (gy.floor().max(0.0) as usize).min(self.size.1 - 2));
        let (fx, fy) = ((gx - i as f64).clamp(0.0, 1.0), (gy - j as f64).clamp(0.0, 1.0));
        let at = |i: usize, j: usize| self.values[j * self.size.0 + i];
        at(i, j) * (1.0 - fx) * (1.0 - fy) + at(i + 1, j) * fx * (1.0 - fy) + at(i, j + 1) * (1.0 - fx) * fy + at(i + 1, j + 1) * fx * fy
    }

    /// The density above which `share` of the points lie.
    fn level(&self, share: f64) -> f64 {
        let mut at = self.at_points.clone();
        quantile(&mut at, 1.0 - share)
    }

    /// The lines where the density crosses `level`, as closed outlines (marching squares).
    fn outlines(&self, level: f64) -> Outlines {
        let (w, h) = self.size;
        let value = |i: usize, j: usize| self.values[j * w + i] - level;
        // An edge of the grid: (the node it starts at, 0 along x / 1 along y).
        let point = |(i, j, vertical): (usize, usize, bool)| {
            let (i2, j2) = if vertical { (i, j + 1) } else { (i + 1, j) };
            let (a, b) = (value(i, j), value(i2, j2));
            let k = a / (a - b);
            (
                self.origin.0 + self.cell.0 * (i as f64 + if vertical { 0.0 } else { k }),
                self.origin.1 + self.cell.1 * (j as f64 + if vertical { k } else { 0.0 }),
            )
        };
        // Each cell crossed by the level links the edges the line enters and leaves by.
        let mut links: std::collections::HashMap<(usize, usize, bool), Vec<(usize, usize, bool)>> = std::collections::HashMap::new();
        for j in 0..h - 1 {
            for i in 0..w - 1 {
                let corners = [value(i, j) >= 0.0, value(i + 1, j) >= 0.0, value(i + 1, j + 1) >= 0.0, value(i, j + 1) >= 0.0];
                let case = corners.iter().enumerate().fold(0u8, |c, (k, &inside)| c | (u8::from(inside) << k));
                if case == 0 || case == 15 {
                    continue;
                }
                // The cell's edges: bottom, right, top, left.
                let edge = [(i, j, false), (i + 1, j, true), (i, j + 1, false), (i, j, true)];
                let mut crossed = Vec::with_capacity(4);
                for k in 0..4 {
                    if corners[k] != corners[(k + 1) % 4] {
                        crossed.push(k);
                    }
                }
                let pairs: Vec<(usize, usize)> = if crossed.len() == 4 {
                    // A saddle: the middle decides which corners are joined.
                    let middle = value(i, j) + value(i + 1, j) + value(i + 1, j + 1) + value(i, j + 1) >= 0.0;
                    if middle == corners[0] { vec![(0, 1), (2, 3)] } else { vec![(3, 0), (1, 2)] }
                } else {
                    vec![(crossed[0], crossed[1])]
                };
                for (a, b) in pairs {
                    links.entry(edge[a]).or_default().push(edge[b]);
                    links.entry(edge[b]).or_default().push(edge[a]);
                }
            }
        }
        // Chain the links into loops, starting at the edges in a fixed order.
        let mut starts: Vec<(usize, usize, bool)> = links.keys().copied().collect();
        starts.sort_unstable();
        let mut used: std::collections::HashSet<(usize, usize, bool)> = std::collections::HashSet::new();
        let mut loops = Vec::new();
        for start in starts {
            if used.contains(&start) {
                continue;
            }
            let (mut at, mut from) = (start, None);
            let mut outline = Vec::new();
            loop {
                used.insert(at);
                outline.push(point(at));
                let next = links[&at].iter().copied().find(|&n| Some(n) != from && !used.contains(&n));
                match next {
                    Some(n) => (from, at) = (Some(at), n),
                    None => break,
                }
            }
            loops.push(thin(outline, 0.6 * self.cell.0.min(self.cell.1)));
        }
        let largest = loops.iter().map(|l| area(l)).fold(0.0, f64::max);
        loops.retain(|l| l.len() >= 3 && area(l) >= SPECK_SHARE * largest);
        loops
    }
}

/// Points of a closed outline closer than `gap` (m) to the one before are left out.
fn thin(outline: Vec<(f64, f64)>, gap: f64) -> Vec<(f64, f64)> {
    let mut kept: Vec<(f64, f64)> = Vec::with_capacity(outline.len());
    for p in outline {
        if kept.last().is_none_or(|q| (p.0 - q.0).hypot(p.1 - q.1) >= gap) {
            kept.push(p);
        }
    }
    kept
}

/// The area a closed outline encloses (m²).
fn area(outline: &[(f64, f64)]) -> f64 {
    (0..outline.len())
        .map(|k| {
            let (a, b) = (outline[k], outline[(k + 1) % outline.len()]);
            a.0 * b.1 - b.0 * a.1
        })
        .sum::<f64>()
        .abs()
        / 2.0
}

/// Whether `p` lies inside the outlines (inside an odd number of them: a hole is outside).
pub fn encloses(outlines: &Outlines, p: (f64, f64)) -> bool {
    let mut inside = false;
    for outline in outlines {
        for k in 0..outline.len() {
            let (a, b) = (outline[k], outline[(k + 1) % outline.len()]);
            if (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0) {
                inside = !inside;
            }
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The M26A1 at Low charge, as the data gives it.
    fn m26a1() -> Projectile {
        Projectile {
            velocity: 180.0,
            gravity: Some(9.81),
            drag_constant: Some(2.4310831814140767e-5),
            lifetime: Some(60.0),
            submunitions: Some(150.0),
            submunition_angular_dispersion: Some(32.5),
            submunition_deploy_factor: Some(0.75),
            ..Projectile::default()
        }
    }

    const FLAT: fn(f64, f64) -> f64 = |_, _| 0.0;

    #[test]
    fn the_axes_walk_the_square_in_equal_shares() {
        let axes: Vec<(f64, f64)> = (0..AXES).map(axis).collect();
        for (e, u) in &axes {
            assert!(((e * e + u * u).sqrt() - 1.0).abs() < 1e-12 && *u >= 0.0);
        }
        // Mirrored left and right; directions near the square's corners come closer together than
        // the middle of its sides.
        for k in 0..AXES / 2 {
            let (a, b) = (axes[k], axes[AXES - 1 - k]);
            assert!((a.0 + b.0).abs() < 1e-12 && (a.1 - b.1).abs() < 1e-12);
        }
        let angle = |k: usize| axes[k].1.atan2(axes[k].0).to_degrees();
        assert!(angle(1) - angle(0) > angle(AXES / 4) - angle(AXES / 4 - 1));
    }

    #[test]
    fn east_and_west_spread_sideways_north_and_south_along() {
        let p = m26a1();
        let launch = LaunchPoint::default();
        let widths = |azimuth: f64| {
            let f = footprint(&p, &launch, 15.0, azimuth, FLAT).expect("splits");
            (f.length_m, f.width_m)
        };
        let (east_along, east_across) = widths(90.0);
        let (north_along, north_across) = widths(0.0);
        assert!(east_across > 3.0 * east_along, "east {east_along} x {east_across}");
        assert!(north_along > 2.0 * north_across, "north {north_along} x {north_across}");
        // The two directions of an axis are alike.
        let (west_along, west_across) = widths(270.0);
        assert!((west_along - east_along).abs() < 3.0 && (west_across - east_across).abs() < 3.0);
    }

    #[test]
    fn the_outlines_hold_their_shares_and_the_footprint_repeats() {
        let p = m26a1();
        let launch = LaunchPoint::fixed(2.5, 13.5);
        for (elevation, azimuth) in [(12.0, 200.0), (15.0, 90.0), (5.0, 33.0)] {
            let points = scatter(&p, &launch, elevation, azimuth, FLAT).expect("splits");
            assert_eq!(points.len(), AXES * ANGLES, "all land on flat ground");
            let f = footprint(&p, &launch, elevation, azimuth, FLAT).expect("splits");
            assert_eq!(f, footprint(&p, &launch, elevation, azimuth, FLAT).expect("splits"));
            let share = |o: &Outlines| points.iter().filter(|&&q| encloses(o, q)).count() as f64 / points.len() as f64;
            assert!((share(&f.outer) - 0.9).abs() < 0.05, "outer holds {} at {elevation}/{azimuth}", share(&f.outer));
            assert!((share(&f.inner) - 0.5).abs() < 0.08, "inner holds {} at {elevation}/{azimuth}", share(&f.inner));
            assert!(f.reach_across_m >= f.width_m / 2.0 - 1.0);
            // Mirrored about the line of fire, as the axes are for the opposite way round.
            assert!(f.centre.1.abs() < 5.0, "centre {:?}", f.centre);
        }
    }

    #[test]
    fn a_shell_on_the_ground_before_it_splits_does_not_spread() {
        let p = m26a1();
        // A hill 200 m out stops it long before the split.
        assert!(footprint(&p, &LaunchPoint::default(), 10.0, 90.0, |x, _| if x > 200.0 { 500.0 } else { 0.0 }).is_none());
        // 3VO28 has so much drag that it is down before the split time.
        let heavy = Projectile { velocity: 207.0, drag_constant: Some(0.009072919583567323), lifetime: Some(45.0), submunitions: Some(40.0), submunition_angular_dispersion: Some(15.0), submunition_deploy_factor: Some(0.8), gravity: Some(9.81), ..Projectile::default() };
        assert!(footprint(&heavy, &LaunchPoint::default(), 20.0, 90.0, FLAT).is_none());
        // Ground left unchecked (infinitely low) until past the split, a plateau 200 m up from
        // there: the bomblets under it come down at its edge, none lost to an infinite
        // interpolation.
        let plateau = |x: f64, _: f64| if x < 1100.0 { f64::NEG_INFINITY } else { 200.0 };
        let points = scatter(&m26a1(), &LaunchPoint::default(), 12.0, 90.0, plateau).expect("splits");
        assert!(points.iter().all(|p| p.0.is_finite() && p.1.is_finite() && p.0 >= 1099.0), "{points:?}");
        // A shell without bomblets does not spread.
        assert!(footprint(&Projectile { velocity: 400.0, ..Projectile::default() }, &LaunchPoint::default(), 20.0, 90.0, FLAT).is_none());
    }

    #[test]
    fn disperses_follows_the_split_delay_across_cluster_shells() {
        // M26A1 charges with the M269 launch point: a flat uphill shot with High charge hits the
        // target before its split delay, while Medium and Low split well before landing.
        let m26_high = Projectile { velocity: 420.0, submunition_angular_dispersion: Some(10.0), submunition_deploy_factor: Some(0.85), ..m26a1() };
        let m26_med = Projectile { velocity: 300.0, submunition_angular_dispersion: Some(15.0), submunition_deploy_factor: Some(0.80), ..m26a1() };
        let m26_low = m26a1();
        let m269 = LaunchPoint { height_m: 0.47, ahead_m: -6.6, right_m: 1.1, arm_m: 4.43, arm_deg: 15.4 };
        let (bh, bm, bl) = (
            super::super::Ballistics::new(m26_high.clone()),
            super::super::Ballistics::new(m26_med.clone()),
            super::super::Ballistics::new(m26_low.clone()),
        );
        // At 780 m, +5 m: High hits the target before its split delay, while Medium and Low split.
        let ah = m269.arcs(&bh, 780.0, 5.0).0.unwrap();
        let am = m269.arcs(&bm, 780.0, 5.0).0.unwrap();
        let al = m269.arcs(&bl, 780.0, 5.0).0.unwrap();
        assert_eq!(m26_high.disperses(ah.elevation, ah.time_of_flight), Some(false), "high +5 {ah:?} delay {:?}", m26_high.split_delay(ah.elevation));
        assert_eq!(m26_med.disperses(am.elevation, am.time_of_flight), Some(true), "med +5 {am:?}");
        assert_eq!(m26_low.disperses(al.elevation, al.time_of_flight), Some(true), "low +5 {al:?}");
        // At 780 m, +10 m: both High and Medium fail to disperse, while Low splits well before landing.
        let ah10 = m269.arcs(&bh, 780.0, 10.0).0.unwrap();
        let am10 = m269.arcs(&bm, 780.0, 10.0).0.unwrap();
        let al10 = m269.arcs(&bl, 780.0, 10.0).0.unwrap();
        assert_eq!(m26_high.disperses(ah10.elevation, ah10.time_of_flight), Some(false), "high +10 {ah10:?}");
        assert_eq!(m26_med.disperses(am10.elevation, am10.time_of_flight), Some(false), "med +10 {am10:?}");
        assert_eq!(m26_low.disperses(al10.elevation, al10.time_of_flight), Some(true), "low +10 {al10:?}");
        // Level ground at the same distance gives High enough flight time to split.
        let af = m269.arcs(&bh, 780.0, 0.0).0.unwrap();
        assert_eq!(m26_high.disperses(af.elevation, af.time_of_flight), Some(true), "level {af:?}");
        // Zero or depressed elevation yields a non-positive delay (splits on the first frame).
        assert_eq!(m26_high.disperses(0.0, 0.5), Some(true));
        assert_eq!(m26_high.disperses(-1.0, 0.5), Some(true));
        // Exceeding lifetime does not disperse (M26A1 High at 60 s lifetime: delay > 60 s at 60 deg).
        assert_eq!(m26_high.disperses(60.0, 70.0), Some(false));

        // TOS-1A Incendiary (35 submunitions, 25 deg spread, 0.70 deploy, 30 s lifetime): flat
        // uphill shot fails to disperse while a higher arc splits before landing.
        let tos = Projectile {
            velocity: 180.0,
            gravity: Some(9.81),
            drag_constant: Some(2.4310831814140767e-5),
            lifetime: Some(30.0),
            submunitions: Some(35.0),
            submunition_angular_dispersion: Some(25.0),
            submunition_deploy_factor: Some(0.70),
            ..Projectile::default()
        };
        let tos_b = super::super::Ballistics::new(tos.clone());
        let (tos_low, tos_high) = tos_b.arcs(300.0, 20.0);
        let tl = tos_low.unwrap();
        assert_eq!(tos.disperses(tl.elevation, tl.time_of_flight), Some(false), "tos low {tl:?}");
        if let Some(th) = tos_high {
            assert_eq!(tos.disperses(th.elevation, th.time_of_flight), Some(true), "tos high {th:?}");
        }
        // High drag cluster shells (3VO28 / 3VO15): drag lands the shell before its drag-free delay.
        let heavy_3vo28 = Projectile {
            velocity: 207.0,
            gravity: Some(9.81),
            drag_constant: Some(0.009072919583567323),
            lifetime: Some(45.0),
            submunitions: Some(40.0),
            submunition_angular_dispersion: Some(15.0),
            submunition_deploy_factor: Some(0.8),
            ..Projectile::default()
        };
        let (low_28, _) = super::super::Ballistics::new(heavy_3vo28.clone()).arcs(200.0, 0.0);
        let a28 = low_28.unwrap();
        assert_eq!(heavy_3vo28.disperses(a28.elevation, a28.time_of_flight), Some(false), "3VO28 {a28:?}");

        // High-velocity cluster shell with normal drag can still land before split delay at mid-angle.
        let fast_3vo28 = Projectile { velocity: 828.0, drag_constant: Some(7.5e-5), ..heavy_3vo28 };
        let (_, t15) = super::super::impact(&fast_3vo28, 15.0, |_| 0.0).unwrap();
        assert_eq!(fast_3vo28.disperses(15.0, t15), Some(false), "fast 3VO28 t={t15} delay={:?}", fast_3vo28.split_delay(15.0));

        // Non-cluster shells and shells with zero dispersion (such as top-attack DM702A1) return None.
        let he = Projectile { velocity: 400.0, ..Projectile::default() };
        assert_eq!(he.split_delay(10.0), None);
        assert_eq!(he.disperses(10.0, 5.0), None);
        let top_attack = Projectile { velocity: 400.0, submunitions: Some(2.0), submunition_angular_dispersion: Some(0.0), ..Projectile::default() };
        assert_eq!(top_attack.disperses(20.0, 10.0), None);

        // Passing an explicit 3D impact time lets a shell clear an overhead roof on the way to split,
        // and suppresses dispersal when the impact is at or before the split delay.
        let delay = m26_low.split_delay(10.0).unwrap();
        let roof = |x: f64, _: f64| if (200.0..230.0).contains(&x) { 500.0 } else { 0.0 };
        assert!(footprint(&m26_low, &LaunchPoint::default(), 10.0, 90.0, roof).is_none());
        assert!(footprint_with_impact(&m26_low, &LaunchPoint::default(), 10.0, 90.0, Some(delay + 1.0), roof).is_some());
        assert!(footprint_with_impact(&m26_low, &LaunchPoint::default(), 10.0, 90.0, Some(delay), FLAT).is_none());
    }
}
