//! Where a cluster shell's bomblets come down (`mtc_ballistics::footprint`), for the map marks, the
//! plan panel, the flight card and the shot log, over the ground the landing prediction uses.
//!
//! On a map of our own data they come down on the ground or on whatever on it cannot be destroyed
//! (roofs, roads); trees and fences do not count, as for a single shell: they may be gone.

use std::sync::Arc as Shared;

use mtc_ammo::{ChargeLevel, Shell};
use mtc_ballistics::{Footprint, LaunchPoint, Outlines};
use mtc_overlay::Zone;

use super::{FireControl, Heights, OCCLUSION_NEAR_M, WORLD_DEEPEST_M, beside};
use crate::loading::ShellPick;
use crate::route;

/// Footprints kept: the aimed target's, the plan panel's and the latest shots'.
const KEPT: usize = 8;

/// What a footprint was made from.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    map: String,
    data: u8,
    gun: (f64, f64),
    weapon: String,
    shell: String,
    launch: LaunchPoint,
    reading: (f64, f64),
}

/// The latest footprints: laid out once per input, asked for on every redraw.
#[derive(Default)]
pub(super) struct Cache(Vec<(Key, Option<Shared<Footprint>>)>);

/// `footprint` drawn through `at` (m along the line of fire and to its right, from the gun, to the
/// drawing's coordinates).
pub fn zone(footprint: &Footprint, at: impl Fn(f64, f64) -> (f32, f32)) -> Zone {
    let place = |outlines: &Outlines| outlines.iter().map(|o| o.iter().map(|&(along, right)| at(along, right)).collect()).collect();
    Zone { outer: place(&footprint.outer), inner: place(&footprint.inner), length_m: footprint.length_m as f32, width_m: footprint.width_m as f32 }
}

/// The member of the pick's shell at `charge` (the shell itself for one without charges).
fn at_charge(pick: &ShellPick, charge: Option<ChargeLevel>) -> &Shell {
    pick.family.iter().find(|s| s.charge() == charge).unwrap_or(&pick.shell)
}

impl FireControl {
    /// Where the bomblets of `weapon`'s `shell` come down fired from `gun` (normalised map
    /// coordinates) at `reading` (elevation, azimuth), in metres from the gun; `None` for a shell
    /// that does not spread, one that is down before it would, or while the map's data loads.
    pub fn footprint(&self, weapon: &str, shell: &Shell, gun: (f64, f64), reading: (f64, f64)) -> Option<Shared<Footprint>> {
        self.footprint_seated(weapon, shell, gun, reading, self.gun_seat, self.gun.map(|g| g.mounted))
    }

    /// As `footprint`, with the arrow read from `seat` and vehicle mount state `mounted`.
    pub fn footprint_seated(&self, weapon: &str, shell: &Shell, gun: (f64, f64), reading: (f64, f64), seat: Option<mtc_ammo::CrewSeat>, mounted: Option<bool>) -> Option<Shared<Footprint>> {
        let projectile = shell.projectile();
        projectile.split()?;
        let map = self.map?;
        let data = self.data_status();
        if data == 0 {
            return None;
        }
        let launch = self.launch_seated(weapon, seat, mounted);
        let key = Key { map: map.id.clone(), data, gun, weapon: weapon.to_owned(), shell: shell.name.clone(), launch, reading };
        let mut cache = self.footprints.lock().expect("footprints lock");
        if let Some((_, made)) = cache.0.iter().find(|(k, _)| *k == key) {
            return made.clone();
        }
        let (elevation, azimuth) = reading;
        let (sin, cos) = azimuth.to_radians().sin_cos();
        let size = map.size_m();
        let at = |along: f64, right: f64| (gun.0 + (along * sin + right * cos) / size, gun.1 + (-along * cos + right * sin) / size);
        // The ground the landing prediction is made on, the stretch before the gun unchecked.
        let made = match self.world() {
            Some(world) => {
                let line = route::line(&world, map, beside(gun, azimuth, launch.right_m, size), azimuth);
                let path = launch.trajectory(&projectile, elevation, line.leaves_m() + 1.0, WORLD_DEEPEST_M);
                let impact_s = route::stop(&line, &path, false).map(|s| s.time_s);
                let base = world.floor_m(gun.0, gun.1).unwrap_or(0.0);
                let ground = |along: f64, right: f64| {
                    if along < route::FROM_M {
                        return f64::NEG_INFINITY;
                    }
                    let p = at(along, right);
                    world.surface_m(p.0, p.1).map_or(0.0, |h| h - base)
                };
                mtc_ballistics::footprint_with_impact(&projectile, &launch, elevation, azimuth, impact_s, ground)
            }
            None => {
                let guard = self.heights.lock().expect("heights lock");
                let height = |p: (f64, f64)| match &guard.1 {
                    Heights::Ready(Some(h), terrain) => terrain.as_ref().unwrap_or(h).height_m(p.0, p.1),
                    _ => 0.0,
                };
                let base = height(gun);
                let ground = |along: f64, right: f64| {
                    if along < OCCLUSION_NEAR_M {
                        return f64::NEG_INFINITY;
                    }
                    let p = at(along, right);
                    height(p) - base
                };
                mtc_ballistics::footprint(&projectile, &launch, elevation, azimuth, ground)
            }
        }
        .map(Shared::new);
        cache.0.truncate(KEPT - 1);
        cache.0.insert(0, (key, made.clone()));
        made
    }

    /// The footprint of the loaded shell on the arc the aim strip guides to (`aim`) from the
    /// solution's gun, with the line of fire's azimuth.
    pub fn aimed_footprint(&self) -> Option<(Shared<Footprint>, (f64, f64), f64)> {
        if self.aim_no_disperse() {
            return None;
        }
        let pick = self.shell()?;
        let (_, s) = self.selected()?;
        let (elevation, azimuth) = self.aim()?;
        let gun = self.gun()?.map;
        let shell = if pick.charge_known { &pick.shell } else { at_charge(pick, s.plan.and_then(|p| p.charge)) };
        let footprint = self.footprint(&pick.weapon, shell, gun, (elevation, azimuth))?;
        Some((footprint, gun, azimuth))
    }

    /// The footprint of the selected target's planned shot: the plan's charge and arc, the one
    /// the plan panel shows.
    pub fn planned_footprint(&self) -> Option<Shared<Footprint>> {
        let pick = self.shell()?;
        let (_, solution) = self.selected()?;
        let plan = solution.plan?;
        if plan.no_disperse() {
            return None;
        }
        self.footprint(&pick.weapon, at_charge(pick, plan.charge), self.gun()?.map, (plan.arc.elevation, solution.azimuth))
    }
}
