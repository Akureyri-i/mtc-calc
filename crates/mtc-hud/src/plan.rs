//! The V1 plan panel's contents, from the fire control, the map and the loading
//! pipelines: live, and in replays that render it.

use mtc_overlay::{ObstacleKind, PanelLoad, PlanArc, PlanChargeBox, PlanDetail, PlanNext, PlanRow, PlanState, PlanTerrain, ProfileArc, ProfileObstacle, TerrainNote, PlanScene, SceneArc};

use crate::fire::{FireControl, Kind};
use crate::loading::LoadingPipeline;
use crate::maps::MapPipeline;
use crate::marks;

/// What the plan panel is made from.
pub struct PlanSources<'a> {
    pub maps: &'a MapPipeline,
    pub fire: &'a FireControl,
    pub loading: &'a LoadingPipeline,
    /// The lowest and highest elevation the readout has shown for this weapon.
    pub elevation_seen: Option<&'a (String, f64, f64)>,
    /// The target under the pointer (map or list).
    pub hover: Option<&'a str>,
    /// The terrain profile is open.
    pub terrain_open: bool,
    /// On a map of our own data: which place in the way is enlarged, and whether the profile draws
    /// what the line of fire passes by.
    pub spot: usize,
    pub scenery: bool,
}

/// The selected target's arc as the plan fires it: target, charge, high or low.
pub type SpotKey = (String, Option<mtc_ammo::ChargeLevel>, bool);

pub fn spot_key(fire: &FireControl) -> Option<SpotKey> {
    let (a, s) = fire.selected()?;
    let plan = s.plan?;
    Some((a.label.clone(), plan.charge, plan.high_chosen))
}

/// The elevations the current gun can be laid to: its range checked against the readout
/// (`data/elevation_limits.json`), widened by what the readout has shown this session (slopes,
/// built-up ground). `None` when not known.
pub fn gun_range(loading: &LoadingPipeline, elevation_seen: Option<&(String, f64, f64)>) -> Option<(f64, f64)> {
    let (lo, hi) = loading.elevation_range()?;
    Some(match (elevation_seen, loading.weapon()) {
        (Some((w, seen_lo, seen_hi)), Some(weapon)) if w == weapon => (lo.min(*seen_lo), hi.max(*seen_hi)),
        _ => (lo, hi),
    })
}

/// Takes a readout's elevation into what the readout has shown for `weapon`.
pub fn see_elevation(seen: &mut Option<(String, f64, f64)>, weapon: &str, elevation: f64) {
    *seen = Some(match seen.take() {
        Some((w, lo, hi)) if w == weapon => (w, lo.min(elevation), hi.max(elevation)),
        _ => (weapon.to_owned(), elevation, elevation),
    });
}

/// Whether `elevation` is outside what the current gun reaches (`gun_range`). Unknown ranges mark
/// nothing.
pub fn beyond_reach(loading: &LoadingPipeline, elevation_seen: Option<&(String, f64, f64)>, elevation: f64) -> bool {
    crate::fire::outside(gun_range(loading, elevation_seen), elevation)
}

/// The V1 plan panel at `at` (screen px of its top-left corner): every target with the charge it
/// needs and its flight time; the selected one's arcs, charges and what to load next (loading
/// needs V3); the gun position.
pub fn plan_state(at: (i32, i32), sources: &PlanSources) -> PlanState {
    use marks::{charge_index, charge_name};
    let fire = sources.fire;
    let shell = fire.shell();
    let map = sources.maps.map();
    let precision = |label: &str| {
        let map = map?;
        let target = sources.maps.targets().iter().find(|t| t.label == label)?;
        let metres = marks::precision_m(map.size_m(), target.scale);
        Some((metres as f32, metres > marks::COARSE_PRECISION_M))
    };
    let named = |c: mtc_ammo::ChargeLevel| (charge_name(c), charge_index(c));
    let rows = fire
        .aimpoints()
        .iter()
        .map(|a| {
            let solution = fire.rows.iter().find(|(r, _)| r.label == a.label).map(|(_, s)| s);
            let plan = solution.and_then(|s| s.plan);
            PlanRow {
                label: a.label.clone(),
                objective: a.objective,
                distance_m: solution.map(|s| s.distance_m),
                charge: plan.and_then(|p| p.charge).map(named),
                time_s: plan.map(|p| p.arc.time_of_flight),
                high_arc: plan.is_some_and(|p| p.high_chosen),
                reachable: shell.is_none() || solution.is_none() || plan.is_some(),
                precision: if a.objective { None } else { precision(&a.label) },
            }
        })
        .collect();
    let selected = fire.selected();
    let plan = selected.and_then(|(_, s)| s.plan);
    // The loaded charge does for the target once it is in (or going in): fired, the same charge
    // is loaded again, or for a rocket pod resupplied first.
    let in_gun = sources.loading.is_loaded() || sources.loading.is_loading();
    let next = match (shell, plan) {
        (None, _) => PlanNext::LoadShell,
        (Some(s), _) if sources.loading.is_fired() && s.shell.salvo() => PlanNext::Resupply,
        (Some(_), None) => PlanNext::Nothing,
        (Some(_), Some(p)) if p.loaded && in_gun => PlanNext::Ready,
        (Some(_), Some(p)) => p.charge.map_or(PlanNext::LoadShell, |c| PlanNext::Load(charge_name(c), charge_index(c))),
    };
    let detail = selected.map(|(a, s)| {
        let arc = |a: Option<mtc_ballistics::Arc>, blocked: Option<f64>, hint: Option<f64>, airburst_short: bool, no_disperse: bool| {
            a.map(|a| PlanArc {
                elevation: a.elevation,
                time_s: a.time_of_flight,
                beyond_reach: beyond_reach(sources.loading, sources.elevation_seen, a.elevation),
                blocked_m: blocked.map(|m| m as f32),
                hint_m: hint.map(|m| m as f32),
                airburst_short,
                no_disperse,
            })
        };
        let high = plan.is_some_and(|p| p.high_chosen);
        let charges = fire
            .charge_options()
            .iter()
            .map(|o| {
                let band = fire.bands().iter().find(|b| b.charge == Some(o.charge));
                // On the target's arc, or the other one where that one does not reach (as the
                // aim falls back).
                let arc = if high { o.high.or(o.low) } else { o.low.or(o.high) };
                PlanChargeBox {
                    name: charge_name(o.charge),
                    index: charge_index(o.charge),
                    band_km: band.map(|b| ((b.min_m / 1000.0) as f32, (b.max_m / 1000.0) as f32)),
                    time_s: arc.map(|a| a.time_of_flight),
                    loaded: o.loaded,
                    planned: plan.is_some_and(|p| p.charge == Some(o.charge)),
                }
            })
            .collect();
        let zone_m = fire.planned_footprint().map(|f| (f.length_m as f32, f.width_m as f32));
        let no_disperse = plan.is_some_and(|p| p.no_disperse())
            || (fire.heights_settled() && plan.is_some() && shell.is_some_and(|p| p.shell.projectile().split().is_some()) && zone_m.is_none());
        PlanDetail {
            label: a.label.clone(),
            height_m: s.height_m,
            azimuth: s.azimuth,
            precision: if a.objective { None } else { precision(&a.label) },
            blast_m: shell.and_then(|p| p.shell.explosive.as_ref()).map(|e| (e.radius as f32, e.kill_radius as f32)),
            zone_m: (!no_disperse).then_some(zone_m).flatten(),
            no_disperse,
            low: arc(plan.and_then(|p| p.low), plan.and_then(|p| p.low_blocked), plan.and_then(|p| p.low_hint), plan.is_some_and(|p| p.low_airburst), plan.is_some_and(|p| p.low_no_disperse)),
            high: arc(plan.and_then(|p| p.high), plan.and_then(|p| p.high_blocked), plan.and_then(|p| p.high_hint), plan.is_some_and(|p| p.high_airburst), plan.is_some_and(|p| p.high_no_disperse)),
            high_chosen: high,
            auto: plan.is_none_or(|p| p.auto),
            arc_switch: true,
            charges,
            terrain: plan.zip(fire.terrain().filter(|t| t.label == a.label)).map(|(p, t)| {
                let gun_error_m = fire.gun().zip(map).map_or(0.0, |(g, map)| marks::gun_precision_m(map.size_m(), g.scale, g.clipped));
                terrain(&p, s.stopped, t, SceneLook { gun_error_m: gun_error_m as f32, spot: sources.spot, quiet: sources.scenery })
            }),
        }
    });
    let gun_source = fire.gun().zip(map).map(|(g, map)| {
        use mtc_overlay::lang::{t, tf};
        let arrow = match g.view {
            mtc_vision::map::MapView::Full => t("gun.full_map"),
            mtc_vision::map::MapView::Scope => t("gun.scope_map"),
            mtc_vision::map::MapView::Mini => t("gun.minimap"),
        };
        let arrow = if g.clipped { tf("gun.at_edge", &[&arrow]) } else { arrow.to_owned() };
        format!("{arrow} · ±{:.1} m", marks::gun_precision_m(map.size_m(), g.scale, g.clipped))
    });
    let notice = if fire.map().is_none() {
        Some(mtc_overlay::lang::t("notice.identifying"))
    } else if !fire.gun_set() {
        Some(mtc_overlay::lang::t("notice.gun_zoom_in"))
    } else if !fire.heights_settled() {
        Some(mtc_overlay::lang::t("notice.heightmap"))
    } else {
        None
    };
    PlanState {
        at,
        rows,
        selected: fire.selected_label().map(str::to_owned),
        hover: sources.hover.map(str::to_owned),
        shell: shell.map(crate::loading::ShellPick::display_name),
        shell_kind: shell.and_then(|p| p.known_kind().map(str::to_owned)),
        loaded_charge: shell.and_then(|p| p.loaded_charge()).map(named),
        menu: None,
        charge_manual: None,
        load: if sources.loading.is_loading() {
            PanelLoad::Loading
        } else if sources.loading.is_loaded() {
            PanelLoad::Loaded
        } else if sources.loading.is_fired() {
            PanelLoad::Fired
        } else {
            PanelLoad::Empty
        },
        next,
        detail,
        gun_set: fire.gun_set(),
        gun_source,
        notice: notice.map(str::to_owned),
        terrain_open: sources.terrain_open,
        settings_open: false,
        scale: 1.0,
        targets_open: true,
        squad: squad_row(sources.maps),
    }
}

/// The squad row: each letter with markers on the map (the followed one even without), when more
/// than one letter is there to choose from.
fn squad_row(maps: &MapPipeline) -> Option<mtc_overlay::SquadRow> {
    let following = maps.following();
    let own = maps.own_letter();
    let mut letters = maps.letters_seen();
    if !letters.iter().any(|&(l, _)| l == following) {
        letters.push((following, 0));
        letters.sort_by_key(|&(l, _)| l);
    }
    (letters.len() > 1).then(|| mtc_overlay::SquadRow {
        letters: letters.into_iter().map(|(letter, markers)| mtc_overlay::SquadLetter { letter, markers, own: own == Some(letter) }).collect(),
        following,
    })
}

/// The plan panel's terrain section for the selected target: the profile, and what the
/// ground does to the arcs, the arc to fire with first.
/// How the line-of-fire section of a map of our own data is shown.
struct SceneLook {
    gun_error_m: f32,
    spot: usize,
    quiet: bool,
}

/// The line-of-fire section: the arc its words are about is the one the note names, enlarged when
/// it decides the shot (the arc fired with, or one the plan moved away from because of what is in
/// the way).
fn scene(plan: &crate::fire::PlanCharge, stopped: Option<crate::fire::PlanCharge>, t: &crate::fire::TerrainProfile, note: &TerrainNote, look: SceneLook) -> Option<PlanScene> {
    use marks::charge_name;
    let scenery = t.scenery.as_ref()?;
    let used = t.arcs.iter().position(|a| a.used);
    let (about, enlarge) = match *note {
        TerrainNote::Used { .. } | TerrainNote::Skims { .. } => (used, true),
        TerrainNote::LoadedCharge { .. } => {
            let charge = stopped.map(|s| s.charge);
            (t.arcs.iter().position(|a| !a.used && Some(a.charge) == charge), true)
        }
        TerrainNote::OtherArc { high, auto, hard, .. } => (t.arcs.iter().position(|a| !a.used && a.high == high && a.charge == plan.charge), hard && auto && plan.high_chosen),
        TerrainNote::Clear => (None, false),
    };
    Some(PlanScene {
        scenery: scenery.clone(),
        arcs: t.arcs.iter().map(|a| SceneArc { charge: a.charge.map(charge_name), meets: a.meets.clone() }).collect(),
        about,
        enlarge,
        target: t.label.clone(),
        gun_error_m: look.gun_error_m,
        spot: look.spot,
        quiet: look.quiet,
    })
}

fn terrain(plan: &crate::fire::PlanCharge, stopped: Option<crate::fire::PlanCharge>, t: &crate::fire::TerrainProfile, look: SceneLook) -> PlanTerrain {
    use marks::{charge_index, charge_name};
    let blocked = |p: &crate::fire::PlanCharge, high: bool| if high { p.high_blocked } else { p.low_blocked };
    let hinted = |p: &crate::fire::PlanCharge, high: bool| if high { p.high_hint } else { p.low_hint };
    let loaded = stopped.and_then(|st| Some((st.charge?, blocked(&st, st.high_chosen)?)));
    let note = if let Some(at) = blocked(plan, plan.high_chosen) {
        TerrainNote::Used { high: plan.high_chosen, at_m: at as f32, auto: plan.auto, hard: true }
    } else if let Some(at) = hinted(plan, plan.high_chosen) {
        TerrainNote::Used { high: plan.high_chosen, at_m: at as f32, auto: false, hard: false }
    } else if let Some((at, _)) = t.skims {
        TerrainNote::Skims { high: plan.high_chosen, at_m: at as f32 }
    } else if let Some((charge, at)) = loaded {
        TerrainNote::LoadedCharge { name: charge_name(charge), index: charge_index(charge), at_m: at as f32 }
    } else if let Some(at) = blocked(plan, !plan.high_chosen) {
        TerrainNote::OtherArc { high: !plan.high_chosen, at_m: at as f32, auto: plan.auto, hard: true }
    } else if let Some(at) = hinted(plan, !plan.high_chosen) {
        TerrainNote::OtherArc { high: !plan.high_chosen, at_m: at as f32, auto: false, hard: false }
    } else {
        TerrainNote::Clear
    };
    let pair = |(x, h): (f64, f64)| (x as f32, h as f32);
    PlanTerrain {
        scene: scene(plan, stopped, t, &note, look),
        distance_m: t.distance_m as f32,
        target_m: t.target_m as f32,
        ground: t.ground.iter().copied().map(pair).collect(),
        obstacles: t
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
            .chain(t.water.iter().map(|w| ProfileObstacle { kind: ObstacleKind::Water, from_m: w.from_m as f32, to_m: w.to_m as f32, top_m: w.surface_m as f32 }))
            .collect(),
        arcs: t
            .arcs
            .iter()
            .map(|a| ProfileArc { points: a.points.iter().copied().map(pair).collect(), high: a.high, charge: a.charge.map(charge_index), used: a.used, stopped: a.stopped.map(pair), hint: a.hint })
            .collect(),
        skims: t.skims.map(pair),
        note,
    }
}

