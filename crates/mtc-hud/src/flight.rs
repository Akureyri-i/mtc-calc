//! The flight panel's cards, from the shot log: a card for each shot as it is fired, with its
//! path from the gun at the readout it was fired at; shots predicted to come down on the same spot
//! while its card is up join it. A shot's card shows its X once the shot log joined one, or that
//! none was seen once it would have shown; a card goes a few seconds after its last shot is down.

use std::time::{Duration, Instant};

use mtc_overlay::{FlightCard, FlightShell, FlightState, Landing};
use mtc_vision::layout::Placement;
use mtc_vision::map::{MapTransform, MapView};

use crate::fire::{FireControl, FlightPath};
use crate::marks::{charge_index, charge_name};
use crate::shots::{self, Shot, ShotLog};

/// Shots whose predicted landings are this close (m, or this share of the distance) share a card.
const SAME_SPOT_M: f64 = 10.0;
const SAME_SPOT_SHARE: f64 = 0.005;
/// A shot's X is given up on this long after the latest it would have been joined (ms): the X
/// shows about 2 s and the minimap is read twice a second.
const UNSEEN_AFTER_MS: f64 = 2_500.0;
/// A card stays this long after its last shot is down (the game's X fades in about 2 s).
const KEEP: Duration = Duration::from_secs(3);

struct Entry {
    n: u32,
    fired_at: Instant,
    time_s: f32,
    landed: Landing,
}

struct Card {
    /// The predicted landing (normalised map coordinates).
    map: (f64, f64),
    path: FlightPath,
    shells: Vec<Entry>,
    /// When the last of its shots was down.
    done_at: Option<Instant>,
}

#[derive(Default)]
pub struct FlightBoard {
    cards: Vec<Card>,
    /// The last shot taken (shots are numbered from 1 on each map).
    last_n: u32,
    map: Option<String>,
    sent: Option<FlightState>,
}

impl FlightBoard {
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
            let Some(path) = fire.flight_path(gun.map, reading, &predicted) else { continue };
            let ago = Duration::from_secs_f64((now_ms as f64 - shot.fired_ms()).max(0.0) / 1000.0);
            let entry = Entry { n: shot.n, fired_at: now.checked_sub(ago).unwrap_or(now), time_s: predicted.time_s as f32, landed: Landing::Flying };
            let near = SAME_SPOT_M.max(SAME_SPOT_SHARE * predicted.distance_m);
            match self.cards.iter_mut().find(|c| c.done_at.is_none() && (c.map.0 - predicted.map.0).hypot(c.map.1 - predicted.map.1) * size_m <= near) {
                Some(card) => {
                    log::info!("Flight panel: shot {} joins the card of shot {} ({:.0} m, {:.1} s)", shot.n, card.shells[0].n, predicted.distance_m, predicted.time_s);
                    card.shells.push(entry);
                }
                None => {
                    log::info!("Flight panel: card for shot {} ({:.0} m, {:.1} s, {} path points)", shot.n, predicted.distance_m, predicted.time_s, path.path.len());
                    self.cards.push(Card { map: predicted.map, path, shells: vec![entry], done_at: None });
                    if self.cards.len() > mtc_overlay::FLIGHT_MAX_CARDS {
                        self.cards.remove(0);
                    }
                }
            }
        }
        for card in &mut self.cards {
            for entry in card.shells.iter_mut().filter(|e| e.landed == Landing::Flying) {
                let Some(shot) = log.shots().iter().find(|s| s.n == entry.n) else { continue };
                if let Some(landed) = landing(shot, size_m) {
                    if let Landing::Seen { along_m, across_m, m_per_px } = landed {
                        log::info!("Flight panel: shot {} down {along_m:+.0} m along, {across_m:+.0} m across (X at {m_per_px:.1} m per pixel)", entry.n);
                    }
                    entry.landed = landed;
                } else if shot.predicted.zip(shot.lands_ms()).is_some_and(|(p, lands)| now_ms as f64 > lands + shot.join_window_ms(&p) + UNSEEN_AFTER_MS) {
                    log::info!("Flight panel: shot {} down, no X seen", entry.n);
                    entry.landed = Landing::Unseen;
                }
            }
            if card.done_at.is_none() && card.shells.iter().all(|e| e.landed != Landing::Flying) {
                card.done_at = Some(now);
            }
        }
        self.cards.retain(|c| c.done_at.is_none_or(|at| now.saturating_duration_since(at) < KEEP));
    }

    /// The panel under the minimap of the layout `placement` (screen offset `offset`), its cards
    /// folded or not; `None` without cards.
    pub fn state(&self, placement: &Placement, offset: (i32, i32), folded: bool) -> Option<FlightState> {
        if self.cards.is_empty() {
            return None;
        }
        let mini = placement.map_transform_to_frame(MapTransform::fixed(MapView::Mini, placement.bottom_origin()));
        let scale = placement.layout.overlay_scales().1;
        Some(FlightState {
            right: (mini.left + mini.size).round() as i32 + offset.0,
            top: (mini.top + mini.size + f64::from(mtc_overlay::FLIGHT_GAP * scale)).round() as i32 + offset.1,
            scale,
            folded,
            cards: self.cards.iter().map(card_view).collect(),
        })
    }

    /// `state` when it differs from what was last sent (`Some(None)`: hide it).
    pub fn changed(&mut self, state: Option<FlightState>) -> Option<Option<FlightState>> {
        if state == self.sent {
            return None;
        }
        self.sent.clone_from(&state);
        Some(state)
    }
}

/// How `shot` came down, once the shot log joined an X to it.
fn landing(shot: &Shot, size_m: f64) -> Option<Landing> {
    let (gun, (_, azimuth), predicted, lands) = (shot.gun?, shot.reading?, shot.predicted?, shot.lands_ms()?);
    let impact = shot.impact.as_ref().or(shot.far.as_ref().map(|(i, _)| i))?;
    let miss = shots::miss(gun.map, azimuth, &predicted, impact.map, size_m, impact.landed_ms as f64, lands);
    Some(Landing::Seen { along_m: miss.along_m as f32, across_m: miss.across_m as f32, m_per_px: (size_m / impact.scale) as f32 })
}

fn card_view(c: &Card) -> FlightCard {
    let pair = |(x, h): (f64, f64)| (x as f32, h as f32);
    FlightCard {
        distance_m: c.path.distance_m as f32,
        landing_m: c.path.landing_m as f32,
        charge: c.path.charge.map(|level| (charge_name(level), charge_index(level))),
        kind: Some(c.path.kind.clone()),
        ground: c.path.ground.iter().copied().map(pair).collect(),
        path: c.path.path.iter().copied().map(pair).collect(),
        shells: c.shells.iter().map(|e| FlightShell { fired_at: e.fired_at, time_s: e.time_s, landed: e.landed }).collect(),
    }
}
