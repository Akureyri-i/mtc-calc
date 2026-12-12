//! Development: opens every map's heightmap and terrain layers and its ground in the map cache once,
//! so their raw copies (`*.r8`, `world.raw`) are made before several replays read the cache at the same time.
//!   MTC_MAP_CACHE=<cache> cargo run --release -p mtc-maps --example warm_cache
fn main() {
    let mut opened = 0;
    for map in mtc_maps::all() {
        let layers: [(&str, std::io::Result<Option<mtc_maps::Heightmap>>); 5] = [
            ("heightmap", mtc_maps::load_heightmap(map)),
            ("terrain", mtc_maps::load_terrain(map)),
            ("ground", mtc_maps::load_ground(map)),
            ("kinds", mtc_maps::load_kinds(map)),
            ("water", mtc_maps::load_water(map)),
        ];
        let mut names = Vec::new();
        for (name, layer) in layers {
            match layer {
                Ok(Some(_)) => {
                    names.push(name);
                    opened += 1;
                }
                Ok(None) => {}
                Err(e) => panic!("{} {name}: {e}", map.slug),
            }
        }
        if let Some(world) = mtc_maps::load_world(map).unwrap_or_else(|e| panic!("{} world: {e}", map.slug)) {
            names.push("ground and obstacles");
            opened += 1;
            drop(world);
        }
        if !names.is_empty() {
            println!("{}: {}", map.slug, names.join(", "));
        }
    }
    println!("{opened} layers opened in {}", mtc_maps::cache_dir().display());
}
