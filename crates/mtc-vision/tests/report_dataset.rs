//! Problem reports put back together as recordings (`examples/report_session`): on each, at the
//! places its screenshots were taken, the angle readout (at its rule, else looked for over the rows
//! around it) and the map view are what the report's `expected.json` says. A readout expected as
//! `null` is not read on that picture; reading one there is no failure, reading a wrong one is.
//! The weapon name and the cards are read by the HUD's replay of the same recordings.

use mtc_dataset::image::RgbImage;
use mtc_dataset::{Session, datasets_dir};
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
        let Ok(session) = Session::open(datasets_dir().join("raw").join(id)) else {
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
