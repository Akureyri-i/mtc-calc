//! The barrel health ring at healths no recording shows, on composite test frames laid over
//! recorded ones (`tools/vision/make_gun_ring_composites.py`; on the development machine only).

use mtc_dataset::image::RgbImage;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::{FrameView, gun_ring};

#[test]
fn composite_rings_read_their_health() {
    let Some(dir) = mtc_dataset::raw_dir().parent().map(|d| d.join("dump/ui/frames")) else { return };
    let mut read = 0;
    for entry in std::fs::read_dir(&dir).into_iter().flatten().filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        // gunring_<w>x<h>_<dpi>_<left>_<top>_<ground>_<health>.png
        let Some(rest) = name.strip_prefix("gunring_").and_then(|n| n.strip_suffix(".png")) else { continue };
        let parts: Vec<&str> = rest.split('_').collect();
        let (width, height) = parts[0].split_once('x').expect("client size");
        let layout = UiLayout { width: width.parse().unwrap(), height: height.parse().unwrap(), dpi: parts[1].parse().unwrap() };
        let health: f32 = parts[5].parse().unwrap();
        let image = RgbImage::load_png(&entry.path()).expect("composite frame");
        let mut view = FrameView::rgb(&image.data, image.width, image.height);
        view.origin = (parts[2].parse().unwrap(), parts[3].parse().unwrap());
        let got = gun_ring::read(&view, &Placement::new((0, 34), layout), 1.0).unwrap_or_else(|| panic!("{name}: not read"));
        assert!((got.health - health).abs() <= 0.02, "{name}: read {}", got.health);
        read += 1;
    }
    if read == 0 {
        eprintln!("skipped: the composites are not on this machine");
    } else {
        println!("{read} composites read");
    }
}
