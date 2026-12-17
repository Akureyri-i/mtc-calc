//! Downloads the wiki's ammunition data and builds the weapon table from it, as the HUD does on
//! start, into the data cache (`MTC_DATA_CACHE` to put it elsewhere). The release build carries
//! the two files this leaves there, `shells.json` and `artillery_weapons.json`. Through the
//! Windows proxy when one is set, as the HUD downloads.
//!
//!   MTC_DATA_CACHE=<empty folder> cargo run --release -p mtc-ammo --example fetch_data

fn main() {
    let dir = mtc_ammo::fetch::cache_dir();
    let proxy = mtc_maps::system_proxy();
    mtc_ammo::fetch::download_shells(proxy.as_deref()).unwrap_or_else(|e| panic!("shells.json: {e}"));
    mtc_ammo::fetch::download_weapons(proxy.as_deref()).unwrap_or_else(|e| panic!("weapon table: {e}"));
    for path in [mtc_ammo::fetch::shells_path(), mtc_ammo::fetch::weapons_path()] {
        let size = std::fs::metadata(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).len();
        println!("{}: {size} bytes", path.display());
    }
    println!("in {}", dir.display());
}
