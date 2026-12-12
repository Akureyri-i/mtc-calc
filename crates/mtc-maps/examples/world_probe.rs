//! The ground (m) of a cached map's `world.bin` at the points given on standard input, "u v" a line
//! (normalised map coordinates): "ground water", "-" for none. With `--fetch` the file is made the
//! published one first. How long loading took, first and again, goes to the error output.
use std::io::{BufRead, BufWriter, Write};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let map = mtc_maps::by_id(&args[0]).expect("map id");
    if args.iter().any(|a| a == "--fetch") {
        let started = Instant::now();
        let world = mtc_maps::fetch_world(map);
        let picture = mtc_maps::ensure_reference(map, true);
        eprintln!("{}: {world:?}, picture {picture:?} in {:.1} s; {:?}", map.id, started.elapsed().as_secs_f64(), mtc_maps::download_summary());
    }
    for _ in 0..2 {
        let started = Instant::now();
        let world = mtc_maps::load_world(map).expect("world file").expect("a world file in the cache");
        eprintln!("{}: data version {}, {} parts, loaded in {:.1} ms", map.id, world.place_version, world.obstacles.parts.len(), started.elapsed().as_secs_f64() * 1e3);
    }
    let world = mtc_maps::load_world(map).expect("world file").expect("a world file in the cache");
    let mut out = BufWriter::new(std::io::stdout().lock());
    let started = Instant::now();
    let mut points = 0u32;
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let mut p = line.split_whitespace().map(|v| v.parse::<f64>().expect("a number"));
        let (u, v) = (p.next().expect("u"), p.next().expect("v"));
        let show = |h: Option<f64>| h.map_or("-".to_owned(), |h| format!("{h:.4}"));
        writeln!(out, "{} {}", show(world.ground_m(u, v)), show(world.water_m(u, v))).expect("output");
        points += 1;
    }
    eprintln!("{points} points in {:.0} ms", started.elapsed().as_secs_f64() * 1e3);
}
