//! Development: how much of the bomblets seen in game lies inside the predicted footprint
//! (`datasets/calibration/cluster-m26a1-xs.json`), over the ground the HUD uses (our own data where
//! the cache has it, see `MTC_MAP_CACHE`, else the terrain layer), and how long a footprint takes.
//!   cargo run --release -p mtc-hud --example cluster_coverage -- <shells.json> [--full-heightmap]
//!       [--layer] [--dump <file>]
//! `--layer`: the terrain layer on every map, our data aside.
use mtc_ballistics::{Footprint, encloses, footprint, scatter};
use serde_json::Value;

/// Ground this close to the gun (m) is not checked, as the HUD's landing prediction: over the
/// terrain layer, and over our own data.
const NEAR_M: f64 = 100.0;
const NEAR_OURS_M: f64 = 60.0;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let full_heightmap = args.iter().any(|a| a == "--full-heightmap");
    let layer_only = full_heightmap || args.iter().any(|a| a == "--layer");
    // `--dump <file>`: each shot's outlines (as drawn on the map, pinned at its edge) and bomblets.
    let dump_to = args.iter().position(|a| a == "--dump").map(|i| args[i + 1].clone());
    let mut dump = Vec::new();
    let ammo = mtc_ammo::AmmoData::from_json(&std::fs::read_to_string(&args[0]).expect("shells json")).expect("ammo data");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../datasets/calibration/cluster-m26a1-xs.json");
    let data: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("measured Xs")).expect("measured Xs json");
    let weapon = data["weapon"].as_str().expect("weapon");
    // `--launch <height>,<ahead>`: another launch point (m) instead of the weapon's.
    let launch = match args.iter().position(|a| a == "--launch") {
        Some(i) => {
            let (h, a) = args[i + 1].split_once(',').expect("height,ahead");
            mtc_ballistics::LaunchPoint::fixed(h.parse().expect("height"), a.parse().expect("ahead"))
        }
        None => mtc_ammo::launch_point_for(weapon, Some(true)).0,
    };
    println!("launch point {launch:?}, ground: {}", if full_heightmap { "full heightmap" } else { "terrain layer" });
    let (mut inside_all, mut inner_all, mut seen_all, mut shares) = (0usize, 0usize, 0usize, Vec::new());
    let mut times = Vec::new();
    for batch in data["batches"].as_array().expect("batches") {
        let map = mtc_maps::by_id(batch["map"].as_str().expect("map")).expect("known map");
        let full = mtc_maps::load_heightmap(map).expect("heightmap").expect("map with a heightmap");
        let terrain = mtc_maps::load_terrain(map).expect("terrain layer");
        let layer = if full_heightmap { &full } else { terrain.as_ref().unwrap_or(&full) };
        let size = map.size_m();
        let gun_m = (batch["gun_m"][0].as_f64().expect("x"), batch["gun_m"][1].as_f64().expect("y"));
        let gun = (gun_m.0 / size, gun_m.1 / size);
        let world = if layer_only { None } else { mtc_maps::load_world(map).expect("world file") };
        let near = if world.is_some() { NEAR_OURS_M } else { NEAR_M };
        let base = world.as_ref().map_or_else(|| layer.height_m(gun.0, gun.1), |w| w.floor_m(gun.0, gun.1).unwrap_or(0.0));
        println!("{} {}: {}", map.id, batch["recording"].as_str().unwrap_or(""), world.as_ref().map_or_else(|| "terrain layer".to_owned(), |w| format!("our data, version {}", w.place_version)));
        // The playable area the heightmap spans (m): Xs of bomblets past it are drawn on its edge.
        let side = f64::from(full.width.max(full.height));
        let margin = (size * (side - f64::from(full.width)) / 2.0 / side, size * (side - f64::from(full.height)) / 2.0 / side);
        let (mut batch_inside, mut batch_seen) = (0usize, 0usize);
        for shot in batch["shots"].as_array().expect("shots") {
            let (el, az) = (shot["elevation"].as_f64().expect("elevation"), shot["azimuth"].as_f64().expect("azimuth"));
            let charge = shot["charge"].as_str().expect("charge");
            let name = format!("{} {charge} Charge", data["shell"].as_str().expect("shell"));
            let shell = ammo.shells(weapon).iter().find(|s| s.name == name).expect("shell in data").projectile();
            let (sin, cos) = az.to_radians().sin_cos();
            let at = |along: f64, right: f64| (gun.0 + (along * sin + right * cos) / size, gun.1 + (-along * cos + right * sin) / size);
            let ground = |along: f64, right: f64| {
                if along < near {
                    return f64::NEG_INFINITY;
                }
                let p = at(along, right);
                match &world {
                    Some(w) => w.surface_m(p.0, p.1).map_or(0.0, |h| h - base),
                    None => layer.height_m(p.0, p.1) - base,
                }
            };
            let started = std::time::Instant::now();
            let f = footprint(&shell, &launch, el, az, ground);
            let took = started.elapsed();
            let mother = launch.impact(&shell, el, |x| ground(x, 0.0)).map_or(f64::NAN, |(x, _)| x);
            let Some(f) = f else {
                println!("  shot {}: did not split (lands {mother:.0} m)", shot["n"]);
                continue;
            };
            times.push(took.as_secs_f64() * 1000.0);
            // The same, drawn on the map's edge as the game draws bomblets past it.
            let points = scatter(&shell, &launch, el, az, ground).expect("splits");
            let pinned: Vec<(f64, f64)> = points
                .iter()
                .map(|&(a, r)| {
                    let (u, v) = at(a, r);
                    let (x, y) = ((u * size).clamp(margin.0, size - margin.0), (v * size).clamp(margin.1, size - margin.1));
                    let (dx, dy) = (x - gun_m.0, y - gun_m.1);
                    (dx * sin - dy * cos, dx * cos + dy * sin)
                })
                .collect();
            let pinned = Footprint::of(&pinned);
            let xs: Vec<(f64, f64)> = shot["xs"].as_array().expect("xs").iter().map(|p| (p[0].as_f64().expect("along"), p[1].as_f64().expect("across"))).collect();
            let inside = xs.iter().filter(|&&p| encloses(&pinned.outer, p)).count();
            let inner = xs.iter().filter(|&&p| encloses(&pinned.inner, p)).count();
            let share = inside as f64 / xs.len().max(1) as f64;
            inside_all += inside;
            inner_all += inner;
            seen_all += xs.len();
            batch_inside += inside;
            batch_seen += xs.len();
            shares.push(share);
            let lines = |o: &mtc_ballistics::Outlines| o.iter().map(|l| l.iter().map(|&(a, r)| [a, r]).collect::<Vec<_>>()).collect::<Vec<_>>();
            dump.push(serde_json::json!({"batch": batch["recording"], "n": shot["n"], "mother_m": mother, "outer": lines(&pinned.outer), "inner": lines(&pinned.inner), "points": points.iter().map(|&(a, r)| [a, r]).collect::<Vec<_>>()}));
            let q = |v: &mut Vec<f64>, k: f64| {
                v.sort_by(f64::total_cmp);
                v[((v.len() - 1) as f64 * k).round() as usize]
            };
            let (mut al, mut ac): (Vec<f64>, Vec<f64>) = xs.iter().map(|p| (p.0, p.1)).unzip();
            println!(
                "  shot {:2} {charge:6} {el:5.2}° az {az:6.1}: seen {:3} | in 90 % {:5.1} % (50 % {:5.1} %) | along seen {:+5.0}..{:+5.0}, predicted {:.0} m long, centre {:+.0} | across seen {:+4.0}..{:+4.0}, predicted {:.0} m wide | {:.1} ms",
                shot["n"],
                xs.len(),
                100.0 * share,
                100.0 * inner as f64 / xs.len() as f64,
                q(&mut al, 0.05) - mother,
                q(&mut al, 0.95) - mother,
                f.length_m,
                f.centre.0 - mother,
                q(&mut ac, 0.05),
                q(&mut ac, 0.95),
                f.width_m,
                took.as_secs_f64() * 1000.0
            );
        }
        println!("{} {}: {:.1} % of {batch_seen} Xs inside the outer outlines", map.id, batch["recording"].as_str().unwrap_or(""), 100.0 * batch_inside as f64 / batch_seen.max(1) as f64);
    }
    if let Some(file) = dump_to {
        std::fs::write(file, serde_json::to_string(&dump).expect("dump")).expect("write dump");
    }
    shares.sort_by(f64::total_cmp);
    times.sort_by(f64::total_cmp);
    println!(
        "all: {:.1} % of {seen_all} Xs in the outer outline ({:.1} % in the inner); per shot median {:.0} %, lowest {:.0} %, {} of {} shots at 90 % or more",
        100.0 * inside_all as f64 / seen_all.max(1) as f64,
        100.0 * inner_all as f64 / seen_all.max(1) as f64,
        100.0 * shares[shares.len() / 2],
        100.0 * shares[0],
        shares.iter().filter(|&&s| s >= 0.9).count(),
        shares.len()
    );
    println!("footprint: median {:.2} ms, longest {:.2} ms", times[times.len() / 2], times[times.len() - 1]);
}
