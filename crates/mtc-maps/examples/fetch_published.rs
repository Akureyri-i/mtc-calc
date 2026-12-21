//! Development: downloads the files we publish for some maps (pictures, and with --world their
//! ground and obstacles) into an empty cache the way the HUD does, one after another, and prints
//! how long each took. With a local copy of the service, to try a bad line:
//!   MTC_WORLD_SERVICE=http://127.0.0.1:8790/world/v1 MTC_MAP_CACHE=<empty dir> \
//!     cargo run --release -p mtc-maps --example fetch_published -- <slug>… [--world]
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let world = args.iter().any(|a| a == "--world");
    let all = Instant::now();
    for slug in args.iter().filter(|a| !a.starts_with("--")) {
        let map = mtc_maps::all().iter().find(|m| &m.slug == slug).expect("map slug");
        let started = Instant::now();
        let picture = mtc_maps::ensure_reference(map, true);
        println!("{slug} picture: {picture:?} in {:.1} s", started.elapsed().as_secs_f64());
        if world {
            let started = Instant::now();
            let status = mtc_maps::fetch_world(map);
            println!("{slug} ground and obstacles: {status:?} in {:.1} s", started.elapsed().as_secs_f64());
        }
    }
    println!("all in {:.1} s; {:?}", all.elapsed().as_secs_f64(), mtc_maps::download_summary());
}
