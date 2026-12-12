//! The count under the gunner bar's lit slot on recorded rocket sessions: read on every frame it
//! is read at all, it only steps down one round at a time (rounds fired) or up (a refill), never
//! jumping to another value and back.

use mtc_dataset::image::RgbImage;
use mtc_dataset::sessions;
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};
use mtc_vision::bar::BarReader;
use mtc_vision::count::CountReader;
use mtc_vision::loading::gunner_bar_highlight;

/// (session, the lit slot's counts in order) from the recording logs: M270 fired a round at a time
/// on 11-17 (slot 1 at 12, then slot 2 from 12 down to 9) and in flow 11 (12 down to 10), and with
/// F held (9 down to 5).
const EXPECTED: &[(&str, &[u32])] = &[("20261117-121745", &[12, 11, 10, 9]), ("20261205-164030", &[12, 11, 10]), ("20261205-164950", &[9, 8, 7, 6, 5])];

#[test]
#[ignore = "decodes every frame of its sessions; run with --ignored"]
fn counts_step_as_rounds_are_fired() {
    if !mtc_dataset::recordings_present() {
        eprintln!("skipped: the recordings are not on this machine");
        return;
    }
    let bar = BarReader::new();
    let counts = CountReader::new();
    for session in sessions().expect("sessions") {
        let Some(&(_, expected)) = EXPECTED.iter().find(|e| e.0 == session.info.id) else { continue };
        let mut aim = AimReader::new();
        let mut seen: Vec<u32> = Vec::new();
        let (mut read, mut unread) = (0, 0);
        for meta in &session.frames {
            let image = RgbImage::load_png(&session.frame_path(meta)).expect("frame");
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let origin = meta.geometry.client_in_frame();
            let origin = (origin.x, origin.y);
            let label_x = match aim.read(&view, origin) {
                AimResult::Read(r) => r.anchor_x,
                AimResult::Unreadable { anchor_x, .. } => anchor_x,
                AimResult::Absent => continue,
            };
            let Some(layout) = bar.layout(&view, origin, label_x) else { continue };
            let Some(slot) = gunner_bar_highlight(&view, origin, &layout) else { continue };
            match counts.read(&view, origin, &layout, slot) {
                Some(c) => {
                    read += 1;
                    if seen.last() != Some(&c.value) {
                        seen.push(c.value);
                    }
                }
                None => unread += 1,
            }
        }
        eprintln!("{}: {read} read, {unread} not, {seen:?}", session.info.id);
        assert_eq!(seen, expected, "{}", session.info.id);
        assert!(unread * 20 <= read, "{}: {unread} frames not read of {}", session.info.id, read + unread);
    }
}
