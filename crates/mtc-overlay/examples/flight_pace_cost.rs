//! Shows the flight panel on the desktop with shells flying (a flat 7 s shot and a 30 s lob,
//! fired again as they land) for `seconds` (default 15) and prints the process's CPU time over
//! that span (driver threads included) and the panel's own redraw lines from the log. For the
//! cost of the panel's redraw pace: `flight_pace_cost [seconds]`.
//!   cargo run --release -p mtc-overlay --example flight_pace_cost
use std::time::{Duration, Instant};

use mtc_overlay::{FlightCard, FlightShell, FlightState, Landing, Overlay};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

fn roblox_font_dir() -> std::path::PathBuf {
    let versions = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA")).join("Roblox/Versions");
    std::fs::read_dir(versions)
        .expect("Roblox versions")
        .filter_map(Result::ok)
        .map(|e| e.path().join("content/fonts"))
        .filter(|p| p.join("Montserrat-Medium.ttf").is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .expect("Montserrat in a Roblox install")
}

/// Process CPU time so far (s), user and kernel.
fn cpu_s() -> f64 {
    let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: the current process's pseudo handle and plain out-parameters.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).expect("process times") };
    let t = |f: FILETIME| ((u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)) as f64 / 1e7;
    t(k) + t(u)
}

/// A drag-free shell path from the gun over flat ground: `time_s` of flight to `distance` m.
fn card(distance: f32, time_s: f32, peak: f32, fired_at: Instant) -> FlightCard {
    let n = (time_s * 60.0) as usize;
    let path: Vec<(f32, f32)> = (0..=n)
        .map(|i| {
            let s = i as f32 / n as f32;
            (distance * s, 4.0 * peak * s * (1.0 - s))
        })
        .collect();
    FlightCard {
        distance_m: distance,
        landing_m: 0.0,
        charge: Some(("Medium".to_owned(), 1)),
        kind: Some("HE".to_owned()),
        ground: vec![(0.0, 0.0), (distance * 1.06, 0.0)],
        obstacles: Vec::new(),
        hit_m: None,
        path,
        salvo: false,
        blast: Some((20.7, 49.7)),
        zone: None,
        no_disperse: false,
        azimuth: 30.0,
        top: None,
        scene: None,
        shells: vec![FlightShell { fired_at, time_s, landed: Landing::Flying, offset_m: (0.0, 0.0), window_s: 0.0 }],
    }
}

fn main() {
    mtc_capture::window::enable_per_monitor_dpi_awareness();
    let _ = simple_logger_init();
    let seconds: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(15);
    let start = Instant::now();
    if std::env::args().any(|a| a == "--offscreen") {
        let state = FlightState { right: 1500, top: 300, scale: 1.5, folded: false, view: true, cards: vec![card(1400.0, 7.0, 60.0, start), card(3500.0, 30.0, 1100.0, start)] };
        let took = mtc_overlay::flight_draw_cost(&roblox_font_dir(), &state, 300).expect("draw cost");
        println!("offscreen: {:.3} ms a redraw", took.as_secs_f64() * 1000.0 / 300.0);
        return;
    }
    let overlay = Overlay::spawn(roblox_font_dir());
    let state = |now: Instant| {
        let since = now - start;
        let flat = start + Duration::from_secs_f32((since.as_secs_f32() / 7.0).floor() * 7.0);
        let lob = start + Duration::from_secs_f32((since.as_secs_f32() / 30.0).floor() * 30.0);
        FlightState { right: 1500, top: 300, scale: 1.5, folded: false, view: true, cards: vec![card(1400.0, 7.0, 60.0, flat), card(3500.0, 30.0, 1100.0, lob)] }
    };
    overlay.show_flight(Some(state(start)));
    std::thread::sleep(Duration::from_secs(1));
    let (cpu0, t0) = (cpu_s(), Instant::now());
    let mut refreshed = Instant::now();
    while t0.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_millis(100));
        // A new shot as each lands, as the HUD would send it.
        if refreshed.elapsed() >= Duration::from_secs(1) {
            overlay.show_flight(Some(state(Instant::now())));
            refreshed = Instant::now();
        }
    }
    let (cpu, wall) = (cpu_s() - cpu0, t0.elapsed().as_secs_f64());
    println!("process CPU {:.3} cores over {wall:.1} s (overlay thread, driver threads and this loop)", cpu / wall);
    overlay.show_flight(None);
    std::thread::sleep(Duration::from_millis(300));
}

/// Log lines (the panel's redraw counts) to standard output.
fn simple_logger_init() -> Result<(), log::SetLoggerError> {
    struct Out;
    impl log::Log for Out {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            if r.args().to_string().contains("flight") {
                println!("{}", r.args());
            }
        }
        fn flush(&self) {}
    }
    static OUT: Out = Out;
    log::set_logger(&OUT).map(|()| log::set_max_level(log::LevelFilter::Info))
}
