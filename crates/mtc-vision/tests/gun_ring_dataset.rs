//! The gun's health ring on recorded frames (datasets/raw). No recording shows a damaged barrel, so
//! every ring read must be full. On frames labelled with the seat menu, the gunner's and commander's
//! seats show it, when the vehicle's gun has health of its own, and the others do not.

use mtc_dataset::eval::{Tally, labelled_frames};
use mtc_dataset::image::RgbImage;
use mtc_dataset::labels::SeatKind;
use mtc_vision::FrameView;
use mtc_vision::gun_ring::{self, GunRing};
use mtc_vision::layout::{Placement, UiLayout};

/// Labelled frames in vehicles with no gun ring (the bottom ring is the turret's, or the sight
/// switch): the recording and its frames.
const NO_GUN_RING: [(&str, &str); 6] = [
    ("20261110-notes", "A14_img1"),
    ("20261117-121745", "000028953 000034117 000045985 000051383 000056766 000062121 000067563 000091164 000096512 000101750"),
    ("20261117-122016", "000017105 000027837 000035823 000043654 000051842 000059848 000067836 000118417 000126655 000134664 000142634"),
    ("20261117-135421", "000462960"),
    ("20261117-222558", "000231546 001095861"),
    ("20261120-000720", "000000408 000501799 004171352"),
];

fn placement(f: &mtc_dataset::FrameMeta) -> Placement {
    let c = f.geometry.client_in_frame();
    Placement::new((c.x, c.y), UiLayout { width: c.width as u32, height: c.height as u32, dpi: f.geometry.dpi })
}

fn read(image: &RgbImage, f: &mtc_dataset::FrameMeta) -> Option<GunRing> {
    gun_ring::read(&FrameView::rgb(&image.data, image.width, image.height), &placement(f), 1.0)
}

/// A recording made with Roblox's text size raised (the readout measures 1.25): the label is
/// larger and reads at that factor.
#[test]
fn gun_ring_with_the_text_size_raised() {
    let Some(session) = mtc_dataset::sessions().ok().and_then(|all| all.into_iter().find(|s| s.info.id == "20261127-221541")) else {
        eprintln!("skipped: the recording is not on this machine");
        return;
    };
    for name in ["frames/000298590.png", "frames/000299094.png", "frames/000365730.png", "frames/000366232.png"] {
        let meta = session.frames.iter().find(|m| m.file == name).expect("frame");
        let image = RgbImage::load_png(&session.frame_path(meta)).expect("frame image");
        let view = FrameView::rgb(&image.data, image.width, image.height);
        let got = gun_ring::read(&view, &placement(meta), 1.25);
        assert!(got.is_some_and(|r| r.health >= 0.99), "{name}: {got:?}");
    }
}

#[test]
fn gun_ring_by_seat() {
    if !mtc_dataset::recordings_present() {
        eprintln!("skipped: the recordings are not on this machine");
        return;
    }
    let mut shown = Tally::new("gun ring: read full in the gunner's and commander's seats");
    let mut hidden = Tally::new("gun ring: not read from other seats or vehicles without one");
    for f in labelled_frames().expect("dataset") {
        let Some(own) = f.label.seats.as_ref().and_then(|rows| rows.iter().find(|r| r.me)) else { continue };
        let image = f.image().expect("frame image");
        let got = read(&image, &f.meta);
        let frame = f.meta.file.trim_start_matches("frames/").trim_end_matches(".png");
        let no_ring = NO_GUN_RING.iter().any(|&(session, frames)| session == f.session && frames.split(' ').any(|n| n == frame));
        if matches!(own.kind, SeatKind::Gunner | SeatKind::Commander) && !no_ring {
            shown.check(&f.id(), got.is_some_and(|r| r.health >= 0.99), || format!("{:?}: {got:?}", own.kind));
        } else {
            hidden.check(&f.id(), got.is_none(), || format!("{:?}: {got:?}", own.kind));
        }
    }
    shown.require(1.0);
    hidden.require(1.0);
}

/// Every twentieth periodic frame of every recording: whatever reads as a ring reads full.
#[test]
#[ignore = "reads thousands of frames"]
fn every_ring_in_the_recordings_is_full() {
    if !mtc_dataset::recordings_present() {
        eprintln!("skipped: the recordings are not on this machine");
        return;
    }
    let (mut frames, mut rings, mut low, mut labels) = (0u32, 0u32, Vec::new(), Vec::new());
    let mut layouts = std::collections::BTreeMap::<(u32, u32, u32), u32>::new();
    for session in mtc_dataset::sessions().expect("sessions") {
        for meta in session.frames.iter().filter(|m| m.reason == mtc_dataset::SaveReason::Periodic).step_by(20) {
            let Ok(image) = RgbImage::load_png(&session.frame_path(meta)) else { continue };
            frames += 1;
            let Some(ring) = read(&image, meta) else { continue };
            rings += 1;
            labels.push(ring.label);
            let c = meta.geometry.client_in_frame();
            *layouts.entry((c.width as u32, c.height as u32, meta.geometry.dpi)).or_default() += 1;
            if ring.health < 0.99 {
                low.push(format!("{}/{}: {:.3} (label {:.2})", session.info.id, meta.file, ring.health, ring.label));
            }
        }
    }
    labels.sort_by(f32::total_cmp);
    let at = |q: usize| labels.get(labels.len().saturating_sub(1) * q / 100).copied().unwrap_or(0.0);
    println!("{frames} frames, {rings} rings, label match min {:.2} p1 {:.2} median {:.2}", at(0), at(1), at(50));
    println!("by client and dpi: {layouts:?}");
    for l in &low {
        println!("below full: {l}");
    }
    assert!(low.is_empty(), "{} rings read below full", low.len());
}
