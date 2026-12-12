//! A line of fire on a map whose ground and obstacles we have (`mtc_maps::World`): where a shell
//! surely stops, what it may meet before that, and what stands on the line for the profiles.
//!
//! What cannot be destroyed (ground, houses, trenches) stops a shell for certain: a prediction ends
//! there, and the plan fires another arc or charge. Trees, fences and wrecks may have been
//! destroyed, which cannot be seen: they are only told, and the predicted landing stays where the
//! shell comes down without them.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use mtc_maps::line::{Beside, Line};
use mtc_maps::world::ThingKind;
use mtc_maps::{MapInfo, World};
use mtc_overlay::{BuildingLook, PathMeets, SceneSection, SceneStop, SceneThing, Scenery, ThingName, TreeLook};

/// Ground and things closer to the gun than this (m) stop nothing: the gun's place is known to a few
/// metres. Of 2 423 shots recorded on Fulvia Gap, those that did stop within 100 m stopped from
/// 60 m on; nearer, all that the data would have stopped flew on.
pub(crate) const FROM_M: f64 = 60.0;
/// A destructible thing nearer than this (m) is not told of: of 193 recorded shots with one on
/// their line between 15 and 100 m, three stopped at it (the trees around the guns' usual places
/// are the first to go); further out a quarter do, beyond 1 200 m half.
const MAY_FROM_M: f64 = 100.0;
/// Ground this far over an arc (m) still lets it pass when a target is planned: the gun's floor is
/// off by about as much where its place is a metre or two off.
const CLEARANCE_M: f64 = 0.25;
/// How near a shell's line a destructible thing's box must stand to be on it (m): once fired, and
/// when planned at the gun and at the target, in between evenly more (the player aims a little
/// beside the target's line). Of the recorded shots that stopped at a tree, 92–94 % did so at one
/// within 2 m of the line as drawn from the readout, none at one beyond 3 m.
const FIRED_REACH_M: f64 = 2.0;
const PLANNED_REACH_M: (f64, f64) = (2.0, 4.0);
/// What stands closer to the gun than this (m) is not drawn.
const DRAWN_FROM_M: f64 = 30.0;
/// The ground line's points (m apart): the finest the enlarged view shows.
const GROUND_STEP_M: f64 = 0.5;

/// What a shell meets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Ground,
    Thing(ThingKind),
}

impl What {
    /// Roads, floors and slopes of earth are ground to whoever reads it.
    fn of(kind: ThingKind) -> Self {
        match kind {
            ThingKind::Road | ThingKind::Plant => Self::Ground,
            kind => Self::Thing(kind),
        }
    }

    /// Lowercase label for logs and diagnostic records.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ground => "ground",
            Self::Thing(kind) => kind_name(kind),
        }
    }
}

/// Lowercase label of an obstacle kind for diagnostic records.
pub fn kind_name(kind: ThingKind) -> &'static str {
    match kind {
        ThingKind::Tree => "tree",
        ThingKind::Fence => "fence",
        ThingKind::Wreck => "wreck",
        ThingKind::House => "house",
        ThingKind::Barn => "barn",
        ThingKind::Garage => "garage",
        ThingKind::Fortification => "fortification",
        ThingKind::Truck => "truck",
        ThingKind::Sign => "sign",
        ThingKind::Base => "base",
        ThingKind::Road => "road",
        ThingKind::Plant => "plant",
        ThingKind::Border => "border",
        ThingKind::Other => "other",
    }
}

/// Where a path surely ends: metres from the gun and above its floor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub x_m: f64,
    pub y_m: f64,
    pub what: What,
    /// The object, for telling a target's own building.
    pub object: Option<u32>,
    /// Seconds from launch.
    pub time_s: f64,
}

/// A destructible thing in a shell's way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct May {
    pub x_m: f64,
    pub kind: ThingKind,
    /// How far its box is from the line (m).
    pub gap_m: f64,
}

/// The line from `gun` at `azimuth`.
pub fn line<'a>(world: &'a World, map: &MapInfo, gun: (f64, f64), azimuth: f64) -> Line<'a> {
    world.line(gun, azimuth, map.size_m())
}

/// Where a path surely ends; `planned`: for planning a target, ground it passes just under counts
/// as cleared.
pub fn stop(line: &Line, path: &[(f64, f64)], planned: bool) -> Option<Stop> {
    let c = line.stop(path, FROM_M, FROM_M, if planned { CLEARANCE_M } else { 0.0 })?;
    Some(Stop { x_m: c.x_m, y_m: c.y_m, what: c.object.map_or(What::Ground, |o| What::of(line.world.model(o).kind)), object: c.object, time_s: c.step / 60.0 })
}

/// How near the line (m) a thing `x` m out must stand to be on it, for a shell fired or planned at a
/// target `distance` m out.
fn reach(planned_at: Option<f64>) -> impl Fn(f64) -> f64 {
    move |x| match planned_at {
        Some(distance) => PLANNED_REACH_M.0 + (PLANNED_REACH_M.1 - PLANNED_REACH_M.0) * (x / distance.max(1.0)).clamp(0.0, 1.0),
        None => FIRED_REACH_M,
    }
}

/// The path's height at `x` m out.
pub fn height_at(path: &[(f64, f64)], x: f64) -> Option<f64> {
    let i = path.partition_point(|p| p.0 < x);
    let (a, b) = (path.get(i.checked_sub(1)?)?, path.get(i)?);
    Some(a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0).max(1e-9))
}

/// The path goes by a thing where a shell can hit it: between its foot and its top.
fn meets(path: &[(f64, f64)], b: &Beside) -> bool {
    height_at(path, b.along).is_some_and(|y| (b.foot - 1.0..=b.top + 0.3).contains(&y))
}

/// The first destructible thing in the path's way before `until` m out.
pub fn may(line: &Line, path: &[(f64, f64)], until: f64, planned_at: Option<f64>) -> Option<May> {
    let first = line.beside(MAY_FROM_M, until, reach(planned_at)).into_iter().find(|b| meets(path, b))?;
    Some(May { x_m: first.along, kind: line.world.model(first.object).kind, gap_m: first.gap })
}

fn name_of(kind: ThingKind) -> ThingName {
    match kind {
        ThingKind::Tree => ThingName::Tree,
        ThingKind::Fence => ThingName::Fence,
        ThingKind::Wreck => ThingName::Wreck,
        ThingKind::House => ThingName::House,
        ThingKind::Barn => ThingName::Barn,
        ThingKind::Garage => ThingName::Garage,
        ThingKind::Fortification => ThingName::Fortification,
        ThingKind::Truck => ThingName::Truck,
        ThingKind::Sign => ThingName::Sign,
        ThingKind::Base => ThingName::Base,
        ThingKind::Road | ThingKind::Plant => ThingName::Ground,
        ThingKind::Border | ThingKind::Other => ThingName::Other,
    }
}

fn look_of(name: &str) -> Option<TreeLook> {
    match name {
        "pine" => Some(TreeLook::Pine),
        "pine_small" => Some(TreeLook::PineSmall),
        "pine_snow" => Some(TreeLook::PineSnow),
        "poplar" => Some(TreeLook::Poplar),
        "broadleaf" => Some(TreeLook::Broadleaf),
        "autumn_tree" => Some(TreeLook::AutumnTree),
        "birch" => Some(TreeLook::Birch),
        "dead_tree" => Some(TreeLook::DeadTree),
        "snow_tree" => Some(TreeLook::SnowTree),
        "palm" => Some(TreeLook::Palm),
        "olive" => Some(TreeLook::Olive),
        _ => None,
    }
}

fn building_look_of(name: &str) -> Option<BuildingLook> {
    match name {
        "house" => Some(BuildingLook::House),
        "townhouse" => Some(BuildingLook::Townhouse),
        "barn" => Some(BuildingLook::Barn),
        "shed" => Some(BuildingLook::Shed),
        "garage" => Some(BuildingLook::Garage),
        "wall" => Some(BuildingLook::Wall),
        "desert_house" => Some(BuildingLook::DesertHouse),
        "village_house" => Some(BuildingLook::VillageHouse),
        "snow_house" => Some(BuildingLook::SnowHouse),
        "stone_house" => Some(BuildingLook::StoneHouse),
        "industrial" => Some(BuildingLook::Industrial),
        "hangar" => Some(BuildingLook::Hangar),
        "bunker" => Some(BuildingLook::Bunker),
        "ruin" => Some(BuildingLook::Ruin),
        "church" => Some(BuildingLook::Church),
        "hedge" => Some(BuildingLook::Hedge),
        _ => None,
    }
}

/// What stands on the line up to `end` m out, and the ground and water under it out to
/// `ground_end`, for the profiles.
pub fn scenery(line: &Line, end: f64, ground_end: f64, planned_at: Option<f64>) -> Arc<Scenery> {
    static IDS: AtomicU64 = AtomicU64::new(1);
    let steps = (ground_end / GROUND_STEP_M).ceil() as usize;
    // Where the map has no ground, the floor of parts; where it has nothing, as the last had.
    let mut last = 0.0;
    let ground: Vec<(f32, f32)> = (0..=steps)
        .map(|i| {
            let x = ground_end * i as f64 / steps.max(1) as f64;
            let (u, v) = line.at(x);
            if let Some(h) = line.world.ground_m(u, v).or_else(|| line.world.surface_m(u, v)) {
                last = h - line.base_m;
            }
            (x as f32, last as f32)
        })
        .collect();
    let things = line
        .beside(DRAWN_FROM_M, end, reach(planned_at))
        .into_iter()
        .map(|on| {
            let model = line.world.model(on.object);
            let tall = on.top - on.foot;
            let (crown_m, crown_top) = model.crown.map_or((0.0, 0.0), |c| (c.width_m + c.width_of_h * tall, c.top * tall));
            SceneThing {
                name: name_of(model.kind),
                look: model.look.as_deref().and_then(look_of),
                post: model.name.contains("Pillar"),
                along_m: on.along as f32,
                run_m: (on.run.0 as f32, on.run.1 as f32),
                gap_m: on.gap as f32,
                foot_m: on.foot as f32,
                top_m: on.top as f32,
                crown_m: crown_m as f32,
                crown_top_m: (on.foot + crown_top.max(tall)) as f32,
            }
        })
        .collect();
    let sections = line
        .sections(DRAWN_FROM_M, end)
        .into_iter()
        .map(|s| {
            let model = line.world.model(s.object);
            SceneSection {
                name: name_of(model.kind),
                look: model.look.as_deref().and_then(building_look_of),
                object: s.object,
                tops: s.tops.iter().map(|&(x, h)| (x as f32, h as f32)).collect(),
            }
        })
        .collect();
    let mut water: Vec<(f32, f32, f32)> = Vec::new();
    if line.world.has_water() {
        for x in (0..=ground_end as usize).map(|x| x as f64) {
            let (u, v) = line.at(x);
            let Some(surface) = line.world.water_m(u, v).map(|h| (h - line.base_m) as f32) else { continue };
            match water.last_mut() {
                Some(w) if x as f32 - w.1 < 1.5 => w.1 = x as f32,
                _ => water.push((x as f32, x as f32, surface)),
            }
        }
    }
    Arc::new(Scenery { id: IDS.fetch_add(1, Ordering::Relaxed), ground, things, sections, water })
}

/// The things in a path's way before `until` m out, by their place in the scenery, nearest first.
pub fn in_the_way(scenery: &Scenery, path: &[(f64, f64)], until: f64) -> Vec<usize> {
    let mut hit: Vec<usize> = scenery
        .things
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            let along = f64::from(t.along_m);
            along >= MAY_FROM_M && along < until && height_at(path, along).is_some_and(|y| (f64::from(t.foot_m) - 1.0..=f64::from(t.top_m) + 0.3).contains(&y))
        })
        .map(|(i, _)| i)
        .collect();
    hit.sort_by(|&a, &b| scenery.things[a].along_m.total_cmp(&scenery.things[b].along_m));
    hit
}

/// What a path ending at `stop` meets, for the profiles.
pub fn path_meets(scenery: &Scenery, path: &[(f64, f64)], stop: Option<&Stop>, until: f64) -> PathMeets {
    let stop = stop.map(|s| SceneStop {
        x_m: s.x_m as f32,
        y_m: s.y_m as f32,
        name: match s.what {
            What::Ground => ThingName::Ground,
            What::Thing(kind) => name_of(kind),
        },
        section: scenery.sections.iter().position(|c| Some(c.object) == s.object && c.tops.first().is_some_and(|t| f64::from(t.0) - 1.0 <= s.x_m) && c.tops.last().is_some_and(|t| s.x_m <= f64::from(t.0) + 1.0)),
    });
    PathMeets { stop, may: in_the_way(scenery, path, until) }
}
