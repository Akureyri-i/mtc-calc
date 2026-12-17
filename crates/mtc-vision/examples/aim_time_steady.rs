//! Development: the angle reader's cost in steady use, one reader per session over its labelled
//! frames in order (as the HUD keeps one between frames), each frame read twice (the second read
//! is timed: with the place the first found, or another search where it found none). The cost is
//! the thread's CPU cycles, which other programs on the machine do not inflate as they do the
//! clock; split by what the timed read returned. The reader's clock goes 100 ms on per read, as
//! searches run while the readout is absent. For comparing reader versions on the same frames.
//!   cargo run --release -p mtc-vision --example aim_time_steady
use std::collections::BTreeMap;

use mtc_dataset::eval::labelled_frames;
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryThreadCycleTime(thread: isize, cycles: *mut u64) -> i32;
    fn GetCurrentThread() -> isize;
}

/// This thread's CPU cycles so far.
fn cycles() -> u64 {
    let mut c = 0u64;
    // Safety: the pseudo handle of the calling thread and a valid out pointer.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut c) };
    c
}

fn main() {
    let (mut session, mut reader) = (String::new(), AimReader::new());
    let (mut both, mut by_result) = (0u64, BTreeMap::<&str, (u32, u64)>::new());
    let mut clock = 0u64;
    for frame in labelled_frames().expect("dataset") {
        let Ok(image) = frame.image() else { continue };
        if frame.session != session {
            session = frame.session.clone();
            reader = AimReader::new();
        }
        let view = FrameView::rgb(&image.data, image.width, image.height);
        let origin = frame.meta.geometry.client_in_frame();
        let c0 = cycles();
        clock += 100;
        reader.set_clock(clock);
        let _ = reader.read(&view, (origin.x, origin.y));
        let c1 = cycles();
        clock += 100;
        reader.set_clock(clock);
        let r = reader.read(&view, (origin.x, origin.y));
        let c2 = cycles();
        both += c2 - c0;
        let kind = match r {
            AimResult::Read(_) => "read",
            AimResult::Unreadable { .. } => "unreadable",
            _ => "absent",
        };
        let e = by_result.entry(kind).or_default();
        e.0 += 1;
        e.1 += c2 - c1;
    }
    println!("both reads: {:.2} Gcycles", both as f64 / 1e9);
    for (kind, (n, c)) in by_result {
        println!("timed read {kind:<10} {n:>5} frames, {:>7.2} Gcycles, {:>6.2} Mcycles each", c as f64 / 1e9, c as f64 / 1e6 / f64::from(n));
    }
}
