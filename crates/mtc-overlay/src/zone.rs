//! Where a cluster shell's bomblets come down, drawn on the maps and in the flight card's view from
//! above: the outline of the densest region that holds nine tenths of them and, inside it, the one
//! that holds half, in the game's amber.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

use crate::render::{Surface, rgba};

/// The game's amber (the selected target's blast is drawn in it too).
pub(crate) const AMBER: (u8, u8, u8) = (226, 174, 70);
/// The outlines' widths (px) and the share of the dark edge under them.
const OUTER_WIDTH: f32 = 1.4;
const INNER_WIDTH: f32 = 0.9;
const EDGE: f32 = 2.0;

/// The outlines of a cluster shell's footprint, in the coordinates of whoever draws them, and the
/// outer one's extent along the line of fire and across it (m).
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub outer: Vec<Vec<(f32, f32)>>,
    pub inner: Vec<Vec<(f32, f32)>>,
    pub length_m: f32,
    pub width_m: f32,
}

impl Zone {
    /// The same outlines with every point through `to`.
    pub fn through(&self, to: impl Fn((f32, f32)) -> (f32, f32)) -> Zone {
        let move_all = |loops: &[Vec<(f32, f32)>]| loops.iter().map(|l| l.iter().map(|&p| to(p)).collect()).collect();
        Zone { outer: move_all(&self.outer), inner: move_all(&self.inner), length_m: self.length_m, width_m: self.width_m }
    }

    /// The box around the outer outlines: left, top, right, bottom.
    pub fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let mut points = self.outer.iter().flatten();
        let first = points.next()?;
        Some(points.fold((first.0, first.1, first.0, first.1), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))))
    }
}

/// The two regions: faintly filled, each outline over a dark edge for bright ground.
pub(crate) fn draw(s: &Surface, zone: &Zone) -> windows::core::Result<()> {
    let amber = |a: f32| -> D2D1_COLOR_F { rgba(AMBER.0, AMBER.1, AMBER.2, a) };
    let edge = rgba(0, 0, 0, 0.45);
    s.region(&zone.outer, Some(amber(0.12)), &[(edge, OUTER_WIDTH + EDGE), (amber(0.92), OUTER_WIDTH)])?;
    s.region(&zone.inner, Some(amber(0.13)), &[(edge, INNER_WIDTH + EDGE), (amber(0.62), INNER_WIDTH)])
}

/// Where an outline's label goes: at its rightmost point, or its leftmost.
pub(crate) fn label_at(loops: &[Vec<(f32, f32)>], left: bool) -> Option<(f32, f32)> {
    let side = if left { -1.0 } else { 1.0 };
    loops.iter().flatten().copied().max_by(|a, b| (side * a.0).total_cmp(&(side * b.0)))
}
