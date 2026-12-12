//! The flight panel, under the minimap: each group of shots while it flies, its path from the gun to
//! where it is predicted to come down over the ground along its line of fire, the shells moving
//! along it in time and the seconds left; beside it the ground around the landing from above, the
//! line of fire up, with the shell's kill radius and blast reach; then the Xs against the
//! prediction, and for a group of several how they fell together; then the card goes. A group is
//! the shots fired one after another with the same shell at one spot (`FlightCard`); cards stack
//! downwards in the order fired.
//!
//! Drawn like the plan panel's terrain profile (same ground, same charge colours and bag pills) on
//! the game's translucent dark card; a shell flies as its type's icon (`flight_shells`), turned
//! along the path, and a pod's rockets behind the lead one as dots. A button on each card folds the
//! stack to the cards' text rows (one state for all, kept by the HUD). The shells move on their
//! own: the window redraws itself while one flies, from the times the HUD gave, so the motion does
//! not wait for the HUD's frames.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};

use crate::lang::{t, tf};
use crate::map_marks::{CHARGE_COLORS, UNCHARGED_COLOR};
use crate::panel::{PanelAction, inside, palette, rect};
use crate::plan::{HeightScale, ObstacleKind};
use crate::render::{CapMetrics, Graphics, Kept, Surface, rgba};
use crate::scenery::{self, Chart, PathMeets, Scenery, Shown, ThingName, colour};
use crate::settings::Setting;
use crate::window;
use crate::zone::{self, Zone};

/// Card width at scale 1: the profile, and the view from above at its right; the stack's right edge
/// lines up with the minimap's.
pub const WIDTH: i32 = TOP_X as i32 + TOP_SIZE as i32 + PAD as i32;
const PAD: f32 = 14.0;
const HEADER_H: f32 = 36.0;
/// The profile and the view from above under the text row.
const BODY_H: f32 = 160.0;
/// A group's results under the body, once some of it is down.
const FOOTER_H: f32 = 26.0;
/// The profile's right edge, and the view from above (a square the body's height less margins).
/// The profile and the view share the body's margin above and below: their bottoms line up.
const PROFILE_RIGHT: f32 = 362.0;
const TOP_X: f32 = 380.0;
const BODY_INSET: f32 = 6.0;
const TOP_SIZE: f32 = BODY_H - 2.0 * BODY_INSET;
/// A folded card: its text row.
const FOLDED_H: f32 = HEADER_H + 4.0;
/// A card without the view from above (`FlightState::view` off): the profile only.
const NARROW_WIDTH: f32 = PROFILE_RIGHT + 4.0 + PAD;
/// The fold button at the right of each card's text row.
const BUTTON: f32 = 26.0;
/// Space between cards, and between the minimap and the first.
pub const GAP: f32 = 8.0;
/// Cards on screen at most.
pub const MAX_CARDS: usize = 3;
/// Points of a path per second (the ballistics' frame rate).
const PATH_HZ: f32 = 60.0;
/// Redraws while a shell flies: often enough that it moves about `STEP_PX` on screen a redraw,
/// between these (a flat shot crosses the card in a few seconds, a lobbed one in a minute; the
/// seconds left show tenths, which is all a folded stack redraws for). The overlay thread sleeps to
/// each (`next_frame`): waiting on the system timer's 15.6 ms steps they came 11–21 a second,
/// unevenly, and the shell moved in jumps.
const FRAME: Duration = Duration::from_micros(33_333);
const FRAME_SLOW: Duration = Duration::from_millis(100);
const STEP_PX: f32 = 0.5;
/// The view from above's reach each way (m) for a shell without blast data and no ground drawn.
const TOP_VIEW_PLAIN_M: f32 = 50.0;
/// The profile over our own map data: room above it for the shell, and a line of words under it
/// when something is in the way (px).
const SCENE_HEAD: f32 = 27.0;
const SCENE_FOOT: f32 = 8.0;
const SCENE_SAYS: f32 = 20.0;
/// A struck building is drawn from the hit point on: the profile ends far enough past it to hold
/// it, at most this many times the distance (the ground under it has to reach that far).
pub const SCENE_ROOM: f32 = 1.6;
/// Heights are linear while the arc's top stays within this many times the ground's relief (at
/// least `SCENE_RELIEF_M`) of the lowest ground: beyond that a house would be a few px.
const SCENE_LINEAR: f32 = 6.0;
const SCENE_RELIEF_M: f32 = 25.0;
/// The game's yellow X.
const X_COLOUR: (u8, u8, u8) = (226, 194, 22);
/// The view from above's rings: kill radius red, the blast's reach amber; neither near the X's
/// yellow or the ground's greens and browns.
const KILL_COLOUR: (u8, u8, u8) = (255, 92, 78);
const BLAST_COLOUR: (u8, u8, u8) = (255, 178, 72);
/// The view from above's corners' radius (px).
const TOP_CORNER: f32 = 5.0;
/// The shell's track in the view: it starts this far from the sight (px, past the view's edge)
/// and is fully drawn from this far in.
const TRACK_FROM: f32 = 110.0;
const TRACK_FULL: f32 = 49.5;
/// The rings' names in the view's bottom corners: their middle this far above its bottom, this far
/// in from its sides, a mark's width with the space after it, and the least space between the two
/// (px).
const LEGEND_BOTTOM: f32 = 8.0;
const LEGEND_INSET: f32 = 7.0;
const LEGEND_MARK: f32 = 11.0;
const LEGEND_GAP: f32 = 6.0;
const INK: (u8, u8, u8) = (14, 17, 19);

#[derive(Clone, Debug, PartialEq)]
pub struct FlightState {
    /// Screen position of the stack's top-right corner (under the minimap's right edge).
    pub right: i32,
    pub top: i32,
    /// The HUD's scale (1 at the reference layout).
    pub scale: f32,
    /// The cards show their text rows only.
    pub folded: bool,
    /// The cards have the view from above at their right (else they are narrower).
    pub view: bool,
    pub cards: Vec<FlightCard>,
}

/// One group of shots: fired one after another with the same shell at one spot.
#[derive(Clone, Debug, PartialEq)]
pub struct FlightCard {
    /// Where it comes down: m from the gun, and the ground there above the gun's (m).
    pub distance_m: f32,
    pub landing_m: f32,
    /// The charge's name and colour index (`CHARGE_COLORS`); `None` for a shell without charges.
    pub charge: Option<(String, u8)>,
    /// The shell's data `type` ("HE"): the icon it flies as.
    pub kind: Option<String>,
    /// (m from the gun, m above the gun's ground), a little past the landing.
    pub ground: Vec<(f32, f32)>,
    /// What stands on that ground (the plan panel's profile obstacles), and where the path may
    /// meet one short of the landing (m from the gun): that one is drawn amber.
    pub obstacles: Vec<crate::plan::ProfileObstacle>,
    pub hit_m: Option<f32>,
    /// The shell's path, one point every 1/60 s from launch to the landing.
    pub path: Vec<(f32, f32)>,
    /// Fired from a pod or belt loaded at once (rockets, grenade launchers): the rounds in flight
    /// behind the lead one show as dots.
    pub salvo: bool,
    /// The shell's kill radius and blast reach (m), when known; none for a cluster shell whose
    /// bomblets spread.
    pub blast: Option<(f32, f32)>,
    /// A cluster shell's: where its bomblets come down, in metres east and south of the predicted
    /// landing.
    pub zone: Option<std::sync::Arc<Zone>>,
    /// A cluster shell that hits before it can disperse (no footprint is drawn).
    pub no_disperse: bool,
    /// The line of fire (degrees clockwise from north): the view from above shows the shell
    /// coming in from the gun's side.
    pub azimuth: f32,
    /// The ground around the predicted landing from above, north up.
    pub top: Option<TopView>,
    pub shells: Vec<FlightShell>,
    /// On a map of our own data: what stands on the line, drawn in place of `ground`,
    /// `obstacles` and `hit_m`.
    pub scene: Option<CardScene>,
}

/// A shot's line over our own map data.
#[derive(Clone, Debug, PartialEq)]
pub struct CardScene {
    pub scenery: Arc<Scenery>,
    pub meets: PathMeets,
    /// It stops short of what it was fired at (something on the line, or the ground in the way):
    /// the bottom line says so.
    pub blocked: bool,
    /// It comes down under water.
    pub under_water: bool,
    /// The things the path passes by are drawn too (the setting).
    pub quiet: bool,
}

impl CardScene {
    /// There is a bottom line.
    fn has_words(&self) -> bool {
        (self.blocked && self.meets.stop.is_some()) || !self.meets.may.is_empty() || self.under_water
    }

    /// The bottom line's words and colour.
    fn says(&self) -> Option<(String, D2D1_COLOR_F)> {
        let at = |x: f32| crate::plan::thousands(f64::from(x));
        if let Some(stop) = self.meets.stop.filter(|_| self.blocked) {
            return Some((tf("terrain.hits_thing", &[&scenery::words(stop.name).1, &at(stop.x_m)]), colour(scenery::BLOCK, 1.0)));
        }
        if let Some(t) = self.meets.may.first().and_then(|&i| self.scenery.things.get(i)) {
            return Some((tf("terrain.may_hit_thing", &[&scenery::words(t.name).1, &at(t.along_m)]), colour(scenery::MAY, 1.0)));
        }
        self.under_water.then(|| (t("flight.under_water").to_owned(), rgba(140, 199, 250, 1.0)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlightShell {
    pub fired_at: Instant,
    /// The predicted flight time (s).
    pub time_s: f32,
    pub landed: Landing,
    /// Its own predicted landing from the card's, along the line of fire (beyond positive) and
    /// across it (right positive), m.
    pub offset_m: (f32, f32),
    /// Fired somewhere in this many seconds from `fired_at` (a round of a pod fired with the full
    /// map open, counted when it closed): not drawn in flight, its landing a window as long.
    pub window_s: f32,
}

/// The ground around a card's predicted landing from above: `side` × `side` premultiplied BGRA
/// pixels covering `view_m` metres each way from it, north up. Told apart by `id` (the
/// pixels are not compared).
#[derive(Clone, Debug)]
pub struct TopView {
    pub id: u64,
    pub side: u32,
    pub view_m: f32,
    pub bgra: std::sync::Arc<Vec<u8>>,
}

impl PartialEq for TopView {
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.side, self.view_m) == (other.id, other.side, other.view_m)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Landing {
    Flying,
    /// Its X off the predicted point along the line of fire (beyond positive) and across it (right
    /// positive), in metres, read on a map at `m_per_px`; `far`: an X far off the prediction taken
    /// as its landing for want of a nearer one (drawn, left out of a group's mean and spread).
    Seen { along_m: f32, across_m: f32, m_per_px: f32, far: bool },
    /// No X seen for it.
    Unseen,
}

impl FlightShell {
    fn elapsed(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.fired_at).as_secs_f32()
    }
}

impl FlightCard {
    fn flying(&self) -> impl Iterator<Item = &FlightShell> {
        self.shells.iter().filter(|s| s.landed == Landing::Flying)
    }

    /// A cluster shell: its bomblets spread, so a group's mean and spread mean something;
    /// rockets and shells come down together.
    fn cluster(&self) -> bool {
        self.zone.is_some()
    }

    /// A group of several with some of it down has its results row.
    fn footer(&self) -> bool {
        self.shells.len() > 1 && self.shells.iter().any(|s| s.landed != Landing::Flying)
    }

    /// The Xs joined within reach of their predictions (`xs` less the far ones): a group's mean and
    /// spread.
    fn joined_xs(&self) -> Vec<((f32, f32), f32)> {
        self.shells
            .iter()
            .filter_map(|sh| match sh.landed {
                Landing::Seen { along_m, across_m, m_per_px, far: false } => Some(((sh.offset_m.0 + along_m, sh.offset_m.1 + across_m), m_per_px)),
                _ => None,
            })
            .collect()
    }

    /// The Xs seen: where each came down from the card's predicted landing (along, across; m) and
    /// the map it was read on (m per px).
    fn xs(&self) -> Vec<((f32, f32), f32)> {
        self.shells
            .iter()
            .filter_map(|sh| match sh.landed {
                Landing::Seen { along_m, across_m, m_per_px, .. } => Some(((sh.offset_m.0 + along_m, sh.offset_m.1 + across_m), m_per_px)),
                _ => None,
            })
            .collect()
    }
}

fn card_h(c: &FlightCard, folded: bool) -> f32 {
    if folded {
        FOLDED_H
    } else {
        HEADER_H + BODY_H + if c.footer() { FOOTER_H } else { 0.0 }
    }
}

/// The tallest a card gets.
const CARD_H_MAX: f32 = HEADER_H + BODY_H + FOOTER_H;

/// Each card's top in the stack (window px at scale 1), and the stack's height.
fn tops<'a>(cards: impl IntoIterator<Item = &'a FlightCard>, folded: bool) -> (Vec<f32>, f32) {
    let mut tops = Vec::new();
    let mut y = 0.0;
    for c in cards {
        if !tops.is_empty() {
            y += GAP;
        }
        tops.push(y);
        y += card_h(c, folded);
    }
    (tops, y)
}

/// A card's width at scale 1, with the view from above or without.
fn card_width(view: bool) -> f32 {
    if view { WIDTH as f32 } else { NARROW_WIDTH }
}

/// The window's size (px) for a stack `height` high (at scale 1) at `scale`.
fn window_size(height: f32, scale: f32, view: bool) -> (i32, i32) {
    ((card_width(view) * scale).ceil() as i32, (height * scale).ceil() as i32)
}

/// The largest the window gets: the most cards, each its tallest.
fn max_size(scale: f32) -> (i32, i32) {
    window_size(MAX_CARDS as f32 * CARD_H_MAX + (MAX_CARDS - 1) as f32 * GAP, scale, true)
}

/// The fold button of the card at `top` (window px at scale 1).
fn button_rect(top: f32, view: bool) -> D2D_RECT_F {
    let top = top + (HEADER_H - BUTTON) / 2.0 + 1.0;
    let right = card_width(view) - PAD;
    rect(right - BUTTON, top, right, top + BUTTON)
}

/// Where the header's right-hand text ends: left of the fold button.
fn text_right(view: bool) -> f32 {
    card_width(view) - PAD - BUTTON - 8.0
}

struct Font {
    format: IDWriteTextFormat,
    metrics: CapMetrics,
}

struct Fonts {
    distance: Font,
    small: Font,
    count_right: Font,
    unit_right: Font,
    result_right: Font,
    result_small_right: Font,
    footer: Font,
    legend: Font,
    legend_small: Font,
    says: Font,
}

pub struct FlightWindow {
    hwnd: HWND,
    surface: Surface,
    fonts: Fonts,
    shown: Option<FlightState>,
    drawn_in: crate::lang::Language,
    placed: Option<(i32, i32, i32, i32)>,
    drawn_at: Option<Instant>,
    capacity: f32,
    /// Redraws and their time since `take_draws`.
    draws: (u32, Duration),
    /// Each card's still parts as last drawn, and what they were drawn from.
    kept: RefCell<Vec<(StillKey, Kept)>>,
    /// The flying shells' pictures on this surface's device, by name.
    pictures: RefCell<Vec<(&'static str, Kept)>>,
    /// The trees' drawings on it.
    trees: scenery::Cache,
    /// The pointer over the window (window px) and the fold button under it.
    hover: Option<(i32, i32)>,
    hovered: Option<usize>,
    /// Where the button went down (window px at scale 1).
    press: Option<(f32, f32)>,
}

fn charge_colour(card: &FlightCard) -> D2D1_COLOR_F {
    let (r, g, b) = card.charge.as_ref().map_or(UNCHARGED_COLOR, |(_, i)| CHARGE_COLORS[usize::from((*i).min(2))]);
    rgba(r, g, b, 1.0)
}

/// The point of `points` (x ascending) at `x`, interpolated.
fn height_at(points: &[(f32, f32)], x: f32) -> f32 {
    match points.iter().position(|p| p.0 >= x) {
        Some(0) => points[0].1,
        Some(i) => {
            let (a, b) = (points[i - 1], points[i]);
            let k = if b.0 > a.0 { (x - a.0) / (b.0 - a.0) } else { 0.0 };
            a.1 + (b.1 - a.1) * k
        }
        None => points.last().map_or(0.0, |p| p.1),
    }
}

/// Where along `path` the shell is `elapsed` s after launch (the last point once it is there).
fn along_path(path: &[(f32, f32)], elapsed: f32) -> (f32, f32) {
    let f = (elapsed * PATH_HZ).max(0.0);
    let i = f.floor() as usize;
    if i + 1 >= path.len() {
        return path.last().copied().unwrap_or((0.0, 0.0));
    }
    let (a, b, k) = (path[i], path[i + 1], f - i as f32);
    (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k)
}

/// The step (m) a miss read on a map at `m_per_px` is given to.
fn step(m_per_px: f32) -> f32 {
    if m_per_px >= 5.0 {
        10.0
    } else if m_per_px >= 2.0 {
        5.0
    } else {
        1.0
    }
}

/// A miss in metres to the step the map it was read on allows.
fn rounded(m: f32, m_per_px: f32) -> i32 {
    let step = step(m_per_px);
    ((m.abs() / step).round() * step) as i32
}

/// "30 m long · 10 m right", each part only when it rounds to something.
pub fn miss_text(along_m: f32, across_m: f32, m_per_px: f32) -> String {
    miss_parts(along_m, across_m, m_per_px, " · ")
}

/// A miss's parts joined by `separator`, or "on the predicted point".
fn miss_parts(along_m: f32, across_m: f32, m_per_px: f32, separator: &str) -> String {
    let (along, across) = (rounded(along_m, m_per_px), rounded(across_m, m_per_px));
    let mut parts = Vec::new();
    if along > 0 {
        let m = along.to_string();
        parts.push(if along_m > 0.0 { tf("flight.long", &[&m]) } else { tf("flight.short", &[&m]) });
    }
    if across > 0 {
        let m = across.to_string();
        parts.push(if across_m > 0.0 { tf("flight.right", &[&m]) } else { tf("flight.left", &[&m]) });
    }
    if parts.is_empty() { t("flight.on_point").to_owned() } else { parts.join(separator) }
}

/// A group's results: how many are down; for a cluster shell also how far off their predictions
/// they came down on average and how widely they fell (the Xs' extent along and across the line of
/// fire). Other shells land together (a pod's rockets within a few metres): their Xs say it. With
/// each part's colour.
fn results(c: &FlightCard) -> Vec<(String, bool)> {
    let down = c.shells.iter().filter(|s| s.landed != Landing::Flying).count();
    let mut parts = vec![(tf("flight.down", &[&down.to_string()]), true)];
    if !c.cluster() {
        if c.xs().is_empty() {
            parts.push((t("flight.unseen").to_owned(), false));
        }
        return parts;
    }
    let misses: Vec<(f32, f32, f32)> = c
        .shells
        .iter()
        .filter_map(|sh| match sh.landed {
            Landing::Seen { along_m, across_m, m_per_px, far: false } => Some((along_m, across_m, m_per_px)),
            _ => None,
        })
        .collect();
    if misses.is_empty() {
        parts.push((t("flight.unseen").to_owned(), false));
        return parts;
    }
    // Rounded to the step of the coarsest map an X was read on.
    let coarse = misses.iter().map(|m| m.2).fold(0.0, f32::max);
    let k = misses.len() as f32;
    let (along, across) = (misses.iter().map(|m| m.0).sum::<f32>() / k, misses.iter().map(|m| m.1).sum::<f32>() / k);
    parts.push((tf("flight.mean", &[&miss_parts(along, across, coarse, t("flight.and"))]), true));
    let xs = c.joined_xs();
    if xs.len() >= 2 {
        let extent = |f: fn(&((f32, f32), f32)) -> f32| xs.iter().map(f).fold(f32::MIN, f32::max) - xs.iter().map(f).fold(f32::MAX, f32::min);
        let (a, b) = (rounded(extent(|x| x.0.0), coarse), rounded(extent(|x| x.0.1), coarse));
        // Xs within the map's step of each other: "under 10 m", not "0 × 0 m".
        let text = if a == 0 && b == 0 { tf("flight.spread_under", &[&format!("{:.0}", step(coarse))]) } else { tf("flight.spread", &[&a.to_string(), &b.to_string()]) };
        parts.push((text, false));
    }
    parts
}

/// A ring of the view from above: the blast's kill radius or its reach.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ring {
    Kill,
    Blast,
}

impl Ring {
    fn colour(self) -> D2D1_COLOR_F {
        let (r, g, b) = match self {
            Ring::Kill => KILL_COLOUR,
            Ring::Blast => BLAST_COLOUR,
        };
        rgba(r, g, b, 1.0)
    }

    /// The legend's entry for the ring `radius_m` wide.
    fn label(self, radius_m: f32) -> String {
        let m = format!("{radius_m:.0}");
        match self {
            Ring::Kill => tf("flight.ring_kill", &[&m]),
            Ring::Blast => tf("flight.ring_blast", &[&m]),
        }
    }
}

/// The rings a shell's `blast` (kill radius, reach) draws, inner first, with their radii (m). A
/// cluster shell (no kill radius) draws none: where its bomblets come down is not a circle.
fn rings(blast: Option<(f32, f32)>) -> Vec<(Ring, f32)> {
    match blast {
        Some((kill, reach)) if kill > 0.0 => vec![(Ring::Kill, kill), (Ring::Blast, reach)],
        _ => Vec::new(),
    }
}


impl FlightWindow {
    pub fn new(graphics: &Rc<Graphics>) -> windows::core::Result<Self> {
        let (w, h) = max_size(1.0);
        let hwnd = window::create_interactive(w, h)?;
        let surface = Surface::new(graphics, hwnd, w as u32, h as u32)?;
        Self::with_surface(hwnd, surface)
    }

    /// The stack drawn offscreen where it would show, as at `now`.
    pub fn render_offscreen(graphics: &Rc<Graphics>, state: &FlightState, now: Instant) -> windows::core::Result<crate::Layer> {
        let (sw, sh) = max_size(state.scale.max(1.0));
        let window = Self::with_surface(HWND::default(), Surface::offscreen(graphics, sw as u32, sh as u32)?)?;
        let (w, h) = window_size(tops(state.cards.iter().take(MAX_CARDS), state.folded).1, state.scale, state.view);
        window.draw(state, now)?;
        let full = window.surface.pixels()?;
        let row = sw as usize * 4;
        let bgra = (0..h as usize).flat_map(|y| full[y * row..y * row + w as usize * 4].iter().copied()).collect();
        Ok(crate::Layer { x: state.right - w, y: state.top, width: w as u32, height: h as u32, bgra })
    }

    fn with_surface(hwnd: HWND, surface: Surface) -> windows::core::Result<Self> {
        let font = |size: f32, weight: DWRITE_FONT_WEIGHT, align: DWRITE_TEXT_ALIGNMENT| -> windows::core::Result<Font> {
            let format = surface.text_format(size, weight, align)?;
            let metrics = surface.cap_metrics(&format)?;
            Ok(Font { format, metrics })
        };
        let (l, r) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING);
        let (reg, med, bold) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_BOLD);
        let fonts = Fonts {
            distance: font(17.0, med, l)?,
            small: font(13.0, reg, l)?,
            count_right: font(22.0, bold, r)?,
            unit_right: font(14.0, med, r)?,
            result_right: font(15.0, med, r)?,
            result_small_right: font(13.0, med, r)?,
            footer: font(13.0, med, l)?,
            legend: font(10.5, med, l)?,
            legend_small: font(9.0, med, l)?,
            says: font(13.0, med, l)?,
        };
        Ok(Self {
            hwnd,
            surface,
            fonts,
            shown: None,
            drawn_in: crate::lang::Language::English,
            placed: None,
            drawn_at: None,
            capacity: 1.0,
            draws: (0, Duration::ZERO),
            kept: RefCell::new(Vec::new()),
            pictures: RefCell::new(Vec::new()),
            trees: scenery::Cache::default(),
            hover: None,
            hovered: None,
            press: None,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// The surface made again after a device loss, the shown stack redrawn.
    pub fn rebuild(&mut self) -> windows::core::Result<()> {
        self.surface.rebuild()?;
        self.kept.borrow_mut().clear();
        self.pictures.borrow_mut().clear();
        self.trees.clear();
        match self.shown.take() {
            Some(shown) => self.show(Some(&shown)),
            None => Ok(()),
        }
    }

    pub fn show(&mut self, state: Option<&FlightState>) -> windows::core::Result<()> {
        let Some(state) = state.filter(|s| !s.cards.is_empty()) else {
            if self.shown.take().is_some() {
                window::hide(self.hwnd);
                self.placed = None;
                self.hover = None;
                self.hovered = None;
                self.press = None;
            }
            return Ok(());
        };
        if self.shown.as_ref() == Some(state) && self.drawn_in == crate::lang::language() {
            return Ok(());
        }
        self.shown = Some(state.clone());
        self.drawn_in = crate::lang::language();
        self.hovered = self.button_at(self.hover);
        self.redraw(Instant::now())
    }

    /// The fold button under `at` (window px).
    fn button_at(&self, at: Option<(i32, i32)>) -> Option<usize> {
        let state = self.shown.as_ref()?;
        let (x, y) = at?;
        let p = ((x as f32 / state.scale) as i32, (y as f32 / state.scale) as i32);
        tops(state.cards.iter().take(MAX_CARDS), state.folded).0.iter().position(|&top| inside(&button_rect(top, state.view), p))
    }

    /// The pointer moved to `at` (window px), or left the window (`None`).
    pub fn hover(&mut self, at: Option<(i32, i32)>) -> windows::core::Result<()> {
        self.hover = at;
        let hovered = self.button_at(at);
        if hovered != self.hovered {
            self.hovered = hovered;
            self.redraw(Instant::now())?;
        }
        Ok(())
    }

    /// The button went down at `at` (window px).
    pub fn press(&mut self, at: (i32, i32)) {
        self.press = self.button_at(Some(at)).map(|_| (at.0 as f32, at.1 as f32));
    }

    /// Capture was lost or cancelled: drop any pending click.
    pub fn cancel(&mut self) {
        self.press = None;
    }

    /// The button came up: a press on a fold button folds or unfolds the stack.
    pub fn release(&mut self) -> Option<PanelAction> {
        let folded = self.shown.as_ref()?.folded;
        self.press.take().map(|_| PanelAction::Set(Setting::FlightFold(!folded)))
    }

    /// How soon to redraw while shells fly (`None`: nothing moves): the fastest crosses the card
    /// in its flight time, and moves about `STEP_PX` a redraw; a folded stack only counts down.
    fn frame(state: &FlightState) -> Option<Duration> {
        let span = (PROFILE_RIGHT - PAD) * state.scale;
        let fastest = state.cards.iter().flat_map(|c| c.flying()).map(|sh| sh.time_s).fold(f32::INFINITY, f32::min);
        if !fastest.is_finite() {
            return None;
        }
        Some(if state.folded { FRAME_SLOW } else { Duration::from_secs_f32(STEP_PX * fastest.max(0.1) / span).clamp(FRAME, FRAME_SLOW) })
    }

    /// When the next redraw is due while shells fly (`None`: nothing moves).
    pub fn next_frame(&self) -> Option<Instant> {
        let frame = self.shown.as_ref().and_then(Self::frame)?;
        Some(self.drawn_at.map_or_else(Instant::now, |at| at + frame))
    }

    /// Redraws while a shell flies; returns whether it drew.
    pub fn tick(&mut self, now: Instant) -> windows::core::Result<bool> {
        let Some(frame) = self.shown.as_ref().and_then(Self::frame) else { return Ok(false) };
        if self.drawn_at.is_some_and(|at| now.saturating_duration_since(at) < frame) {
            return Ok(false);
        }
        self.redraw(now)?;
        Ok(true)
    }

    /// Redraws and their total time since the last call.
    pub fn take_draws(&mut self) -> (u32, Duration) {
        std::mem::take(&mut self.draws)
    }

    /// The time `frames` redraws of `state` take offscreen, a shell's flight apart.
    pub fn draw_cost(graphics: &Rc<Graphics>, state: &FlightState, frames: u32) -> windows::core::Result<Duration> {
        let (sw, sh) = max_size(state.scale.max(1.0));
        let window = Self::with_surface(HWND::default(), Surface::offscreen(graphics, sw as u32, sh as u32)?)?;
        let start = Instant::now();
        for i in 0..frames {
            window.draw(state, start + FRAME * i)?;
        }
        Ok(start.elapsed())
    }

    fn redraw(&mut self, now: Instant) -> windows::core::Result<()> {
        let started = Instant::now();
        let Some(state) = self.shown.clone() else { return Ok(()) };
        if state.scale > self.capacity {
            let (w, h) = max_size(state.scale);
            self.surface.resize_window((w as u32, h as u32))?;
            self.capacity = state.scale;
        }
        self.draw(&state, now)?;
        let (w, h) = window_size(tops(state.cards.iter().take(MAX_CARDS), state.folded).1, state.scale, state.view);
        let at = (state.right - w, state.top, w, h);
        if self.placed != Some(at) {
            window::place_sized(self.hwnd, at.0, at.1, at.2, at.3);
            self.placed = Some(at);
        }
        self.drawn_at = Some(now);
        self.draws.0 += 1;
        self.draws.1 += started.elapsed();
        Ok(())
    }

    fn txt(&self, text: &str, font: &Font, left: f32, right: f32, cy: f32, color: D2D1_COLOR_F) {
        self.surface.text_on_caps(text, &font.format, &font.metrics, left, right, cy, color);
    }

    fn width(&self, text: &str, font: &Font) -> windows::core::Result<f32> {
        self.surface.text_width(text, &font.format)
    }

    fn draw(&self, state: &FlightState, now: Instant) -> windows::core::Result<()> {
        let s = &self.surface;
        s.set_scale(state.scale);
        // Each card's still parts are kept in a bitmap while they stay the same; only what moves
        // is drawn on every redraw (redrawing all of it took about three times as long).
        let cards: Vec<&FlightCard> = state.cards.iter().take(MAX_CARDS).collect();
        let (tops, _) = tops(cards.iter().copied(), state.folded);
        {
            let mut kept = self.kept.borrow_mut();
            kept.truncate(cards.len());
            let language = crate::lang::language();
            for (i, card) in cards.iter().enumerate() {
                let key = StillKey::of(card, state.scale, state.folded, state.view, language);
                if kept.get(i).is_some_and(|k| k.0 == key) {
                    continue;
                }
                let size = ((card_width(state.view) * state.scale).ceil() as u32, (card_h(card, state.folded) * state.scale).ceil() as u32);
                let bitmap = s.keep(size, |_| self.still(card, state.folded, state.view))?;
                if i < kept.len() {
                    kept[i] = (key, bitmap);
                } else {
                    kept.push((key, bitmap));
                }
            }
        }
        s.started(|| {
            let kept = self.kept.borrow();
            for (i, card) in cards.iter().enumerate() {
                let top = tops[i];
                s.draw_kept(&kept[i].1, (0.0, top));
                self.moving(card, top, now, state.folded, state.view)?;
                self.button(i, top, state.folded, state.view);
            }
            Ok(())
        })
    }

    /// Card `i`'s fold button: a square key like the plan panel's TERRAIN toggle, its chevron
    /// pointing where the card goes (up: fold, down: unfold).
    fn button(&self, i: usize, top: f32, folded: bool, view: bool) {
        let p = palette();
        let s = &self.surface;
        let r = button_rect(top, view);
        let hovered = self.hovered == Some(i);
        if hovered {
            s.fill_rect(r, p.hover);
        }
        s.stroke_rect(rect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5), if hovered { p.white } else { rgba(235, 238, 228, 0.43) }, 1.0);
        let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
        let d = if folded { 1.0 } else { -1.0 };
        s.line((cx - 5.0, cy - 2.5 * d), (cx, cy + 2.5 * d), p.white, 2.0);
        s.line((cx, cy + 2.5 * d), (cx + 5.0, cy - 2.5 * d), p.white, 2.0);
    }

    /// The game's bag capsule for a charge: three pills, `bags` filled.
    fn pills(&self, x: f32, cy: f32, bags: u8, color: D2D1_COLOR_F) {
        self.surface.charge_bags(x, cy, bags, color);
    }

    /// The card's parts that stay as they are while it shows, its top at 0: the card, distance
    /// and charge, how many and how they came down, and unless folded the ground, the whole path,
    /// the gun, the predicted landing, the Xs, the view from above and a group's results.
    fn still(&self, c: &FlightCard, folded: bool, view: bool) -> windows::core::Result<()> {
        let p = palette();
        let s = &self.surface;
        let f = &self.fonts;
        let w = card_width(view);
        let text_right = text_right(view);
        let colour = charge_colour(c);
        s.fill_rect(rect(0.0, 0.0, w, card_h(c, folded)), rgba(14, 17, 19, 0.80));
        // A thin line of the charge's colour along the top edge: which card is which charge at a glance.
        s.fill_rect(rect(0.0, 0.0, w, 2.0), D2D1_COLOR_F { a: 0.85, ..colour });
        let cy = HEADER_H / 2.0 + 1.0;
        let n = c.shells.len();
        let seen = c.shells.iter().filter(|sh| matches!(sh.landed, Landing::Seen { .. })).count();
        let flying = c.flying().count();
        // How it came down, on the right once all are down: a group says how many Xs were seen
        // (its results row says the rest).
        let result = (flying == 0).then(|| {
            if n > 1 {
                (tf("flight.x_seen", &[&seen.to_string()]), p.white)
            } else if let Some(Landing::Seen { along_m, across_m, m_per_px, .. }) = c.shells.first().map(|sh| sh.landed) {
                (miss_text(along_m, across_m, m_per_px), p.white)
            } else {
                (t("flight.unseen").to_owned(), p.grey)
            }
        });
        // A group: how many, a pod's as how many are in flight while they fly.
        let count = (n > 1).then(|| {
            if c.salvo && flying > 0 {
                tf("flight.in_flight", &[&flying.to_string()])
            } else if c.kind.as_deref() == Some("ROCKET") {
                tf("flight.rockets", &[&n.to_string()])
            } else {
                tf("flight.shots", &[&n.to_string()])
            }
        });
        let distance = format!("{:.0} m", c.distance_m);
        let distance_w = self.width(&distance, &f.distance)?;
        let count_w = match &count {
            Some(text) => self.width(text, &f.small)?,
            None => 0.0,
        };
        let pills_w = if c.charge.is_some() { 3.0 * 8.0 + 8.0 } else { 0.0 };
        let left_end = PAD + distance_w + 12.0 + pills_w + count_w;
        // The result fits beside the rest, in a smaller size if need be.
        let mut result_font = &f.result_right;
        if let Some((text, _)) = &result
            && self.width(text, &f.result_right)? > text_right - left_end - 10.0
        {
            result_font = &f.result_small_right;
        }
        self.txt(&distance, &f.distance, PAD, w, cy, p.white);
        let mut x = PAD + distance_w + 12.0;
        // The charge as its bag capsule only, in the path's colour: its name (Low, High) beside a
        // drawn path read as the arc's height.
        if let Some((_, index)) = &c.charge {
            self.pills(x, cy, index + 1, colour);
            x += pills_w;
        }
        if let Some(text) = &count {
            self.txt(text, &f.small, x, w, cy, p.grey);
        }
        if let Some((text, colour)) = &result {
            self.txt(text, result_font, text_right - 260.0, text_right, cy, *colour);
        }
        if folded {
            return Ok(());
        }

        let g = Frame::of(c, 0.0);
        let ink = rgba(INK.0, INK.1, INK.2, 0.9);
        let yellow = rgba(X_COLOUR.0, X_COLOUR.1, X_COLOUR.2, 1.0);
        if let Some(scene) = &c.scene {
            self.scene_profile(c, scene, &g)?;
        } else {
            s.clipped(rect(g.left - 6.0, g.top - 6.0, g.right + 6.0, g.bottom + 1.0), || {
                let mut outline: Vec<(f32, f32)> = vec![(g.x(0.0), g.bottom)];
                outline.extend(c.ground.iter().map(|&(x, h)| (g.x(x), g.y(h))));
                outline.push((g.x(g.ground_end), g.bottom));
                s.polygon(&outline, Some(rgba(206, 210, 203, 0.14)), None)?;
                let ridge: Vec<(f32, f32)> = c.ground.iter().map(|&(x, h)| (g.x(x), g.y(h))).collect();
                if ridge.len() >= 2 {
                    s.polyline(&ridge, rgba(235, 238, 228, 0.62), 1.5)?;
                }
                // The water; houses and other things to scale as on the plan panel (they stop a shell: it
                // may come down on a roof); trees as small icons, the stand the path may meet amber over it.
                let (sx, sy) = (|m: f32| g.x(m), |h: f32| g.y(h));
                let slack = 3.0 * g.end / (g.right - g.left);
                let hit = c.hit_m.and_then(|m| c.obstacles.iter().position(|o| o.kind == ObstacleKind::Tree && m >= o.from_m - slack && m <= o.to_m + slack));
                crate::plan::draw_water(s, &c.ground, &c.obstacles, &sx, &sy, g.bottom)?;
                let blocks: Vec<crate::plan::ProfileObstacle> = c.obstacles.iter().filter(|o| matches!(o.kind, ObstacleKind::House | ObstacleKind::Other)).cloned().collect();
                crate::plan::draw_obstacles(s, &c.ground, &blocks, &sx, &sy, g.top - 2.0, &[], false, 1.0)?;
                crate::plan::draw_trees_compact(s, &c.ground, &c.obstacles, &sx, &sy, &|i| Some(i) != hit, false)?;
                // The path: dashed and faint while a shell is still on it (the flown part is drawn solid
                // over it as it goes); once all are down, solid and a little dimmer.
                let all: Vec<(f32, f32)> = g.points(c).iter().map(|&(_, q)| q).collect();
                if all.len() >= 2 {
                    if c.flying().next().is_some() {
                        s.dashed_polyline(&all, D2D1_COLOR_F { a: 0.5, ..colour }, 1.5, (6.0, 5.0))?;
                    } else {
                        s.polyline(&all, D2D1_COLOR_F { a: 0.7, ..colour }, 2.0)?;
                    }
                }
                crate::plan::draw_trees_compact(s, &c.ground, &c.obstacles, &sx, &sy, &|i| Some(i) == hit, true)?;
                Ok(())
            })?;
            // The gun, and the predicted landing as the map's white sight.
            s.circle(g.x(0.0), g.y(0.0), 3.5, p.white);
            self.landing_sight(g.x(c.distance_m), g.y(c.landing_m), None);
            if c.no_disperse {
                self.txt(t("flight.no_disperse"), &self.fonts.says, PAD + 8.0, PROFILE_RIGHT, HEADER_H + BODY_H - 13.0, p.amber);
            }
        }
        // The Xs where the game drew them along the line, in its yellow; past the frame an arrow.
        // One on a point where something stops the shell for certain is marked by the cross there.
        let ground = c.scene.as_ref().map_or(&c.ground, |scene| &scene.scenery.ground);
        let struck = c.scene.as_ref().and_then(|scene| scene.meets.stop).filter(|stop| stop.name != ThingName::Ground);
        for sh in &c.shells {
            let Landing::Seen { along_m, across_m, m_per_px, .. } = sh.landed else { continue };
            let at_m = c.distance_m + sh.offset_m.0 + along_m;
            if struck.is_some() && rounded(sh.offset_m.0 + along_m, m_per_px) == 0 && rounded(sh.offset_m.1 + across_m, m_per_px) == 0 {
                continue;
            }
            if at_m > g.end {
                let gy = g.y(height_at(ground, g.ground_end)) - 8.0;
                let tip = g.right + 8.0;
                s.triangle([(tip - 11.0, gy - 8.0), (tip + 1.5, gy), (tip - 11.0, gy + 8.0)], ink)?;
                s.triangle([(tip - 9.0, gy - 5.5), (tip, gy), (tip - 9.0, gy + 5.5)], yellow)?;
                continue;
            }
            let (cx, cy) = (g.x(at_m), g.y(height_at(ground, at_m)));
            let arm = 5.5;
            for (dx, dy) in [(1.0, 1.0), (1.0, -1.0)] {
                s.line((cx - arm * dx, cy - arm * dy), (cx + arm * dx, cy + arm * dy), ink, 5.0);
            }
            for (dx, dy) in [(1.0, 1.0), (1.0, -1.0)] {
                s.line((cx - arm * dx, cy - arm * dy), (cx + arm * dx, cy + arm * dy), yellow, 2.5);
            }
        }
        if view {
            self.top_view(c)?;
        }
        if c.footer() {
            // The results row under a thin rule: down, mean miss, spread.
            let y = HEADER_H + BODY_H;
            s.fill_rect(rect(PAD, y - 2.0, w - PAD, y - 1.0), rgba(235, 238, 228, 0.16));
            let cy = y + FOOTER_H / 2.0 - 2.0;
            let right = w - PAD;
            let mut x = PAD;
            for (i, (text, bright)) in results(c).iter().enumerate() {
                if x >= right {
                    break;
                }
                if i > 0 {
                    // Measured widths leave out spaces at the ends: the gaps are fixed instead.
                    x += 8.0;
                    if x >= right {
                        break;
                    }
                    self.txt("·", &f.footer, x, right, cy, p.dim);
                    x += self.width("·", &f.footer)? + 8.0;
                    if x >= right {
                        break;
                    }
                }
                self.txt(text, &f.footer, x, right, cy, if *bright { p.white } else { p.grey });
                x += self.width(text, &f.footer)?;
            }
        }
        Ok(())
    }

    /// The predicted landing as the map's white sight; `fill`: its middle covers what is behind.
    fn landing_sight(&self, lx: f32, ly: f32, fill: Option<D2D1_COLOR_F>) {
        let p = palette();
        let s = &self.surface;
        let ink = rgba(INK.0, INK.1, INK.2, 0.9);
        s.ring(lx, ly, 6.0, ink, 3.5);
        if let Some(fill) = fill {
            s.circle(lx, ly, 5.5, fill);
        }
        s.ring(lx, ly, 6.0, p.white, 1.5);
        for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            s.line((lx + dx * 8.0, ly + dy * 8.0), (lx + dx * 11.0, ly + dy * 11.0), p.white, 1.5);
        }
    }

    /// The profile over our own map data: the ground, what stands on the line as the line cuts it,
    /// the path to where it ends (a red cross where something surely stops it), a ring on the path
    /// at the first thing that may, and the words for it underneath.
    fn scene_profile(&self, c: &FlightCard, scene: &CardScene, g: &Frame) -> windows::core::Result<()> {
        let p = palette();
        let s = &self.surface;
        let ink = rgba(INK.0, INK.1, INK.2, 0.9);
        let (x, y) = (|m: f32| g.x(m), |h: f32| g.y(h));
        let chart = Chart { x: &x, y: &y, ky: g.heights.near_ground() };
        let colour_of = charge_colour(c);
        let screen: Vec<(f32, f32)> = g.points(c).iter().map(|&(_, q)| q).collect();
        let upto = screen.last().map_or(g.x(c.distance_m), |q| q.0);
        let path_at = |px: f32| -> Option<f32> {
            (px <= upto).then(|| height_at(&screen, px.max(screen.first().map_or(px, |q| q.0))))
        };
        let ceiling = g.top - SCENE_HEAD;
        s.clipped(rect(g.left - 6.0, ceiling, g.right + 6.0, g.bottom + 1.0), || {
            let line = chart.ground_line(&scene.scenery.ground, 0.0, g.ground_end);
            let mut outline: Vec<(f32, f32)> = vec![(g.x(0.0), g.bottom)];
            outline.extend(line.iter().copied());
            outline.push((g.x(g.ground_end), g.bottom));
            s.polygon(&outline, Some(rgba(206, 210, 203, 0.14)), None)?;
            scenery::draw_water(s, &scene.scenery, &chart, g.ground_end)?;
            let shown = Shown { meets: &scene.meets, quiet: scene.quiet, path: &path_at, from_m: 0.0, to_m: g.end };
            scenery::draw_silhouettes(s, &self.trees, &scene.scenery, &chart, &shown, ceiling)?;
            s.polyline(&line, rgba(235, 238, 228, 0.62), 1.5)?;
            // Dark under the path where it crosses what stands there.
            if screen.len() >= 2 {
                s.polyline(&screen, rgba(INK.0, INK.1, INK.2, 0.6), 4.0)?;
                if c.flying().next().is_some() {
                    s.dashed_polyline(&screen, D2D1_COLOR_F { a: 0.55, ..colour_of }, 1.5, (6.0, 5.0))?;
                } else {
                    s.polyline(&screen, D2D1_COLOR_F { a: 0.8, ..colour_of }, 2.0)?;
                }
            }
            if let Some(t) = scene.meets.may.first().and_then(|&i| scene.scenery.things.get(i)) {
                let (rx, ry) = (g.x(t.along_m), g.y(height_at(&c.path, t.along_m)));
                s.circle(rx, ry, 3.5, ink);
                s.ring(rx, ry, 3.5, colour(scenery::MAY, 1.0), 1.6);
            }
            s.circle(g.x(0.0), g.y(0.0), 3.5, p.white);
            let (lx, ly) = (g.x(c.distance_m), g.y(c.landing_m));
            self.landing_sight(lx, ly, Some(ink));
            // What is in the way stands nearer than where the shell comes down.
            scenery::draw_in_way(s, &self.trees, &scene.scenery, &chart, &scene.meets, rect(lx - 12.0, ly - 12.0, lx + 12.0, ly + 12.0))?;
            if let Some(stop) = scene.meets.stop.filter(|stop| scene.blocked || stop.name != ThingName::Ground) {
                let (cx, cy) = (g.x(stop.x_m), g.y(stop.y_m));
                let arm = 5.0;
                for (w, colour) in [(4.4, ink), (2.4, colour(scenery::BLOCK, 1.0))] {
                    for (dx, dy) in [(1.0, 1.0), (1.0, -1.0)] {
                        s.line((cx - arm * dx, cy - arm * dy), (cx + arm * dx, cy + arm * dy), colour, w);
                    }
                }
            }
            Ok(())
        })?;
        let says_y = HEADER_H + BODY_H - 13.0;
        match (scene.says(), c.no_disperse) {
            (Some((text, colour)), false) => self.txt(&text, &self.fonts.says, PAD + 8.0, PROFILE_RIGHT, says_y, colour),
            (Some((text, colour)), true) => {
                let mut x = PAD + 8.0;
                self.txt(&text, &self.fonts.says, x, PROFILE_RIGHT, says_y, colour);
                x += self.width(&text, &self.fonts.says)? + 6.0;
                self.txt("·", &self.fonts.says, x, PROFILE_RIGHT, says_y, p.dim);
                x += self.width("·", &self.fonts.says)? + 6.0;
                self.txt(t("flight.no_disperse"), &self.fonts.says, x, PROFILE_RIGHT, says_y, p.amber);
            }
            (None, true) => self.txt(t("flight.no_disperse"), &self.fonts.says, PAD + 8.0, PROFILE_RIGHT, says_y, p.amber),
            (None, false) => {}
        }
        Ok(())
    }

    /// The view from above, north up as on the game's maps: the ground around the predicted
    /// landing (the sight in the middle) in a rounded frame darkened towards its edges, the shell's
    /// track coming in from the gun's side in the path's colour, the blast's rings each in its own
    /// colour with their names in the bottom corners, and the Xs.
    fn top_view(&self, c: &FlightCard) -> windows::core::Result<()> {
        let p = palette();
        let s = &self.surface;
        let (x0, y0) = (TOP_X, HEADER_H + BODY_INSET);
        let frame = rect(x0, y0, x0 + TOP_SIZE, y0 + TOP_SIZE);
        let view_m = match &c.top {
            Some(top) => {
                s.rounded_image(&top.bgra, top.side, frame, TOP_CORNER)?;
                top.view_m
            }
            None => {
                s.rounded(frame, TOP_CORNER, Some(rgba(58, 64, 56, 1.0)), None);
                match (c.zone.as_ref().and_then(|z| z.bounds()), c.blast) {
                    (Some(b), _) => (b.0.abs().max(b.1.abs()).max(b.2.abs()).max(b.3.abs()) * 1.1).max(TOP_VIEW_PLAIN_M),
                    (None, Some((_, reach))) => (reach * 1.3).max(1.0),
                    (None, None) => TOP_VIEW_PLAIN_M,
                }
            }
        };
        s.vignette(frame, TOP_CORNER, TOP_SIZE * 0.72, 0.58, rgba(10, 12, 14, 0.55))?;
        let k = TOP_SIZE / (2.0 * view_m);
        let (cx, cy) = (x0 + TOP_SIZE / 2.0, y0 + TOP_SIZE / 2.0);
        let ink = rgba(INK.0, INK.1, INK.2, 0.9);
        // A soft dark edge under each mark: two wider strokes, fainter outside.
        let halo = [(3.2, rgba(6, 8, 10, 0.22)), (1.8, rgba(6, 8, 10, 0.4))];
        // On screen, the line of fire towards the target and its right; along/across offsets
        // turned into px from the sight.
        let a = c.azimuth.to_radians();
        let (fx, fy) = (a.sin(), -a.cos());
        let (rx, ry) = (-fy, fx);
        let at = |along: f32, across: f32| ((along * fx + across * rx) * k, (along * fy + across * ry) * k);
        let rings = rings(c.blast);
        s.clipped(frame, || {
            // A cluster shell: where its bomblets come down, under the track and the marks.
            if let Some(z) = &c.zone {
                zone::draw(s, &z.through(|(e, south)| (cx + e * k, cy + south * k)))?;
            }
            for &(ring, radius_m) in &rings {
                let (r, colour) = (radius_m * k, ring.colour());
                let (width, dash) = match ring {
                    Ring::Kill => {
                        s.circle(cx, cy, r, D2D1_COLOR_F { a: 0.12, ..colour });
                        (1.6, None)
                    }
                    Ring::Blast => (1.3, Some((4.0, 3.0))),
                };
                for (grow, dark) in halo {
                    s.styled_ring(cx, cy, r, dark, width + grow, dash)?;
                }
                s.styled_ring(cx, cy, r, colour, width, dash)?;
            }
            // The shell's track over the ground, fading in from the gun's side to an arrowhead at the
            // kill ring (the ground inside it left to the Xs).
            let colour = charge_colour(c);
            let kill_px = rings.iter().find(|r| r.0 == Ring::Kill).map_or(0.0, |r| r.1 * k);
            let stop = (kill_px + 3.0).clamp(12.0, TRACK_FROM - 8.0);
            let from = (cx - fx * TRACK_FROM, cy - fy * TRACK_FROM);
            let tip = (cx - fx * stop, cy - fy * stop);
            let full = ((TRACK_FROM - TRACK_FULL) / (TRACK_FROM - stop)).clamp(0.0, 1.0);
            for (grow, dark) in halo {
                s.faded_line(from, tip, dark, 2.2 + grow, full)?;
            }
            s.faded_line(from, tip, colour, 2.2, full)?;
            let (bx, by, nx, ny) = (tip.0 - fx * 6.0, tip.1 - fy * 6.0, -fy, fx);
            let head = |grow: f32| [(tip.0 + fx * grow, tip.1 + fy * grow), (bx - fx * grow + nx * (3.6 + grow), by - fy * grow + ny * (3.6 + grow)), (bx - fx * grow - nx * (3.6 + grow), by - fy * grow - ny * (3.6 + grow))];
            s.triangle(head(1.2), rgba(6, 8, 10, 0.45))?;
            s.triangle(head(0.0), colour)?;
            // The sight, as at the profile's end.
            let ticks = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)];
            for (grow, dark) in halo.iter().copied().chain([(0.0, p.white)]) {
                s.ring(cx, cy, 5.5, dark, 1.5 + grow);
                for (dx, dy) in ticks {
                    s.line((cx + dx * 7.5, cy + dy * 7.5), (cx + dx * 10.5, cy + dy * 10.5), dark, 1.5 + grow);
                }
            }
            // An X off the view sits at its edge as an arrow pointing out.
            let yellow = rgba(X_COLOUR.0, X_COLOUR.1, X_COLOUR.2, 1.0);
            let half = TOP_SIZE / 2.0 - 6.0;
            let inside = |dx: f32, dy: f32| half / dx.abs().max(dy.abs()).max(f32::EPSILON);
            let xs = c.xs();
            for &((along, across), _) in &xs {
                let (dx, dy) = at(along, across);
                let t = inside(dx, dy);
                if t < 1.0 {
                    let (tx, ty) = (cx + dx * t, cy + dy * t);
                    let len = dx.hypot(dy);
                    let (fx, fy, nx, ny) = (dx / len, dy / len, -dy / len, dx / len);
                    s.triangle([(tx + fx * 4.0, ty + fy * 4.0), (tx - fx * 3.0 + nx * 4.0, ty - fy * 3.0 + ny * 4.0), (tx - fx * 3.0 - nx * 4.0, ty - fy * 3.0 - ny * 4.0)], yellow)?;
                    continue;
                }
                let (x, y, arm) = (cx + dx, cy + dy, 3.0);
                for (w, colour) in [(3.6, ink), (1.6, yellow)] {
                    for (ax, ay) in [(1.0, 1.0), (1.0, -1.0)] {
                        s.line((x - arm * ax, y - arm * ay), (x + arm * ax, y + arm * ay), colour, w);
                    }
                }
            }
            // A cluster shell's group: the mean of its Xs (the others land together).
            let joined = c.joined_xs();
            if c.cluster() && joined.len() >= 2 {
                let n = joined.len() as f32;
                let (dx, dy) = at(joined.iter().map(|x| x.0.0).sum::<f32>() / n, joined.iter().map(|x| x.0.1).sum::<f32>() / n);
                let t = inside(dx, dy).min(1.0);
                let (x, y) = (cx + dx * t, cy + dy * t);
                s.circle(x, y, 3.2, ink);
                s.circle(x, y, 2.2, p.white);
            }
            // A cluster shell's: the outer outline's size in the bottom left corner, a mark of it
            // before.
            if let Some(z) = &c.zone {
                let amber = rgba(zone::AMBER.0, zone::AMBER.1, zone::AMBER.2, 1.0);
                let text = tf("flight.zone", &[&format!("{:.0}", z.length_m), &format!("{:.0}", z.width_m)]);
                let font = if self.width(&text, &self.fonts.legend)? + LEGEND_MARK + 2.0 * LEGEND_INSET <= TOP_SIZE { &self.fonts.legend } else { &self.fonts.legend_small };
                let (x, ly) = (x0 + LEGEND_INSET, y0 + TOP_SIZE - LEGEND_BOTTOM);
                let outline = rgba(8, 10, 12, 0.5);
                let mark = rect(x + 0.5, ly - 3.5, x + 7.5, ly + 3.5);
                s.rounded(mark, 2.0, None, Some((outline, 3.2)));
                s.rounded(mark, 2.0, Some(D2D1_COLOR_F { a: 0.25, ..amber }), Some((amber, 1.4)));
                s.outlined_on_caps(&text, &font.format, &font.metrics, x + LEGEND_MARK, x0 + TOP_SIZE, ly, amber, outline);
            }
            // Each ring's name and radius in a bottom corner, in its colour, a mark of it before: the
            // kill radius at the left, the reach at the right; smaller type when they would not fit.
            if !rings.is_empty() {
                let texts: Vec<String> = rings.iter().map(|&(ring, m)| ring.label(m)).collect();
                let fits = |font: &Font| -> windows::core::Result<bool> {
                    let used = texts.iter().map(|t| self.width(t, font)).sum::<windows::core::Result<f32>>()?;
                    Ok(used + texts.len() as f32 * LEGEND_MARK + 2.0 * LEGEND_INSET + LEGEND_GAP <= TOP_SIZE)
                };
                let font = if fits(&self.fonts.legend)? { &self.fonts.legend } else { &self.fonts.legend_small };
                let ly = y0 + TOP_SIZE - LEGEND_BOTTOM;
                let outline = rgba(8, 10, 12, 0.5);
                for (i, (&(ring, _), text)) in rings.iter().zip(&texts).enumerate() {
                    let colour = ring.colour();
                    let w = self.width(text, font)?;
                    let x = if i == 0 { x0 + LEGEND_INSET } else { x0 + TOP_SIZE - LEGEND_INSET - w - LEGEND_MARK };
                    let (mx, r) = (x + 4.0, 3.6);
                    s.ring(mx, ly, r, outline, 3.4);
                    match ring {
                        Ring::Kill => {
                            s.circle(mx, ly, r, D2D1_COLOR_F { a: 0.35, ..colour });
                            s.ring(mx, ly, r, colour, 1.4);
                        }
                        Ring::Blast => s.styled_ring(mx, ly, r, colour, 1.4, Some((2.2, 1.6)))?,
                    }
                    s.outlined_on_caps(text, &font.format, &font.metrics, x + LEGEND_MARK, x0 + TOP_SIZE, ly, colour, outline);
                }
            }
            Ok(())
        })
    }

    /// What moves, over the kept card at `top`: the seconds left (to the first and the last landing
    /// while several fly), and unless folded the flown part of the path and the shells in flight.
    fn moving(&self, c: &FlightCard, top: f32, now: Instant, folded: bool, view: bool) -> windows::core::Result<()> {
        let text_right = text_right(view);
        let left: Vec<(f32, f32)> = c.flying().map(|sh| ((sh.time_s - sh.elapsed(now)).max(0.0), (sh.time_s + sh.window_s - sh.elapsed(now)).max(0.0))).collect();
        let Some(next) = left.iter().map(|l| l.0).reduce(f32::min) else { return Ok(()) };
        let last = left.iter().map(|l| l.1).fold(next, f32::max);
        let p = palette();
        let s = &self.surface;
        let f = &self.fonts;
        let cy = top + HEADER_H / 2.0 + 1.0;
        let unit = " s";
        let uw = self.width(unit, &f.unit_right)?;
        self.txt(unit, &f.unit_right, text_right - uw - 2.0, text_right, cy, p.grey);
        let seconds = if last - next >= 0.1 { format!("{next:.1}–{last:.1}") } else { format!("{next:.1}") };
        self.txt(&seconds, &f.count_right, text_right - 200.0, text_right - uw, cy, if last > 0.0 { p.white } else { p.dim });
        if folded {
            return Ok(());
        }
        let g = Frame::of(c, top);
        let colour = charge_colour(c);
        // Shells known only within a window are not drawn: where they are is not known.
        let lead = c.flying().filter(|sh| sh.window_s <= 0.0).map(|sh| sh.elapsed(now)).fold(f32::NEG_INFINITY, f32::max);
        if !lead.is_finite() {
            return Ok(());
        }
        let reached = (lead * PATH_HZ).floor() as usize;
        let mut flown: Vec<(f32, f32)> = g.points(c).iter().take_while(|&&(i, _)| i <= reached).map(|&(_, q)| q).collect();
        let (hx, hy) = along_path(&c.path, lead);
        flown.push((g.x(hx), g.y(hy)));
        if flown.len() >= 2 {
            s.clipped(rect(g.left - 6.0, g.top - 6.0, g.right + 6.0, g.bottom + 1.0), || s.polyline(&flown, colour, 2.5))?;
        }
        // The shells: their type's icon turned along the path (a white dot for types without
        // one); one past its time waits at the landing. A pod's rounds behind the lead one are
        // dots, each where it is: how far apart they are is how fast they were fired.
        let sprite = c.kind.as_deref().and_then(crate::flight_shells::for_kind);
        let ink = rgba(INK.0, INK.1, INK.2, 0.9);
        s.clipped(rect(0.0, top + HEADER_H, TOP_X - 4.0, top + HEADER_H + BODY_H), || {
            let timed: Vec<&FlightShell> = c.flying().filter(|sh| sh.window_s <= 0.0).collect();
            let lead_index = timed.iter().enumerate().max_by(|a, b| a.1.elapsed(now).total_cmp(&b.1.elapsed(now))).map(|(i, _)| i);
            let dot = |i: usize| c.salvo && Some(i) != lead_index;
            for (_, sh) in timed.iter().enumerate().filter(|&(i, _)| dot(i)) {
                let (x, h) = along_path(&c.path, sh.elapsed(now));
                let (px, py) = (g.x(x), g.y(h));
                s.circle(px, py, 3.4, ink);
                s.circle(px, py, 2.6, p.white);
            }
            for (_, sh) in timed.iter().enumerate().filter(|&(i, _)| !dot(i)) {
                let e = sh.elapsed(now);
                let (x, h) = along_path(&c.path, e);
                let (px, py) = (g.x(x), g.y(h));
                match sprite {
                    Some(sp) => {
                        // The direction on screen: towards where it is a moment later (or from a
                        // moment before, once it waits at the end of its path).
                        let last = c.path.len().saturating_sub(1) as f32 / PATH_HZ;
                        let (e0, e1) = if e + 0.05 < last { (e, e + 0.05) } else { ((last - 0.05).max(0.0), last) };
                        let (a, b) = (along_path(&c.path, e0), along_path(&c.path, e1));
                        let degrees = (g.y(b.1) - g.y(a.1)).atan2(g.x(b.0) - g.x(a.0)).to_degrees();
                        let picture = self.picture(sp)?;
                        s.draw_turned(&picture, sp.anchor, (px, py), 1.0 / crate::flight_shells::store(), degrees);
                    }
                    None => {
                        s.circle(px, py, 8.0, rgba(255, 255, 255, 0.16));
                        s.circle(px, py, 5.0, ink);
                        s.circle(px, py, 3.5, p.white);
                    }
                }
            }
            Ok(())
        })
    }

    /// A flying shell's picture on this surface's device, made once.
    fn picture(&self, sp: &'static crate::flight_shells::Sprite) -> windows::core::Result<std::cell::Ref<'_, Kept>> {
        let index = {
            let mut pictures = self.pictures.borrow_mut();
            match pictures.iter().position(|(n, _)| *n == sp.name.as_str()) {
                Some(i) => i,
                None => {
                    pictures.push((sp.name.as_str(), self.surface.picture(&sp.bgra, sp.width, sp.height)?));
                    pictures.len() - 1
                }
            }
        };
        Ok(std::cell::Ref::map(self.pictures.borrow(), |p| &p[index].1))
    }
}

/// What a card's kept bitmap was drawn from: everything but the shells' launch times.
#[derive(Clone, Debug, PartialEq)]
struct StillKey {
    distance_m: f32,
    landing_m: f32,
    charge: Option<(String, u8)>,
    ground: Vec<(f32, f32)>,
    obstacles: Vec<crate::plan::ProfileObstacle>,
    hit_m: Option<f32>,
    path_len: usize,
    path_end: Option<(f32, f32)>,
    landed: Vec<(Landing, (f32, f32))>,
    kind: Option<String>,
    salvo: bool,
    blast: Option<(f32, f32)>,
    zone: Option<std::sync::Arc<Zone>>,
    no_disperse: bool,
    azimuth: f32,
    top: Option<TopView>,
    scene: Option<CardScene>,
    scale: f32,
    folded: bool,
    view: bool,
    language: crate::lang::Language,
}

impl StillKey {
    fn of(c: &FlightCard, scale: f32, folded: bool, view: bool, language: crate::lang::Language) -> Self {
        Self {
            distance_m: c.distance_m,
            landing_m: c.landing_m,
            charge: c.charge.clone(),
            ground: c.ground.clone(),
            obstacles: c.obstacles.clone(),
            hit_m: c.hit_m,
            path_len: c.path.len(),
            path_end: c.path.last().copied(),
            landed: c.shells.iter().map(|sh| (sh.landed, sh.offset_m)).collect(),
            kind: c.kind.clone(),
            salvo: c.salvo,
            blast: c.blast,
            zone: c.zone.clone(),
            no_disperse: c.no_disperse,
            azimuth: c.azimuth,
            top: c.top.clone(),
            scene: c.scene.clone(),
            scale,
            folded,
            view,
            language,
        }
    }
}

/// A card's profile frame: metres along and heights to px, as the plan panel's profile.
struct Frame {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    end: f32,
    ground_end: f32,
    heights: HeightScale,
}

impl Frame {
    fn of(c: &FlightCard, card_top: f32) -> Self {
        if let Some(scene) = &c.scene {
            return Self::of_scene(c, scene, card_top);
        }
        let (left, right) = (PAD + 4.0, PROFILE_RIGHT);
        let (top, bottom) = (card_top + HEADER_H + BODY_INSET, card_top + HEADER_H + BODY_INSET + TOP_SIZE - if c.no_disperse { SCENE_SAYS } else { 0.0 });
        let ground_end = c.ground.last().map_or(c.distance_m, |g| g.0);
        let end = ground_end.max(c.distance_m * 1.04).max(1.0);
        let (gmin, gmax) = c.ground.iter().map(|g| g.1).chain([0.0, c.landing_m]).fold((f32::MAX, f32::MIN), |(lo, hi), h| (lo.min(h), hi.max(h)));
        let apex = c.path.iter().map(|q| q.1).fold(f32::MIN, f32::max);
        Self { left, right, top, bottom, end, ground_end, heights: HeightScale::new(gmin, gmax, apex, c.distance_m, bottom - top) }
    }

    /// Over our own map data: the heights take in what is in the way, and the profile ends far
    /// enough past a struck building to hold it.
    fn of_scene(c: &FlightCard, scene: &CardScene, card_top: f32) -> Self {
        let (left, right) = (PAD + 4.0, PROFILE_RIGHT);
        let top = card_top + HEADER_H + SCENE_HEAD;
        let bottom = card_top + HEADER_H + BODY_H - SCENE_FOOT - if scene.has_words() || c.no_disperse { SCENE_SAYS } else { 0.0 };
        let ground = &scene.scenery.ground;
        let ground_last = ground.last().map_or(c.distance_m, |g| g.0);
        let mut end = (c.distance_m * 1.04).max(1.0);
        let apex = c.path.iter().map(|q| q.1).fold(f32::MIN, f32::max);
        let mut tallest = apex.max(c.landing_m);
        let struck = scene.meets.stop.and_then(|stop| Some((scene.scenery.sections.get(stop.section?)?, stop)));
        if let Some((section, _)) = struck {
            tallest = section.tops.iter().map(|t| t.1).fold(tallest, f32::max);
        }
        for t in scene.meets.may.iter().filter_map(|&i| scene.scenery.things.get(i)) {
            tallest = tallest.max(if t.name == ThingName::Tree { t.crown_top_m } else { t.top_m });
        }
        let range = |end: f32| {
            ground.iter().take_while(|g| g.0 <= end).map(|g| g.1).chain([0.0, c.landing_m]).fold((f32::MAX, f32::MIN), |(lo, hi), h| (lo.min(h), hi.max(h)))
        };
        let scale = |end: f32| {
            let (gmin, gmax) = range(end);
            if tallest - gmin > SCENE_LINEAR * (gmax - gmin).max(SCENE_RELIEF_M) {
                return HeightScale::new(gmin, gmax, tallest, c.distance_m, bottom - top);
            }
            let span = (tallest.max(gmax) - gmin).max(12.0);
            HeightScale::linear(gmin - 0.10 * span - 0.5, tallest.max(gmax).max(gmin + span) + 0.06 * span + 0.5, bottom - top)
        };
        if let Some((section, stop)) = struck
            && let Some(last) = section.tops.last()
        {
            let need = (last.0 + 0.5 - stop.x_m) * scale(end).near_ground() + 8.0;
            end = end.max((c.distance_m / (1.0 - need / (right - left)).max(1.0 / SCENE_ROOM)).min(c.distance_m * SCENE_ROOM));
        }
        let heights = scale(end);
        Self { left, right, top, bottom, end, ground_end: end.min(ground_last), heights }
    }

    fn x(&self, m: f32) -> f32 {
        self.left + (self.right - self.left) * m / self.end
    }

    fn y(&self, h: f32) -> f32 {
        self.bottom - self.heights.px(h)
    }

    /// The path's points a pixel or more apart (a point a frame is thousands for a lobbed shot),
    /// each with its index in the path.
    fn points(&self, c: &FlightCard) -> Vec<(usize, (f32, f32))> {
        let mut points: Vec<(usize, (f32, f32))> = Vec::new();
        for (i, &(x, h)) in c.path.iter().enumerate() {
            let q = (self.x(x), self.y(h));
            if points.last().is_none_or(|&(_, l)| (q.0 - l.0).hypot(q.1 - l.1) >= 1.0 || i + 1 == c.path.len()) {
                points.push((i, q));
            }
        }
        points
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_follows_its_path_in_time() {
        let path: Vec<(f32, f32)> = (0..=120).map(|i| (i as f32 * 10.0, 0.0)).collect();
        assert_eq!(along_path(&path, 0.0), (0.0, 0.0));
        assert_eq!(along_path(&path, 1.0), (600.0, 0.0));
        assert!((along_path(&path, 1.0 / 120.0).0 - 5.0).abs() < 1e-3);
        // Past its time it waits at the end.
        assert_eq!(along_path(&path, 5.0), (1200.0, 0.0));
    }

    #[test]
    fn misses_round_to_what_the_map_shows() {
        assert_eq!(rounded(34.0, 15.0), 30);
        assert_eq!(rounded(-7.0, 3.0), 5);
        assert_eq!(rounded(2.4, 0.8), 2);
        assert_eq!(rounded(4.0, 15.0), 0);
    }

    fn card(landed: &[Landing]) -> FlightCard {
        let now = Instant::now();
        FlightCard {
            distance_m: 1000.0,
            landing_m: 0.0,
            charge: None,
            kind: Some("HE".into()),
            ground: vec![(0.0, 0.0), (1100.0, 0.0)],
            obstacles: Vec::new(),
            hit_m: None,
            path: vec![(0.0, 0.0), (1000.0, 0.0)],
            salvo: false,
            blast: Some((20.0, 50.0)),
            zone: None,
            no_disperse: false,
            azimuth: 30.0,
            top: None,
            scene: None,
            shells: landed.iter().map(|&landed| FlightShell { fired_at: now, time_s: 5.0, landed, offset_m: (0.0, 0.0), window_s: 0.0 }).collect(),
        }
    }

    #[test]
    fn a_folded_stack_is_its_text_rows() {
        let seen = Landing::Seen { along_m: 10.0, across_m: -4.0, m_per_px: 1.0, far: false };
        let cards = [card(&[Landing::Flying]), card(&[seen, Landing::Flying]), card(&[Landing::Flying, Landing::Flying])];
        let (open_tops, open) = tops(&cards, false);
        let (folded_tops, folded) = tops(&cards, true);
        // A group with some of it down has its results row; one still all in flight does not.
        assert_eq!(open, 3.0 * (HEADER_H + BODY_H) + FOOTER_H + 2.0 * GAP);
        assert_eq!(folded, 3.0 * FOLDED_H + 2.0 * GAP);
        // Each card's button sits in its own text row.
        for tops in [open_tops, folded_tops] {
            for top in tops {
                let r = button_rect(top, true);
                assert!(r.top >= top && r.bottom <= top + HEADER_H, "{top}");
            }
        }
    }

    #[test]
    fn a_cluster_groups_results_come_from_its_xs() {
        let x = |along_m: f32, across_m: f32| Landing::Seen { along_m, across_m, m_per_px: 1.0, far: false };
        // An X far off taken for want of a nearer one stays out of the mean and spread.
        let landed = [x(-20.0, 4.0), x(-30.0, -2.0), x(-10.0, 1.0), Landing::Unseen, Landing::Seen { along_m: -1900.0, across_m: 3.0, m_per_px: 1.0, far: true }];
        let zone = crate::Zone { outer: Vec::new(), inner: Vec::new(), length_m: 200.0, width_m: 80.0 };
        let c = FlightCard { blast: None, zone: Some(std::sync::Arc::new(zone)), ..card(&landed) };
        let parts: Vec<String> = results(&c).into_iter().map(|p| p.0).collect();
        assert_eq!(parts.len(), 3);
        assert!(parts[0].contains('5'), "{parts:?}");
        // Mean 20 m short, 1 m right; spread 20 m along by 6 m across.
        assert!(parts[1].contains("20") && parts[1].contains('1'), "{parts:?}");
        assert!(parts[2].contains("20") && parts[2].contains('6'), "{parts:?}");
        // Other shells land together: only how many are down (and that none was seen, if so).
        assert_eq!(results(&card(&landed)).len(), 1);
        assert_eq!(results(&card(&[Landing::Unseen, Landing::Unseen])).len(), 2);
    }

    #[test]
    fn a_shell_draws_its_blast_rings_a_cluster_shell_none() {
        assert_eq!(rings(Some((17.0, 45.0))), vec![(Ring::Kill, 17.0), (Ring::Blast, 45.0)]);
        assert!(rings(Some((0.0, 60.0))).is_empty());
        assert!(rings(None).is_empty());
    }
}
