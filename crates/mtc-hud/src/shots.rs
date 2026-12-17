//! The shot log (single-shot guns): each shot with the readout and the landing predicted for it,
//! joined to the X it makes, and the miss along and across the line of fire.
//!
//! A shot is the gunner's bar going dark (the loading pipeline's fired check); it fell between the
//! last read with the slot lit and the first without, 200 ms apart, and the gun was laid at the
//! last lit read. The landing is predicted from the arrow at that moment, not the solution's gun
//! position (that one moves only on UPDATE GUN): the miss measures the ballistics, not a stale gun.
//! Mounted or not: an emplaced gun's gunner shows the on-foot arrow (the D-30 and the 60 mm
//! mortar), and a shot means the player is at the gun. A coarser sighting within its own
//! precision of a finer one is the same spot, so the finer one is kept (V3 between V1 looks).
//! An X joins the shot whose predicted landing is nearest in time, when it lands near the
//! predicted point about when predicted. The miss is printed once the X has faded, from its
//! sharpest sighting. An X no prediction explains that lands near a shot's line of fire after it
//! was fired is kept as that shot's landing (off the prediction: a hit on something on the way,
//! or a shell that flew otherwise than the readout says).
//!
//! Each record also says what surrounded the shot: how the readout moved just before it, the seat
//! changes and UPDATE GUN presses since the previous shot, how far the arrow moved, and where the
//! solution's gun and target stood (its gun moves only on UPDATE GUN or a finer sighting, so a
//! player aiming with a stale gun shows here, not in the miss).

use std::collections::VecDeque;

use mtc_vision::map::MapView;
use mtc_vision::map::impacts::Impact;
use mtc_vision::map::swarm::{Swarm, SwarmSpec};
use mtc_vision::seats::SeatKind;

use crate::fire::{FireControl, Prediction, ShotPath};
use crate::loading::LoadingPipeline;
use crate::maps::{ExpectedImpact, GunSighting, MapPipeline};
use crate::marks;
use crate::route;

/// Readings kept to look back over a shot's window (ms).
const READINGS_KEPT_MS: u64 = 15_000;
/// The readout at a shot is sure when the window between the last lit and the first dark read is
/// no wider than this and a reading came this soon before the last lit read, or the readings
/// covered a wider window with no gap wider than this and did not change (ms; reads come every
/// 33 ms, the bar every 200).
const SURE_WITHIN_MS: u64 = 450;
/// An X joins a shot landing within this of the predicted time (ms; at least, and as a share of
/// the flight) and this near the predicted point (m; at least, and as a share of the distance).
const JOIN_TIME_MS: f64 = 1_500.0;
const JOIN_TIME_SHARE: f64 = 0.1;
const JOIN_DISTANCE_M: f64 = 150.0;
const JOIN_DISTANCE_SHARE: f64 = 0.15;
/// A shot whose X has not come this long (ms) after its predicted landing missed being seen.
const UNSEEN_AFTER_MS: f64 = 4_000.0;
/// The X shows this long (ms) after the landing: it fades out in ~2 s (`impacts::FADE_MS`).
const X_SHOWS_MS: f64 = 2_000.0;
/// An X no shot claimed is kept this long (ms) after it landed and tried again as shots come on
/// the record: a shot can be confirmed after its X (a short flight fired on the full map, the
/// menu read only back on the minimap 3 s later; a pod's rounds fired with the full map open are
/// counted only once it closes, which may be a while after they landed).
const UNCLAIMED_KEPT_MS: u64 = 60_000;
/// How long the gun ring read at an F press is kept for its shot (a press with a map open is
/// confirmed only back on the minimap), and how far a shot's time may be from the press it takes.
const BARREL_PRESS_KEPT_MS: u64 = 120_000;
const BARREL_PRESS_MATCH_MS: u64 = 1_500;
/// How the readout moved before a shot is taken over this long (ms).
const STEADY_MS: u64 = 2_000;
/// An X no prediction explains is a shot's off-prediction landing when it lies this near its line
/// of fire (m; at least, and as a share of the distance), at least `FAR_MIN_M` out, and came down
/// about when the shell would reach it (`far_in_time`): the predicted flight time scaled by how
/// far along the predicted distance it lies, within this early and, short of the predicted point,
/// this late (ms; late also a share of the flight, the X showing a moment after the landing).
/// Beyond it, within `FAR_WITHIN_MS` after the shot: a shell that flew farther (a higher charge
/// than the one read) comes down later than its prediction by more than the model's error.
const FAR_ACROSS_M: f64 = 60.0;
const FAR_ACROSS_SHARE: f64 = 0.04;
const FAR_MIN_M: f64 = 30.0;
const FAR_EARLY_MS: f64 = 3_000.0;
const FAR_LATE_MS: f64 = 3_000.0;
const FAR_LATE_SHARE: f64 = 0.15;
const FAR_WITHIN_MS: f64 = 60_000.0;
/// A cluster shell's bomblets are looked for from its landing window's start until this long (ms)
/// after its end: the far ones' Xs came up to 3.6 s after the predicted landing.
const SWARM_TAIL_MS: f64 = 3_000.0;
/// A cluster shell's bomblets are read only for a round fired within this long (ms) of when it is
/// known to have been.
const SWARM_FIRED_WITHIN_MS: f64 = 1_500.0;

/// What surrounded a shot, for its record.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShotContext {
    /// How far the elevation and azimuth readout moved (largest minus smallest, degrees) over
    /// `STEADY_MS` before the shot.
    pub elevation_moved: Option<f64>,
    pub azimuth_moved: Option<f64>,
    /// Since the previous shot: changes of the player's seat, entries into the driver's seat and
    /// UPDATE GUN presses.
    pub seat_changes: u32,
    pub driver_entries: u32,
    pub gun_updates: u32,
    /// How far the arrow moved since the previous shot (m).
    pub gun_moved_m: Option<f64>,
    /// How far the solution's gun position was from the arrow at the shot (m), and how many shots
    /// were fired before this one since it last changed.
    pub solution_gun_off_m: Option<f64>,
    pub gun_age: Option<u32>,
    /// The selected target (normalised map coordinates) and the elevation and azimuth the
    /// solution gave for it.
    pub target: Option<(f64, f64)>,
    pub aim: Option<(f64, f64)>,
}

/// How far a series of readings moved over the `STEADY_MS` up to `at_ms`: elevation and azimuth
/// (largest minus smallest, degrees; azimuths taken around the first, so 359° then 1° is 2°);
/// `None` with fewer than two readings.
fn moved(readings: &VecDeque<(u64, (f64, f64))>, at_ms: u64) -> (Option<f64>, Option<f64>) {
    let window: Vec<(f64, f64)> = readings.iter().filter(|&&(t, _)| t <= at_ms && at_ms - t <= STEADY_MS).map(|&(_, r)| r).collect();
    if window.len() < 2 {
        return (None, None);
    }
    let range = |v: &[f64]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max) - v.iter().copied().fold(f64::INFINITY, f64::min);
    let a0 = window[0].1;
    let elevations: Vec<f64> = window.iter().map(|r| r.0).collect();
    let azimuths: Vec<f64> = window.iter().map(|r| a0 + ((r.1 - a0 + 540.0) % 360.0 - 180.0)).collect();
    (Some(range(&elevations)), Some(range(&azimuths)))
}

/// How many seconds of per-second game frame interval buckets to keep for per-shot mean frame time.
const FRAME_BUCKETS_KEPT_S: u64 = 120;
/// Pre-shot fallback window (s) when no game frame intervals fall inside a shot's flight window.
const FRAME_FALLBACK_S: u64 = 5;

/// Lowercase seat name for diagnostic records.
fn seat_name(seat: SeatKind) -> &'static str {
    match seat {
        SeatKind::Gunner => "gunner",
        SeatKind::Loader => "loader",
        SeatKind::Commander => "commander",
        SeatKind::Driver => "driver",
        SeatKind::BowGunner => "bow_gunner",
        SeatKind::AaGunner => "aa_gunner",
        SeatKind::Passenger => "passenger",
    }
}

/// One shot.
#[derive(Clone, Debug)]
pub struct Shot {
    /// Numbered from 1 on the map.
    pub n: u32,
    /// The last read with the slot lit and the first without (ms).
    pub lit_ms: u64,
    pub dark_ms: u64,
    /// Elevation and azimuth at the last lit read.
    pub reading: Option<(f64, f64)>,
    /// Why that reading may not be the one the shot was fired at (`None`: it is).
    pub unsure: Option<String>,
    pub shell: Option<String>,
    pub weapon: Option<String>,
    pub charge: Option<&'static str>,
    /// Where the shell came from (`ShellPick::source`) and whether the charge was picked by hand.
    pub shell_source: Option<&'static str>,
    pub charge_by_hand: bool,
    /// The ammo slot (1-based) and number of unresolved same-trajectory candidates when fired.
    pub slot: Option<u8>,
    pub ballistic_candidates: Option<u8>,
    /// The player's seat when `gun` was read.
    pub gun_seat: Option<SeatKind>,
    /// Predicted cluster 90 % footprint: (length_m, width_m, centre offset from predicted landing m).
    pub predicted_footprint: Option<(f64, f64, f64)>,
    /// Its arc and the trees and houses in its way (`FireControl::shot_path`).
    pub path: ShotPath,
    /// A press the screen did not confirm, joined to its X afterwards.
    pub backfilled: bool,
    /// Its shell is fired from a pod or belt loaded at once (`Shell::salvo`).
    pub salvo: bool,
    /// The arrow it was fired from (the last one seen in a vehicle).
    pub gun: Option<GunSighting>,
    pub predicted: Option<Prediction>,
    /// The X it made, as last seen.
    pub impact: Option<Impact>,
    /// An X off its prediction near its line of fire, kept as its landing when no X matched.
    pub far: Option<(Impact, Miss)>,
    /// A cluster shell's bomblets as the map views showed them, once their time is up.
    pub swarm: Option<Swarm>,
    /// Unique over the run (rounds of a pod fired with the full map open share their times).
    pub id: u64,
    pub context: ShotContext,
    /// The gun barrel's health ring as it was fired (0..1); `None` when no gun ring showed or read.
    pub barrel: Option<f32>,
    /// Printed in full (the X faded) or given up on.
    pub done: bool,
}

impl Shot {
    fn log_barrel(&self) {
        match self.barrel {
            Some(h) => log::info!("Shot {} barrel health {:.0} %", self.n, h * 100.0),
            None => log::info!("Shot {} barrel health unknown: no gun ring read", self.n),
        }
    }

    /// When it was fired (ms): between the two reads.
    pub fn fired_ms(&self) -> f64 {
        (self.lit_ms + self.dark_ms) as f64 / 2.0
    }

    /// When its predicted landing is (ms).
    pub fn lands_ms(&self) -> Option<f64> {
        self.predicted.map(|p| self.fired_ms() + p.time_s * 1000.0)
    }


    /// How far from the predicted landing (ms) its X may land: the model's error grows with the
    /// flight, and the shot is known only between two reads without the fire key.
    pub fn join_window_ms(&self, p: &Prediction) -> f64 {
        JOIN_TIME_MS.max(JOIN_TIME_SHARE * p.time_s * 1000.0) + (self.dark_ms - self.lit_ms) as f64 / 2.0
    }

    /// How far from the predicted point (m) its X may be.
    fn join_radius_m(p: &Prediction) -> f64 {
        JOIN_DISTANCE_M.max(JOIN_DISTANCE_SHARE * p.distance_m)
    }

    /// A cluster shell's: when and where its bomblets are due (`SwarmWatch`). Not for a round
    /// known only within a long window (fired with the full map open): when they come is not known.
    pub fn swarm_spec(&self) -> Option<SwarmSpec> {
        if (self.dark_ms.saturating_sub(self.lit_ms) as f64) > SWARM_FIRED_WITHIN_MS {
            return None;
        }
        let (p, g, (_, azimuth), lands) = (self.predicted?, self.gun?, self.reading?, self.lands_ms()?);
        let window = self.join_window_ms(&p);
        Some(SwarmSpec {
            key: self.id,
            from_ms: (lands - window).max(0.0) as u64,
            lands_ms: lands.max(0.0) as u64,
            until_ms: (lands + window + SWARM_TAIL_MS) as u64,
            gun: g.map,
            azimuth,
            distance_m: p.distance_m,
            half_width_m: p.half_width_m?,
            confirmed: true,
        })
    }

    /// Its bomblets' yellow was seen, at least an X's box of it (a stray X is not a swarm): their
    /// centre is its landing.
    pub fn swarm_seen(&self) -> Option<&Swarm> {
        self.swarm.as_ref().filter(|s| s.area_m2 > 0.0 && s.area_m2 >= s.glyph_m * s.glyph_m)
    }

    /// A cluster shell whose bomblets are still being read.
    pub fn swarm_pending(&self) -> bool {
        self.swarm.is_none() && self.swarm_spec().is_some()
    }
}

/// Where the loaded cluster shell's bomblets come down fired from `gun` at `reading`
/// (`FireControl::footprint`): `None` for other shells, or with the charge unknown.
fn bomblets(fire: &FireControl, gun: Option<GunSighting>, reading: Option<(f64, f64)>, seat: Option<mtc_ammo::CrewSeat>) -> Option<std::sync::Arc<mtc_ballistics::Footprint>> {
    let pick = fire.shell().filter(|p| p.charge_known)?;
    let g = gun?;
    fire.footprint_seated(&pick.weapon, &pick.shell, g.map, reading?, seat, Some(g.mounted))
}

/// The miss of one shot from the arrow it was fired from: along the line of fire (beyond the
/// predicted landing positive) and across it (right positive), in metres; where the X is from
/// the gun; and how much later than predicted it landed (s).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Miss {
    pub along_m: f64,
    pub across_m: f64,
    pub distance_m: f64,
    pub azimuth: f64,
    pub late_s: f64,
}

/// The miss of a shot fired from `gun` at `azimuth` whose predicted landing is `predicted` and
/// whose X is at `impact` (normalised map coordinates, a map `size_m` across), landed at
/// `landed_ms` against a predicted `lands_ms`.
pub fn miss(gun: (f64, f64), azimuth: f64, predicted: &Prediction, impact: (f64, f64), size_m: f64, landed_ms: f64, lands_ms: f64) -> Miss {
    // A point from the gun: its distance, bearing, and metres along the line of fire and right of it.
    let seen = |at: (f64, f64)| {
        let (dx, dy) = ((at.0 - gun.0) * size_m, (at.1 - gun.1) * size_m);
        let distance_m = dx.hypot(dy);
        // Azimuth 0° is up the map (−v), 90° to the right (+u).
        let bearing = (dx.atan2(-dy).to_degrees() + 360.0) % 360.0;
        let off = (bearing - azimuth).to_radians();
        (distance_m, bearing, distance_m * off.cos(), distance_m * off.sin())
    };
    // From the predicted point: beside the arrow's line where the shell leaves beside it.
    let (_, _, along, across) = seen(predicted.map);
    let (distance_m, bearing, x_along, x_across) = seen(impact);
    Miss { along_m: x_along - along, across_m: x_across - across, distance_m, azimuth: bearing, late_s: (landed_ms - lands_ms) / 1000.0 }
}

/// A shot settled (its diagnostic record written): when its slot was last lit (its key over the
/// run), how it ended (`ShotRecord::outcome`), its miss from the prediction (m) and how far off
/// its X could be and still be joined to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settled {
    pub key: u64,
    pub n: u32,
    pub outcome: &'static str,
    pub miss_m: Option<f64>,
    pub radius_m: Option<f64>,
}

impl Settled {
    /// Whether the shot's pictures are worth a problem report: it came to no X of its own, or to
    /// one well beyond the spread of shots that land as predicted (most land within 15 m).
    pub fn worth_pictures(&self) -> bool {
        self.outcome != "x" || self.miss_m.zip(self.radius_m).is_some_and(|(m, r)| m > r / 3.0)
    }

    /// The log line of a shot whose pictures are kept.
    pub fn describe(&self) -> String {
        let why = match (self.outcome, self.miss_m) {
            ("x", Some(m)) => format!("its X {m:.0} m off the prediction"),
            (outcome, _) => format!("ended as {outcome}"),
        };
        format!("Shot {}: {why}; its readout and landing pictures kept for a problem report", self.n)
    }
}

#[derive(Default)]
pub struct ShotLog {
    readings: VecDeque<(u64, (f64, f64))>,
    /// The player's arrow: the latest, or a finer one the latest agrees with; and the player's
    /// seat when it was read.
    arrow: Option<GunSighting>,
    arrow_seat: Option<mtc_ammo::CrewSeat>,
    arrow_seat_kind: Option<SeatKind>,
    /// Per-second sums of game frame intervals: `(second, sum_ms, count)`.
    frame_buckets: VecDeque<(u64, f64, u32)>,
    shots: Vec<Shot>,
    /// The last `Shot::id` given.
    next_id: u64,
    /// F presses the screen did not confirm with the gun loaded, worked out as shots: one becomes
    /// a shot when an X lands where and when it would (the X is only ever the player's own; seen
    /// with AVRE shots fired on V1 or driven away from).
    candidates: Vec<Shot>,
    /// Xs no shot claimed yet (`UNCLAIMED_KEPT_MS`).
    unclaimed: Vec<Impact>,
    map: Option<String>,
    /// Settled shots for the diagnostic data (`take_records`).
    records: Vec<crate::diag::ShotRecord>,
    /// Shots settled since the last `take_settled`.
    settled: Vec<Settled>,
    /// Shots numbered over the run (`Shot::n` restarts on each map).
    run_n: u32,
    /// Shots and presses (`Shot::id`) added since the barrel's health was last given.
    barrel_due: Vec<u64>,
    /// The barrel's health read as recent F presses went down: (key ms, health).
    barrel_presses: VecDeque<(u64, f32)>,
    /// Seat changes, entries into the driver's seat and UPDATE GUN presses so far
    /// (`note_counters`), and their values at the last shot.
    counters: (u32, u32, u32),
    counters_at_shot: (u32, u32, u32),
    /// The arrow at the last shot, the solution's gun-change count then and the shots fired since
    /// that changed.
    arrow_at_shot: Option<(f64, f64)>,
    gun_changes_at_shot: Option<u32>,
    shots_since_gun_change: u32,
}

impl ShotLog {
    /// The shots on this map so far.
    pub fn shots(&self) -> &[Shot] {
        &self.shots
    }

    /// The shots settled since the last call.
    pub fn take_settled(&mut self) -> Vec<Settled> {
        std::mem::take(&mut self.settled)
    }

    /// The shots (keys) whose X should be on screen at `now_ms` and is not joined yet: from the
    /// predicted landing for as long as an X shows.
    pub fn landing_due(&self, now_ms: u64) -> Vec<u64> {
        let now = now_ms as f64;
        self.shots.iter().filter(|s| !s.done && s.impact.is_none()).filter(|s| s.lands_ms().is_some_and(|t| now >= t && now <= t + X_SHOWS_MS)).map(|s| s.lit_ms).collect()
    }

    /// The frame's state at `now_ms`: the readout, a shot the loading pipeline saw, Xs the map
    /// pipeline saw; prints each shot as it is fired and its miss once its X faded.
    pub fn update(&mut self, now_ms: u64, reading: Option<(f64, f64)>, loading: &mut LoadingPipeline, maps: &mut MapPipeline, fire: &FireControl, seat: Option<mtc_vision::seats::SeatKind>) {
        let map = maps.map();
        if map.map(|m| m.id.clone()) != self.map {
            self.flush();
            let (records, settled, run_n, counters, next_id, frame_buckets) = (
                std::mem::take(&mut self.records),
                std::mem::take(&mut self.settled),
                self.run_n,
                self.counters,
                self.next_id,
                std::mem::take(&mut self.frame_buckets),
            );
            *self = ShotLog { map: map.map(|m| m.id.clone()), records, settled, run_n, counters, counters_at_shot: counters, next_id, frame_buckets, ..ShotLog::default() };
        }
        if let Some(r) = reading {
            self.readings.push_back((now_ms, r));
        }
        while self.readings.front().is_some_and(|&(t, _)| now_ms.saturating_sub(t) > READINGS_KEPT_MS) {
            self.readings.pop_front();
        }
        if let (Some(arrow), Some(m)) = (maps.arrow(), map) {
            let size_m = m.size_m();
            let same_finer = self.arrow.is_some_and(|g| {
                g.scale > arrow.scale
                    && (g.map.0 - arrow.map.0).hypot(g.map.1 - arrow.map.1) * size_m <= marks::gun_precision_m(size_m, arrow.scale, arrow.clipped)
            });
            if !same_finer {
                self.arrow = Some(arrow);
                self.arrow_seat = crate::fire::crew_seat(seat);
                self.arrow_seat_kind = seat;
            }
        }
        let mut added = false;
        if let Some((lit_ms, dark_ms)) = loading.take_shot() {
            // With no shell known and no angle readout around the shot, nothing says it is an
            // artillery gunner's: other vehicles show no readout, while a readout read a moment
            // before keeps its value coming when it cannot be read. Such a shot has no prediction
            // either, so it is not recorded.
            if fire.shell().is_none() && !self.readout_near(lit_ms) {
                log::info!("Fired with no shell known and no angle readout at {:.1} s: not recorded", lit_ms as f64 / 1000.0);
            } else {
                self.fired(lit_ms, dark_ms, fire);
                if self.shots.last().is_some_and(|s| s.barrel.is_none()) {
                    self.barrel_due.push(self.next_id);
                }
                added = true;
            }
        }
        for key in loading.take_unconfirmed() {
            let shot = self.shot_at(key, key, fire);
            if shot.predicted.is_some() {
                let shot = Shot { id: self.new_id(), ..shot };
                if shot.barrel.is_none() {
                    self.barrel_due.push(shot.id);
                }
                self.candidates.push(shot);
                added = true;
            }
        }
        for press in self.expire_presses(now_ms) {
            self.record(&press, "no_x", "press");
        }
        self.unclaimed.retain(|i| now_ms.saturating_sub(i.landed_ms) <= UNCLAIMED_KEPT_MS);
        if added {
            for impact in std::mem::take(&mut self.unclaimed) {
                let id = impact.id;
                match self.claim(impact, fire) {
                    Ok(()) => log::info!("Impact #{id}: landed before its shot was on the record, joined now"),
                    Err(impact) => self.unclaimed.push(impact),
                }
            }
        }
        for impact in maps.take_new_impacts() {
            self.join(impact, fire);
        }
        for swarm in maps.take_swarms() {
            if let Some(shot) = self.shots.iter_mut().chain(self.candidates.iter_mut()).find(|s| s.id == swarm.key && s.swarm.is_none()) {
                log::info!("Shot {} (fired {:.1} s): bomblets read by {:.1} s, {:.0} m² of yellow over {} frames", shot.n, shot.fired_ms() / 1000.0, now_ms as f64 / 1000.0, swarm.area_m2, swarm.frames);
                shot.swarm = Some(swarm);
            }
        }
        // Presses the screen has not confirmed too (a round fired on the full map is confirmed only
        // when its X matches), behind the confirmed shots: one that fired nothing must not take a
        // real round's bomblets.
        let specs: Vec<SwarmSpec> = self
            .shots
            .iter()
            .filter(|s| !s.done && s.swarm.is_none())
            .filter_map(Shot::swarm_spec)
            .chain(self.candidates.iter().filter(|s| s.swarm.is_none()).filter_map(Shot::swarm_spec).map(|s| SwarmSpec { confirmed: false, ..s }))
            .collect();
        maps.expect_swarms(&specs);
        // Where and when the shots not landed yet will: read the maps more often then, and look
        // under the objective icons there.
        let expected = self
            .shots
            .iter()
            .chain(&self.candidates)
            .filter(|s| !s.done && s.impact.is_none())
            .filter_map(|s| {
                let (p, lands) = (s.predicted?, s.lands_ms()?);
                let window = s.join_window_ms(&p);
                Some(ExpectedImpact { from_ms: (lands - window).max(0.0) as u64, until_ms: (lands + window + X_SHOWS_MS) as u64, map: p.map, radius_m: Shot::join_radius_m(&p) })
            })
            .collect();
        maps.expect_impacts(expected);
        // Follow each joined X to its sharpest sighting; print the miss once it is gone.
        let active = maps.impacts();
        let mut finished = Vec::new();
        let mut unseen = Vec::new();
        for (k, shot) in self.shots.iter_mut().enumerate().filter(|(_, s)| !s.done) {
            // A cluster shell: settled on its bomblets once they are read; on its X as any shell
            // when none showed.
            if shot.swarm_pending() {
                continue;
            }
            if shot.swarm_seen().is_some() {
                finished.push(k);
                continue;
            }
            match &shot.impact {
                Some(i) => match active.iter().find(|a| a.id == i.id) {
                    Some(a) => shot.impact = Some(a.clone()),
                    None => finished.push(k),
                },
                None => {
                    let late = shot.lands_ms().map_or(now_ms as f64 - shot.fired_ms() > 60_000.0, |t| now_ms as f64 - t > UNSEEN_AFTER_MS);
                    if late {
                        shot.done = true;
                        let outcome = match shot.predicted {
                            _ if shot.far.is_some() => "x_far",
                            Some(p) if maps.objective_over(p.map).is_some() => "no_x_under_icon",
                            Some(_) => "no_x",
                            None => "no_prediction",
                        };
                        unseen.push((k, outcome));
                        match shot.predicted {
                            _ if shot.far.is_some() => {}
                            Some(p) => match maps.objective_over(p.map) {
                                Some(letter) => log::info!("Shot {}: due to land after {:.1} s, {:.0} m out, under objective {letter}'s icon; its X was not seen (hidden by the icon)", shot.n, p.time_s, p.distance_m),
                                None => log::info!("Shot {}: due to land after {:.1} s, {:.0} m out; its X was not seen", shot.n, p.time_s, p.distance_m),
                            },
                            None => log::info!("Shot {}: no prediction (shell, readout or gun missing) and no X matched", shot.n),
                        }
                    }
                }
            }
        }
        for k in finished {
            self.print_miss(k);
            self.shots[k].done = true;
            self.record_shot(k, "x");
        }
        for (k, outcome) in unseen {
            self.record_shot(k, outcome);
        }
    }

    /// Drops the presses whose X would have landed and faded by now: no shot, or its X went unseen.
    /// Those of a weapon fired from a pod or belt come back to go on the record (the screen
    /// confirms almost no round of such a weapon, so a press is all there is of a round whose X
    /// went unseen, besides presses that fired nothing).
    fn expire_presses(&mut self, now_ms: u64) -> Vec<Shot> {
        let (waiting, gone): (Vec<Shot>, Vec<Shot>) = std::mem::take(&mut self.candidates)
            .into_iter()
            .partition(|c| c.predicted.zip(c.lands_ms()).is_some_and(|(p, lands)| now_ms as f64 <= lands + c.join_window_ms(&p) + X_SHOWS_MS));
        self.candidates = waiting;
        gone.into_iter().filter(|c| c.salvo).collect()
    }

    /// Shots were just added: the gun's ring is to be read now.
    pub fn barrel_wanted(&self) -> bool {
        !self.barrel_due.is_empty()
    }

    /// The barrel's health as the gun's ring read when F went down at `key_ms` (`None`: not
    /// shown or not read).
    pub fn barrel_at_press(&mut self, key_ms: u64, health: Option<f32>) {
        self.barrel_presses.retain(|&(k, _)| key_ms.saturating_sub(k) <= BARREL_PRESS_KEPT_MS);
        if let Some(h) = health {
            self.barrel_presses.push_back((key_ms, h));
        }
    }

    /// The barrel health saved at the F press nearest `lit_ms`, within `BARREL_PRESS_MATCH_MS`.
    fn barrel_for(&self, lit_ms: u64) -> Option<f32> {
        self.barrel_presses
            .iter()
            .filter(|(k, _)| k.abs_diff(lit_ms) <= BARREL_PRESS_MATCH_MS)
            .min_by_key(|(k, _)| k.abs_diff(lit_ms))
            .map(|&(_, h)| h)
    }

    /// For the shots just added: the barrel's health read at their F press, or failing that as the
    /// gun's ring reads now (`health`).
    pub fn barrel_read(&mut self, health: Option<f32>) {
        for id in std::mem::take(&mut self.barrel_due) {
            if let Some(i) = self.shots.iter().position(|s| s.id == id) {
                let h = self.barrel_for(self.shots[i].lit_ms).or(health);
                self.shots[i].barrel = h;
                self.shots[i].log_barrel();
            } else if let Some(i) = self.candidates.iter().position(|s| s.id == id) {
                self.candidates[i].barrel = self.barrel_for(self.candidates[i].lit_ms).or(health);
            }
        }
    }

    /// Records one measured game frame interval (ms) at `now_ms`, aggregated per second for
    /// per-shot mean frame duration.
    pub fn note_frame_interval(&mut self, now_ms: u64, gap_ms: f64) {
        if !(gap_ms > 0.0 && gap_ms < 200.0) {
            return;
        }
        let sec = now_ms / 1000;
        if let Some(back) = self.frame_buckets.back_mut().filter(|b| b.0 == sec) {
            back.1 += gap_ms;
            back.2 += 1;
        } else {
            self.frame_buckets.push_back((sec, gap_ms, 1));
        }
        while self.frame_buckets.front().is_some_and(|b| sec.saturating_sub(b.0) > FRAME_BUCKETS_KEPT_S) {
            self.frame_buckets.pop_front();
        }
    }

    /// Mean game frame interval (ms) during `shot`'s flight window, or over the last
    /// `FRAME_FALLBACK_S` seconds up to firing when none fell in flight.
    fn mean_frame_ms(&self, shot: &Shot) -> Option<f64> {
        let average = |from_s: u64, to_s: u64| {
            let (sum, count) = self
                .frame_buckets
                .iter()
                .filter(|b| b.0 >= from_s && b.0 <= to_s)
                .fold((0.0, 0u32), |(s, n), b| (s + b.1, n + b.2));
            (count > 0).then(|| sum / f64::from(count))
        };
        let fired_s = (shot.fired_ms().max(0.0) as u64) / 1000;
        let in_flight = shot.lands_ms().and_then(|lands| {
            let end_s = (lands.max(shot.fired_ms()) as u64) / 1000;
            average(fired_s, end_s)
        });
        in_flight.or_else(|| average(fired_s.saturating_sub(FRAME_FALLBACK_S), fired_s))
    }

    /// The run's totals so far of seat changes, entries into the driver's seat and UPDATE GUN
    /// presses.
    pub fn note_counters(&mut self, seat_changes: u32, driver_entries: u32, gun_updates: u32) {
        self.counters = (seat_changes, driver_entries, gun_updates);
    }

    /// The settled shots' records since the last call.
    pub fn take_records(&mut self) -> Vec<crate::diag::ShotRecord> {
        std::mem::take(&mut self.records)
    }

    /// The shot at `lit_ms` has a readout, as `shot_at` takes one: the last read up to it within
    /// `SURE_WITHIN_MS`, or, with none up to it (the readings start over on a new map), one after.
    fn readout_near(&self, lit_ms: u64) -> bool {
        match self.readings.iter().rev().find(|&&(t, _)| t <= lit_ms) {
            Some(&(t, _)) => lit_ms - t <= SURE_WITHIN_MS,
            None => !self.readings.is_empty(),
        }
    }

    /// The diagnostic record of shot `k`, settled as `outcome`.
    fn record_shot(&mut self, k: usize, outcome: &'static str) {
        let shot = self.shots[k].clone();
        let recorded = if shot.backfilled { "backfill" } else { "screen" };
        self.record(&shot, outcome, recorded);
    }

    /// The diagnostic record of `shot`, settled as `outcome` and put on the record as `recorded`.
    fn record(&mut self, shot: &Shot, outcome: &'static str, recorded: &'static str) {
        // The map the shot was fired on: the log's own (when the map changes, its shots are written
        // before it is reset, while the fire control already has the new one).
        let own = self.own_map();
        // Its own X, else an X off the prediction near its line of fire; a cluster shell's
        // bomblets' centre when they showed.
        let landing = shot.impact.as_ref().or(shot.far.as_ref().map(|(i, _)| i));
        let first_x = match (landing, shot.predicted, shot.gun, shot.reading, own) {
            (Some(i), Some(p), Some(g), Some((_, azimuth)), Some(map)) => Some(miss(g.map, azimuth, &p, i.map, map.size_m(), i.landed_ms as f64, shot.lands_ms().unwrap_or(0.0))),
            _ => None,
        };
        let centre = own.and_then(|map| swarm_centre(shot, map.size_m()));
        let m = centre.map(|(_, m)| m).or(first_x);
        if recorded != "press" {
            self.settled.push(Settled {
                key: shot.lit_ms,
                n: shot.n,
                outcome,
                miss_m: m.map(|m| m.along_m.hypot(m.across_m)),
                radius_m: shot.predicted.as_ref().map(Shot::join_radius_m),
            });
        }
        let Some(map) = own else { return };
        let size_m = map.size_m();
        let c = shot.context;
        let r2 = |x: f64| (x * 100.0).round() / 100.0;
        let r1 = |x: f64| (x * 10.0).round() / 10.0;
        let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
        let r5 = |x: f64| (x * 100_000.0).round() / 100_000.0;
        self.run_n += 1;
        self.records.push(crate::diag::ShotRecord {
            kind: "shot",
            v: crate::diag::RECORD_VERSION,
            run: String::new(),
            app: env!("CARGO_PKG_VERSION"),
            day: String::new(),
            map: map.id.clone(),
            weapon: shot.weapon.clone(),
            shell: shot.shell.clone(),
            charge: shot.charge.map(str::to_owned),
            shell_source: shot.shell_source,
            charge_by_hand: shot.charge_by_hand,
            slot: shot.slot,
            ballistic_candidates: shot.ballistic_candidates,
            launch: shot.weapon.as_deref().map(|w| match mtc_ammo::launch_point_for(w, shot.gun.map(|g| g.mounted)) {
                (_, Some(from)) => format!("borrowed {from}"),
                (point, None) if point.arm_m > 0.0 => "model".to_owned(),
                _ => "measured".to_owned(),
            }),
            elevation: shot.reading.map(|r| r.0),
            azimuth: shot.reading.map(|r| r.1),
            sure: shot.unsure.is_none(),
            barrel: shot.barrel.map(|h| (f64::from(h) * 1000.0).round() / 1000.0),
            gun_seat: shot.gun_seat.map(seat_name),
            frame_ms: self.mean_frame_ms(shot).map(r1),
            gun: shot.gun.map(|g| [r5(g.map.0), r5(g.map.1)]),
            gun_view: shot.gun.map(|g| match g.view {
                MapView::Full => "V1",
                MapView::Scope => "V2",
                MapView::Mini => "V3",
            }),
            gun_px_per_m: shot.gun.map(|g| r3(g.scale / size_m)),
            predicted: shot.predicted.map(|p| [r5(p.map.0), r5(p.map.1)]),
            predicted_m: shot.predicted.map(|p| (p.distance_m * 10.0).round() / 10.0),
            predicted_s: shot.predicted.map(|p| (p.time_s * 100.0).round() / 100.0),
            x: centre.map(|(c, _)| [r5(c.0), r5(c.1)]).or(landing.map(|i| [r5(i.map.0), r5(i.map.1)])),
            x_px_per_m: match (shot.swarm_seen(), landing) {
                (Some(s), _) => Some(r3(1.0 / s.m_per_px)),
                (None, Some(i)) => Some(r3(i.scale / size_m)),
                (None, None) => None,
            },
            along_m: m.map(|m| (m.along_m * 10.0).round() / 10.0),
            across_m: m.map(|m| (m.across_m * 10.0).round() / 10.0),
            late_s: m.map(|m| (m.late_s * 100.0).round() / 100.0),
            recorded,
            outcome,
            n: self.run_n,
            fired_s: (shot.fired_ms() / 100.0).round() / 10.0,
            elevation_moved: c.elevation_moved.map(r2),
            azimuth_moved: c.azimuth_moved.map(r2),
            seat_changes: c.seat_changes,
            driver_entries: c.driver_entries,
            gun_updates: c.gun_updates,
            gun_moved_m: c.gun_moved_m.map(r1),
            solution_gun_off_m: c.solution_gun_off_m.map(r1),
            gun_age: c.gun_age,
            target: c.target.map(|t| [r5(t.0), r5(t.1)]),
            aim_elevation: c.aim.map(|a| r2(a.0)),
            aim_azimuth: c.aim.map(|a| r2(a.1)),
            arc: shot.path.high.map(|high| if high { "high" } else { "low" }),
            path: shot.predicted.map(|_| match shot.path.objects {
                None => "no_layer",
                Some(None) => "clear",
                Some(Some(_)) => "objects",
            }),
            objects_m: shot.path.objects.flatten().map(r1),
            path_m: shot.path.path_m.map(r1),
            world: shot.path.world_version,
            lands_on: shot.path.lands_on,
            may_kind: shot.path.may.map(|m| route::kind_name(m.kind)),
            may_gap_m: shot.path.may.map(|m| r2(m.gap_m)),
            swarm: shot.swarm.as_ref().zip(shot.predicted.and_then(|p| p.half_width_m)).map(|(s, half)| crate::diag::SwarmRecord {
                half_width_m: r1(half),
                area_m2: s.area_m2.round(),
                along_m: r1(s.along_m),
                across_m: r1(s.across_m),
                along_q: s.along_q.map(r1),
                across_q: s.across_q.map(r1),
                first_s: r2(s.first_s),
                last_s: r2(s.last_s),
                cell_m: s.cell_m,
                cells: s.cells.clone(),
                frames: s.frames,
                views: s.views.iter().map(|v| crate::maps::view_name(*v)).collect(),
                m_per_px: r3(s.m_per_px),
                glyph_m: r1(s.glyph_m),
                clipped: r3(s.clipped),
                first_x_m: first_x.map(|m| [r1(m.along_m), r1(m.across_m)]),
                predicted_length_m: shot.predicted_footprint.map(|f| r1(f.0)),
                predicted_width_m: shot.predicted_footprint.map(|f| r1(f.1)),
                predicted_centre_m: shot.predicted_footprint.map(|f| r1(f.2)),
            }),
        });
    }

    /// Prints the misses of shots whose X is still showing (the end of a replay).
    pub fn flush(&mut self) {
        for k in 0..self.shots.len() {
            if !self.shots[k].done && self.shots[k].impact.is_some() {
                self.print_miss(k);
                self.shots[k].done = true;
            }
        }
    }

    fn fired(&mut self, lit_ms: u64, dark_ms: u64, fire: &FireControl) {
        let mut shot = self.shot_at(lit_ms, dark_ms, fire);
        shot.n = self.shots.len() as u32 + 1;
        shot.id = self.new_id();
        self.print_fired(&shot, fire, "");
        if shot.barrel.is_some() {
            shot.log_barrel();
        }
        self.commit(&shot, fire);
        self.shots.push(shot);
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// A shot is on the record: what "since the previous shot" counts from.
    fn commit(&mut self, shot: &Shot, fire: &FireControl) {
        self.counters_at_shot = self.counters;
        self.arrow_at_shot = shot.gun.map(|g| g.map);
        let changes = fire.gun_changes();
        self.shots_since_gun_change = if self.gun_changes_at_shot == Some(changes) { self.shots_since_gun_change + 1 } else { 1 };
        self.gun_changes_at_shot = Some(changes);
    }

    /// What surrounds a shot laid at `lit_ms` from `gun`.
    fn context(&self, lit_ms: u64, gun: Option<GunSighting>, fire: &FireControl) -> ShotContext {
        let (elevation_moved, azimuth_moved) = moved(&self.readings, lit_ms);
        let size_m = fire.map().map(|m| m.size_m());
        let dist = |a: (f64, f64), b: (f64, f64)| size_m.map(|s| (a.0 - b.0).hypot(a.1 - b.1) * s);
        let changes = fire.gun_changes();
        ShotContext {
            elevation_moved,
            azimuth_moved,
            seat_changes: self.counters.0.saturating_sub(self.counters_at_shot.0),
            driver_entries: self.counters.1.saturating_sub(self.counters_at_shot.1),
            gun_updates: self.counters.2.saturating_sub(self.counters_at_shot.2),
            gun_moved_m: gun.zip(self.arrow_at_shot).and_then(|(g, a)| dist(g.map, a)),
            solution_gun_off_m: gun.zip(fire.gun()).and_then(|(g, s)| dist(g.map, s.map)),
            gun_age: fire.gun().map(|_| if self.gun_changes_at_shot == Some(changes) { self.shots_since_gun_change } else { 0 }),
            target: fire.selected().map(|(a, _)| a.map),
            aim: fire.aim(),
        }
    }

    /// A shot fired between the reads at `lit_ms` and `dark_ms`: the readout then, the arrow, the
    /// predicted landing (not numbered).
    fn shot_at(&self, lit_ms: u64, dark_ms: u64, fire: &FireControl) -> Shot {
        // The readout at the last lit read (the gun laid), else the nearest one.
        let at_lit = self.readings.iter().rev().find(|&&(t, _)| t <= lit_ms).or_else(|| self.readings.iter().min_by_key(|&&(t, _)| t.abs_diff(lit_ms))).copied();
        let reading = at_lit.map(|(_, r)| r);
        let unsure = match at_lit {
            None => Some("no readout".to_owned()),
            Some((t, _)) if lit_ms.saturating_sub(t) > SURE_WITHIN_MS => Some(format!("no readout for {:.1} s before the shot", (dark_ms - t) as f64 / 1000.0)),
            Some((t, r)) if dark_ms - lit_ms > SURE_WITHIN_MS => {
                // A wide window: sure only if the readout showed the whole time and held still.
                let mut times = vec![t];
                let mut same = true;
                for &(u, q) in self.readings.iter().filter(|&&(u, _)| u > lit_ms && u <= dark_ms) {
                    times.push(u);
                    same &= q == r;
                }
                times.push(dark_ms);
                let gaps = times.windows(2).all(|w| w[1] - w[0] <= SURE_WITHIN_MS);
                (!(gaps && same)).then(|| format!("the shot is known only within a {:.1} s window, during which {}", (dark_ms - lit_ms) as f64 / 1000.0, if gaps { "the readout changed" } else { "the readout was missing for a while" }))
            }
            Some(_) => None,
        };
        let gun = self.arrow;
        let gun_seat = self.arrow_seat_kind;
        // A cluster shell's bomblets too: how far to the sides to read them, and for the record.
        let footprint = bomblets(fire, gun, reading, self.arrow_seat);
        let reach = footprint.as_ref().map(|f| f.reach_across_m);
        let predicted = gun.zip(reading).and_then(|(g, r)| fire.landing_from(g.map, r, self.arrow_seat, Some(g.mounted))).map(|p| Prediction { half_width_m: reach, ..p });
        let predicted_footprint = footprint.zip(predicted).map(|(f, p)| (f.length_m, f.width_m, f.centre.0 - p.distance_m));
        let pick = fire.shell();
        // With the charge unknown, the shell without it.
        let shell = pick.map(crate::loading::ShellPick::log_name);
        let weapon = pick.map(|p| p.weapon.clone());
        let charge = pick.and_then(|p| p.loaded_charge()).map(|c| c.word());
        let salvo = pick.is_some_and(|p| p.shell.salvo());
        let (shell_source, charge_by_hand) = (pick.and_then(|p| p.source), pick.is_some_and(|p| p.charge_by_hand));
        let slot = pick.map(|p| (p.slot + 1).min(u8::MAX as usize) as u8);
        let ballistic_candidates = pick.map(|p| if p.ambiguous_kind { p.candidates.len().clamp(2, u8::MAX as usize) as u8 } else { 1 });
        let path = match (gun, reading, predicted) {
            (Some(g), Some(r), Some(p)) => fire.shot_path(g.map, r, &p, self.arrow_seat, Some(g.mounted)),
            _ => ShotPath::default(),
        };
        let context = self.context(lit_ms, gun, fire);
        let barrel = self.barrel_for(lit_ms);
        Shot {
            n: 0, lit_ms, dark_ms, reading, unsure, shell, weapon, charge, shell_source, charge_by_hand, slot, ballistic_candidates, gun_seat, predicted_footprint,
            path, backfilled: false, salvo, gun, predicted, impact: None, far: None, swarm: None, id: 0, context, barrel, done: false,
        }
    }

    fn print_fired(&self, shot: &Shot, fire: &FireControl, note: &str) {
        let (lit_ms, dark_ms, gun, predicted) = (shot.lit_ms, shot.dark_ms, shot.gun, shot.predicted);
        let read = shot.reading.map_or("no readout".to_owned(), |(e, a)| format!("elevation {e:+.2}° azimuth {a:06.2}°"));
        let from = match (gun, fire.map()) {
            (Some(g), Some(m)) => format!(", gun from the {}", arrow_source(&g, m.size_m())),
            _ => ", no arrow seen".to_owned(),
        };
        let landing = predicted.map_or(", no prediction".to_owned(), |p| format!(", predicted {:.1} m out, landing after {:.1} s", p.distance_m, p.time_s));
        let unsure = shot.unsure.as_ref().map_or(String::new(), |u| format!(" (the readout may not be the one fired at: {u})"));
        log::info!("Shot {} ({}){note}: fired between {:.1} and {:.1} s, {read}{from}{landing}{unsure}", shot.n, shot.shell.as_deref().unwrap_or("shell unknown"), lit_ms as f64 / 1000.0, dark_ms as f64 / 1000.0);
        if let (Some(f), Some(p)) = (bomblets(fire, gun, shot.reading, self.arrow_seat), predicted) {
            log::info!("Shot {} bomblets predicted: nine tenths within {:.0} m along by {:.0} m across, centred {:+.0} m from the predicted landing", shot.n, f.length_m, f.width_m, f.centre.0 - p.distance_m);
        }
    }

    /// Joins an X to the shot it is, or keeps it for a shot recorded later (`unclaimed`).
    fn join(&mut self, impact: Impact, fire: &FireControl) {
        if let Err(impact) = self.claim(impact, fire) {
            log::info!("Impact #{}: no shot matches (none predicted to land near it about then)", impact.id);
            self.unclaimed.push(impact);
        }
    }

    /// The shot an X is: landed about when predicted, near the predicted point (of several, the
    /// nearest in time); a press the screen did not confirm whose prediction it fits; or a shot
    /// along whose line of fire it fell (`far_shot`). The X back when none.
    fn claim(&mut self, impact: Impact, fire: &FireControl) -> Result<(), Impact> {
        let Some(size_m) = fire.map().map(|m| m.size_m()) else { return Err(impact) };
        let landed = impact.landed_ms as f64;
        let best = self
            .shots
            .iter_mut()
            .filter(|s| s.impact.is_none() && !s.done)
            .filter_map(|s| {
                let p = s.predicted?;
                let dt = (landed - s.lands_ms()?).abs();
                let dm = (impact.map.0 - p.map.0).hypot(impact.map.1 - p.map.1) * size_m;
                (dt <= s.join_window_ms(&p) && dm <= Shot::join_radius_m(&p)).then_some((dt, s))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, shot)) = best {
            shot.impact = Some(impact);
            return Ok(());
        }
        // A press the screen did not confirm, whose X this is: a shot after all.
        let candidate = self
            .candidates
            .iter()
            .enumerate()
            .filter_map(|(k, s)| {
                let p = s.predicted?;
                let dt = (landed - s.lands_ms()?).abs();
                let dm = (impact.map.0 - p.map.0).hypot(impact.map.1 - p.map.1) * size_m;
                (dt <= s.join_window_ms(&p) && dm <= Shot::join_radius_m(&p)).then_some((dt, k))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        match candidate {
            Some((_, k)) => {
                let mut shot = self.candidates.remove(k);
                shot.n = self.shots.len() as u32 + 1;
                shot.backfilled = true;
                self.print_fired(&shot, fire, " (not confirmed on screen at F; its X matched the prediction, recorded afterwards)");
                // A press added just now gets its barrel line once the ring is read.
                if !self.barrel_due.contains(&shot.id) {
                    shot.log_barrel();
                }
                shot.impact = Some(impact);
                self.commit(&shot, fire);
                self.shots.push(shot);
                Ok(())
            }
            None => match far_shot(&self.shots, &impact, size_m) {
                Some((k, m)) => {
                    log::info!(
                        "Impact #{}: off shot {}'s prediction, {:.0} m out at azimuth {:.2}° ({:+.1} m along, {:+.1} m across, landed {:+.1} s against the prediction); kept as its landing",
                        impact.id,
                        self.shots[k].n,
                        m.distance_m,
                        m.azimuth,
                        m.along_m,
                        m.across_m,
                        m.late_s
                    );
                    self.shots[k].far = Some((impact, m));
                    Ok(())
                }
                None => Err(impact),
            },
        }
    }

    /// The map this log's shots were fired on.
    fn own_map(&self) -> Option<&'static mtc_maps::MapInfo> {
        self.map.as_deref().and_then(mtc_maps::by_id_or_debug)
    }

    fn print_miss(&self, k: usize) {
        let shot = &self.shots[k];
        if let Some(s) = shot.swarm_seen() {
            let views: Vec<&str> = s.views.iter().map(|v| crate::maps::view_name(*v)).collect();
            let first = shot.impact.as_ref().map_or(String::new(), |i| format!("; impact #{} was its first bomblet's X", i.id));
            log::info!(
                "Shot {} bomblets: centre {:+.1} m along, {:+.1} m across against the prediction; 5–95 % {:+.0} to {:+.0} m along, {:+.0} to {:+.0} m across (an X {:.0} m across included); came down {:+.1} to {:+.1} s from the predicted landing; {:.0} m² over {} frames on {} at {:.2} m per pixel, {:.0} % at the view's edge{first}",
                shot.n,
                s.along_m,
                s.across_m,
                s.along_q[0],
                s.along_q[4],
                s.across_q[0],
                s.across_q[2],
                s.glyph_m,
                s.first_s,
                s.last_s,
                s.area_m2,
                s.frames,
                views.join(", "),
                s.m_per_px,
                s.clipped * 100.0
            );
            return;
        }
        let (Some(impact), Some(p), Some(gun), Some((_, azimuth)), Some(map)) = (&shot.impact, shot.predicted, shot.gun, shot.reading, self.own_map()) else { return };
        let m = miss(gun.map, azimuth, &p, impact.map, map.size_m(), impact.landed_ms as f64, shot.lands_ms().unwrap_or(0.0));
        let when = if m.late_s >= 0.0 { format!("{:.1} s late", m.late_s) } else { format!("{:.1} s early", -m.late_s) };
        let caveat = shot.unsure.as_ref().map_or(String::new(), |u| format!("; this shot's miss is not reliable ({u})"));
        log::info!(
            "Shot {} impact #{}: {:.1} m out at azimuth {:.2}°; against the prediction {:+.1} m along, {:+.1} m across (right positive), landed {when} (X seen on a map at {:.1} m per pixel){caveat}",
            shot.n,
            impact.id,
            m.distance_m,
            m.azimuth,
            m.along_m,
            m.across_m,
            map.size_m() / impact.scale
        );
    }
}

/// Where a cluster shell's bomblets showed (normalised map coordinates) and that centre's miss
/// from the prediction, once they showed.
fn swarm_centre(shot: &Shot, size_m: f64) -> Option<((f64, f64), Miss)> {
    let (s, p, g, (_, azimuth)) = (shot.swarm_seen()?, shot.predicted?, shot.gun?, shot.reading?);
    let (fx, fy) = (azimuth.to_radians().sin(), -azimuth.to_radians().cos());
    let (along, across) = (p.distance_m + s.along_m, s.across_m);
    let map = (g.map.0 + (along * fx - across * fy) / size_m, g.map.1 + (along * fy + across * fx) / size_m);
    let distance_m = along.hypot(across);
    let bearing = (azimuth + across.atan2(along).to_degrees() + 360.0) % 360.0;
    Some((map, Miss { along_m: s.along_m, across_m: s.across_m, distance_m, azimuth: bearing, late_s: s.first_s }))
}

/// The shot an X no prediction explains most likely is: fired before it landed, with no X of its
/// own yet, the X near its line of fire, at least `FAR_MIN_M` out and down about when the shell
/// would be there (`far_in_time`); of several, the one whose line passes nearest. With the X's
/// miss from it.
fn far_shot(shots: &[Shot], impact: &Impact, size_m: f64) -> Option<(usize, Miss)> {
    let landed = impact.landed_ms as f64;
    shots
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.done && s.impact.is_none() && s.far.is_none())
        .filter_map(|(k, s)| {
            let (p, g, (_, azimuth)) = (s.predicted?, s.gun?, s.reading?);
            if landed < s.lit_ms as f64 {
                return None;
            }
            let m = miss(g.map, azimuth, &p, impact.map, size_m, landed, s.lands_ms()?);
            let on_line = m.distance_m >= FAR_MIN_M && m.across_m.abs() <= FAR_ACROSS_M.max(FAR_ACROSS_SHARE * m.distance_m);
            (on_line && far_in_time(s, &p, &m, landed)).then_some((k, m))
        })
        .min_by(|a, b| a.1.across_m.abs().total_cmp(&b.1.across_m.abs()))
}

/// Whether an X `m` off a shot's prediction `p`, landed at `landed` (ms), came down about when the
/// shell would be that far out (`FAR_ACROSS_M`): an X of an earlier round along the same line, or
/// short of the predicted point a later one, is not this shot's.
fn far_in_time(s: &Shot, p: &Prediction, m: &Miss, landed: f64) -> bool {
    let flight_ms = p.time_s * 1000.0;
    let share = if p.distance_m > 0.0 { ((p.distance_m + m.along_m) / p.distance_m).clamp(0.0, 1.0) } else { 1.0 };
    // When the shot left is known only between two reads.
    let unknown = (s.dark_ms - s.lit_ms) as f64 / 2.0;
    let off = landed - (s.fired_ms() + flight_ms * share);
    let late = if m.along_m > 0.0 { FAR_WITHIN_MS - flight_ms } else { FAR_LATE_MS + FAR_LATE_SHARE * flight_ms };
    -FAR_EARLY_MS - unknown <= off && off <= late + unknown
}

/// "V1 arrow ±0.9 m": where a gun position came from and how sure it is.
fn arrow_source(g: &GunSighting, size_m: f64) -> String {
    let view = match g.view {
        MapView::Full => "V1",
        MapView::Scope => "V2",
        MapView::Mini => "V3",
    };
    format!("{view}{} arrow ±{:.1} m", if g.clipped { " clipped" } else { "" }, marks::gun_precision_m(size_m, g.scale, g.clipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shot east (azimuth 90°) predicted to land 500 m out: an X 540 m east and 10 m south is
    /// 40 m long and 10 m right; landed 0.3 s after the predicted time.
    #[test]
    fn a_miss_splits_along_and_across_the_line_of_fire() {
        let size = 1000.0;
        let gun = (0.2, 0.5);
        let p = Prediction { map: (0.7, 0.5), distance_m: 500.0, time_s: 3.0, half_width_m: None, stop: None };
        let m = miss(gun, 90.0, &p, (0.74, 0.51), size, 10_300.0, 10_000.0);
        assert!((m.along_m - 40.0).abs() < 0.2, "{m:?}");
        assert!((m.across_m - 10.0).abs() < 0.2, "{m:?}");
        assert!((m.late_s - 0.3).abs() < 1e-9);
        // North (0°), the X left of the line: across negative.
        let p = Prediction { map: (0.2, 0.3), distance_m: 200.0, time_s: 2.0, half_width_m: None, stop: None };
        let m = miss(gun, 0.0, &p, (0.19, 0.3), size, 0.0, 0.0);
        assert!((m.across_m + 10.0).abs() < 0.1 && m.along_m.abs() < 0.5, "{m:?}");
    }

    /// The readout's movement before a shot: over the last 2 s only, azimuth across north counted
    /// the short way.
    #[test]
    fn readout_movement_counts_the_last_two_seconds() {
        let readings: VecDeque<(u64, (f64, f64))> = [(1_000, (9.0, 10.0)), (8_100, (5.90, 359.5)), (9_000, (5.93, 0.4)), (10_000, (5.93, 0.6))].into_iter().collect();
        let (el, az) = moved(&readings, 10_000);
        assert!((el.unwrap() - 0.03).abs() < 1e-9 && (az.unwrap() - 1.1).abs() < 1e-9, "{el:?} {az:?}");
        assert_eq!(moved(&readings, 1_500), (None, None));
    }

    /// Presses no X joined are dropped once their X would have faded; those of a weapon fired from
    /// a pod or belt come back for the record.
    #[test]
    fn presses_of_a_pod_with_no_x_come_back_for_the_record() {
        let press = |lit_ms: u64, salvo: bool| Shot {
            n: 0,
            lit_ms,
            dark_ms: lit_ms,
            reading: Some((5.9, 90.0)),
            unsure: None,
            shell: None,
            weapon: None,
            charge: None,
            shell_source: None,
            charge_by_hand: false,
            slot: None,
            ballistic_candidates: None,
            gun_seat: None,
            predicted_footprint: None,
            path: ShotPath::default(),
            backfilled: false,
            salvo,
            gun: None,
            predicted: Some(Prediction { map: (1.0, 0.5), distance_m: 2700.0, time_s: 7.4, half_width_m: None, stop: None }),
            impact: None,
            far: None,
            swarm: None,
            id: 0,
            context: ShotContext::default(),
            barrel: None,
            done: false,
        };
        let mut log = ShotLog::default();
        log.candidates = vec![press(10_000, true), press(10_500, false), press(30_000, true)];
        assert!(log.expire_presses(12_000).is_empty());
        assert_eq!(log.candidates.len(), 3);
        // 40 s on, the first two have long faded: the pod's press comes back, the gun's is gone.
        let gone = log.expire_presses(40_000);
        assert_eq!(gone.iter().map(|s| (s.lit_ms, s.salvo)).collect::<Vec<_>>(), vec![(10_000, true)]);
        assert_eq!(log.candidates.iter().map(|s| s.lit_ms).collect::<Vec<_>>(), vec![30_000]);
    }

    /// An X no prediction explains: kept for the shot whose line of fire it lies on (one landed
    /// 240 m beyond its prediction), not for a shot fired after it landed nor one off the line.
    #[test]
    fn an_x_off_the_prediction_on_the_line_is_the_shots() {
        let size = 3000.0;
        let gun = GunSighting { map: (0.1, 0.5), mounted: true, scale: 1000.0, clipped: false, view: MapView::Full };
        let shot = |n: u32, lit_ms: u64, azimuth: f64| Shot {
            n,
            lit_ms,
            dark_ms: lit_ms + 100,
            reading: Some((5.9, azimuth)),
            unsure: None,
            shell: None,
            weapon: None,
            charge: None,
            shell_source: None,
            charge_by_hand: false,
            slot: None,
            ballistic_candidates: None,
            gun_seat: None,
            predicted_footprint: None,
            path: ShotPath::default(),
            backfilled: false,
            salvo: false,
            gun: Some(gun),
            // 2700 m east of the gun, landing after 7.4 s.
            predicted: Some(Prediction { map: (1.0, 0.5), distance_m: 2700.0, time_s: 7.4, half_width_m: None, stop: None }),
            impact: None,
            far: None,
            swarm: None,
            id: 0,
            context: ShotContext::default(),
            barrel: None,
            done: false,
        };
        let x = |landed_ms: u64, map: (f64, f64)| Impact { id: 1, map, scale: 1000.0, first_ms: landed_ms, last_ms: landed_ms, landed_ms, first_alpha: 1.0, last_alpha: 1.0, sightings: 1 };
        // Shot 1 east, shot 2 north-east; an X 2940 m east, 8.5 s after shot 1.
        let shots = vec![shot(1, 10_000, 90.0), shot(2, 11_000, 45.0)];
        let (k, m) = far_shot(&shots, &x(18_550, (1.08, 0.5)), size).expect("shot 1");
        assert_eq!(k, 0);
        assert!((m.along_m - 240.0).abs() < 1.0 && m.across_m.abs() < 1.0 && (m.late_s - 1.1).abs() < 0.1, "{m:?}");
        // Fired after it landed: not that shot.
        assert!(far_shot(&shots[1..], &x(10_500, (1.08, 0.5)), size).is_none());
        // 300 m off the line (beyond max(60 m, 4 % of 2940 m)): no shot.
        assert!(far_shot(&shots[..1], &x(18_550, (1.08, 0.6)), size).is_none());
        // 1200 m short, 1500 m out, where the shell is 4.1 s after it left: an X then is its own;
        // one before the shot, or 3.6 s early (an earlier round along the same line), is not.
        let short = (0.6, 0.5);
        let (k, m) = far_shot(&shots[..1], &x(14_400, short), size).expect("short, on time");
        assert!(k == 0 && (m.along_m + 1200.0).abs() < 1.0, "{m:?}");
        assert!(far_shot(&shots[..1], &x(2_400, short), size).is_none());
        assert!(far_shot(&shots[..1], &x(10_600, short), size).is_none());
        // Beyond the predicted point: long before the predicted landing it is not this shot's;
        // 8 s after it (a higher charge than the one read flies farther and longer) it is.
        assert!(far_shot(&shots[..1], &x(13_000, (1.08, 0.5)), size).is_none());
        assert!(far_shot(&shots[..1], &x(25_500, (1.08, 0.5)), size).is_some_and(|(k, _)| k == 0));
    }

    /// Per-shot mean frame duration averages the buckets during the flight window and falls back
    /// to the pre-shot window when no intervals fell in flight.
    #[test]
    fn mean_frame_ms_uses_flight_window_then_pre_shot_fallback() {
        let mut log = ShotLog::default();
        // Before firing (seconds 7..=9): ~16.7 ms.
        for s in 7..=9 {
            log.note_frame_interval(s * 1000 + 100, 16.0);
            log.note_frame_interval(s * 1000 + 200, 17.4);
        }
        // During flight (seconds 10..=14): ~33.3 ms (drops to 30 fps).
        for s in 10..=14 {
            log.note_frame_interval(s * 1000 + 100, 33.3);
        }
        let make_shot = |lit_ms: u64, time_s: f64| Shot {
            n: 1, lit_ms, dark_ms: lit_ms, reading: Some((10.0, 90.0)), unsure: None,
            shell: None, weapon: None, charge: None, shell_source: None, charge_by_hand: false,
            slot: Some(1), ballistic_candidates: Some(1), gun_seat: Some(SeatKind::Gunner), predicted_footprint: None,
            path: ShotPath::default(), backfilled: false, salvo: false, gun: None,
            predicted: Some(Prediction { map: (0.5, 0.5), distance_m: 1000.0, time_s, half_width_m: None, stop: None }),
            impact: None, far: None, swarm: None, id: 1, context: ShotContext::default(), barrel: Some(1.0), done: false,
        };
        let in_flight = log.mean_frame_ms(&make_shot(10_000, 4.0)).expect("flight mean");
        assert!((in_flight - 33.3).abs() < 0.05, "{in_flight}");
        // Shot at 18 s (no buckets in 18..=22): falls back to 13..=18 -> 33.3 ms.
        let fallback = log.mean_frame_ms(&make_shot(18_000, 4.0)).expect("fallback mean");
        assert!((fallback - 33.3).abs() < 0.05, "{fallback}");
        // Shot at 8 s with no prediction: falls back to 3..=8 -> 16.7 ms.
        let mut no_pred = make_shot(8_000, 4.0);
        no_pred.predicted = None;
        let pre = log.mean_frame_ms(&no_pred).expect("pre-shot mean");
        assert!((pre - 16.7).abs() < 0.05, "{pre}");
        assert_eq!(seat_name(SeatKind::Loader), "loader");
    }
}
