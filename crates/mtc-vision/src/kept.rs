//! What a dataset frame keeps: the regions the HUD reads, as the frame's display configuration
//! places them, or the whole bottom band with the maps (for a UI not read yet, where the new
//! elements' places are not known), or everything. The rest is painted black, so a frame keeps its
//! size and coordinates and every reader works on it unchanged.

use std::str::FromStr;

use crate::FrameView;
use crate::aim::AimReader;
use crate::layout::{Placement, UiLayout};
use crate::loading::LOADING_REGION;
use crate::map::cues::CueReader;
use crate::map::geometry::MapView;
use crate::seats::SeatReader;

/// Margin kept round the bottom group's regions (client px).
const REGION_MARGIN: i32 = 8;
/// Margin kept round a map container (client px).
const MAP_MARGIN: f64 = 40.0;
/// Top of the bottom band `Keep::Bottom` keeps, in the reference client (the loading cards'
/// charge panel starts at 751).
const BAND_TOP: f64 = 700.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// The regions the HUD reads back: the loading UI, the angle readout's search area, the seat
    /// menu's corner, the minimap, the view cues, and the full map or the scope when shown.
    Hud,
    /// The whole width from above the loading cards down, with the maps and the cues.
    Bottom,
    Full,
}

impl FromStr for Keep {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "hud" => Ok(Self::Hud),
            "bottom" => Ok(Self::Bottom),
            "full" => Ok(Self::Full),
            _ => Err(format!("hud, bottom or full, not {s}")),
        }
    }
}

impl Keep {
    pub fn name(self) -> &'static str {
        match self {
            Self::Hud => "hud",
            Self::Bottom => "bottom",
            Self::Full => "full",
        }
    }
}

/// The view shown on a kept frame, for the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    FullMap,
    Scope,
    Other,
}

/// The client's top-left in an RGB frame, from the pixels: below the title bar (rows the colour of
/// the first row), right of the border columns. A restored window's recorded geometry is off by a
/// few px.
pub fn client_origin(rgb: &[u8], width: u32, height: u32) -> (i32, i32) {
    let px = |x: u32, y: u32| {
        let i = ((y * width + x) * 3) as usize;
        [rgb[i], rgb[i + 1], rgb[i + 2]]
    };
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(p, q)| p.abs_diff(q) <= 6);
    let title = px(width / 2, 4);
    let is_title = |y: u32| (width / 4..width * 3 / 4).step_by(5).filter(|&x| near(px(x, y), title)).count() * 10 >= (width / 2 / 5) as usize * 9;
    let first = (0..8).find(|&y| is_title(y)).unwrap_or(0);
    let top = (first..height / 10).find(|&y| !is_title(y)).unwrap_or(0);
    let border = px(0, height / 2);
    let is_border = |x: u32| (top..height.saturating_sub(20)).step_by(11).all(|y| near(px(x, y), border));
    let left = (0..8).find(|&x| !is_border(x)).unwrap_or(0);
    (left as i32, top as i32)
}

/// The frame rectangles (x0, y0, x1, y1) `keep` keeps on `view` (client at `origin`, laid out as
/// `layout`), and the view shown; none for `Keep::Full`.
pub fn regions(keep: Keep, view: &FrameView, origin: (i32, i32), layout: UiLayout) -> Option<(Vec<(f64, f64, f64, f64)>, Shown)> {
    if keep == Keep::Full {
        return None;
    }
    let size = (view.width, view.height);
    let placement = Placement::new(origin, layout);
    let cues = CueReader::for_placement(&placement);
    let shown = cues.read(view, origin).primary();
    let mut kept: Vec<(f64, f64, f64, f64)> = Vec::new();
    let (ox, oy) = (f64::from(origin.0), f64::from(origin.1));
    let mut source = |r: (i32, i32, i32, i32)| {
        let (x, y, w, h) = r;
        kept.push((f64::from(x - REGION_MARGIN), f64::from(y - REGION_MARGIN), f64::from(x + w + REGION_MARGIN), f64::from(y + h + REGION_MARGIN)));
    };
    match keep {
        Keep::Hud => {
            let bo = placement.bottom_origin();
            let (lx, ly, lw, lh) = LOADING_REGION;
            source(placement.bottom_source((lx + bo.0, ly + bo.1, lw, lh), size));
            source(placement.bottom_source(AimReader::new().wanted_region(bo), size));
            let client = (origin.0, origin.1, layout.width, layout.height);
            let (sx, sy, sw, sh) = SeatReader::region(placement.seats_client(client));
            source(placement.seats_source((sx, sy, sw as i32, sh as i32), size));
        }
        Keep::Bottom => {
            let b = layout.bottom();
            kept.push((0.0, oy + b.s * BAND_TOP + b.ty, f64::from(view.width), f64::from(view.height)));
        }
        Keep::Full => unreachable!(),
    }
    let container = |v: MapView| {
        let (left, top, side) = layout.map_container(v);
        (ox + left - MAP_MARGIN, oy + top - MAP_MARGIN, ox + left + side + MAP_MARGIN, oy + top + side + MAP_MARGIN)
    };
    kept.push(container(MapView::Mini));
    for (x, y, w, h) in cues.regions(origin) {
        kept.push((f64::from(x), f64::from(y), f64::from(x + w), f64::from(y + h)));
    }
    let shown = match shown {
        Some(MapView::Full) => {
            kept.push(container(MapView::Full));
            if let Some((x, y, w, h)) = cues.ping_band(origin) {
                kept.push((f64::from(x), f64::from(y), f64::from(x + w), f64::from(y + h)));
            }
            Shown::FullMap
        }
        Some(MapView::Scope) => {
            kept.push(container(MapView::Scope));
            Shown::Scope
        }
        _ => Shown::Other,
    };
    Some((kept, shown))
}

/// Paints black every pixel of an RGB frame outside the rectangles.
pub fn black_out(rgb: &mut [u8], width: u32, height: u32, kept: &[(f64, f64, f64, f64)]) {
    let w = width as usize;
    for y in 0..height as usize {
        let row: Vec<(usize, usize)> = kept
            .iter()
            .filter(|r| (y as f64) >= r.1.floor() && (y as f64) < r.3.ceil())
            .map(|r| (r.0.floor().max(0.0) as usize, (r.2.ceil().max(0.0) as usize).min(w)))
            .collect();
        for x in 0..w {
            if !row.iter().any(|&(a, z)| x >= a && x < z) {
                let i = (y * w + x) * 3;
                rgb[i..i + 3].fill(0);
            }
        }
    }
}
