//! The plan panel's terrain profile with what stands on the ground drawn by kind, on real lines:
//! profile_kinds <frame.png> <profile.json> <out_dir> [--gun <x>,<y>]. The JSON (made from the
//! heightmap, the terrain layer and the house-against-tree classifier) gives each target's ground,
//! surface and obstacles; the arcs are the M284's M107 charges, checked against the ground (stops)
//! and the surface (hints) as the HUD does. Writes the panel docked beside the V1 map for each
//! target in three states (the arc chosen automatically, the high arc, the low arc).
use std::path::Path;

use mtc_ammo::AmmoData;
use mtc_ballistics::{Arc, Ballistics, Projectile};
use mtc_dataset::image::RgbImage;
use mtc_overlay::{
    ObstacleKind, PanelLoad, PlanArc, PlanChargeBox, PlanDetail, PlanNext, PlanRow, PlanState, PlanTerrain, ProfileArc, ProfileObstacle, TerrainNote, render_plan,
};
use serde::Deserialize;

const OCCLUSION_NEAR_M: f64 = 100.0;
const CHARGES: [(&str, u8); 3] = [("Low", 0), ("Medium", 1), ("High", 2)];

#[derive(Deserialize)]
struct Profiles {
    step_m: f64,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    distance_m: f64,
    target_m: f64,
    ground: Vec<(f64, f64)>,
    surface: Vec<(f64, f64)>,
    /// What an arc surely stops on (the ground with the houses on it); the ground when absent.
    #[serde(default)]
    solid: Vec<(f64, f64)>,
    obstacles: Vec<Obstacle>,
}

#[derive(Deserialize)]
struct Obstacle {
    kind: String,
    from_m: f64,
    to_m: f64,
    tops: Vec<(f64, f64)>,
}

fn roblox_font_dir() -> std::path::PathBuf {
    let versions = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA")).join("Roblox/Versions");
    std::fs::read_dir(versions)
        .expect("Roblox versions")
        .filter_map(Result::ok)
        .map(|e| e.path().join("content/fonts"))
        .filter(|p| p.join("Montserrat-Medium.ttf").is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .expect("Montserrat in a Roblox install")
}

fn composite(image: &mut RgbImage, layer: &mtc_overlay::Layer) {
    for y in 0..layer.height as i32 {
        for x in 0..layer.width as i32 {
            let (fx, fy) = (layer.x + x, layer.y + y);
            if fx < 0 || fy < 0 || fx >= image.width as i32 || fy >= image.height as i32 {
                continue;
            }
            let i = (y as usize * layer.width as usize + x as usize) * 4;
            let (b, g, r, a) = (layer.bgra[i], layer.bgra[i + 1], layer.bgra[i + 2], layer.bgra[i + 3]);
            let j = (fy as usize * image.width as usize + fx as usize) * 3;
            let keep = 255 - u32::from(a);
            for (k, src) in [r, g, b].into_iter().enumerate() {
                image.data[j + k] = (u32::from(src) + (u32::from(image.data[j + k]) * keep + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// Linear interpolation along a sampled line.
fn at(line: &[(f64, f64)], x: f64) -> f64 {
    let i = line.partition_point(|q| q.0 < x);
    match (line.get(i.wrapping_sub(1)), line.get(i)) {
        (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0).max(1e-6),
        (Some(a), None) | (None, Some(a)) => a.1,
        (None, None) => 0.0,
    }
}

/// One charge's arc to the target, where the ground stops it and where something on it may.
struct Checked {
    charge: u8,
    high: bool,
    arc: Arc,
    stop: Option<f64>,
    hint: Option<f64>,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let frame = RgbImage::load_png(Path::new(&args[0])).expect("frame");
    let data: Profiles = serde_json::from_str(&std::fs::read_to_string(&args[1]).expect("profile json")).expect("profile json");
    let out = Path::new(&args[2]);
    std::fs::create_dir_all(out).expect("out dir");
    let shells_json = std::fs::read_to_string(mtc_ammo::fetch::shells_path()).expect("shells.json");
    let ammo = AmmoData::from_json(&shells_json).expect("shells");
    let projectile = |charge: &str| -> Projectile {
        let name = format!("M107 {charge} Charge");
        ammo.shells("155mm M284").iter().find(|s| s.name == name).expect("M107 charge").projectile()
    };
    // `--zh`: the calculator's text in Chinese.
    if args.iter().any(|a| a == "--zh") {
        mtc_overlay::lang::set_language(mtc_overlay::lang::Language::Chinese);
    }
    let fonts = roblox_font_dir();
    for t in &data.targets {
        let (d, h) = (t.distance_m, t.target_m);
        let end = d * 1.06;
        let margin = (0.02 * d).max(20.0);
        // The building the target stands on: an arc that comes down on it has reached the target.
        let target_building = t.obstacles.iter().find(|o| o.kind == "house" && o.from_m <= d && d <= o.to_m).map(|o| o.from_m - 1.0);
        let first = |p: &Projectile, arc: &Arc, line: &[(f64, f64)]| -> Option<f64> {
            let along = |x: f64| if x < OCCLUSION_NEAR_M { f64::NEG_INFINITY } else { at(line, x) - data.step_m };
            let (x, _) = mtc_ballistics::impact(p, arc.elevation, along)?;
            (x < d - margin && target_building.is_none_or(|b| x < b)).then_some(x)
        };
        let mut checked = Vec::new();
        for (name, index) in CHARGES {
            let p = projectile(name);
            let (low, high) = Ballistics::new(p.clone()).arcs(d, h);
            for (arc, is_high) in [(low, false), (high, true)] {
                let Some(arc) = arc else { continue };
                let stop = first(&p, &arc, if t.solid.is_empty() { &t.ground } else { &t.solid });
                let hint = first(&p, &arc, &t.surface).filter(|&x| stop.is_none_or(|s| x < s - 1.0));
                checked.push(Checked { charge: index, high: is_high, arc, stop, hint });
            }
        }
        for c in &checked {
            println!("{} {} {} {:.2}° stop {:?} hint {:?}", t.name, CHARGES[c.charge as usize].0, if c.high { "high" } else { "low" }, c.arc.elevation, c.stop.map(|x| x.round()), c.hint.map(|x| x.round()));
        }
        // `--before`: as the panel draws it now, the heightmap's line and nothing on it.
        let before = args.iter().any(|a| a == "--before");
        let line = if before { &t.surface } else { &t.ground };
        let ground: Vec<(f32, f32)> = (0..=160).map(|i| end * f64::from(i) / 160.0).map(|x| (x as f32, at(line, x) as f32)).collect();
        let obstacles: Vec<ProfileObstacle> = t
            .obstacles
            .iter()
            .map(|o| ProfileObstacle {
                kind: match o.kind.as_str() {
                    "tree" => ObstacleKind::Tree,
                    "house" => ObstacleKind::House,
                    _ => ObstacleKind::Other,
                },
                from_m: o.from_m as f32,
                to_m: o.to_m as f32,
                top_m: o.tops.iter().map(|q| q.1).fold(f64::MIN, f64::max) as f32,
            })
            .filter(|_| !before)
            .collect();
        let profile_arc = |c: &Checked, used: bool| -> ProfileArc {
            let p = projectile(CHARGES[c.charge as usize].0);
            let to = c.stop.unwrap_or(if used { d } else { end });
            let points = mtc_ballistics::trajectory(&p, c.arc.elevation, to, 500.0).into_iter().map(|(x, y)| (x as f32, y as f32)).collect();
            let mark = c.stop.map(|x| (x, at(&t.ground, x))).or(c.hint.map(|x| (x, at(&t.surface, x))));
            ProfileArc { points, high: c.high, charge: Some(c.charge), used, stopped: mark.map(|(x, y)| (x as f32, y as f32)), hint: c.stop.is_none() && c.hint.is_some() }
        };
        // The loaded charge is Low; the plan keeps it unless the ground stops its arc.
        let pick = |charge: u8, high: Option<bool>| -> Option<(&Checked, Option<&Checked>, bool)> {
            let of = |hi: bool| checked.iter().find(|c| c.charge == charge && c.high == hi);
            let (low, high_arc) = (of(false), of(true));
            let (used_high, auto) = match high {
                Some(hi) => (hi, false),
                None => (low.is_none_or(|l| l.stop.is_some()) && high_arc.is_some_and(|x| x.stop.is_none()), true),
            };
            let used = if used_high { high_arc? } else { low? };
            Some((used, if used_high { low } else { high_arc }, auto))
        };
        // (name, the arc chosen by hand, the loaded charge)
        let states: Vec<(&str, Option<bool>, u8)> = vec![("auto", None, 0), ("high", Some(true), 0), ("low", Some(false), 0), ("loaded_high", None, 2)];
        for (state_name, choice, loaded) in states {
            // The loaded charge if its arc goes through, else the closest that does.
            let mut order: Vec<u8> = vec![0, 1, 2];
            order.sort_by_key(|&i| ((i as i32 - loaded as i32).abs(), i));
            let Some((used, other, auto)) = order.iter().find_map(|&i| pick(i, choice).filter(|(u, _, _)| choice.is_some() || u.stop.is_none())).or_else(|| pick(loaded, choice)) else {
                continue;
            };
            let mut arcs = vec![profile_arc(used, true)];
            if let Some(o) = other.filter(|o| o.stop.is_some() || o.hint.is_some()) {
                arcs.push(profile_arc(o, false));
            }
            let loaded_moved = used.charge != loaded;
            let loaded_arc = checked.iter().find(|c| c.charge == loaded && c.high == used.high);
            if loaded_moved && let Some(l) = loaded_arc {
                arcs.push(profile_arc(l, false));
            }
            let note = if let Some(at_m) = used.stop {
                TerrainNote::Used { high: used.high, at_m: at_m as f32, auto, hard: true }
            } else if let Some(at_m) = used.hint {
                TerrainNote::Used { high: used.high, at_m: at_m as f32, auto: false, hard: false }
            } else if let Some(l) = loaded_arc.filter(|l| loaded_moved && l.stop.is_some()) {
                TerrainNote::LoadedCharge { name: CHARGES[loaded as usize].0.into(), index: loaded, at_m: l.stop.unwrap_or_default() as f32 }
            } else if let Some(o) = other.filter(|o| o.stop.is_some()) {
                TerrainNote::OtherArc { high: o.high, at_m: o.stop.unwrap_or_default() as f32, auto, hard: true }
            } else if let Some(o) = other.filter(|o| o.hint.is_some()) {
                TerrainNote::OtherArc { high: o.high, at_m: o.hint.unwrap_or_default() as f32, auto: false, hard: false }
            } else {
                TerrainNote::Clear
            };
            let terrain = PlanTerrain { distance_m: d as f32, target_m: h as f32, ground: ground.clone(), obstacles: obstacles.clone(), arcs, skims: None, note, scene: None };
            let arc_row = |high: bool| {
                checked.iter().find(|c| c.charge == used.charge && c.high == high).map(|c| PlanArc {
                    elevation: c.arc.elevation,
                    time_s: c.arc.time_of_flight,
                    beyond_reach: false,
                    blocked_m: c.stop.map(|x| x as f32),
                    hint_m: c.hint.map(|x| x as f32),
                    airburst_short: false,
                    no_disperse: false,
                })
            };
            let row = |label: &str, dist: f64| PlanRow {
                label: label.into(),
                objective: false,
                distance_m: Some(dist),
                charge: Some((CHARGES[used.charge as usize].0.into(), used.charge)),
                time_s: Some(used.arc.time_of_flight),
                high_arc: used.high,
                reachable: true,
                precision: Some((1.2, false)),
            };
            let state = PlanState {
                at: (839 + 882 + 64, 34 + 226),
                rows: data.targets.iter().map(|o| row(&o.name, o.distance_m)).collect(),
                selected: Some(t.name.clone()),
                hover: None,
                shell: Some("M107".into()),
                loaded_charge: Some((CHARGES[loaded as usize].0.into(), loaded)),
                shell_kind: Some("HE".into()),
                menu: None,
                charge_manual: None,
                load: PanelLoad::Loaded,
                next: if loaded_moved { PlanNext::Load(CHARGES[used.charge as usize].0.into(), used.charge) } else { PlanNext::Ready },
                detail: Some(PlanDetail {
                    label: t.name.clone(),
                    height_m: h,
                    azimuth: 194.47,
                    precision: Some((1.2, false)),
                    blast_m: Some((49.7, 20.7)), zone_m: None, no_disperse: false,
                    low: arc_row(false),
                    high: arc_row(true),
                    high_chosen: used.high,
                    auto,
                    arc_switch: args.iter().any(|a| a == "--switch"),
                    charges: CHARGES
                        .iter()
                        .map(|&(n, i)| PlanChargeBox {
                            name: n.into(),
                            index: i,
                            band_km: Some([(0.1, 2.8), (0.1, 7.1), (0.1, 8.8)][i as usize]),
                            time_s: checked.iter().find(|c| c.charge == i && c.high == used.high).map(|c| c.arc.time_of_flight),
                            loaded: i == loaded,
                            planned: i == used.charge,
                        })
                        .collect(),
                    terrain: Some(terrain),
                }),
                gun_set: true,
                gun_source: Some(format!("{} · ±1.7 m", mtc_overlay::lang::t("gun.full_map"))),
                notice: None,
                terrain_open: true,
                settings_open: false,
                targets_open: true,
                squad: None,
                scale: 1.0,
            };
            let mut image = frame.clone();
            let layer = render_plan(&fonts, &state).expect("render");
            composite(&mut image, &layer);
            image.save_png(&out.join(format!("{}_{state_name}.png", t.name))).expect("save");
        }
    }
}
