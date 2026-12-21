//! Development: shots of the statistics database that flew at another charge than the one read. A
//! shot counts when its X lies where another charge of its shell comes down at the readout, by
//! distance (within 4 % or 15 m) and by time of flight (within 0.7 s), and not where the read one
//! does; hits short of either on the way are left out by the time. Flat ground: distances are
//! compared as shares of the read charge's.
//!   cargo run --release -p mtc-hud --example charge_misreads -- <shells.json> <shots.json> <version>…
use std::collections::BTreeMap;

use serde_json::Value;

/// Distance and time of flight on level ground from the weapon's launch point.
fn landing(p: &mtc_ballistics::Projectile, launch: &mtc_ballistics::LaunchPoint, elevation: f64) -> Option<(f64, f64)> {
    let path = launch.trajectory(p, elevation, 1.0e5, 5.0);
    let i = (1..path.len()).find(|&i| path[i].1 < path[i - 1].1 && path[i].1 <= 0.0)?;
    let speed = p.velocity * elevation.to_radians().cos();
    // The horizontal speed falls with drag: the time from frames is not in the path, so it is
    // estimated from the mean of the first and the last leg's.
    let leg = |k: usize| path[k].0 - path[k - 1].0;
    let mean = speed * 0.5 * (1.0 + leg(i) / leg(1).max(1e-6));
    Some((path[i].0, path[i].0 / mean))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let ammo = mtc_ammo::AmmoData::from_json(&std::fs::read_to_string(&a[0]).expect("shells json")).expect("ammo data");
    let shots: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&a[1]).expect("shots")).expect("shots json");
    for version in &a[2..] {
        let (mut looked, mut wrong) = (0, 0);
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        let mut lines = Vec::new();
        for s in shots.iter().filter(|s| s["app"] == version.as_str()) {
            let n = |k: &str| s[k].as_f64();
            let (Some(weapon), Some(charge), Some(elevation), Some(predicted), Some(time), Some(along), Some(late)) =
                (s["weapon"].as_str(), s["charge"].as_str(), n("elevation"), n("predicted_m"), n("predicted_s"), n("along_m"), n("late_s"))
            else {
                continue;
            };
            if s["charge_by_hand"] == true || n("across_m").is_some_and(|x| x.abs() > 40.0) || predicted < 80.0 {
                continue;
            }
            let shells = ammo.shells(weapon);
            let Some(read) = shells.iter().find(|x| Some(x.name.as_str()) == s["shell"].as_str()) else { continue };
            let launch = mtc_ammo::launch_point(weapon).0;
            let Some((r0, t0)) = landing(&read.projectile(), &launch, elevation) else { continue };
            looked += 1;
            let (x, flown) = (predicted + along, time + late);
            if along.abs() <= 25.0 {
                continue;
            }
            for other in shells.iter().filter(|o| o.base_name() == read.base_name() && o.kind == read.kind && o.charge() != read.charge()) {
                let Some((r1, t1)) = landing(&other.projectile(), &launch, elevation) else { continue };
                let (at, takes) = (predicted * r1 / r0, time * t1 / t0);
                if (x - at).abs() <= (0.04 * at).max(15.0) && (flown - takes).abs() <= 0.7 {
                    wrong += 1;
                    *kinds.entry(format!("{weapon}: read {charge}, flew {:?}", other.charge())).or_default() += 1;
                    lines.push(format!("    {} n{} {weapon} {} at {elevation}: predicted {predicted:.0} m {time:.1} s, X {x:.0} m {flown:.1} s; {:?} lands {at:.0} m {takes:.1} s; from {}", &s["run"].as_str().unwrap_or("")[..6], s["n"], s["shell"], other.charge(), s["shell_source"]));
                    break;
                }
            }
        }
        println!("{version}: {wrong} of {looked} shots with an X flew at another charge than read ({:.1} %)", 100.0 * f64::from(wrong) / f64::from(looked.max(1)));
        for (k, n) in kinds {
            println!("  {n:>4} {k}");
        }
        for l in lines.iter().take(14) {
            println!("{l}");
        }
    }
}
