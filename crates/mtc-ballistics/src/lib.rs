//! Artillery ballistics, ported from the upstream calculator (`math.ts` of
//! grand-hawk/artillery-calculator at 8c83e02) and checked against its output on every projectile
//! of the gun data (`fixtures/ballistics/golden.json`).
//!
//! The flight is stepped like the game's: 1/60 s frames, each split into sub-steps of at most
//! about `SUBSTEP_STUDS`, gravity then quadratic drag then position. One trajectory per degree
//! from −90° to 90° is traced once per projectile (`Ballistics::new`); an arc is found where the
//! height miss at the target distance changes sign between two of them and refined by bisection
//! on freshly shot trajectories.
//!
//! Distances are in metres, heights relative to the gun, angles in degrees, times in seconds.
//! The integration is the original's step by step (the game's own is the same), so results match it
//! to rounding.

use serde::Deserialize;

mod cluster;
pub use cluster::{Footprint, Outlines, encloses, footprint, footprint_with_impact, scatter, scatter_with_impact};

/// In-game gravity (m/s²), the default.
const G: f64 = 9.81;
/// Air density (kg/m³) of the blast formula.
const AIR_DENSITY: f64 = 1.2;
/// The game's frame step: the trajectory depends on it.
const FRAME_STEP: f64 = 1.0 / 60.0;
const SUBSTEP_STUDS: f64 = 20.0;
/// Traced trajectories keep every this many frames.
const FRAMES_PER_SAMPLE: u32 = 3;
const MIN_ANGLE: i32 = -90;
const MAX_ANGLE: i32 = 90;
/// Height (m) below the gun at which a trajectory stops being traced.
const MIN_HEIGHT: f64 = -3000.0;
const REFINE_ITERATIONS: u32 = 20;
/// Largest height miss (m) for a refined angle to count as a solution.
const REFINE_TOLERANCE: f64 = 1.0;

/// A projectile's physics, as in the gun data (missing values take the game's defaults).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Projectile {
    /// Muzzle velocity, m/s.
    pub velocity: f64,
    /// Gravitational acceleration, m/s² (default `G`).
    pub gravity: Option<f64>,
    /// Quadratic drag constant, 1/m (default 0).
    pub drag_constant: Option<f64>,
    /// Seconds before the projectile despawns (default: never).
    pub lifetime: Option<f64>,
    pub submunitions: Option<f64>,
    /// Full spread angle of the submunitions, degrees.
    pub submunition_angular_dispersion: Option<f64>,
    /// Share of the apex time at which the submunitions deploy.
    pub submunition_deploy_factor: Option<f64>,
    /// kg.
    pub explosive_mass: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arc {
    /// Elevation, degrees.
    pub elevation: f64,
    pub time_of_flight: f64,
}

/// Studs to metres (5 studs = 1.8 m).
pub fn studs_to_meters(s: f64) -> f64 {
    s / (5.0 / 1.8)
}

pub fn meters_to_studs(m: f64) -> f64 {
    m * (5.0 / 1.8)
}

/// The speed of a velocity (the game's `Vector3.Magnitude`).
fn magnitude(x: f64, y: f64, z: f64) -> f64 {
    (x * x + y * y + z * z).sqrt()
}

#[derive(Clone, Copy, Debug)]
struct Flight {
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    time: f64,
}

fn launch(v: f64, elevation: f64) -> Flight {
    let radians = (elevation * std::f64::consts::PI) / 180.0;
    Flight { x: 0.0, y: 0.0, z: 0.0, vx: v * radians.cos(), vy: v * radians.sin(), vz: 0.0, time: 0.0 }
}

fn in_flight(f: &Flight, p: &Projectile) -> bool {
    f.time <= p.lifetime.unwrap_or(f64::INFINITY) && f.y > MIN_HEIGHT && f.vx > 0.0
}

fn step_frame(f: &mut Flight, p: &Projectile) {
    let gravity = p.gravity.unwrap_or(G);
    let drag = p.drag_constant.unwrap_or(0.0);
    let speed = magnitude(f.vx, f.vy, f.vz);
    let substeps = ((meters_to_studs(speed) * FRAME_STEP) / SUBSTEP_STUDS).max(1.0).round();
    let dt = FRAME_STEP / substeps;
    for _ in 0..substeps as u32 {
        f.vy -= gravity * dt;
        let scale = (-drag * magnitude(f.vx, f.vy, f.vz) * dt).exp();
        f.vx *= scale;
        f.vy *= scale;
        f.vz *= scale;
        f.x += f.vx * dt;
        f.y += f.vy * dt;
        f.z += f.vz * dt;
    }
    f.time += FRAME_STEP;
}

fn has_landed(f: &Flight, h: f64) -> bool {
    f.vy < 0.0 && f.y < h
}

/// Height miss at distance `d` for a target at height `h` (−∞ when the projectile falls short,
/// NaN when it despawns above the target), and the time of flight.
fn shoot(p: &Projectile, elevation: f64, d: f64, h: f64) -> (f64, f64) {
    let mut f = launch(p.velocity, elevation);
    while in_flight(&f, p) {
        let (x, y, time) = (f.x, f.y, f.time);
        step_frame(&mut f, p);
        if f.x >= d {
            let fraction = (d - x) / (f.x - x);
            return (y + (f.y - y) * fraction - h, time + FRAME_STEP * fraction);
        }
    }
    (if f.y < h { f64::NEG_INFINITY } else { f64::NAN }, f64::NAN)
}

struct Trajectory {
    xs: Vec<f64>,
    ys: Vec<f64>,
}

impl Trajectory {
    /// Horizontal distance (m) where it comes down through height `h`, interpolated between
    /// samples; `None` when it ends above `h`.
    fn landing(&self, h: f64) -> Option<f64> {
        let last = self.xs.len() - 1;
        if self.ys[last] >= h {
            return None;
        }
        let mut i = last;
        while i > 0 && self.ys[i - 1] < h {
            i -= 1;
        }
        if i == 0 {
            return None;
        }
        let fraction = (self.ys[i - 1] - h) / (self.ys[i - 1] - self.ys[i]);
        Some(self.xs[i - 1] + (self.xs[i] - self.xs[i - 1]) * fraction)
    }
}

fn miss_on(t: &Trajectory, d: f64, h: f64) -> f64 {
    let last = t.xs.len() - 1;
    if t.xs[last] < d {
        return if t.ys[last] < h { f64::NEG_INFINITY } else { f64::NAN };
    }
    let (mut low, mut high) = (0usize, last);
    while high - low > 1 {
        let middle = (low + high) / 2;
        if t.xs[middle] < d {
            low = middle;
        } else {
            high = middle;
        }
    }
    let fraction = (d - t.xs[low]) / (t.xs[high] - t.xs[low]);
    t.ys[low] + (t.ys[high] - t.ys[low]) * fraction - h
}

/// Bisects the elevation between `short` and `long` until the shot passes the target as seen from
/// where it leaves at that elevation (`target`: its distance and height).
fn refine_arc(p: &Projectile, short: f64, long: f64, target: &impl Fn(f64) -> (f64, f64)) -> Option<Arc> {
    let (mut short, mut long) = (short, long);
    for _ in 0..REFINE_ITERATIONS {
        let middle = (short + long) / 2.0;
        let (d, h) = target(middle);
        if shoot(p, middle, d, h).0 < 0.0 {
            short = middle;
        } else {
            long = middle;
        }
    }
    let elevation = (short + long) / 2.0;
    let (d, h) = target(elevation);
    let (miss, time_of_flight) = shoot(p, elevation, d, h);
    (miss.abs() < REFINE_TOLERANCE).then_some(Arc { elevation, time_of_flight })
}

/// One projectile's traced trajectories (one per degree), for arcs and maximum range.
pub struct Ballistics {
    projectile: Projectile,
    trajectories: Vec<Trajectory>,
}

impl Ballistics {
    pub fn new(projectile: Projectile) -> Self {
        let trajectories = (MIN_ANGLE..=MAX_ANGLE)
            .map(|elevation| {
                let mut f = launch(projectile.velocity, f64::from(elevation));
                let (mut xs, mut ys) = (vec![0.0], vec![0.0]);
                let mut frame = 1u32;
                while in_flight(&f, &projectile) {
                    step_frame(&mut f, &projectile);
                    if frame % FRAMES_PER_SAMPLE == 0 {
                        xs.push(f.x);
                        ys.push(f.y);
                    }
                    frame += 1;
                }
                Trajectory { xs, ys }
            })
            .collect();
        Self { projectile, trajectories }
    }

    pub fn projectile(&self) -> &Projectile {
        &self.projectile
    }

    /// Low and high arcs to a target `d` m away at height `h` (relative to the gun); `None` where
    /// the projectile cannot reach it on that arc.
    pub fn arcs(&self, d: f64, h: f64) -> (Option<Arc>, Option<Arc>) {
        self.arcs_from(&LaunchPoint::default(), d, h)
    }

    /// `arcs` to a target `d` m from the arrow and `h` above its ground, fired from `from`: the
    /// muzzle moves with the elevation, so each elevation tried sees the target from where the
    /// shell leaves at it.
    pub fn arcs_from(&self, from: &LaunchPoint, d: f64, h: f64) -> (Option<Arc>, Option<Arc>) {
        if !(d > 0.0) {
            return (None, None);
        }
        let target = |e: f64| from.seen(e, d, h);
        let misses: Vec<f64> = (MIN_ANGLE..).zip(&self.trajectories).map(|(e, t)| {
            let (d, h) = target(f64::from(e));
            miss_on(t, d, h)
        }).collect();
        let (mut low, mut high) = (None, None);
        for i in 1..misses.len() {
            let elevation = f64::from(MIN_ANGLE + i as i32);
            if low.is_none() && misses[i - 1] < 0.0 && misses[i] >= 0.0 {
                low = refine_arc(&self.projectile, elevation - 1.0, elevation, &target);
            }
            if misses[i - 1] >= 0.0 && misses[i] < 0.0 {
                high = refine_arc(&self.projectile, elevation, elevation - 1.0, &target).or(high);
            }
        }
        (low, high)
    }

    /// Whether some arc reaches a target `d` m away at height `h`: the traced trajectories cross
    /// it, as `arcs` finds them before refining (a fraction of its cost).
    pub fn reaches(&self, d: f64, h: f64) -> bool {
        if !(d > 0.0) {
            return false;
        }
        let misses: Vec<f64> = self.trajectories.iter().map(|t| miss_on(t, d, h)).collect();
        misses.windows(2).any(|w| (w[0] < 0.0 && w[1] >= 0.0) || (w[0] >= 0.0 && w[1] < 0.0))
    }

    /// The greatest range (m) at height `h` over the traced trajectories (one per degree), and
    /// the elevation that gives it: what the trajectories alone say, as `reaches` does.
    fn traced_max_range(&self, h: f64) -> (f64, i32) {
        let mut max_range = 0.0f64;
        let mut max_elevation = MIN_ANGLE;
        for (index, t) in self.trajectories.iter().enumerate() {
            if let Some(range) = t.landing(h)
                && range > max_range
            {
                max_range = range;
                max_elevation = MIN_ANGLE + index as i32;
            }
        }
        (max_range, max_elevation)
    }

    /// Shortest and longest range (m) on ground at height `h` for elevations `min_e..=max_e` (the
    /// gun's limits; whole degrees, the traced trajectories): range rises with elevation up to
    /// about 45° and falls after, so the gun reaches every range between the two by some
    /// elevation. `None` when no elevation in the limits lands.
    pub fn band(&self, h: f64, min_e: f64, max_e: f64) -> Option<(f64, f64)> {
        self.band_from(&LaunchPoint::default(), h, min_e, max_e)
    }

    /// `band` fired from `from`, ranges from the arrow, on ground `h` above its ground.
    pub fn band_from(&self, from: &LaunchPoint, h: f64, min_e: f64, max_e: f64) -> Option<(f64, f64)> {
        let first = (min_e.ceil() as i32).max(MIN_ANGLE);
        let last = (max_e.floor() as i32).min(MAX_ANGLE);
        let at = |e: i32| {
            let (ahead, up) = from.muzzle(f64::from(e));
            self.trajectories.get((e - MIN_ANGLE) as usize).and_then(|t| t.landing(h - up)).map(|r| r + ahead)
        };
        let longest = (first..=last).filter_map(at).fold(None, |m: Option<f64>, r| Some(m.map_or(r, |m| m.max(r))))?;
        let shortest = [at(first), at(last)].into_iter().flatten().fold(longest, f64::min);
        Some((shortest, longest))
    }

    /// Maximum range (m) to a target at height `h`.
    pub fn max_range(&self, h: f64) -> f64 {
        let (mut max_range, max_elevation) = self.traced_max_range(h);
        let mut landed = f64::from(max_elevation);
        let mut despawned = f64::from(max_elevation + 1);
        if !landing_range(&self.projectile, despawned, h).is_nan() {
            return max_range;
        }
        for _ in 0..REFINE_ITERATIONS {
            let middle = (landed + despawned) / 2.0;
            let range = landing_range(&self.projectile, middle, h);
            if range.is_nan() {
                despawned = middle;
            } else {
                landed = middle;
                max_range = max_range.max(range);
            }
        }
        max_range
    }
}

/// Whether a projectile reaches a target, kept as its maximum range over a ladder of heights: a
/// few hundred bytes instead of the traced trajectories (for shells merely on offer, such as the
/// loading menu's other cards). Some arc reaches a target `d` m away at height `h` exactly when
/// `d` is within the maximum range at `h`; between rungs the range is interpolated.
#[derive(Clone, Debug, PartialEq)]
pub struct ReachTable {
    lowest: f64,
    step: f64,
    ranges: Vec<f64>,
}

impl ReachTable {
    /// Heights the table covers relative to the gun (m) and its step.
    pub const LOWEST_M: f64 = -400.0;
    pub const HIGHEST_M: f64 = 400.0;
    pub const STEP_M: f64 = 10.0;

    /// From the traced trajectories, as `Ballistics::reaches` judges (no refining: a table costs
    /// well under a millisecond).
    pub fn new(b: &Ballistics) -> Self {
        let rungs = ((Self::HIGHEST_M - Self::LOWEST_M) / Self::STEP_M).round() as usize + 1;
        let ranges = (0..rungs).map(|k| b.traced_max_range(Self::LOWEST_M + Self::STEP_M * k as f64).0).collect();
        Self { lowest: Self::LOWEST_M, step: Self::STEP_M, ranges }
    }

    /// Whether some arc reaches `d` m away at height `h` (outside the table's heights: no).
    pub fn reaches(&self, d: f64, h: f64) -> bool {
        let at = (h - self.lowest) / self.step;
        if !(d > 0.0) || at < 0.0 || at > (self.ranges.len() - 1) as f64 {
            return false;
        }
        let k = (at.floor() as usize).min(self.ranges.len() - 2);
        let f = at - k as f64;
        d <= self.ranges[k] + (self.ranges[k + 1] - self.ranges[k]) * f
    }
}

/// Horizontal distance (m) at which a shot at `elevation` comes down to height `h`; NaN when it
/// despawns first.
pub fn landing_range(p: &Projectile, elevation: f64, h: f64) -> f64 {
    let mut f = launch(p.velocity, elevation);
    while in_flight(&f, p) {
        step_frame(&mut f, p);
        if has_landed(&f, h) {
            return f.x;
        }
    }
    f64::NAN
}

/// Ground this close to the gun (m) is not hit: the heightmap's steps and the vehicle itself.
const MUZZLE_CLEAR_M: f64 = 30.0;

/// The ground is looked at this often (m) along each frame's flight: a flat full-charge shot covers
/// 11 m a frame, and a crest a heightmap cell or two wide between two frames' points is still in
/// its way (the game tests the whole segment; in one recorded case, with objective A 478 m out,
/// a crest at 359 m lay between frame points).
const GROUND_SAMPLE_M: f64 = 2.0;

/// Where a shot at `elevation` hits the ground, `ground(x)` being the ground's height (m, relative
/// to the gun) at horizontal distance `x` (m) along the shot: the distance and the time of flight,
/// where it first passes below the ground, on the way up too (a hill in front stops a low arc; the
/// upstream solutions know only the target's height, so an arc they give over a hill shows here
/// where the hill takes it). Each frame's flight is taken as straight and the ground looked at
/// every `GROUND_SAMPLE_M` along it. Where the ground in between stays below the arc, an arc to a
/// target comes down on it. `None` when it despawns first.
pub fn impact(p: &Projectile, elevation: f64, ground: impl Fn(f64) -> f64) -> Option<(f64, f64)> {
    let mut f = launch(p.velocity, elevation);
    // The last point looked at: distance, height above the ground, time.
    let mut last: (f64, f64, f64) = (f.x, 0.0, f.time);
    while in_flight(&f, p) {
        let (x0, y0, t0) = (f.x, f.y, f.time);
        step_frame(&mut f, p);
        let samples = ((f.x - x0).abs() / GROUND_SAMPLE_M).ceil().max(1.0);
        for j in 1..=samples as u32 {
            let u = f64::from(j) / samples;
            let (x, t) = (x0 + (f.x - x0) * u, t0 + (f.time - t0) * u);
            let above = y0 + (f.y - y0) * u - ground(x);
            if x >= MUZZLE_CLEAR_M && above < 0.0 {
                // Between the last point and this one; at this one where the last had no ground
                // under it (`ground` infinitely low there: a caller's unchecked stretch).
                let k = match last.1 {
                    h if h.is_infinite() => 1.0,
                    h if h > 0.0 => h / (h - above),
                    _ => 0.0,
                };
                return Some((last.0 + (x - last.0) * k, last.2 + (t - last.2) * k));
            }
            last = (x, above, t);
        }
    }
    None
}

/// The path of a shot at `elevation` (horizontal m, height m, one point a frame) up to `max_x` m out
/// or until it comes down `below` m under the launch height, for drawing a terrain profile.
pub fn trajectory(p: &Projectile, elevation: f64, max_x: f64, below: f64) -> Vec<(f64, f64)> {
    let mut f = launch(p.velocity, elevation);
    let mut points = vec![(0.0, 0.0)];
    while in_flight(&f, p) && f.x < max_x && !(f.vy < 0.0 && f.y < -below) {
        step_frame(&mut f, p);
        points.push((f.x, f.y));
    }
    points
}

/// Path length (m) travelled by a projectile launched at `elevation` (degrees) until it reaches
/// horizontal distance `d` (m) from launch, interpolated on the final frame as `shoot` does.
/// `f64::NAN` if it stops before `d`.
pub fn path_length_m(p: &Projectile, elevation: f64, d: f64) -> f64 {
    if !d.is_finite() || d < 0.0 {
        return f64::NAN;
    }
    if d == 0.0 {
        return 0.0;
    }
    let mut f = launch(p.velocity, elevation);
    let mut length = 0.0;
    while in_flight(&f, p) {
        let (x, y) = (f.x, f.y);
        step_frame(&mut f, p);
        let seg = (f.x - x).hypot(f.y - y);
        if f.x >= d {
            let fraction = (d - x) / (f.x - x);
            return length + seg * fraction;
        }
        length += seg;
    }
    f64::NAN
}

/// Reach tests take the muzzle at this elevation (degrees): its few metres of travel only matter at
/// the very limit of the range.
const REACH_ELEVATION: f64 = 30.0;

/// Where the shell leaves the gun, relative to the player's arrow on the map. The muzzle swings
/// about the gun's trunnions on an arm, so it rises and draws back as the gun is laid higher, and
/// sits `right_m` to the right of the line of fire; a point measured as one has no arm. The
/// functions above launch from the ground at the arrow, as the upstream calculator does
/// (`LaunchPoint::default()` is that). Distances in and out are from the arrow, heights relative to
/// the ground under it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LaunchPoint {
    /// The trunnions' (or the point's) height above the ground under the arrow, m.
    pub height_m: f64,
    /// ...and distance ahead of the arrow along the line of fire, m.
    pub ahead_m: f64,
    pub right_m: f64,
    /// From the trunnions to the muzzle: the length (m) and its angle above the bore (degrees).
    pub arm_m: f64,
    pub arm_deg: f64,
}

impl LaunchPoint {
    /// A point that does not move with the elevation.
    pub const fn fixed(height_m: f64, ahead_m: f64) -> Self {
        Self { height_m, ahead_m, right_m: 0.0, arm_m: 0.0, arm_deg: 0.0 }
    }

    /// The same gun for an arrow `forward` m along the bore and `right` m beside it from the
    /// gunner's seat, which the point is relative to: the arrow marks the player's own seat.
    pub fn from_seat(&self, forward: f64, right: f64) -> Self {
        Self { ahead_m: self.ahead_m - forward, right_m: self.right_m - right, ..*self }
    }

    /// The muzzle laid at `elevation` (degrees): m ahead of the arrow and above its ground.
    pub fn muzzle(&self, elevation: f64) -> (f64, f64) {
        if self.arm_m == 0.0 {
            return (self.ahead_m, self.height_m);
        }
        let (up, ahead) = (elevation + self.arm_deg).to_radians().sin_cos();
        (self.ahead_m + self.arm_m * ahead, self.height_m + self.arm_m * up)
    }

    /// A target `d` m out at height `h` as the muzzle laid at `elevation` sees it.
    pub fn seen(&self, elevation: f64, d: f64, h: f64) -> (f64, f64) {
        let (ahead, up) = self.muzzle(elevation);
        (d - ahead, h - up)
    }

    /// A target as the muzzle sees it, for `Ballistics::reaches` and `ReachTable::reaches`.
    pub fn target(&self, d: f64, h: f64) -> (f64, f64) {
        self.seen(REACH_ELEVATION, d, h)
    }

    /// `Ballistics::arcs` to a target from the arrow.
    pub fn arcs(&self, b: &Ballistics, d: f64, h: f64) -> (Option<Arc>, Option<Arc>) {
        b.arcs_from(self, d, h)
    }

    /// The azimuth to lay on a target `d` m out along `bearing` (degrees), the shell leaving
    /// `right_m` beside the arrow's line.
    pub fn aim_azimuth(&self, bearing: f64, d: f64) -> f64 {
        if d <= self.right_m.abs() {
            return bearing;
        }
        (bearing - (self.right_m / d).asin().to_degrees()).rem_euclid(360.0)
    }

    /// `impact` from the launch point: `ground(x)` is the ground's height at `x` m from the arrow.
    pub fn impact(&self, p: &Projectile, elevation: f64, ground: impl Fn(f64) -> f64) -> Option<(f64, f64)> {
        let (ahead, up) = self.muzzle(elevation);
        impact(p, elevation, |x| ground(x + ahead) - up).map(|(x, t)| (x + ahead, t))
    }

    /// `landing_range` from the launch point down to ground at height `h`.
    pub fn landing_range(&self, p: &Projectile, elevation: f64, h: f64) -> f64 {
        let (ahead, up) = self.muzzle(elevation);
        landing_range(p, elevation, h - up) + ahead
    }

    /// `trajectory` from the launch point, up to `max_x` m from the arrow or `below` m under the
    /// arrow's ground.
    pub fn trajectory(&self, p: &Projectile, elevation: f64, max_x: f64, below: f64) -> Vec<(f64, f64)> {
        let (ahead, up) = self.muzzle(elevation);
        trajectory(p, elevation, max_x - ahead, below + up).into_iter().map(|(x, y)| (x + ahead, y + up)).collect()
    }

    /// `Ballistics::band` on ground at height `h`.
    pub fn band(&self, b: &Ballistics, h: f64, min_e: f64, max_e: f64) -> Option<(f64, f64)> {
        b.band_from(self, h, min_e, max_e)
    }
}

/// Azimuth (0–360°) from position 1 to position 2 (map coordinates, y down; 0° is up).
pub fn azimuth(x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let radians = (y2 - y1).atan2(x2 - x1);
    ((90.0 + (radians * 180.0) / std::f64::consts::PI + 360.0) % 360.0).abs()
}

pub fn distance(x1: f64, y1: f64, x2: f64, y2: f64, z1: f64, z2: f64) -> f64 {
    let (dx, dy, dz) = (x2 - x1, y2 - y1, z2 - z1);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Map size in studs from its grid size in metres.
pub fn map_size(grid_m: f64, grids: f64) -> f64 {
    meters_to_studs(grid_m) * grids
}

/// Blast diameter (studs) of `mass` kg of explosive: cap multiplier `c`, blast multiplier `b`,
/// explosive constant `a` (the game uses 1, 1, 0.07 with air density 1.2).
pub fn blast_diameter(mass: f64, c: f64, b: f64, a: f64) -> f64 {
    let range = (1.0 / a) * ((mass / AIR_DENSITY).powf(1.0 / 3.0) / 0.1);
    range.min(500.0 * c) * b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reach_tables_agree_with_the_trajectories() {
        // M107 at Low and High charge: away from the range limit the table and the traced
        // trajectories agree; at the limit they differ by under a metre of range.
        for velocity in [207.0, 684.0] {
            let b = Ballistics::new(Projectile {
                velocity,
                gravity: Some(9.81),
                drag_constant: Some(7.5e-5),
                lifetime: Some(60.0),
                ..Projectile::default()
            });
            let table = ReachTable::new(&b);
            for h in [-250.0, -37.0, 0.0, 12.5, 60.0, 143.0] {
                let limit = b.traced_max_range(h).0;
                for d in (1..=400).map(|k| f64::from(k) * 50.0) {
                    if (d - limit).abs() > 1.0 {
                        assert_eq!(table.reaches(d, h), b.reaches(d, h), "v {velocity} d {d} h {h} limit {limit}");
                    }
                }
            }
        }
    }

    #[test]
    fn band_spans_what_the_limits_reach() {
        // M107 High: a howitzer's limits (-3..75 deg) reach from next to the gun to the maximum
        // range (shots above ~40 deg outlive the 60 s lifetime and do not land).
        let b = Ballistics::new(Projectile { velocity: 684.0, gravity: Some(9.81), drag_constant: Some(7.5e-5), lifetime: Some(60.0), ..Projectile::default() });
        let (short, long) = b.band(0.0, -3.0, 75.0).expect("lands");
        assert!(short < 50.0, "{short}");
        assert!((long - b.traced_max_range(0.0).0).abs() < 1e-9, "{long}");
        // M107 Low within a mortar's limits (40..85 deg): from the range of the highest elevation.
        let b = Ballistics::new(Projectile { velocity: 207.0, gravity: Some(9.81), drag_constant: Some(7.5e-5), lifetime: Some(60.0), ..Projectile::default() });
        let (short, long) = b.band(0.0, 40.0, 85.0).expect("lands");
        assert!(short > 300.0 && short < long, "{short} {long}");
        for d in [short + 10.0, (short + long) / 2.0, long - 10.0] {
            assert!(b.reaches(d, 0.0), "{d}");
        }
    }

    #[test]
    fn reaches_agrees_with_arcs() {
        // M107 at Low and High charge (wiki data), targets from 100 m to past the maximum range,
        // level and on a 60 m rise.
        for velocity in [207.0, 684.0] {
            let b = Ballistics::new(Projectile {
                velocity,
                gravity: Some(9.81),
                drag_constant: Some(7.5e-5),
                lifetime: Some(60.0),
                ..Projectile::default()
            });
            for h in [0.0, 60.0] {
                for d in (1..=200).map(|k| f64::from(k) * 100.0) {
                    let (low, high) = b.arcs(d, h);
                    assert_eq!(b.reaches(d, h), low.is_some() || high.is_some(), "v {velocity} d {d} h {h}");
                }
            }
        }
    }

    #[test]
    fn a_shot_at_an_arc_comes_down_on_its_target() {
        // M107 Low and High: fired at an arc to a target with the ground in between below the arc
        // (level; a valley from the muzzle on; a rise halfway under a high arc), it comes down
        // within a metre of the target, at the arc's time.
        for velocity in [207.0, 684.0] {
            let p = Projectile { velocity, gravity: Some(9.81), drag_constant: Some(7.5e-5), lifetime: Some(60.0), ..Projectile::default() };
            let b = Ballistics::new(p.clone());
            for (d, h, high_only) in [(800.0, 0.0, false), (2400.0, 0.0, false), (3000.0, -60.0, false), (1500.0, 45.0, true)] {
                let (low, high) = b.arcs(d, h);
                for arc in [if high_only { None } else { low }, high].into_iter().flatten() {
                    let step = if h > 0.0 { d / 2.0 } else { MUZZLE_CLEAR_M };
                    let ground = |x: f64| if x > step { h } else { 0.0 };
                    let (x, t) = impact(&p, arc.elevation, ground).expect("lands");
                    assert!((x - d).abs() < 1.0 + d * 1e-3, "v {velocity} d {d} h {h} e {}: {x}", arc.elevation);
                    assert!((t - arc.time_of_flight).abs() < 0.05, "v {velocity} d {d} h {h}: {t} vs {}", arc.time_of_flight);
                }
            }
        }
        let p = Projectile { velocity: 684.0, gravity: Some(9.81), drag_constant: Some(7.5e-5), lifetime: Some(60.0), ..Projectile::default() };
        // A low arc to 2400 m on level ground with a 100 m rise from 1000 m on: it hits the rise,
        // within a ground sample of its face.
        let (low, _) = Ballistics::new(p.clone()).arcs(2400.0, 0.0);
        let (x, _) = impact(&p, low.expect("reaches").elevation, |x| if x >= 1000.0 { 100.0 } else { 0.0 }).expect("hits");
        assert!((x - 1000.0).abs() <= GROUND_SAMPLE_M, "{x}");
        // A crest 3 m wide between two frames' points (a flat full-charge shot covers 11 m a
        // frame) still stops it.
        let (low, _) = Ballistics::new(p.clone()).arcs(800.0, 0.0);
        let e = low.expect("reaches").elevation;
        let crest = |x: f64| if (500.0..503.0).contains(&x) { 40.0 } else { 0.0 };
        let (x, _) = impact(&p, e, crest).expect("hits the crest");
        assert!((497.0..503.0).contains(&x), "{x}");
        // Ground left unchecked (infinitely low) up to 100 m, a crest rising from there: met at
        // the crest, not lost to an infinite interpolation.
        let near = |x: f64| if x < 100.0 { f64::NEG_INFINITY } else if x < 110.0 { 30.0 } else { 0.0 };
        let (x, _) = impact(&p, e, near).expect("hits the crest past the unchecked stretch");
        assert!((100.0..=100.0 + GROUND_SAMPLE_M).contains(&x), "{x}");
        // Despawned in the air (a 60 s lifetime at 80 degrees and full charge): nowhere.
        assert!(impact(&p, 80.0, |_| 0.0).is_none());
    }

    /// The launch point at the arrow is the upstream model; a raised one lands farther on a flat
    /// shot, and the arc found for a target through `target` lands on it.
    #[test]
    fn a_launch_point_moves_the_shot_and_the_arcs_agree() {
        let p = Projectile { velocity: 350.0, gravity: Some(9.81), drag_constant: Some(9.652183153767759e-05), lifetime: Some(50.0), ..Projectile::default() };
        let at_arrow = LaunchPoint::default();
        assert_eq!(at_arrow.landing_range(&p, 2.5, 0.0), landing_range(&p, 2.5, 0.0));
        let d30 = LaunchPoint::fixed(1.3, 22.8);
        // On the debug map, Medium at 2.50 degrees landed 1061.4 m out (the model from the ground: 1014.8).
        let r = d30.landing_range(&p, 2.5, 0.0);
        assert!((r - 1061.4).abs() < 8.0, "{r}");
        // The arc solved for the target as the launch point sees it passes it within the solver's
        // tolerance (a height miss of `REFINE_TOLERANCE`).
        let (d, h) = d30.target(1500.0, 5.0);
        let (low, _) = Ballistics::new(p.clone()).arcs(d, h);
        let (miss, _) = shoot(&p, low.unwrap().elevation, d, h);
        assert!(miss.abs() <= REFINE_TOLERANCE, "{miss}");
        // Over flat ground `impact` agrees with `landing_range` (which stops at the frame after the
        // landing, up to a frame's flight on); the path starts at the launch point.
        let (x, _) = d30.impact(&p, 2.5, |_| 0.0).unwrap();
        assert!(x <= r && r - x < p.velocity / 60.0, "{x} {r}");
        let path = d30.trajectory(&p, 2.5, 500.0, 10.0);
        assert_eq!(path[0], (22.8, 1.3));
    }

    #[test]
    fn path_length_grows_with_arc_height_and_detects_time_fuze_limit() {
        // M107 Low Charge (171 m/s): at 2 000 m horizontal range both arcs land; the low arc stays
        // well under 2 880 m path length while the high arc climbs past it.
        let low_p = Projectile { velocity: 171.0, gravity: Some(9.81), drag_constant: Some(7.5e-5), lifetime: Some(45.0), ..Projectile::default() };
        let low_b = Ballistics::new(low_p.clone());
        let (low_2k, high_2k) = low_b.arcs(2000.0, 0.0);
        let low_len = path_length_m(&low_p, low_2k.expect("low 2 km").elevation, 2000.0);
        let high_len = path_length_m(&low_p, high_2k.expect("high 2 km").elevation, 2000.0);
        assert!(low_len > 2000.0 && low_len < 2500.0, "low 2 km path length {low_len}");
        assert!(high_len > 2880.0, "high 2 km path length {high_len}");

        // M107 Medium Charge (342 m/s): at 2 900 m even the low arc exceeds 2 880 m path length.
        let med_p = Projectile { velocity: 342.0, gravity: Some(9.81), drag_constant: Some(7.5e-5), lifetime: Some(45.0), ..Projectile::default() };
        let med_b = Ballistics::new(med_p.clone());
        let (low_2900, _) = med_b.arcs(2900.0, 0.0);
        let long_len = path_length_m(&med_p, low_2900.expect("low 2.9 km").elevation, 2900.0);
        assert!(long_len > 2880.0, "low 2.9 km path length {long_len}");
    }

    /// The muzzle of a swinging gun rises and draws back with the elevation; its arcs pass the
    /// target as seen from where each leaves, the band's ends land where `landing_range` says, and
    /// the azimuth is laid across the shell's side offset.
    #[test]
    fn a_swinging_muzzle_is_followed_by_the_arcs() {
        let p = Projectile { velocity: 350.0, gravity: Some(9.81), drag_constant: Some(9.652183153767759e-05), lifetime: Some(50.0), ..Projectile::default() };
        let b = Ballistics::new(p.clone());
        let gun = LaunchPoint { height_m: 1.0, ahead_m: 0.2, right_m: 1.1, arm_m: 8.8, arm_deg: -0.5 };
        let (level, raised) = (gun.muzzle(0.0), gun.muzzle(45.0));
        assert!(raised.0 < level.0 - 2.0 && raised.1 > level.1 + 5.0, "{level:?} {raised:?}");
        for d in [300.0, 1500.0, 4000.0] {
            let (low, high) = gun.arcs(&b, d, 12.0);
            for arc in [low, high].into_iter().flatten() {
                let (x, y) = gun.seen(arc.elevation, d, 12.0);
                assert!(shoot(&p, arc.elevation, x, y).0.abs() < REFINE_TOLERANCE, "{d} {arc:?}");
                // The path from the arrow passes the target at its height.
                let path = gun.trajectory(&p, arc.elevation, d + 50.0, 100.0);
                let w = path.windows(2).find(|w| w[0].0 <= d && d <= w[1].0).expect("reaches the target");
                let height = w[0].1 + (w[1].1 - w[0].1) * (d - w[0].0) / (w[1].0 - w[0].0);
                assert!((height - 12.0).abs() < 2.0 * REFINE_TOLERANCE, "{d} {arc:?} {height}");
            }
        }
        let (near, far) = gun.band(&b, 0.0, -5.0, 45.0).expect("lands");
        let longest = (-5..=45).map(|e| gun.landing_range(&p, f64::from(e), 0.0)).fold(0.0, f64::max);
        assert!((far - longest).abs() < 10.0 && near < far, "{near} {far} {longest}");
        // A shell leaving to the right of the arrow is laid a little left of the bearing.
        let laid = gun.aim_azimuth(90.0, 1000.0);
        assert!((laid - (90.0 - (0.0011f64).asin().to_degrees())).abs() < 1e-9, "{laid}");
        assert!((gun.aim_azimuth(0.01, 1000.0) - 359.947).abs() < 1e-2);
    }
}
