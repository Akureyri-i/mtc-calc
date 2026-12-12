//! The flight panel's cards, from the shot log: a card for each group of shots, a group being the
//! shots fired one after another by the same weapon with the same shell (and charge) predicted to
//! come down on the same spot. A shot that does not belong to the last group starts a new one. The
//! card shows each shot's path from the gun at the readout it was fired at, and its X once the shot
//! log joined one, or that none was seen once it would have shown; a card goes a few seconds after
//! its last shot is down, and comes back with the group's earlier shots when the group goes on.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mtc_overlay::{CardScene, FlightCard, FlightShell, FlightState, FlightTopView, FlightView, Landing, ObstacleKind, PathMeets, ProfileObstacle, Scenery, ThingName, Zone};
use mtc_vision::layout::Placement;
use mtc_vision::map::{MapTransform, MapView};

use crate::fire::{FireControl, FlightPath, Kind};
use crate::marks::{charge_index, charge_name};
use crate::shots::{self, Shot, ShotLog};

/// Shots whose predicted landings are this close to their group's first (m, or this share of the
/// distance) belong to it: about the readout's own wobble between shots fired without laying the
/// gun again.
const SAME_SPOT_M: f64 = 10.0;
const SAME_SPOT_SHARE: f64 = 0.005;
/// A shot's X is given up on this long after the latest it would have been joined (ms): the X
/// shows about 2 s and the minimap is read twice a second.
const UNSEEN_AFTER_MS: f64 = 2_500.0;
/// A card stays this long after its last shot is down (the game's X fades in about 2 s); a group's,
/// with its results row to read, longer.
const KEEP: Duration = Duration::from_secs(3);
const KEEP_GROUP: Duration = Duration::from_secs(6);
/// The view from above: its pixels (enough for the panel's scale up to 2), its reach each way as a
/// share of the blast reach, and how far it widens to take in Xs that came down outside it.
const TOP_SIDE: usize = 256;
const TOP_REACH_SHARE: f64 = 1.3;
const TOP_PLAIN_M: f64 = 50.0;
/// A cluster shell's view from above reaches past its footprint by this share.
const TOP_FOOTPRINT_MARGIN: f64 = 1.1;
const TOP_WIDEST: f64 = 4.0;
/// A shot known only within a window longer than this (ms) is not drawn in flight: only when it
/// may land is told.
const WINDOW_DRAWN_MAX_MS: f64 = 2_000.0;
/// A shot fired within this many degrees of the selected target's line, coming down this much (m,
/// or this share of the distance) short of it, was stopped on the way.
const SAME_LINE_DEG: f64 = 3.0;
const SHORT_OF_M: f64 = 30.0;
const SHORT_OF_SHARE: f64 = 0.05;

struct Entry {
    n: u32,
    fired_at: Instant,
    time_s: f32,
    landed: Landing,
    /// Its predicted landing from the card's, along and across the line of fire (m).
    offset_m: (f64, f64),
    /// Fired somewhere in this many seconds from `fired_at` (`WINDOW_DRAWN_MAX_MS`), else 0.
    window_s: f32,
}

struct Card {
    /// What the group was fired with: weapon and shell (its name carries the charge).
    weapon: Option<String>,
    shell: Option<String>,
    /// The first shot's predicted landing (normalised map coordinates) and line of fire (degrees).
    map: (f64, f64),
    azimuth: f64,
    path: FlightPath,
    /// Where its first shot's path may meet a tree or house short of the landing (m from the gun).
    hit_m: Option<f64>,
    shells: Vec<Entry>,
    /// When the last of its shots was down.
    done_at: Option<Instant>,
    /// Gone from the panel; kept while it is the last group, to come back if the group goes on.
    hidden: bool,
    top: Option<FlightTopView>,
    /// On a map of our own data: it stops short of what it was fired at, and whether it comes down
    /// under water.
    blocked: bool,
    under_water: bool,
}

impl Card {
    fn keep(&self) -> Duration {
        if self.shells.len() > 1 { KEEP_GROUP } else { KEEP }
    }

    /// The view from above's reach each way (m): the blast's (a cluster shell's footprint),
    /// widened in steps to take in the Xs.
    fn view_m(&self) -> f64 {
        let base = match (&self.path.footprint, self.path.blast) {
            (Some(f), _) => {
                let reach = from_landing(f, self.path.distance_m, self.azimuth).outer.iter().flatten().map(|&(e, s)| e.abs().max(s.abs())).fold(0.0, f32::max);
                (f64::from(reach) * TOP_FOOTPRINT_MARGIN).max(TOP_PLAIN_M)
            }
            (None, Some((_, reach))) => (reach * TOP_REACH_SHARE).max(10.0),
            (None, None) => TOP_PLAIN_M,
        };
        let far = self
            .shells
            .iter()
            .filter_map(|e| match e.landed {
                Landing::Seen { along_m, across_m, .. } => Some((e.offset_m.0 + f64::from(along_m)).hypot(e.offset_m.1 + f64::from(across_m))),
                _ => None,
            })
            .fold(0.0, f64::max);
        let mut view = base;
        while view < far * 1.15 && view < base * TOP_WIDEST {
            view *= 1.25;
        }
        view.min(base * TOP_WIDEST)
    }
}

#[derive(Default)]
pub struct FlightBoard {
    cards: Vec<Card>,
    /// The last shot taken (shots are numbered from 1 on each map).
    last_n: u32,
    map: Option<String>,
    sent: Option<FlightState>,
    sent_lang: Option<mtc_overlay::lang::Language>,
    /// Views from above made so far (their ids).
    tops: u64,
    /// What the cards show beside the profile (the setting), and the game's map picture of the
    /// current map for `FlightView::Map` (loaded when first wanted).
    view: FlightView,
    picture: Option<(String, Arc<mtc_maps::RgbaImage>)>,
    /// The profiles over our own map data draw only what is in a shot's way, not what it passes
    /// by (the setting).
    bare: bool,
}

impl FlightBoard {
    /// What the cards show beside the profile: the cards' views are made again for another.
    pub fn set_view(&mut self, view: FlightView, fire: &FireControl) {
        if view == self.view {
            return;
        }
        self.view = view;
        for i in 0..self.cards.len() {
            let (map, view_m) = (self.cards[i].map, self.cards[i].view_m());
            let top = self.top_view(fire, map, view_m);
            self.cards[i].top = top;
        }
    }

    pub fn set_scenery(&mut self, on: bool) {
        self.bare = !on;
    }

    /// The shot log at `now_ms` (the frames' clock), `now` being that moment.
    pub fn update(&mut self, log: &ShotLog, fire: &FireControl, now_ms: u64, now: Instant) {
        let map = fire.map().map(|m| m.id.clone());
        if map != self.map {
            self.cards.clear();
            self.last_n = 0;
            self.map = map;
        }
        let Some(size_m) = fire.map().map(|m| m.size_m()) else { return };
        let since = self.last_n;
        for shot in log.shots().iter().filter(|s| s.n > since) {
            self.last_n = shot.n;
            let (Some(gun), Some(reading), Some(predicted)) = (shot.gun, shot.reading, shot.predicted) else { continue };
            let Some(path) = fire.flight_path(gun.map, reading, &predicted, crate::fire::crew_seat(shot.gun_seat), Some(gun.mounted)) else { continue };
            // A shot known only within a long window (a pod's round fired with the full map open)
            // flies from the window's start and lands somewhere in it; others from their middle.
            let window_ms = shot.dark_ms.saturating_sub(shot.lit_ms) as f64;
            let (from_ms, window_s) = if window_ms > WINDOW_DRAWN_MAX_MS { (shot.lit_ms as f64, (window_ms / 1000.0) as f32) } else { (shot.fired_ms(), 0.0) };
            let ago = Duration::from_secs_f64((now_ms as f64 - from_ms).max(0.0) / 1000.0);
            let mut entry = Entry { n: shot.n, fired_at: now.checked_sub(ago).unwrap_or(now), time_s: predicted.time_s as f32, landed: Landing::Flying, offset_m: (0.0, 0.0), window_s };
            let near = SAME_SPOT_M.max(SAME_SPOT_SHARE * predicted.distance_m);
            let group = self.cards.last_mut().filter(|c| c.weapon == shot.weapon && c.shell == shot.shell && (c.map.0 - predicted.map.0).hypot(c.map.1 - predicted.map.1) * size_m <= near);
            match group {
                Some(card) => {
                    entry.offset_m = offset(card.map, card.azimuth, predicted.map, size_m);
                    log::info!("Flight panel: shot {} joins the group of shot {} ({:.0} m, {:.1} s; {} shots)", shot.n, card.shells[0].n, predicted.distance_m, predicted.time_s, card.shells.len() + 1);
                    card.shells.push(entry);
                    card.done_at = None;
                    card.hidden = false;
                }
                None => {
                    let ours = path.scene.as_ref().map_or_else(String::new, |(_, meets)| {
                        let stop = meets.stop.map_or_else(String::new, |s| format!("stops on {:?} at {:.0} m, ", s.name, s.x_m));
                        format!(", our data: {stop}may hit {}", meets.may.len())
                    });
                    log::info!("Flight panel: card for shot {} ({:.0} m, {:.1} s, {} path points, {} obstacles{}{ours})", shot.n, predicted.distance_m, predicted.time_s, path.path.len(), path.obstacles.len(), if path.water.is_empty() { "" } else { ", water" });
                    let (blocked, under_water) = path.scene.as_ref().map_or((false, false), |(scenery, meets)| {
                        let target = fire.selected().map(|(_, s)| (s.distance_m, s.azimuth));
                        (blocked(&path, meets, reading.1, target), under_water(scenery, &path))
                    });
                    self.cards.retain(|c| !c.hidden);
                    let mut card = Card {
                        weapon: shot.weapon.clone(),
                        shell: shot.shell.clone(),
                        map: predicted.map,
                        azimuth: reading.1,
                        path,
                        hit_m: shot.path.objects.flatten(),
                        shells: vec![entry],
                        done_at: None,
                        hidden: false,
                        top: None,
                        blocked,
                        under_water,
                    };
                    card.top = self.top_view(fire, card.map, card.view_m());
                    self.cards.push(card);
                }
            }
            // At most so many on the panel: the oldest shown goes.
            while self.cards.iter().filter(|c| !c.hidden).count() > mtc_overlay::FLIGHT_MAX_CARDS {
                let oldest = self.cards.iter().position(|c| !c.hidden).expect("a shown card");
                self.cards.remove(oldest);
            }
        }
        for i in 0..self.cards.len() {
            let card = &mut self.cards[i];
            if card.hidden {
                continue;
            }
            let mut landed_now = false;
            for entry in card.shells.iter_mut().filter(|e| e.landed == Landing::Flying) {
                let Some(shot) = log.shots().iter().find(|s| s.n == entry.n) else { continue };
                if let Some(landed) = landing(shot, size_m) {
                    if let Landing::Seen { along_m, across_m, m_per_px, .. } = landed {
                        log::info!("Flight panel: shot {} down {along_m:+.0} m along, {across_m:+.0} m across (X at {m_per_px:.1} m per pixel)", entry.n);
                        landed_now = true;
                    }
                    entry.landed = landed;
                } else if !shot.swarm_pending() && shot.predicted.zip(shot.lands_ms()).is_some_and(|(p, lands)| now_ms as f64 > lands + shot.join_window_ms(&p) + UNSEEN_AFTER_MS) {
                    log::info!("Flight panel: shot {} down, no X seen", entry.n);
                    entry.landed = Landing::Unseen;
                }
            }
            if card.done_at.is_none() && card.shells.iter().all(|e| e.landed != Landing::Flying) {
                card.done_at = Some(now);
            }
            // An X outside the view from above widens it.
            if landed_now && card.top.as_ref().is_some_and(|t| f64::from(t.view_m) < card.view_m() - 0.5) {
                let (map, view_m) = (self.cards[i].map, self.cards[i].view_m());
                let top = self.top_view(fire, map, view_m);
                self.cards[i].top = top;
            }
        }
        for card in &mut self.cards {
            if card.done_at.is_some_and(|at| now.saturating_duration_since(at) >= card.keep()) {
                card.hidden = true;
            }
        }
        // Gone cards are dropped but the last: its group may go on.
        let last = self.cards.len().saturating_sub(1);
        let mut i = 0;
        self.cards.retain(|c| {
            let keep = !c.hidden || i == last;
            i += 1;
            keep
        });
    }

    /// The card's view from above as the setting wants it: drawn from the map's layers, or cut
    /// from the game's map picture; none when it is off.
    fn top_view(&mut self, fire: &FireControl, centre: (f64, f64), view_m: f64) -> Option<FlightTopView> {
        let started = Instant::now();
        let bgra = match self.view {
            FlightView::Off => return None,
            FlightView::Terrain => fire.top_view(centre, view_m, TOP_SIDE)?,
            FlightView::Map => {
                let map = fire.map()?;
                if self.picture.as_ref().is_none_or(|(id, _)| *id != map.id) {
                    let loaded = mtc_maps::load_reference(map).map_err(|e| log::warn!("Flight panel: map picture of {} not read ({e})", map.id)).ok().map(Arc::new)?;
                    self.picture = Some((map.id.clone(), loaded));
                }
                let picture = self.picture.as_ref().map(|(_, p)| p.clone())?;
                picture_view(&picture, centre, view_m, map.size_m(), TOP_SIDE)
            }
        };
        self.tops += 1;
        log::info!("Flight panel: view from above ({:?}) {:.0} m each way in {:.1} ms", self.view, view_m, started.elapsed().as_secs_f64() * 1000.0);
        Some(FlightTopView { id: self.tops, side: TOP_SIDE as u32, view_m: view_m as f32, bgra: Arc::new(bgra) })
    }

    /// The panel under the minimap of the layout `placement` (screen offset `offset`), its cards
    /// folded or not; `None` without cards.
    pub fn state(&self, placement: &Placement, offset: (i32, i32), folded: bool) -> Option<FlightState> {
        let cards: Vec<FlightCard> = self.cards.iter().filter(|c| !c.hidden).map(|c| card_view(c, !self.bare)).collect();
        if cards.is_empty() {
            return None;
        }
        let mini = placement.map_transform_to_frame(MapTransform::fixed(MapView::Mini, placement.bottom_origin()));
        let scale = placement.layout.overlay_scales().1;
        Some(FlightState {
            right: (mini.left + mini.size).round() as i32 + offset.0,
            top: (mini.top + mini.size + f64::from(mtc_overlay::FLIGHT_GAP * scale)).round() as i32 + offset.1,
            scale,
            folded,
            view: self.view != FlightView::Off,
            cards,
        })
    }

    /// `state` when it differs from what was last sent or the display language changed (`Some(None)`: hide it).
    pub fn changed(&mut self, state: Option<FlightState>) -> Option<Option<FlightState>> {
        let lang = mtc_overlay::lang::language();
        if state == self.sent && self.sent_lang == Some(lang) {
            return None;
        }
        self.sent.clone_from(&state);
        self.sent_lang = Some(lang);
        Some(state)
    }
}

/// The game's map picture around `centre` (normalised map coordinates, the picture spanning the
/// map's square) `view_m` m each way, north up, as `side` × `side` BGRA pixels, sampled between
/// its pixels; outside the picture (its transparent margins) dark.
fn picture_view(picture: &mtc_maps::RgbaImage, centre: (f64, f64), view_m: f64, size_m: f64, side: usize) -> Vec<u8> {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let mpp = 2.0 * view_m / side as f64;
    let half = side as f64 / 2.0;
    let px = |x: usize, y: usize| -> [f64; 4] {
        let i = (y.min(h - 1) * w + x.min(w - 1)) * 4;
        let d = &picture.data[i..i + 4];
        [f64::from(d[0]), f64::from(d[1]), f64::from(d[2]), f64::from(d[3])]
    };
    let mut out = Vec::with_capacity(side * side * 4);
    for j in 0..side {
        for i in 0..side {
            let (u, v) = (centre.0 + (i as f64 + 0.5 - half) * mpp / size_m, centre.1 + (j as f64 + 0.5 - half) * mpp / size_m);
            let (x, y) = (u * w as f64 - 0.5, v * h as f64 - 0.5);
            let (x0, y0) = (x.floor().max(0.0) as usize, y.floor().max(0.0) as usize);
            let (ax, ay) = ((x - x.floor()).clamp(0.0, 1.0), (y - y.floor()).clamp(0.0, 1.0));
            let mix = |a: [f64; 4], b: [f64; 4], k: f64| [0, 1, 2, 3].map(|c| a[c] + (b[c] - a[c]) * k);
            let c = mix(mix(px(x0, y0), px(x0 + 1, y0), ax), mix(px(x0, y0 + 1), px(x0 + 1, y0 + 1), ax), ay);
            // The margins' transparency over the card's dark.
            let alpha = c[3] / 255.0;
            let dark = 28.0;
            out.extend(crate::fire::top_tone([c[0], c[1], c[2]].map(|v| (v * alpha + dark * (1.0 - alpha)) as f32)));
        }
    }
    out
}

/// A footprint (from the gun) as the view from above has it: metres east and south of the predicted
/// landing `distance_m` out along the line of fire `azimuth`.
fn from_landing(footprint: &mtc_ballistics::Footprint, distance_m: f64, azimuth: f64) -> Zone {
    let (sin, cos) = azimuth.to_radians().sin_cos();
    crate::fire::zone(footprint, |along, right| (((along - distance_m) * sin + right * cos) as f32, (-(along - distance_m) * cos + right * sin) as f32))
}

/// `at` (normalised map coordinates) from `from` along the line of fire `azimuth` (beyond positive)
/// and across it (right positive), m.
fn offset(from: (f64, f64), azimuth: f64, at: (f64, f64), size_m: f64) -> (f64, f64) {
    let (du, dv) = ((at.0 - from.0) * size_m, (at.1 - from.1) * size_m);
    let (fu, fv) = (azimuth.to_radians().sin(), -azimuth.to_radians().cos());
    (du * fu + dv * fv, du * -fv + dv * fu)
}

/// How `shot` came down, once the shot log joined an X to it: a cluster shell once its bomblets
/// are read, at their centre (on its X when none showed).
fn landing(shot: &Shot, size_m: f64) -> Option<Landing> {
    let (gun, (_, azimuth), predicted, lands) = (shot.gun?, shot.reading?, shot.predicted?, shot.lands_ms()?);
    if shot.swarm_pending() {
        return None;
    }
    if let Some(s) = shot.swarm_seen() {
        return Some(Landing::Seen { along_m: s.along_m as f32, across_m: s.across_m as f32, m_per_px: s.m_per_px as f32, far: false });
    }
    let impact = shot.impact.as_ref().or(shot.far.as_ref().map(|(i, _)| i))?;
    let miss = shots::miss(gun.map, azimuth, &predicted, impact.map, size_m, impact.landed_ms as f64, lands);
    Some(Landing::Seen { along_m: miss.along_m as f32, across_m: miss.across_m as f32, m_per_px: (size_m / impact.scale) as f32, far: shot.impact.is_none() })
}

/// A shot over our own map data stops short of what it was fired at: on something standing in
/// the way, on ground it meets while still climbing, or well before the selected target on its
/// line.
fn blocked(path: &FlightPath, meets: &PathMeets, azimuth: f64, target: Option<(f64, f64)>) -> bool {
    let Some(stop) = meets.stop else { return false };
    let n = path.path.len();
    let climbing = n >= 4 && path.path[n - 1].1 > path.path[n - 4].1;
    let short = target.is_some_and(|(distance, towards)| {
        let off = (azimuth - towards + 540.0) % 360.0 - 180.0;
        off.abs() < SAME_LINE_DEG && f64::from(stop.x_m) < distance - SHORT_OF_M.max(SHORT_OF_SHARE * distance)
    });
    stop.name != ThingName::Ground || climbing || short
}

fn under_water(scenery: &Scenery, path: &FlightPath) -> bool {
    let (x, y) = (path.distance_m as f32, path.landing_m as f32);
    scenery.water.iter().any(|&(from, to, surface)| x >= from - 1.0 && x <= to + 1.0 && y < surface - 0.3)
}

fn card_view(c: &Card, scenery: bool) -> FlightCard {
    let pair = |(x, h): (f64, f64)| (x as f32, h as f32);
    FlightCard {
        distance_m: c.path.distance_m as f32,
        landing_m: c.path.landing_m as f32,
        charge: c.path.charge.map(|level| (charge_name(level), charge_index(level))),
        kind: Some(c.path.kind.clone()),
        ground: c.path.ground.iter().copied().map(pair).collect(),
        obstacles: c
            .path
            .obstacles
            .iter()
            .map(|o| ProfileObstacle {
                kind: match o.kind {
                    Kind::Tree => ObstacleKind::Tree,
                    Kind::House => ObstacleKind::House,
                    Kind::Other => ObstacleKind::Other,
                },
                from_m: o.from_m as f32,
                to_m: o.to_m as f32,
                top_m: o.top_m as f32,
            })
            .chain(c.path.water.iter().map(|w| ProfileObstacle { kind: ObstacleKind::Water, from_m: w.from_m as f32, to_m: w.to_m as f32, top_m: w.surface_m as f32 }))
            .collect(),
        hit_m: c.hit_m.map(|m| m as f32),
        path: c.path.path.iter().copied().map(pair).collect(),
        salvo: c.path.salvo,
        blast: c.path.blast.map(|(kill, reach)| (kill as f32, reach as f32)),
        zone: c.path.footprint.as_ref().map(|f| Arc::new(from_landing(f, c.path.distance_m, c.azimuth))),
        no_disperse: c.path.no_disperse,
        azimuth: c.azimuth as f32,
        top: c.top.clone(),
        scene: c.path.scene.as_ref().map(|(line, meets)| CardScene { scenery: line.clone(), meets: meets.clone(), blocked: c.blocked, under_water: c.under_water, quiet: scenery }),
        shells: c.shells.iter().map(|e| FlightShell { fired_at: e.fired_at, time_s: e.time_s, landed: e.landed, offset_m: (e.offset_m.0 as f32, e.offset_m.1 as f32), window_s: e.window_s }).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_go_along_and_across_the_line_of_fire() {
        // Firing east (90°): a point further east is beyond, one south (v down) is to the right.
        let (along, across) = offset((0.5, 0.5), 90.0, (0.51, 0.5), 1000.0);
        assert!((along - 10.0).abs() < 1e-6 && across.abs() < 1e-6);
        let (along, across) = offset((0.5, 0.5), 90.0, (0.5, 0.51), 1000.0);
        assert!(along.abs() < 1e-6 && (across - 10.0).abs() < 1e-6);
        // Firing north (0°): a point east is to the right.
        let (along, across) = offset((0.5, 0.5), 0.0, (0.51, 0.5), 1000.0);
        assert!(along.abs() < 1e-6 && (across - 10.0).abs() < 1e-6);
    }
}
