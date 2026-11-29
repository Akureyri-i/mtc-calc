//! Development: the statistics database's shots with a seen X, recomputed as the HUD predicts them
//! (terrain layer, the weapon's launch point now in `data/launch_points.json`), with how far the
//! landing moves for a launch point 1 m higher and 1 m further ahead, for fitting launch points to
//! the shots (`launch_point` below). One CSV row a shot.
//!   cargo run --release -p mtc-hud --example launch_point_stats -- <shells.json> <shots.json>
//! shots.json: the `record` objects of the `shots` table, as a JSON array.
use std::collections::HashMap;

use mtc_ballistics::LaunchPoint;
use serde_json::Value;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let ammo = mtc_ammo::AmmoData::from_json(&std::fs::read_to_string(&a[0]).expect("shells json")).expect("ammo data");
    let recs: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&a[1]).expect("records")).expect("records json");
    let mut layers: HashMap<String, Option<(mtc_maps::Heightmap, mtc_maps::Heightmap)>> = HashMap::new();
    println!(
        "run,n,app,map,weapon,shell,charge,launch,elevation,gun_view,gun_px_per_m,x_px_per_m,gun_age,gun_moved_m,solution_gun_off_m,seat_changes,gun_updates,height_m,ahead_m,predicted_m,seen_along_m,across_m,error_m,per_height_m,per_ahead_m,verdict,recorded_along_m"
    );
    for r in &recs {
        if r.get("outcome").and_then(Value::as_str) != Some("x") || r.get("sure").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let num = |k: &str| r.get(k).and_then(Value::as_f64);
        let text = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let opt = |k: &str| num(k).map_or(String::new(), |v| format!("{v}"));
        let pair = |k: &str| r.get(k).and_then(Value::as_array).and_then(|v| Some((v.first()?.as_f64()?, v.get(1)?.as_f64()?)));
        let (Some(el), Some(az), Some(gun), Some(x)) = (num("elevation"), num("azimuth"), pair("gun"), pair("x")) else { continue };
        let (map_id, weapon, shell_name) = (text("map"), text("weapon"), text("shell"));
        let Some(map) = mtc_maps::by_id(&map_id) else { continue };
        let Some(shell) = ammo.shells(&weapon).iter().find(|s| s.name == shell_name).map(|s| s.projectile()) else { continue };
        let Some((full, terrain)) = layers
            .entry(map_id.clone())
            .or_insert_with(|| Some((mtc_maps::load_heightmap(map).ok()??, mtc_maps::load_terrain(map).ok()??)))
            .as_ref()
        else {
            continue;
        };
        let size = map.size_m();
        let (du, dv) = (az.to_radians().sin(), -az.to_radians().cos());
        let base = terrain.height_m(gun.0, gun.1);
        let at = |layer: &mtc_maps::Heightmap, d: f64| layer.height_m(gun.0 + du * d / size, gun.1 + dv * d / size) - base;
        let ground = |d: f64| if d < 30.0 { f64::NEG_INFINITY } else { at(terrain, d) };
        let launch = mtc_ammo::launch_point(&weapon).0;
        let land = |l: LaunchPoint| l.impact(&shell, el, ground).map(|(d, _)| d);
        let Some(predicted) = land(launch) else { continue };
        let higher = land(LaunchPoint { height_m: launch.height_m + 1.0, ..launch }).map_or(f64::NAN, |d| d - predicted);
        let ahead = land(LaunchPoint { ahead_m: launch.ahead_m + 1.0, ..launch }).map_or(f64::NAN, |d| d - predicted);
        let (ex, ey) = ((x.0 - gun.0) * size, (x.1 - gun.1) * size);
        let (seen_along, across) = (ex * du + ey * dv, -ex * dv + ey * du);
        // The X inside trees or houses on the arc (the heightmap has something over 3 m above the
        // terrain within 15 m along the line, and the arc is not above it).
        let arc = launch.trajectory(&shell, el, seen_along + 50.0, 500.0);
        let arc_at = arc.windows(2).find(|w| w[0].0 <= seen_along && seen_along <= w[1].0).map(|w| w[0].1 + (w[1].1 - w[0].1) * (seen_along - w[0].0) / (w[1].0 - w[0].0));
        let t_x = at(terrain, seen_along);
        let top = (-15..=15).map(|k| at(full, seen_along + f64::from(k))).fold(f64::NEG_INFINITY, f64::max);
        let verdict = match arc_at {
            None => "arc ends before",
            Some(h) if h > top + 3.0 => "clear",
            Some(h) if h >= t_x - 3.0 && top - t_x > 3.0 => "objects",
            Some(h) if (h - t_x).abs() <= 3.0 => "terrain",
            Some(_) => "under terrain",
        };
        println!(
            "{},{},{},{map_id},{weapon},{shell_name},{},{},{el:.2},{},{},{},{},{},{},{},{},{:.2},{:.2},{predicted:.1},{seen_along:.1},{across:.1},{:.1},{higher:.2},{ahead:.2},{verdict},{}",
            text("run"),
            opt("n"),
            text("app"),
            text("charge"),
            text("launch"),
            text("gun_view"),
            opt("gun_px_per_m"),
            opt("x_px_per_m"),
            opt("gun_age"),
            opt("gun_moved_m"),
            opt("solution_gun_off_m"),
            opt("seat_changes"),
            opt("gun_updates"),
            launch.height_m,
            launch.ahead_m,
            seen_along - predicted,
            opt("along_m")
        );
    }
}
