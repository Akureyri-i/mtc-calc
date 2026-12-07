//! Development: where a weapon's shells come down at each charge from one gun position and
//! readout, over a map's terrain layer as the HUD predicts (to tell which charge a shot flew at
//! from its X). Map metres as in the HUD's log ("gun x … m  y … m").
//!   MTC_MAP_CACHE=… cargo run --release -p mtc-hud --example charge_landings -- <shells.json> <map id> <weapon> <gun x m> <gun y m> <elevation> <azimuth>
use mtc_ammo::AmmoData;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let data = AmmoData::from_json(&std::fs::read_to_string(&a[0]).expect("shells.json")).expect("parse");
    let map = mtc_maps::by_id(&a[1]).expect("map");
    let weapon = &a[2];
    let (gx, gy, elevation, azimuth): (f64, f64, f64, f64) = (a[3].parse().unwrap(), a[4].parse().unwrap(), a[5].parse().unwrap(), a[6].parse().unwrap());
    let heights = mtc_maps::load_terrain(map).ok().flatten().or_else(|| mtc_maps::load_heightmap(map).ok().flatten()).expect("heights");
    let size = map.size_m();
    let gun = (gx / size, gy / size);
    let (du, dv) = (azimuth.to_radians().sin(), -azimuth.to_radians().cos());
    let at = |x: f64| (gun.0 + du * x / size, gun.1 + dv * x / size);
    let base = heights.height_m(gun.0, gun.1);
    let along = |x: f64| if x < 100.0 { f64::NEG_INFINITY } else { heights.height_m(at(x).0, at(x).1) - base };
    let launch = mtc_ammo::launch_point(weapon).0;
    // With a sweep elevation range ("--sweep from to step"), every elevation of each shell.
    if let Some(i) = a.iter().position(|s| s == "--sweep") {
        let (from, to, step): (f64, f64, f64) = (a[i + 1].parse().unwrap(), a[i + 2].parse().unwrap(), a[i + 3].parse().unwrap());
        let name = a.get(i + 4).cloned().unwrap_or_default();
        for shell in data.shells(weapon).iter().filter(|s| s.name.contains(&name)) {
            let mut e = from;
            while e <= to + 1e-9 {
                if let Some((x, t)) = launch.impact(&shell.projectile(), e, along) {
                    println!("{:<24} {e:6.2}°  {x:7.1} m  {t:5.2} s", shell.name);
                }
                e += step;
            }
        }
        return;
    }
    // With "--profile <shell part>": the ground of every layer along the line and that shell's path.
    if let Some(i) = a.iter().position(|s| s == "--profile") {
        let name = a[i + 1].clone();
        let shell = data.shells(weapon).iter().find(|s| s.name.contains(&name)).expect("shell");
        let full = mtc_maps::load_heightmap(map).ok().flatten().expect("heightmap");
        let bare = mtc_maps::load_ground(map).ok().flatten();
        let kinds = mtc_maps::load_kinds(map).ok().flatten();
        let path = launch.trajectory(&shell.projectile(), elevation, 2300.0, 200.0);
        let path_at = |x: f64| path.windows(2).find(|w| w[0].0 <= x && w[1].0 >= x).map(|w| w[0].1 + (w[1].1 - w[0].1) * (x - w[0].0) / (w[1].0 - w[0].0));
        let mut x = 1500.0;
        while x <= 2050.0 {
            let p = at(x);
            println!("{x:6.0} m  terrain {:6.1}  full {:6.1}  bare {:>6}  kind {:>2}  path {:>6}", heights.height_m(p.0, p.1) - base, full.height_m(p.0, p.1) - base,
                bare.as_ref().map_or("-".into(), |b| format!("{:.1}", b.height_m(p.0, p.1) - base)), kinds.as_ref().map_or(0, |k| k.level(p.0, p.1)),
                path_at(x).map_or("-".into(), |h| format!("{h:.1}")));
            x += 25.0;
        }
        return;
    }
    for shell in data.shells(weapon) {
        match launch.impact(&shell.projectile(), elevation, along) {
            Some((x, t)) => println!("{:<28} {:>4.0} m/s  lands {x:7.1} m out after {t:5.2} s", shell.name, shell.velocity),
            None => println!("{:<28} no landing", shell.name),
        }
    }
}
