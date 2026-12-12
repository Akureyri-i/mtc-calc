//! Where the game draws its UI, by the game's own layout rules: from a client size and a Windows
//! display scaling to the place of every element the recognizers read, in client pixels.
//!
//! The game lays out in logical pixels (client pixels over the display scaling `d`) with a few
//! scale curves over the logical height. Two engine rules turn that into pixels:
//! - an offset is a whole number of logical pixels, its fraction cut off (`cut`);
//! - a box's edges are not antialiased, each lands on the nearest whole client pixel by itself
//!   (`snap`), so a box drawn 354.57 px wide can show 354 or 355.
//!
//! The map views, the hint row and "Clear all" share one scale (`map_scale`); the gunner's bottom
//! group has its own (`gunner_scale`, always 1.08 times it); the seat menu and the status column
//! beside it shrink on top of that in small windows (`corner_scale`).
//!
//! Text widths do not scale: each size has its own whole width, which also depends on the display
//! scaling, so what is sized from text takes it from tables.
//!
//! Not covered: below a logical width of about 920 the game shrinks the bottom group further to
//! keep it clear of the seat menu, by an amount that depends on the vehicle's ammo bar.

use crate::map::geometry::MapView;

/// Roblox's top bar, logical px.
const TOP_BAR: f64 = 58.0;
/// The room the game keeps for the hint row under an opened map, in map units.
const HINT_ROOM: f64 = 34.45;
/// The hint row is drawn this much larger than the map's other elements.
const HINT_SCALE: f64 = 1.15;

/// "Clear all" in its font at sizes 8-26, logical px, by display scaling.
const CLEAR_ALL_WIDTHS: [(u32, [u16; 19]); 5] = [
    (96, CLEAR_ALL_100),
    (120, CLEAR_ALL_125),
    (144, CLEAR_ALL_150),
    (168, CLEAR_ALL_175),
    (192, CLEAR_ALL_200),
];
const CLEAR_ALL_100: [u16; 19] = [31, 34, 38, 41, 45, 48, 52, 55, 59, 62, 65, 69, 72, 76, 79, 83, 86, 90, 93];
const CLEAR_ALL_125: [u16; 19] = [31, 33, 36, 39, 44, 48, 50, 52, 58, 61, 64, 67, 72, 75, 77, 80, 86, 88, 92];
const CLEAR_ALL_150: [u16; 19] = [30, 32, 37, 40, 44, 46, 51, 53, 58, 60, 64, 67, 72, 74, 78, 81, 86, 88, 92];
const CLEAR_ALL_175: [u16; 19] = [30, 32, 36, 40, 44, 46, 50, 54, 58, 59, 63, 67, 71, 74, 77, 81, 85, 87, 91];
const CLEAR_ALL_200: [u16; 19] = [30, 33, 36, 40, 43, 47, 50, 54, 57, 61, 64, 67, 71, 74, 78, 81, 85, 88, 92];

/// The hint row's width in its own units. The game measures the captions once, when it starts, so
/// the width depends on the display scaling it was started at, which cannot be known afterwards:
/// 150 and 175 %, 125 %, 100 %, 200 %. Roblox's text size raised at that moment makes it wider
/// still.
pub const HINT_ROW_WIDTHS: [f64; 4] = [185.0, 186.0, 188.0, 183.0];

/// The fraction of an offset is cut off.
fn cut(v: f64) -> f64 {
    v.trunc()
}

/// A box's edge on the nearest whole pixel.
fn snap(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// A box on the client, its edges on whole pixels (`right` and `bottom` just past it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PxBox {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl PxBox {
    /// From a place and size in logical px.
    fn logical(d: f64, (x, y): (f64, f64), (w, h): (f64, f64)) -> Self {
        Self { left: snap(x * d), top: snap(y * d), right: snap((x + w) * d), bottom: snap((y + h) * d) }
    }

    pub fn width(&self) -> f64 {
        self.right - self.left
    }

    pub fn height(&self) -> f64 {
        self.bottom - self.top
    }

    pub fn contains(&self, (x, y): (f64, f64)) -> bool {
        x >= self.left && y >= self.top && x < self.right && y < self.bottom
    }
}

/// What the seat menu stands beside, which says where its column is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatColumn {
    /// Nothing (loader, passengers): against the client's left margin.
    Plain,
    /// The status column of sights and GUN / BRC / TRT rings (gunner, commander).
    BesideStatus,
    /// The driver's gauges. They sway with the vehicle, the menu with them.
    BesideGauges,
    /// As `BesideGauges`, with a status column left of the gauges (a driver who has a sight).
    BesideStatusAndGauges,
}

impl SeatColumn {
    pub const ALL: [Self; 4] = [Self::BesideStatus, Self::Plain, Self::BesideGauges, Self::BesideStatusAndGauges];
}

/// The seat menu in one column, client px: the rows' rings stand one above the other from the
/// bottom up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeatMenuPlace {
    pub column: SeatColumn,
    /// The bottom row's ring centre.
    pub x: f64,
    pub y: f64,
    /// Client px per unit of the menu: rings are `SeatMenuPlace::RING` units in radius, rows
    /// `PITCH` apart, names start `NAME` right of the ring's centre and are cut at `NAME_END`.
    pub unit: f64,
    /// How far the menu may be drawn from here, px each way.
    pub sway: f64,
}

impl SeatMenuPlace {
    pub const RING: f64 = 16.0;
    pub const PITCH: f64 = 42.0;
    /// A passenger group (more than five seats, more than one of them not crew) takes this much
    /// under the crew's rows.
    pub const PASSENGER_GROUP: f64 = 36.0;
    pub const NAME: f64 = 28.0;
    pub const NAME_END: f64 = 154.0;

    /// Ring centre of the `row`th row from the bottom.
    pub fn ring(&self, row: usize) -> (f64, f64) {
        (self.x, self.y - row as f64 * Self::PITCH * self.unit)
    }

    /// The menu above a passenger group.
    pub fn above_passengers(&self) -> Self {
        Self { y: self.y - Self::PASSENGER_GROUP * self.unit, ..*self }
    }
}

/// The game's UI on one client.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GameUi {
    /// Client size, logical px.
    w: f64,
    h: f64,
    d: f64,
    dpi: u32,
}

impl GameUi {
    /// For a client of `width` x `height` px at `dpi` (96 at 100 %).
    pub fn new(width: u32, height: u32, dpi: u32) -> Self {
        let dpi = dpi.max(1);
        let d = f64::from(dpi) / 96.0;
        Self { w: f64::from(width) / d, h: f64::from(height) / d, d, dpi }
    }

    /// The game's scale curve: 0.92 at 720 logical px of height, growing by `share` of the
    /// height's growth.
    fn curve(&self, share: f64) -> f64 {
        (0.92 * (1.0 + share * (self.h / 720.0 - 1.0))).clamp(0.8, 2.2)
    }

    /// `curve` for what stands in the bottom-left corner: held down in windows under 1280 x 720
    /// logical px.
    fn corner_scale(&self, share: f64) -> f64 {
        let room = (self.w / 1280.0).min(self.h / 720.0);
        let s = self.curve(share);
        if room < 1.0 { s.min(0.92 * room.sqrt()) } else { s }
    }

    /// The map views' scale (logical px per map unit): markers, arrow, vehicle icons, the impact
    /// X, the hint row and "Clear all" follow it.
    pub fn map_scale(&self) -> f64 {
        self.curve(0.3)
    }

    /// The scale a map view is drawn at: `map_scale`, the minimap's held to 0.32 of the client's
    /// shorter side.
    pub fn view_scale(&self, view: MapView) -> f64 {
        match view {
            MapView::Mini => self.map_scale().min(self.w.min(self.h) / 750.0),
            MapView::Full | MapView::Scope => self.map_scale(),
        }
    }

    /// The bottom group's scale (readout, ammo bar, loading cards).
    pub fn gunner_scale(&self) -> f64 {
        1.08 * self.curve(0.3)
    }

    /// A map view's place and side before they land on pixels, logical px.
    fn map_frame(&self, view: MapView) -> ((f64, f64), f64) {
        let s = self.view_scale(view);
        let opened = |share_of_width: f64| cut((0.7 * self.h).min(share_of_width * self.w) / s - HINT_ROOM) * s;
        match view {
            MapView::Mini => {
                let side = 240.0 * s;
                ((self.w - cut(16.0 * s) - side, cut(TOP_BAR + 16.0 * s)), side)
            }
            MapView::Full => {
                let side = opened(0.75);
                (((self.w - side) / 2.0, (self.h - side) / 2.0), side)
            }
            MapView::Scope => {
                let side = opened(0.28);
                ((self.w - cut(16.0 * s) - side, (self.h - side) / 2.0), side)
            }
        }
    }

    /// A map view's box.
    pub fn map_box(&self, view: MapView) -> PxBox {
        let (at, side) = self.map_frame(view);
        PxBox::logical(self.d, at, (side, side))
    }

    /// The "Clear all" button in the full map's top right corner (shown while the player has
    /// markers). Its width follows the button's text.
    pub fn clear_all(&self) -> PxBox {
        let s = self.map_scale();
        let ((x, y), side) = self.map_frame(MapView::Full);
        let size = (12.0 * s).floor() as usize;
        // The nearest measured display scaling; past the table the widths are close to linear.
        let widths = CLEAR_ALL_WIDTHS.iter().min_by_key(|(dpi, _)| dpi.abs_diff(self.dpi)).map_or(&CLEAR_ALL_150, |(_, w)| w);
        let text = widths.get(size.saturating_sub(8)).map_or(3.6 * size as f64, |&w| f64::from(w));
        let width = text + 12.0 * s;
        let (right, top) = (cut(x + side - 8.0 * s), cut(y + 8.0 * s));
        PxBox::logical(self.d, (right - width, top), (width, 24.0 * s))
    }

    /// The Ping hint's mouse icon under the full map, for a hint row `row` units wide
    /// (`HINT_ROW_WIDTHS`): its left and top (px) and its side.
    pub fn ping_icon(&self, row: f64) -> PxBox {
        let s = self.map_scale();
        let ((x, y), side) = self.map_frame(MapView::Full);
        let (right, top) = (cut(x + side), cut(y + side + 8.0 * s));
        let icon = 23.0 * HINT_SCALE * s;
        PxBox::logical(self.d, (right - row * HINT_SCALE * s, top), (icon, icon))
    }

    /// The loading countdown's bar: it does not follow the HUD's scale.
    pub fn countdown(&self) -> PxBox {
        let bottom = TOP_BAR + 0.75 * (self.h - TOP_BAR);
        PxBox::logical(self.d, (self.w / 2.0 - 150.0, bottom - 20.0), (300.0, 20.0))
    }

    /// The seat menu's place in a column.
    pub fn seat_menu(&self, column: SeatColumn) -> SeatMenuPlace {
        let (gauges, rows) = (self.corner_scale(0.3), self.corner_scale(0.18));
        let margin = (16.0 * gauges).round();
        let (left, below, unit, sway) = match column {
            SeatColumn::Plain => (margin, margin, rows, 0.0),
            SeatColumn::BesideStatus => (margin + (StatusRing::SIZE * gauges).round() + margin, margin, rows, 0.0),
            SeatColumn::BesideGauges | SeatColumn::BesideStatusAndGauges => {
                // Narrower than 1920 logical px the gauges, and the menu with them, are drawn
                // smaller.
                let fit = (self.w / 1920.0).min(1.0).sqrt();
                let margin = cut(18.0 + 14.0 * gauges * fit);
                let status = if column == SeatColumn::BesideStatusAndGauges { StatusRing::SIZE + 16.0 } else { 0.0 };
                (margin + (status + 234.0) * gauges * fit, margin, rows * fit, 12.0)
            }
        };
        SeatMenuPlace { column, x: (left + 18.0 * unit) * self.d, y: (self.h - below - 18.0 * unit) * self.d, unit: unit * self.d, sway: sway * self.d }
    }

    /// The `nth` ring from the bottom of the status column beside the gunner's (and commander's)
    /// seat menu. The rings a vehicle has stand in the order gun, breech, turret, battery, so the
    /// gun's is the bottom one.
    pub fn status_ring(&self, nth: usize) -> StatusRing {
        let s = self.corner_scale(0.3);
        let margin = (16.0 * s).round();
        let half = StatusRing::SIZE / 2.0;
        let up = (nth as f64 * (StatusRing::SIZE + 4.0) + half) * s;
        StatusRing { x: (margin + half * s) * self.d, y: (self.h - margin - up) * self.d, radius: (half - 2.0) * s * self.d }
    }
}

/// A ring of the status column, client px: its centre and the radius its arc is drawn at. The arc
/// starts at the top and runs clockwise over the part's health.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusRing {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
}

impl StatusRing {
    /// The ring's box, logical px before its scale.
    pub const SIZE: f64 = 46.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui((dpi, w, h): (u32, u32, u32)) -> GameUi {
        GameUi::new(w, h, dpi)
    }

    fn edges(b: PxBox) -> [f64; 4] {
        [b.left, b.top, b.right, b.bottom]
    }

    /// Boxes measured by their edges on recorded frames and players' screenshots: (dpi, client),
    /// view, left, top, right, bottom.
    #[test]
    fn map_boxes_land_on_the_measured_pixels() {
        let measured = [
            ((96, 1920, 1080), MapView::Full, [600.0, 180.0, 1320.0, 900.0]),
            ((96, 1280, 720), MapView::Full, [404.0, 124.0, 876.0, 596.0]),
            ((96, 1366, 715), MapView::Full, [449.0, 123.0, 917.0, 592.0]),
            ((120, 2560, 1334), MapView::Full, [836.0, 223.0, 1724.0, 1111.0]),
            ((144, 2560, 1334), MapView::Full, [839.0, 226.0, 1721.0, 1108.0]),
            ((144, 2560, 1440), MapView::Full, [803.0, 243.0, 1757.0, 1197.0]),
            ((96, 1920, 1080), MapView::Mini, [1650.0, 74.0, 1904.0, 328.0]),
            ((96, 1920, 1017), MapView::Mini, [1656.0, 74.0, 1904.0, 322.0]),
            ((96, 1920, 1200), MapView::Mini, [1638.0, 75.0, 1903.0, 340.0]),
            ((96, 2560, 1440), MapView::Mini, [2254.0, 77.0, 2541.0, 364.0]),
            ((120, 2560, 1440), MapView::Mini, [2213.0, 94.0, 2539.0, 419.0]),
            ((144, 2560, 1494), MapView::Mini, [2167.0, 111.0, 2536.0, 480.0]),
            ((144, 2560, 1600), MapView::Mini, [2157.0, 111.0, 2536.0, 490.0]),
            // Held to the client's height.
            ((120, 1920, 750), MapView::Mini, [1665.0, 88.0, 1905.0, 328.0]),
            ((120, 1920, 760), MapView::Mini, [1662.0, 88.0, 1905.0, 331.0]),
        ];
        for (config, view, want) in measured {
            let got = edges(ui(config).map_box(view));
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() <= 1.0, "{view:?} {config:?}: {got:?}, measured {want:?}");
            }
        }
    }

    /// The reference containers the recognizers work in are these boxes.
    #[test]
    fn the_reference_containers_are_the_games() {
        for view in MapView::ALL {
            let (b, c) = (ui((144, 2560, 1334)).map_box(view), view.container());
            for (g, w) in edges(b).iter().zip([c.x, c.y, c.x + c.size, c.y + c.size]) {
                assert!((g - w).abs() <= 0.6, "{view:?}: {b:?}, {c:?}");
            }
        }
    }

    #[test]
    fn clear_all_lands_where_measured() {
        let measured = [
            ((96, 1920, 1080), [1252.0, 188.0, 1311.0, 213.0]),
            ((96, 2560, 1369), [1663.0, 235.0, 1729.0, 263.0]),
            ((96, 2560, 1440), [1686.0, 246.0, 1753.0, 275.0]),
            ((144, 2560, 1334), [1631.0, 237.0, 1709.0, 272.0]),
            ((168, 2560, 1316), [1610.0, 238.0, 1699.0, 277.0]),
            ((192, 2560, 1299), [1593.0, 240.0, 1688.0, 283.0]),
            ((216, 2560, 1281), [1574.0, 241.0, 1679.0, 287.0]),
        ];
        for (config, want) in measured {
            let got = edges(ui(config).clear_all());
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() <= 2.0, "{config:?}: {got:?}, measured {want:?}");
            }
        }
    }

    /// The Ping icon's left and top, with the row width of the display scaling the game was
    /// started at.
    #[test]
    fn the_ping_icon_lands_where_measured() {
        let measured = [
            ((96, 1280, 720), 188.0, 676.0, 603.0),
            ((96, 1366, 768), 188.0, 732.0, 643.0),
            ((96, 1600, 900), 188.0, 883.0, 755.0),
            ((96, 1920, 1080), 188.0, 1090.0, 908.0),
            ((96, 2560, 1080), 188.0, 1410.0, 908.0),
            ((96, 2560, 1369), 185.0, 1489.0, 1152.0),
            ((96, 2560, 1440), 185.0, 1509.0, 1212.0),
            ((120, 2560, 1334), 185.0, 1442.0, 1120.0),
            ((120, 2560, 1440), 186.0, 1470.0, 1210.0),
            ((144, 2560, 1334), 185.0, 1406.0, 1119.0),
            ((144, 2560, 1440), 185.0, 1434.0, 1209.0),
            ((168, 2560, 1316), 185.0, 1364.0, 1103.0),
            ((192, 2560, 1299), 185.0, 1322.0, 1086.0),
            ((216, 2560, 1281), 185.0, 1279.0, 1069.0),
        ];
        for (config, row, left, top) in measured {
            assert!(HINT_ROW_WIDTHS.contains(&row));
            let b = ui(config).ping_icon(row);
            assert!((b.left - left).abs() <= 1.0 && (b.top - top).abs() <= 1.0, "{config:?}: {b:?}, measured ({left}, {top})");
        }
    }

    #[test]
    fn the_countdown_lands_where_measured() {
        let measured = [
            ((96, 1920, 1080), [810.0, 805.0, 1110.0, 825.0]),
            ((96, 2560, 1369), [1130.0, 1021.0, 1430.0, 1041.0]),
            ((120, 1920, 1001), [773.0, 744.0, 1148.0, 769.0]),
            ((120, 2560, 1440), [1093.0, 1073.0, 1468.0, 1098.0]),
            ((144, 2560, 1334), [1055.0, 992.0, 1505.0, 1022.0]),
            ((168, 2560, 1316), [1018.0, 977.0, 1543.0, 1012.0]),
            ((192, 2560, 1299), [980.0, 963.0, 1580.0, 1003.0]),
            ((216, 2560, 1281), [943.0, 948.0, 1618.0, 993.0]),
        ];
        for (config, want) in measured {
            assert_eq!(edges(ui(config).countdown()), want, "{config:?}");
        }
    }

    /// Ring centres and radii from circle fits on recorded frames and players' screenshots:
    /// column, row from the bottom, centre, radius.
    #[test]
    fn seat_rings_lie_where_measured() {
        use SeatColumn::{BesideGauges, BesideStatus, BesideStatusAndGauges, Plain};
        let measured = [
            ((144, 2560, 1334), BesideStatus, 2, (141.38, 1163.25), 23.02),
            ((144, 2560, 1334), Plain, 0, (49.91, 1284.08), 23.04),
            ((144, 2560, 1440), BesideStatus, 2, (144.82, 1266.79), 23.40),
            ((168, 2560, 1316), BesideStatus, 2, (156.97, 1124.17), 25.96),
            ((168, 2560, 1316), Plain, 0, (55.47, 1260.54), 25.99),
            ((192, 2560, 1299), BesideStatus, 2, (167.45, 1092.72), 27.98),
            ((216, 2560, 1281), Plain, 0, (62.36, 1218.64), 29.48),
            ((120, 2560, 1440), BesideStatus, 2, (127.94, 1288.75), 20.37),
            ((96, 1920, 1080), BesideStatus, 2, (101.02, 960.72), 16.05),
            ((96, 2560, 1369), BesideStatus, 2, (111.28, 1240.95), 17.12),
            ((96, 2560, 1440), Plain, 0, (38.52, 1401.47), 17.41),
            ((144, 2560, 1600), BesideStatus, 0, (150.0, 1547.5), 24.0),
            ((144, 2560, 1494), BesideStatus, 0, (145.0, 1443.5), 23.6),
        ];
        for (config, column, row, centre, radius) in measured {
            let place = ui(config).seat_menu(column);
            let (x, y) = place.ring(row);
            let r = SeatMenuPlace::RING * place.unit;
            assert!((x - centre.0).abs() <= 0.1 && (y - centre.1).abs() <= 0.1 && (r - radius).abs() <= 0.1, "{config:?} {column:?}: ({x:.2}, {y:.2}) r {r:.2}, measured {centre:?} r {radius}");
        }
        // While driving the menu is smaller under 1920 logical px of width, its usual size above.
        let driving = |config| ui(config).seat_menu(BesideGauges).unit / ui(config).seat_menu(Plain).unit;
        assert!((driving((144, 2560, 1334)) - 0.9435).abs() < 0.002);
        assert_eq!(driving((96, 2560, 1440)), 1.0);
        // Standing still, on recorded frames (whole px).
        let at = |column| ui((144, 2560, 1334)).seat_menu(column).ring(0);
        for (got, want) in [(at(BesideGauges), (396.0, 1262.0)), (at(BesideStatusAndGauges), (483.0, 1263.0))] {
            assert!((got.0 - want.0).abs() <= 1.5 && (got.1 - want.1).abs() <= 1.5, "{got:?}, measured {want:?}");
        }
    }
}
