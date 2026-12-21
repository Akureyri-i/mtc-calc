//! Problem reports put back together as recordings (`examples/report_session`): on each, at the
//! places its screenshots were taken, the angle readout (at its rule, else looked for over the rows
//! around it) and the map view are what the report's `expected.json` says. A readout expected as
//! `null` is not read on that picture; reading one there is no failure, reading a wrong one is.
//! The weapon name and the cards are read by the HUD's replay of the same recordings.
//!
//! The reports' pictures of readouts the program failed on when they were taken (`failures.json`:
//! where each was taken and the answer, written down by eye): none is read wrong, nothing is read
//! where there is no readout, and each report has at least as many read as it says. The accuracy
//! over whole recordings is `aim_dataset`'s; these are only the hard ones, and are counted apart.
//! `MTC_HARD_LIST=1` names the pictures not read of the reports open to look at; the held-out ones
//! give their totals only (a picture read wrong is named in either).

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir, raw_dir};
use mtc_vision::FrameView;
use mtc_vision::aim::{AimReader, AimResult, AimReading};
use mtc_vision::layout::{Placement, UiLayout, remap};
use mtc_vision::map::{CueReader, MapView};

/// The readout on `view` through `placement`: at the rule, else over the rows around it.
fn readout(view: &FrameView, placement: &Placement) -> Option<(i32, AimReading)> {
    let layout = placement.layout;
    let mut reader = AimReader::with_scale(layout.readout_text());
    reader.set_shadow_offsets(layout.readout_shadow());
    let origin = placement.bottom_origin();
    let at = |rect: (i32, i32, i32, i32)| {
        (!placement.is_reference()).then(|| {
            let (vx, vy) = Placement::VIRTUAL_ORIGIN;
            remap(view, placement.origin, &layout.bottom(), (rect.0 - vx, rect.1 - vy, rect.2, rect.3), Placement::VIRTUAL_ORIGIN)
        })
    };
    let whole = at(AimReader::whole_region(origin));
    // Two searches, as two frames in a row: the second looks for the labels on the other plane.
    for _ in 0..2 {
        if let AimResult::Read(r) = reader.read(&whole.as_ref().map_or(*view, |r| r.view()), origin) {
            return Some((0, r));
        }
    }
    let rows = at(AimReader::rows_region(origin));
    reader.find_rows(&rows.as_ref().map_or(*view, |r| r.view()), origin)
}

fn view_name(v: Option<MapView>) -> &'static str {
    match v {
        Some(MapView::Full) => "V1",
        Some(MapView::Scope) => "V2",
        Some(MapView::Mini) => "V3",
        None => "none",
    }
}

#[test]
fn reports_read_where_their_screenshots_were_taken() {
    let Ok(entries) = std::fs::read_dir(datasets_dir().join("reports")) else {
        eprintln!("skipped: the reports are not on this machine");
        return;
    };
    let mut checked = 0;
    for entry in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path().join("expected.json")) else { continue };
        let expected: serde_json::Value = serde_json::from_str(&text).expect("expected.json");
        let id = expected["session"].as_str().expect("session");
        let Ok(session) = Session::open(raw_dir().join(id)) else {
            eprintln!("{id}: not on this machine (made by examples/report_session from the report)");
            continue;
        };
        let meta = &session.frames[0];
        let image = RgbImage::load_png(&session.frame_path(meta)).expect("frame");
        let view = FrameView::rgb(&image.data, image.width, image.height);
        let c = meta.geometry.client_in_frame();
        let layout = UiLayout { width: c.width as u32, height: c.height as u32, dpi: meta.geometry.dpi };
        let placement = Placement::new((c.x, c.y), layout);

        let read = readout(&view, &placement);
        let shown = read.as_ref().map(|(rows, r)| format!("{} {} ({rows:+} rows)", r.elevation_text, r.azimuth_text));
        match expected["readout"].as_array() {
            Some(truth) => {
                let truth: Vec<&str> = truth.iter().map(|t| t.as_str().expect("text")).collect();
                let got = read.as_ref().map(|(_, r)| vec![r.elevation_text.as_str(), r.azimuth_text.as_str()]);
                assert_eq!(got.as_deref(), Some(truth.as_slice()), "{id}: readout {shown:?}");
            }
            None => eprintln!("{id}: readout not expected to read; read {shown:?}"),
        }

        // `null`: the report does not hold every region the cues read.
        if let Some(truth) = expected["view"].as_str() {
            let cues = CueReader::for_placement(&placement).read(&view, placement.origin);
            assert_eq!(view_name(cues.primary()), truth, "{id}: map view");
        }
        checked += 1;
    }
    eprintln!("{checked} reports checked");
}

/// A picture of a readout strip put back where it was taken: the readout's whole search area as the
/// reader sees it, the ground around a narrower picture carried on from its edges.
fn put_back(picture: &RgbImage, rect: [i32; 4], placement: &Placement, frame: (u32, u32)) -> mtc_vision::layout::Remapped {
    let area = AimReader::whole_region(placement.bottom_origin());
    let (x, y, w, h) = placement.bottom_source(area, frame);
    let mut strip = RgbImage::new(w as u32, h as u32);
    for row in 0..h {
        for column in 0..w {
            let px = (x + column - rect[0]).clamp(0, picture.width as i32 - 1) as usize;
            let py = (y + row - rect[1]).clamp(0, picture.height as i32 - 1) as usize;
            let (from, to) = ((py * picture.width as usize + px) * 3, (row * w + column) as usize * 3);
            strip.data[to..to + 3].copy_from_slice(&picture.data[from..from + 3]);
        }
    }
    placement.bottom_remap(&FrameView { origin: (x, y), ..FrameView::rgb(&strip.data, strip.width, strip.height) }, area)
}

/// What a report's pictures came to.
#[derive(Default)]
struct Tally {
    /// English readouts, those read by a search, and those read by a search or at a known place
    /// (right, and wrong by neither).
    shown: usize,
    searched: usize,
    read: usize,
    /// Readouts whose labels are not in English (left unread by design) and those read anyway.
    foreign: usize,
    foreign_read: usize,
    /// Pictures with no readout.
    empty: usize,
    wrong: Vec<String>,
    unread: Vec<String>,
}

fn tally(folder: &std::path::Path, set: &serde_json::Value) -> Tally {
    let field = |picture: &serde_json::Value, name: &str| picture.get(name).or_else(|| set.get(name)).cloned().unwrap_or_else(|| panic!("{name}"));
    let numbers = |v: serde_json::Value| -> Vec<i32> { v.as_array().expect("numbers").iter().map(|n| n.as_i64().expect("number") as i32).collect() };
    let mut shots = Vec::new();
    for (name, picture) in set["pictures"].as_object().expect("pictures") {
        let (frame, client) = (numbers(field(picture, "frame")), numbers(field(picture, "client")));
        let dpi = field(picture, "dpi").as_u64().expect("dpi") as u32;
        let rows = field(picture, "readout_rows").as_i64().expect("readout_rows") as i32;
        let layout = UiLayout { width: client[2] as u32, height: client[3] as u32, dpi };
        let placement = Placement::new((client[0], client[1]), layout).bottom_moved((0, rows));
        let rect: [i32; 4] = numbers(field(picture, "rect")).try_into().expect("rect");
        let image = RgbImage::load_png(&folder.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        shots.push((name, picture, layout, placement.bottom_origin(), put_back(&image, rect, &placement, (frame[0] as u32, frame[1] as u32))));
    }
    let reader = |layout: &UiLayout| {
        let mut reader = AimReader::with_scale(layout.readout_text());
        reader.set_shadow_offsets(layout.readout_shadow());
        reader
    };
    // Searched for, as when the readout has just appeared: two frames of it.
    let search = |shot: &(&String, &serde_json::Value, UiLayout, (i32, i32), mtc_vision::layout::Remapped)| {
        let mut reader = reader(&shot.2);
        let read = (0..2).find_map(|_| match reader.read(&shot.4.view(), shot.3) {
            AimResult::Read(r) => Some(r),
            _ => None,
        });
        (reader, read)
    };
    let searched: Vec<_> = shots.iter().map(search).collect();
    // The places it was found at on this report's pictures, one picture each.
    let mut places: Vec<(i32, usize)> = Vec::new();
    for (k, (reader, read)) in searched.iter().enumerate() {
        let at = reader.wanted_region(shots[k].3).0;
        if read.is_some() && places.iter().all(|(p, _)| (p - at).abs() > 4) {
            places.push((at, k));
        }
    }
    let mut out = Tally::default();
    for (shot, (_, found)) in shots.iter().zip(&searched) {
        let (name, picture, _, origin, strip) = shot;
        // Read at a place known from the frames before, as while the readout stays on screen.
        let known: Vec<AimReading> = places
            .iter()
            .filter_map(|&(_, k)| {
                let (mut reader, _) = search(&shots[k]);
                match reader.read_near(&strip.view(), *origin) {
                    Some(AimResult::Read(r)) => Some(r),
                    _ => None,
                }
            })
            .collect();
        let truth: Option<Vec<&str>> = picture["readout"].as_array().map(|t| t.iter().map(|t| t.as_str().expect("text")).collect());
        let reads: Vec<&AimReading> = found.iter().chain(&known).collect();
        let right = |r: &AimReading| truth.as_deref() == Some(&[r.elevation_text.as_str(), r.azimuth_text.as_str()]);
        let read = !reads.is_empty() && reads.iter().all(|r| right(r));
        // Not legible to the eye ("?"): unread is no failure, and there is nothing to hold a reading to.
        if picture["readout"].as_str() != Some("?") {
            for r in &reads {
                if !right(r) {
                    out.wrong.push(format!("{name}: {} {}, is {truth:?}", r.elevation_text, r.azimuth_text));
                }
            }
        }
        match (&truth, picture.get("labels")) {
            (None, _) => out.empty += 1,
            (_, Some(_)) => {
                out.foreign += 1;
                out.foreign_read += usize::from(!reads.is_empty());
            }
            _ => {
                out.shown += 1;
                out.searched += usize::from(read && found.is_some());
                out.read += usize::from(read);
                if !read {
                    out.unread.push((*name).clone());
                }
            }
        }
    }
    out
}

#[test]
fn readouts_that_once_failed() {
    let Ok(entries) = std::fs::read_dir(datasets_dir().join("reports")) else {
        eprintln!("skipped: the reports are not on this machine");
        return;
    };
    let sets: Vec<_> = entries
        .flatten()
        .filter_map(|e| Some((e.path(), std::fs::read_to_string(e.path().join("failures.json")).ok()?)))
        // The pictures stay on the machine the reports were sent to.
        .filter(|(folder, _)| std::fs::read_dir(folder).is_ok_and(|mut d| d.any(|f| f.is_ok_and(|f| f.path().extension().is_some_and(|x| x == "png")))))
        .map(|(folder, text)| (folder, serde_json::from_str::<serde_json::Value>(&text).expect("failures.json")))
        .collect();
    let tallies: Vec<Tally> = std::thread::scope(|s| {
        let running: Vec<_> = sets.iter().map(|(folder, set)| s.spawn(move || tally(folder, set))).collect();
        running.into_iter().map(|t| t.join().expect("a report")).collect()
    });
    let list = std::env::var("MTC_HARD_LIST").is_ok_and(|v| v == "1");
    let mut failures = Vec::new();
    for half in ["open", "held-out"] {
        let mine: Vec<_> = sets.iter().zip(&tallies).filter(|((_, set), _)| set["half"] == half).collect();
        let sum = |f: fn(&Tally) -> usize| mine.iter().map(|(_, t)| f(t)).sum::<usize>();
        eprintln!(
            "{half}: {} reports, read {}/{} ({} by a search), wrong {}, no readout {}, not English {} ({} read)",
            mine.len(),
            sum(|t| t.read),
            sum(|t| t.shown),
            sum(|t| t.searched),
            sum(|t| t.wrong.len()),
            sum(|t| t.empty),
            sum(|t| t.foreign),
            sum(|t| t.foreign_read)
        );
        for ((folder, set), t) in mine {
            let id = folder.file_name().expect("a name").to_string_lossy().into_owned();
            let least = set["read_at_least"].as_u64().expect("read_at_least") as usize;
            if half == "open" {
                eprintln!("  {id}: {}/{} ({} by a search)", t.read, t.shown, t.searched);
                if list {
                    t.unread.iter().for_each(|n| eprintln!("    not read: {n}"));
                }
            }
            failures.extend(t.wrong.iter().map(|w| format!("{id}: {w}")));
            if t.read < least {
                failures.push(format!("{id}: {} read, was {least}", t.read));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
