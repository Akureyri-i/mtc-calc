//! Development: shots of the statistics database flown again over a map's own ground and obstacles
//! (`mtc_maps::World`), one line of CSV a shot: where each ends and on what, what destructible things
//! its path goes through, and where the game's X was. With `--start` the launch points (world studs)
//! instead, for offline comparison.
//!   MTC_MAP_CACHE=<cache> cargo run --release -p mtc-hud --example world_shots -- <map id> <shots.json> [--start] [--ground-from M] [--things-from M] [--base ground|floor|surface]
//! shots.json: a list of {id, gu, gv, az, el, sp, drag, g, life, h, a, xu, xv}: the gun (normalised map
//! position), azimuth and elevation (°), the shell's speed, drag, gravity and lifetime, the launch
//! point's height and distance ahead (m), the X.
use mtc_ballistics::{LaunchPoint, Projectile};
use serde_json::Value;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let metres = |name: &str, usual: f64| option(name).map_or(usual, |v| v.parse().expect("metres"));
    let (ground_from, things_from) = (metres("--ground-from", 0.0), metres("--things-from", 0.0));
    let map = mtc_maps::by_id_or_debug(&args[0]).expect("map id");
    let world = mtc_maps::load_world(map).expect("world file").expect("a world file in the cache");
    let shots: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&args[1]).expect("shots")).expect("shots json");
    let size = world.frame.size * mtc_maps::METRES_PER_STUD;
    let start = args.iter().any(|a| a == "--start");
    if !start {
        println!("id,base_over_ground,stop_x,stop_y,stop_t,stop,stop_u,stop_v,x_along,x_across,passed,beside");
    }
    let started = std::time::Instant::now();
    for s in &shots {
        let n = |k: &str| s[k].as_f64().unwrap_or_else(|| panic!("{k} in {s}"));
        let gun = (n("gu"), n("gv"));
        let mut line = world.line(gun, n("az"), size);
        let ground = world.ground_m(gun.0, gun.1);
        match option("--base").map(String::as_str) {
            Some("ground") => line.base_m = ground.unwrap_or(line.base_m),
            Some("surface") => line.base_m = world.surface_m(gun.0, gun.1).unwrap_or(line.base_m),
            _ => {}
        }
        let launch = LaunchPoint::fixed(n("h"), n("a"));
        if start {
            let (x, z) = world.at(line.at(launch.ahead_m).0, line.at(launch.ahead_m).1);
            println!("{},{x:.3},{:.3},{z:.3}", s["id"], (line.base_m + launch.height_m) / mtc_maps::METRES_PER_STUD);
            continue;
        }
        let shell = Projectile { velocity: n("sp"), drag_constant: Some(n("drag")), gravity: Some(n("g")), lifetime: Some(n("life")), ..Default::default() };
        let path = launch.trajectory(&shell, n("el"), 1e5, 1e3);
        let stop = line.stop(&path, ground_from, things_from, 0.0);
        let passed = line.through(&path, things_from, stop.map_or(f64::INFINITY, |c| c.step), |m| m.destructible);
        let what = |o: Option<u32>| o.map_or("ground".to_owned(), |o| format!("{:?}/{}", world.model(o).kind, world.model(o).name));
        let (sin, cos) = n("az").to_radians().sin_cos();
        let (ex, ey) = ((n("xu") - gun.0) * size, (n("xv") - gun.1) * size);
        let (along, across) = (ex * sin - ey * cos, ex * cos + ey * sin);
        let place = stop.map(|c| line.at(c.x_m));
        let show = |v: Option<f64>, digits: usize| v.map_or(String::new(), |v| format!("{v:.digits$}"));
        println!(
            "{},{},{},{},{},{},{},{},{along:.2},{across:.2},{},{}",
            s["id"],
            show(ground.map(|g| line.base_m - g), 2),
            show(stop.map(|c| c.x_m), 2),
            show(stop.map(|c| c.y_m), 2),
            show(stop.map(|c| c.step / 60.0), 3),
            stop.map_or(String::new(), |c| what(c.object)),
            show(place.map(|p| p.0), 6),
            show(place.map(|p| p.1), 6),
            passed.iter().map(|c| format!("{}:{:.2}:{:.2}", what(c.object), c.x_m, c.y_m)).collect::<Vec<_>>().join(";"),
            // What stands within 12 m of the line with its height met by the path: gap, where.
            line.beside(things_from.max(15.0), along.max(stop.map_or(0.0, |c| c.x_m)) + 60.0, |_| 12.0)
                .iter()
                .filter(|b| {
                    let y = path.windows(2).find(|w| w[1].0 >= b.along).map(|w| w[0].1 + (w[1].1 - w[0].1) * (b.along - w[0].0) / (w[1].0 - w[0].0).max(1e-9));
                    y.is_some_and(|y| (b.foot - 1.0..=b.top + 0.3).contains(&y))
                })
                .map(|b| format!("{}:{:.1}:{:.2}:{:.2}", what(Some(b.object)), b.along, b.gap, b.across))
                .collect::<Vec<_>>()
                .join(";")
        );
    }
    eprintln!("{} shots in {:.1} ms each", shots.len(), started.elapsed().as_secs_f64() * 1e3 / shots.len() as f64);
}
