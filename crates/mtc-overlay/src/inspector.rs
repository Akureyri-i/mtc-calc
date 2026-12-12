//! The plan panel's line-of-fire section on a map of our own data: the whole line squeezed into a
//! strip (the ground, the arcs each with its charge, what stands on the line, what is in the way by
//! name), and below it the stretch that decides the shot enlarged to one scale both ways, with what
//! it says in words beside it. A box on the strip marks the stretch; other places in the way have
//! boxes of their own to click.

use std::sync::Arc;

use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL};

use crate::lang::{t, tf};
use crate::panel::{rect, PanelAction};
use crate::plan::{charge_color, ground_at, thousands, Font, HeightScale, PlanTerrain, ProfileArc, TerrainNote};
use crate::render::{rgba, Surface};
use crate::scenery::{self, colour, Cache, Chart, Paint, PathMeets, SceneStop, SceneThing, Scenery, Shown, ThingName, BLOCK, MAY};

/// The section's width, and its parts' heights: the squeezed line, its scale, the room between it
/// and the enlarged view, and under that (px).
const WIDTH: f32 = 448.0;
const STRIP_H: f32 = 64.0;
const AXIS_H: f32 = 22.0;
const GAP: f32 = 14.0;
const LENS_H: f32 = 126.0;
const LENS_W: f32 = 240.0;
const FOOT: f32 = 8.0;
/// Fence parts this near one another along the line are one fence.
const FENCE_RUN_M: f32 = 5.0;
/// Between the enlarged view and the words beside it.
const FACTS_GAP: f32 = 18.0;
/// Heights on the strip are linear while the arcs' tops stay within this many times the ground's
/// relief (at least `RELIEF_M`) of the lowest ground.
const LINEAR: f32 = 6.0;
const RELIEF_M: f32 = 25.0;

const GROUND_FILL: (u8, u8, u8) = (206, 210, 203);
const GROUND_LINE: (u8, u8, u8) = (235, 238, 228);
const ZOOM: (u8, u8, u8) = (235, 238, 228);
const CARD: (u8, u8, u8) = (14, 17, 19);
const GREY: (u8, u8, u8) = (201, 208, 211);
const DIM: (u8, u8, u8) = (138, 143, 140);
const BUILT: (u8, u8, u8) = (176, 166, 152);
const FENCE: (u8, u8, u8) = (156, 128, 110);

/// A line of fire over our own map data, for the terrain section.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanScene {
    pub scenery: Arc<Scenery>,
    /// For each of `PlanTerrain::arcs`.
    pub arcs: Vec<SceneArc>,
    /// The arc the section's line of words is about (`PlanTerrain::arcs`); `None`: nothing is in
    /// an arc's way.
    pub about: Option<usize>,
    /// Its stretch that decides the shot is enlarged below the line.
    pub enlarge: bool,
    /// The target's name.
    pub target: String,
    /// The gun position's own error (m).
    pub gun_error_m: f32,
    /// Which of the places in the way is enlarged, counted from the one that decides.
    pub spot: usize,
    /// The things the arcs pass by are drawn too.
    pub quiet: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneArc {
    /// The charge's name ("Medium"); `None` for a shell without charges.
    pub charge: Option<String>,
    pub meets: PathMeets,
}

/// A place in the way that can be enlarged.
#[derive(Clone, Debug, PartialEq)]
enum Spot {
    /// Where the arc surely stops.
    Stop,
    /// Things close together that it may hit (`Scenery::things`), nearest first.
    May(Vec<usize>),
}

/// The stretch the enlarged view shows: px a metre, and its left edge (m from the gun).
#[derive(Clone, Copy)]
struct Window {
    k: f32,
    x0: f32,
}

impl Window {
    fn to(self) -> f32 {
        self.x0 + LENS_W / self.k
    }

    /// Around a thing: a tree smaller than a fence, which is two metres high.
    fn thing(t: &SceneThing) -> Self {
        if t.name == ThingName::Tree {
            let k = (70.0 / (t.crown_top_m - t.foot_m).max(1.0)).min(4.4);
            Self { k, x0: t.along_m - LENS_W * 0.4 / k }
        } else {
            let k = (70.0 / (t.top_m - t.foot_m).max(1.0)).clamp(4.4, 11.0);
            Self { k, x0: t.along_m - LENS_W * 0.5 / k }
        }
    }

    /// Around where an arc stops.
    fn stop(scenery: &Scenery, stop: &SceneStop) -> Self {
        let k = match stop.section.and_then(|i| scenery.sections.get(i)) {
            Some(section) => {
                let roof = section.tops.iter().map(|t| t.1).fold(f32::MIN, f32::max);
                (70.0 / (roof - ground_at(&scenery.ground, stop.x_m)).max(1.0)).min(6.0)
            }
            None => 5.0,
        };
        Self { k, x0: stop.x_m - LENS_W * 0.45 / k }
    }
}

/// The places in the way of the arc the section is about: where it stops first, then what it may
/// hit before, near things together.
fn spots(scene: &PlanScene) -> Vec<Spot> {
    let Some(arc) = scene.about.and_then(|i| scene.arcs.get(i)) else { return Vec::new() };
    let mut spots = Vec::new();
    let blocker = arc.meets.stop.map(|s| Window::stop(&scene.scenery, &s));
    if blocker.is_some() {
        spots.push(Spot::Stop);
    }
    let mut group: Vec<usize> = Vec::new();
    let mut reach = 0.0;
    for &i in &arc.meets.may {
        let Some(thing) = scene.scenery.things.get(i) else { continue };
        // What the blocker's own view shows needs no place of its own.
        if blocker.is_some_and(|w| thing.along_m >= w.x0 && thing.along_m <= w.to()) {
            continue;
        }
        if !group.is_empty() && thing.along_m > reach {
            spots.push(Spot::May(std::mem::take(&mut group)));
        }
        if group.is_empty() {
            reach = thing.along_m + LENS_W * 0.5 / Window::thing(thing).k;
        }
        group.push(i);
    }
    if !group.is_empty() {
        spots.push(Spot::May(group));
    }
    spots
}

fn lens_shown(scene: &PlanScene) -> bool {
    scene.enlarge && !spots(scene).is_empty()
}

/// The section's height.
pub(crate) fn height(scene: &PlanScene) -> f32 {
    STRIP_H + AXIS_H + if lens_shown(scene) { GAP + LENS_H } else { 0.0 } + FOOT
}

pub(crate) struct Fonts {
    small: Font,
    name: Font,
    value: Font,
    plate: Font,
    key: Font,
    tick: Font,
}

impl Fonts {
    pub(crate) fn new(font: &dyn Fn(f32, DWRITE_FONT_WEIGHT) -> windows::core::Result<Font>) -> windows::core::Result<Self> {
        Ok(Self {
            small: font(12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            name: font(12.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
            value: font(16.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
            plate: font(12.0, DWRITE_FONT_WEIGHT_BOLD)?,
            key: font(11.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
            tick: font(11.0, DWRITE_FONT_WEIGHT_NORMAL)?,
        })
    }
}

/// The height of a path at `x` m, `None` outside its points.
fn height_at(points: &[(f32, f32)], x: f32) -> Option<f32> {
    let i = points.partition_point(|p| p.0 < x);
    if i == points.len() || (i == 0 && points.first().is_some_and(|p| p.0 > x)) {
        return None;
    }
    let (b, a) = (points[i], points[i.saturating_sub(1)]);
    Some(if b.0 > a.0 { a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0) } else { b.1 })
}

/// An arc's points up to where it surely stops, or the target.
fn drawn(arc: &ProfileArc, meets: &PathMeets, distance_m: f32) -> Vec<(f32, f32)> {
    let end = meets.stop.map_or(distance_m, |s| s.x_m);
    let mut points: Vec<(f32, f32)> = arc.points.iter().copied().take_while(|p| p.0 < end).collect();
    match meets.stop {
        Some(stop) => points.push((stop.x_m, stop.y_m)),
        None => points.extend(height_at(&arc.points, end).map(|h| (end, h)).or(arc.points.last().copied())),
    }
    points
}

struct Text<'a> {
    s: &'a Surface,
}

impl Text<'_> {
    /// `text` from `x`, its capitals centred on `cy`; returns its width.
    fn at(&self, text: &str, f: &Font, x: f32, cy: f32, color: D2D1_COLOR_F) -> windows::core::Result<f32> {
        let w = self.s.text_width(text, &f.format)?;
        self.s.text_on_caps(text, &f.format, &f.metrics, x, x + w + 2.0, cy, color);
        Ok(w)
    }

    fn width(&self, text: &str, f: &Font) -> windows::core::Result<f32> {
        self.s.text_width(text, &f.format)
    }

    fn cross(&self, x: f32, y: f32, arm: f32, width: f32) {
        for (w, c) in [(width + 2.0, colour(CARD, 0.9)), (width, colour(BLOCK, 1.0))] {
            for (dx, dy) in [(1.0, 1.0), (1.0, -1.0)] {
                self.s.line((x - arm * dx, y - arm * dy), (x + arm * dx, y + arm * dy), c, w);
            }
        }
    }
}

/// The section's line of words, beside its title: what the arc it is about meets.
pub(crate) fn title(s: &Surface, f: &Fonts, terrain: &PlanTerrain, scene: &PlanScene, (x, right, cy): (f32, f32, f32)) -> windows::core::Result<()> {
    let text = Text { s };
    let grey = colour(GREY, 0.9);
    let about = scene.about.and_then(|i| Some((terrain.arcs.get(i)?, scene.arcs.get(i)?)));
    let words = about.and_then(|(_, arc)| {
        if let Some(stop) = arc.meets.stop {
            return Some((tf("terrain.hits_thing", &[&scenery::words(stop.name).1, &thousands(f64::from(stop.x_m))]), colour(BLOCK, 1.0)));
        }
        let thing = scene.scenery.things.get(*arc.meets.may.first()?)?;
        Some((tf("terrain.may_hit_thing", &[&scenery::words(thing.name).1, &thousands(f64::from(thing.along_m))]), colour(MAY, 1.0)))
    });
    let (Some((arc, _)), Some((words, color))) = (about, words) else {
        text.at(t("terrain.clear"), &f.value, x, cy, grey)?;
        return Ok(());
    };
    let mut x = x;
    if matches!(terrain.note, TerrainNote::Used { hard: true, auto: true, .. }) {
        // No arc of any charge clears.
        x += text.at(t("terrain.no_clear_arc"), &f.value, x, cy, color)? + 6.0;
    }
    match &terrain.note {
        TerrainNote::LoadedCharge { name, index, .. } => {
            let charge = charge_color(*index);
            s.charge_bags(x, cy, index + 1, charge);
            x += 30.0;
            x += text.at(name, &f.value, x, cy, charge)? + 6.0;
        }
        _ => {
            s.arc_glyph(x, cy + 5.0, 22.0, 11.0, arc.high, color, 2.0)?;
            x += 30.0;
        }
    }
    let font = if text.width(&words, &f.value)? <= right - x { &f.value } else { &f.small };
    s.text_on_caps(&words, &font.format, &font.metrics, x, right, cy, color);
    Ok(())
}

/// The strip's two scales.
struct Strip {
    left: f32,
    end_m: f32,
    base: f32,
    heights: HeightScale,
}

impl Strip {
    fn x(&self, m: f32) -> f32 {
        self.left + 5.0 + (WIDTH - 14.0) * m / self.end_m
    }

    fn y(&self, h: f32) -> f32 {
        self.base - self.heights.px(h)
    }

    /// px a metre along the line.
    fn kx(&self) -> f32 {
        (WIDTH - 14.0) / self.end_m
    }
}

/// A box on the strip around a place in the way: its middle, the arc's height there, its half
/// width and its upper edge, and the ground under it (px).
struct Frame {
    x: f32,
    mark: f32,
    half: f32,
    upper: f32,
    ground: f32,
}

fn frame(strip: &Strip, terrain: &PlanTerrain, scene: &PlanScene, spot: &Spot) -> Option<Frame> {
    let about = scene.about?;
    let (arc, meets) = (terrain.arcs.get(about)?, &scene.arcs.get(about)?.meets);
    let ground = &scene.scenery.ground;
    match spot {
        Spot::Stop => {
            let stop = meets.stop?;
            let mark = strip.y(stop.y_m);
            Some(Frame { x: strip.x(stop.x_m), mark, half: 8.0, upper: mark - 8.0, ground: strip.y(ground_at(ground, stop.x_m)) })
        }
        Spot::May(things) => {
            let thing = scene.scenery.things.get(*things.first()?)?;
            let x = strip.x(thing.along_m);
            let mark = strip.y(height_at(&arc.points, thing.along_m)?);
            let (upper, half) = if thing.name == ThingName::Tree {
                (strip.y(thing.crown_top_m) - 3.0, (thing.crown_m * strip.heights.near_ground() / 2.0 + 3.0).max(8.0))
            } else {
                (strip.y(thing.top_m) - 4.0, 8.0)
            };
            Some(Frame { x, mark, half, upper: upper.min(mark - 8.0), ground: strip.y(ground_at(ground, thing.along_m)) })
        }
    }
}

/// The section from `top` down, its left edge at `left`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    s: &Surface,
    f: &Fonts,
    trees: &Cache,
    terrain: &PlanTerrain,
    scene: &PlanScene,
    (left, top): (f32, f32),
    loaded: Option<u8>,
    hits: &mut Vec<(D2D_RECT_F, PanelAction)>,
) -> windows::core::Result<()> {
    let strip = strip(left, top, terrain, scene);
    draw_strip(s, f, trees, &strip, terrain, scene, loaded)?;
    let places = spots(scene);
    if !lens_shown(scene) {
        return axis(s, f, &strip, top + STRIP_H, None);
    }
    let current = scene.spot.min(places.len() - 1);
    let lens_top = top + STRIP_H + AXIS_H + GAP;
    let frames: Vec<Option<Frame>> = places.iter().map(|p| frame(&strip, terrain, scene, p)).collect();
    let Some(at) = &frames[current] else { return axis(s, f, &strip, top + STRIP_H, None) };
    // The view sits under the place it is about.
    let lens_left = if at.x < left + WIDTH / 2.0 { left } else { left + WIDTH - LENS_W };
    let plate_x = at.x.clamp(lens_left + 28.0, lens_left + LENS_W - 28.0);
    for (i, frame) in frames.iter().enumerate() {
        let Some(frame) = frame else { continue };
        let bottom = (frame.ground + 3.0).max(frame.mark + 8.0).min(lens_top - 12.0);
        let b = rect(frame.x - frame.half, frame.upper, frame.x + frame.half, bottom);
        if i == current {
            let from = plate_x.clamp(frame.x - frame.half + 2.0, frame.x + frame.half - 2.0);
            s.line((from, bottom), (plate_x, lens_top - 9.0), colour(CARD, 0.85), 3.6);
            s.line((from, bottom), (plate_x, lens_top - 9.0), colour(ZOOM, 0.94), 1.4);
            s.stroke_rect(b, colour(ZOOM, 0.94), 1.4);
        } else {
            s.stroke_rect(b, colour(ZOOM, 0.47), 1.0);
        }
        if places.len() > 1 {
            hits.push((rect(b.left - 5.0, b.top - 5.0, b.right + 5.0, b.bottom + 5.0), PanelAction::Spot(i)));
        }
    }
    axis(s, f, &strip, top + STRIP_H, Some(plate_x))?;
    let window = match &places[current] {
        Spot::Stop => scene.about.and_then(|i| scene.arcs.get(i)?.meets.stop).map(|stop| Window::stop(&scene.scenery, &stop)),
        Spot::May(things) => things.first().and_then(|&i| scene.scenery.things.get(i)).map(Window::thing),
    };
    let Some(window) = window else { return Ok(()) };
    draw_lens(s, f, trees, window, terrain, scene, (lens_left, lens_top), plate_x, loaded)?;
    plate(s, f, (window.k / strip.kx()).round().max(2.0), plate_x, lens_top)?;
    let facts_left = if lens_left == left { left + LENS_W + FACTS_GAP } else { left };
    draw_facts(s, f, &facts(terrain, scene, &places, current), facts_left, lens_top - 2.0)
}

fn strip(left: f32, top: f32, terrain: &PlanTerrain, scene: &PlanScene) -> Strip {
    let end_m = (terrain.distance_m * 1.06).max(1.0);
    let ground = &scene.scenery.ground;
    let (gmin, gmax) = ground.iter().take_while(|g| g.0 <= end_m).map(|g| g.1).chain([0.0, terrain.target_m]).fold((f32::MAX, f32::MIN), |(lo, hi), h| (lo.min(h), hi.max(h)));
    let apex = terrain
        .arcs
        .iter()
        .zip(&scene.arcs)
        .flat_map(|(arc, meets)| drawn(arc, &meets.meets, terrain.distance_m))
        .map(|p| p.1)
        .fold(gmax, f32::max);
    // What the arc is stopped by, or may hit, stands whole.
    let mut tallest = apex;
    if let Some(arc) = scene.about.and_then(|i| scene.arcs.get(i)) {
        for thing in arc.meets.may.iter().filter_map(|&i| scene.scenery.things.get(i)) {
            tallest = tallest.max(if thing.name == ThingName::Tree { thing.crown_top_m } else { thing.top_m });
        }
        if let Some(section) = arc.meets.stop.and_then(|s| scene.scenery.sections.get(s.section?)) {
            tallest = section.tops.iter().map(|t| t.1).fold(tallest, f32::max);
        }
    }
    let base = top + STRIP_H - 2.0;
    let span_px = STRIP_H - 6.0;
    let heights = if tallest - gmin > LINEAR * (gmax - gmin).max(RELIEF_M) {
        HeightScale::new(gmin, gmax, tallest, terrain.distance_m, span_px)
    } else {
        let span = (tallest - gmin).max(1.0);
        HeightScale::linear(gmin - 0.16 * span - 1.0, tallest + 0.34 * span + 2.0, span_px)
    };
    Strip { left, end_m, base, heights }
}

/// How an arc is drawn, as the map's range rings are: the loaded charge solid, the charge the plan
/// fires with long dashes, others thin short dashes.
fn stroke(s: &Surface, points: &[(f32, f32)], arc: &ProfileArc, loaded: Option<u8>, planned: Option<u8>, width: f32) -> windows::core::Result<()> {
    let color = arc.charge.map_or(crate::panel::palette().white, charge_color);
    if arc.charge.is_none() || loaded.is_none() || arc.charge == loaded {
        s.polyline(points, color, width)
    } else if arc.charge == planned {
        s.dashed_polyline(points, color, width, (9.0, 6.0))
    } else {
        s.dashed_polyline(points, color, width - 0.5, (5.0, 5.0))
    }
}

fn draw_strip(s: &Surface, f: &Fonts, trees: &Cache, strip: &Strip, terrain: &PlanTerrain, scene: &PlanScene, loaded: Option<u8>) -> windows::core::Result<()> {
    let p = crate::panel::palette();
    let text = Text { s };
    let ground = &scene.scenery.ground;
    let (x, y) = (|m: f32| strip.x(m), |h: f32| strip.y(h));
    let chart = Chart { x: &x, y: &y, ky: strip.heights.near_ground() };
    let top = strip.base + 2.0 - STRIP_H;
    let used = terrain.arcs.iter().position(|a| a.used);
    let focus = scene.about.or(used);
    s.clipped(rect(strip.left, top, strip.left + WIDTH, strip.base + 2.0), || {
        let line = chart.ground_line(ground, 0.0, strip.end_m);
        let mut outline = vec![(strip.x(0.0), strip.base + 2.0)];
        outline.extend(line.iter().copied());
        outline.push((strip.x(strip.end_m), strip.base + 2.0));
        s.polygon(&outline, Some(colour(GROUND_FILL, 0.14)), None)?;
        scenery::draw_water(s, &scene.scenery, &chart, strip.end_m)?;
        // The scenery as the arc it is about meets it, else the one fired with.
        let empty = PathMeets::default();
        let meets = focus.and_then(|i| scene.arcs.get(i)).map_or(&empty, |a| &a.meets);
        let path: Vec<(f32, f32)> = focus.and_then(|i| terrain.arcs.get(i)).map_or_else(Vec::new, |a| drawn(a, meets, terrain.distance_m).iter().map(|&(m, h)| (strip.x(m), strip.y(h))).collect());
        let path_at = |px: f32| height_at(&path, px);
        let shown = Shown { meets, quiet: scene.quiet, path: &path_at, from_m: 0.0, to_m: strip.end_m };
        scenery::draw_silhouettes(s, trees, &scene.scenery, &chart, &shown, top)?;
        s.polyline(&line, colour(GROUND_LINE, 0.62), 1.5)?;
        Ok(())
    })?;

    // Names and boxes first: the charges go where they cover neither.
    let names = names(s, f, strip, terrain, scene)?;
    let mut taken: Vec<D2D_RECT_F> = names.iter().map(|n| rect(n.left - 2.0, n.cy - 8.0, n.left + n.width + 2.0, n.cy + 8.0)).collect();
    for frame in spots(scene).iter().filter_map(|place| frame(strip, terrain, scene, place)) {
        taken.push(rect(frame.x - frame.half, frame.upper, frame.x + frame.half, frame.ground));
    }
    let planned = used.and_then(|i| terrain.arcs[i].charge);
    let mut order: Vec<usize> = (0..terrain.arcs.len().min(scene.arcs.len())).collect();
    order.sort_by_key(|&i| (Some(i) == focus, terrain.arcs[i].used));
    for &i in &order {
        let arc = &terrain.arcs[i];
        let points: Vec<(f32, f32)> = drawn(arc, &scene.arcs[i].meets, terrain.distance_m).iter().map(|&(m, h)| (strip.x(m), strip.y(h))).collect();
        if points.len() >= 2 {
            stroke(s, &points, arc, loaded, planned, 2.0)?;
        }
    }
    // Each charge by its bags and name beside its arc, once.
    let mut tagged: Vec<&str> = Vec::new();
    for &i in order.iter().rev() {
        let (arc, one) = (&terrain.arcs[i], &scene.arcs[i]);
        let (Some(name), Some(index)) = (one.charge.as_deref(), arc.charge) else { continue };
        if tagged.contains(&name) {
            continue;
        }
        let points = drawn(arc, &one.meets, terrain.distance_m);
        let upto = points.last().map_or(0.0, |p| p.0);
        let width = 22.0 + 5.0 + text.width(name, &f.name)?;
        let (share, below) = [(0.3, false), (0.74, true), (0.52, true)][tagged.len().min(2)];
        let places = [share, 0.18, 0.45, 0.62, 0.8, 0.92].into_iter().flat_map(|share| [(share, below), (share, !below)]);
        let at = |(share, below): (f32, bool)| {
            let h = height_at(&points, share * upto)?;
            let (px, py) = (strip.x(share * upto), strip.y(h));
            let px = px.clamp(strip.left + width / 2.0 + 3.0, strip.left + WIDTH - width / 2.0 - 3.0);
            Some((px, (if below { py + 12.0 } else { py - 12.0 }).clamp(top + 8.0, strip.base - 8.0)))
        };
        let chip = |(px, cy): (f32, f32)| rect(px - width / 2.0 - 3.0, cy - 8.0, px + width / 2.0 + 3.0, cy + 8.0);
        let clear = places.clone().filter_map(at).find(|&p| taken.iter().all(|r| covered(chip(p), *r) == 0.0));
        let Some((px, cy)) = clear.or_else(|| at((share, below))) else { continue };
        s.fill_rect(chip((px, cy)), colour(CARD, 0.92));
        taken.push(chip((px, cy)));
        let color = charge_color(index);
        s.charge_bags(px - width / 2.0, cy, index + 1, color);
        text.at(name, &f.name, px - width / 2.0 + 27.0, cy, color)?;
        tagged.push(name);
    }
    for (arc, one) in terrain.arcs.iter().zip(&scene.arcs) {
        if let Some(stop) = one.meets.stop.filter(|_| !arc.points.is_empty()) {
            text.cross(strip.x(stop.x_m), strip.y(stop.y_m), 3.5, 2.0);
        }
    }
    for name in &names {
        text.at(name.word, &f.name, name.left, name.cy, name.color)?;
    }
    s.circle(strip.x(0.0), strip.y(0.0), 3.5, p.white);
    let (tx, ty) = (strip.x(terrain.distance_m), strip.y(terrain.target_m));
    s.polygon(&[(tx, ty - 6.0), (tx + 6.0, ty), (tx, ty + 6.0), (tx - 6.0, ty)], Some(colour(CARD, 1.0)), Some((p.amber, 2.0)))?;
    Ok(())
}

/// A name on the strip and where it goes.
struct Name {
    word: &'static str,
    left: f32,
    width: f32,
    cy: f32,
    color: D2D1_COLOR_F,
}

/// A ring on the arc at each thing it may hit, and where the names of what stands in its way go:
/// what stops it, the first thing it may hit, and the next of another kind.
fn names(s: &Surface, f: &Fonts, strip: &Strip, terrain: &PlanTerrain, scene: &PlanScene) -> windows::core::Result<Vec<Name>> {
    let text = Text { s };
    let Some(about) = scene.about else { return Ok(Vec::new()) };
    let (Some(arc), Some(one)) = (terrain.arcs.get(about), scene.arcs.get(about)) else { return Ok(Vec::new()) };
    let mut named: Vec<(f32, f32, ThingName, D2D1_COLOR_F)> = Vec::new();
    for &i in &one.meets.may {
        let Some(thing) = scene.scenery.things.get(i) else { continue };
        let Some(h) = height_at(&arc.points, thing.along_m) else { continue };
        let (x, y) = (strip.x(thing.along_m), strip.y(h));
        s.circle(x, y, 3.5, colour(CARD, 1.0));
        s.ring(x, y, 3.5, colour(MAY, 1.0), 1.6);
        if named.iter().all(|n| n.2 != thing.name) && named.len() < 2 {
            let top = strip.y(if thing.name == ThingName::Tree { thing.crown_top_m } else { thing.top_m });
            named.push((x, (y - 12.0).min(top - 8.0), thing.name, colour(MAY, 1.0)));
        }
    }
    if let Some(stop) = one.meets.stop {
        let (x, y) = (strip.x(stop.x_m), strip.y(stop.y_m));
        let top = stop.section.and_then(|i| scene.scenery.sections.get(i)).map_or(y, |c| strip.y(c.tops.iter().map(|t| t.1).fold(f32::MIN, f32::max)));
        named.insert(0, (x, (y - 12.0).min(top - 8.0), stop.name, colour(BLOCK, 1.0)));
    }
    // What the names keep clear of: the things in the way as drawn, and one another.
    let mut taken: Vec<D2D_RECT_F> = one
        .meets
        .may
        .iter()
        .filter_map(|&i| scene.scenery.things.get(i))
        .map(|thing| {
            let (x, tree) = (strip.x(thing.along_m), thing.name == ThingName::Tree);
            let half = if tree { (thing.crown_m * strip.heights.near_ground() / 2.0).max(4.0) } else { 4.0 };
            rect(x - half, strip.y(if tree { thing.crown_top_m } else { thing.top_m }), x + half, strip.y(thing.foot_m))
        })
        .collect();
    let mut placed: Vec<Name> = Vec::new();
    let ceiling = strip.base + 2.0 - STRIP_H + 6.0;
    for (x, y, name, color) in named {
        let word = scenery::words(name).0;
        let width = text.width(word, &f.name)?;
        let centred = (x - width / 2.0).clamp(strip.left, strip.left + WIDTH - width);
        let cy = (y - 4.0).max(ceiling);
        // Over its thing, beside it, or higher. One that fits nowhere is left to the words under
        // the strip, except the first.
        let free = |&(left, cy): &(f32, f32)| {
            let chip = rect(left - 2.0, cy - 7.0, left + width + 2.0, cy + 7.0);
            left >= strip.left && left + width <= strip.left + WIDTH && taken.iter().all(|r| covered(chip, *r) == 0.0)
        };
        let at = [(centred, cy), (x + 11.0, cy), (x - 11.0 - width, cy), (centred, ceiling), (x + 11.0, ceiling), (x - 11.0 - width, ceiling)]
            .into_iter()
            .find(free)
            .or_else(|| placed.is_empty().then_some((centred, cy)));
        let Some((left, cy)) = at else { continue };
        taken.push(rect(left - 2.0, cy - 7.0, left + width + 2.0, cy + 7.0));
        placed.push(Name { word, left, width, cy, color });
    }
    Ok(placed)
}

/// The distances under the strip; a number the leader (at `avoid`) would run through is written
/// beside it.
fn axis(s: &Surface, f: &Fonts, strip: &Strip, y: f32, avoid: Option<f32>) -> windows::core::Result<()> {
    let text = Text { s };
    let end = strip.end_m;
    let step = [200.0, 500.0, 1000.0, 2000.0, 5000.0].into_iter().find(|&st| end / st <= 7.5).unwrap_or(10_000.0);
    let ticks: Vec<f32> = (0..).map(|i| i as f32 * step).take_while(|&x| x <= end + 1.0).collect();
    for (i, &m) in ticks.iter().enumerate() {
        let x = strip.x(m);
        s.line((x, y), (x, y + 4.0), colour(ZOOM, 0.35), 1.0);
        let km = m / 1000.0;
        let mut label = match (m == 0.0, step < 1000.0) {
            (true, _) => "0".to_owned(),
            (false, true) => format!("{km:.1}"),
            (false, false) => format!("{km:.0}"),
        };
        if i + 1 == ticks.len() {
            label.push_str(" km");
        }
        let w = text.width(&label, &f.small)?;
        let mut middle = x;
        if let Some(leader) = avoid.filter(|&a| x - w / 2.0 - 5.0 < a && a < x + w / 2.0 + 5.0) {
            middle = if x <= leader { leader - 6.0 - w / 2.0 } else { leader + 6.0 + w / 2.0 };
        }
        middle = middle.clamp(strip.left + w / 2.0, strip.left + WIDTH - w / 2.0 - 2.0);
        s.fill_rect(rect(middle - w / 2.0 - 3.0, y + 6.0, middle + w / 2.0 + 3.0, y + 20.0), colour(CARD, 0.84));
        text.at(&label, &f.small, middle - w / 2.0, y + 13.0, rgba(170, 176, 172, 1.0))?;
    }
    Ok(())
}

/// The stretch that decides the shot, one scale both ways: the ground, what stands on the line (a
/// trunk or a wall stops a shell, a crown does not), the arc, where it stops.
#[allow(clippy::too_many_arguments)]
fn draw_lens(
    s: &Surface,
    f: &Fonts,
    trees: &Cache,
    window: Window,
    terrain: &PlanTerrain,
    scene: &PlanScene,
    (left, top): (f32, f32),
    plate_x: f32,
    loaded: Option<u8>,
) -> windows::core::Result<()> {
    let text = Text { s };
    let Some((arc, one)) = scene.about.and_then(|i| Some((terrain.arcs.get(i)?, scene.arcs.get(i)?))) else { return Ok(()) };
    let ground = &scene.scenery.ground;
    let (x0, x1, k) = (window.x0, window.to(), window.k);
    let bottom = top + LENS_H;
    // The ground across the middle, a little above the lower edge; where the shell stops, clear of
    // the distances along it.
    let (lo, hi) = ground.iter().filter(|g| g.0 >= x0 - 2.0 && g.0 <= x1 + 2.0).fold((f32::MAX, f32::MIN), |(lo, hi), g| (lo.min(g.1), hi.max(g.1)));
    let floor = if lo <= hi { (lo + hi) / 2.0 } else { ground_at(ground, x0) } - 21.0 / k;
    let floor = one.meets.stop.filter(|s| s.x_m >= x0 && s.x_m <= x1).map_or(floor, |s| floor.min(s.y_m - 24.0 / k));
    let x = |m: f32| left + (m - x0) * k;
    let y = |h: f32| bottom - (h - floor) * k;
    let chart = Chart { x: &x, y: &y, ky: k };
    let frame = rect(left, top, left + LENS_W, bottom);
    s.fill_rect(frame, rgba(0, 0, 0, 0.25));
    s.clipped(frame, || {
        let line = chart.ground_line(ground, x0 - 2.0, x1 + 2.0);
        let mut outline = vec![(line[0].0, bottom)];
        outline.extend(line.iter().copied());
        outline.push((line[line.len() - 1].0, bottom));
        s.polygon(&outline, Some(colour(GROUND_FILL, 0.13)), None)?;
        scenery::draw_water(s, &scene.scenery, &chart, x1 + 2.0)?;
        let in_way = &one.meets.may;
        // What is drawn, and of it what the view is about.
        let mut drawn_over: Vec<D2D_RECT_F> = Vec::new();
        let mut subject: Vec<D2D_RECT_F> = Vec::new();
        if scene.quiet {
            for (i, thing) in scene.scenery.things.iter().enumerate().filter(|(i, t)| !in_way.contains(i) && t.along_m >= x0 - 12.0 && t.along_m <= x1 + 12.0) {
                match thing.look {
                    Some(look) if thing.name == ThingName::Tree => {
                        trees.draw(s, look, Paint::Quiet, tree_at(&chart, thing), i % 2 == 1, 1.0)?;
                        drawn_over.push(tree_at(&chart, thing));
                    }
                    _ => {
                        let (a, b) = span(&chart, thing, 2.5);
                        let bar = rect(a, y(thing.top_m), b, y(thing.foot_m.min(ground_at(ground, thing.along_m))));
                        s.fill_rect(bar, colour(FENCE, 0.59));
                        drawn_over.push(bar);
                    }
                }
            }
        }
        let struck = one.meets.stop.and_then(|stop| stop.section);
        for (i, section) in scene.scenery.sections.iter().enumerate() {
            let (Some(first), Some(last)) = (section.tops.first(), section.tops.last()) else { continue };
            let step = if section.tops.len() > 1 { section.tops[1].0 - first.0 } else { 0.5 };
            let (a, b) = (first.0, last.0 + step);
            if b < x0 - 30.0 || a > x1 + 30.0 || (struck != Some(i) && !scene.quiet) {
                continue;
            }
            let mut outline: Vec<(f32, f32)> = section.tops.iter().map(|&(m, h)| (x(m), y(h))).collect();
            outline.push((x(b), y(last.1)));
            let foot = chart.ground_line(ground, a, b);
            outline.extend(foot.iter().rev().copied());
            let around = outline.iter().fold(rect(f32::MAX, f32::MAX, f32::MIN, f32::MIN), |r, p| rect(r.left.min(p.0), r.top.min(p.1), r.right.max(p.0), r.bottom.max(p.1)));
            drawn_over.push(around);
            if struck != Some(i) {
                s.polygon(&outline, Some(colour(BUILT, 0.59)), None)?;
                continue;
            }
            subject.push(around);
            // The struck building as one: the nearest drawing's wall over its true section, a roof
            // along its own top edge, a line around it, masked to the section so sloped ground trims it cleanly.
            let roof = section.tops.iter().map(|t| t.1).fold(f32::MIN, f32::max);
            let low = ground
                .iter()
                .filter(|g| g.0 >= a && g.0 <= b)
                .map(|g| g.1)
                .fold(ground_at(ground, a).min(ground_at(ground, b)), f32::min);
            let px = k * s.scale();
            let (columns, rows) = ((((b - a) * px).round() as usize).clamp(2, 1024), (((roof - low) * px).round() as usize).clamp(2, 1024));
            let tops: Vec<f32> = (0..columns).map(|c| (roof - ground_at(&section.tops, a + (b - a) * (c as f32 + 0.5) / columns as f32)) * px).collect();
            let picture = section.look.map(scenery::building_picture).unwrap_or_else(|| scenery::building_for(b - a, roof - low));
            let band_m = match picture.name.as_str() {
                "wall" | "hedge" | "ruin" => 0.25,
                "bunker" | "desert_house" | "industrial" => 0.55,
                _ => 0.9,
            };
            let band = (band_m * px).round() as usize;
            let bitmap = s.picture(&scenery::dressed(picture, &tops, rows, band), columns as u32, rows as u32)?;
            s.polygon(&outline, None, Some((colour(BLOCK, 1.0), 3.2)))?;
            s.masked(&outline, || {
                s.bitmap(&bitmap, rect(x(a), y(roof), x(b), y(low)), 1.0, false);
                Ok(())
            })?;
        }
        let path = drawn(arc, &one.meets, terrain.distance_m);
        // A tree or a fence in the way: whole, only what stops a shell lit.
        for &i in in_way {
            let Some(thing) = scene.scenery.things.get(i) else { continue };
            if thing.along_m < x0 - 12.0 || thing.along_m > x1 + 12.0 {
                continue;
            }
            if let Some(look) = thing.look.filter(|_| thing.name == ThingName::Tree) {
                trees.draw(s, look, Paint::Drawing, tree_at(&chart, thing), i % 2 == 1, 0.78)?;
                let w = ((thing.run_m.1 - thing.run_m.0).min(1.3) * k).max(2.0);
                let up = height_at(&path, thing.along_m).map_or(thing.top_m, |h| (h + 1.6).min(thing.top_m));
                let cx = x(thing.along_m);
                subject.push(tree_at(&chart, thing));
                if w >= 4.0 {
                    s.fill_rect(rect(cx - w / 2.0 - 0.8, y(up) - 0.8, cx + w / 2.0 + 0.8, y(thing.foot_m)), colour(CARD, 0.59));
                }
                s.fill_rect(rect(cx - w / 2.0, y(up), cx + w / 2.0, y(thing.foot_m)), colour(MAY, 1.0));
            } else {
                let (a, b) = span(&chart, thing, 3.0);
                let bar = rect(a, y(thing.top_m), b, y(thing.foot_m));
                s.fill_rect(bar, colour(MAY, 1.0));
                subject.push(bar);
            }
        }
        s.polyline(&line, colour(GROUND_LINE, 0.62), 1.5)?;
        let points: Vec<(f32, f32)> = path.iter().map(|&(m, h)| (x(m), y(h))).collect();
        if points.len() >= 2 {
            s.polyline(&points, colour(CARD, 0.82), 4.2)?;
            let planned = terrain.arcs.iter().find(|a| a.used).and_then(|a| a.charge);
            stroke(s, &points, arc, loaded, planned, 2.2)?;
        }
        let stop = one.meets.stop.filter(|stop| stop.x_m >= x0 && stop.x_m <= x1);
        if let Some(stop) = stop {
            let (cx, cy) = (x(stop.x_m), y(stop.y_m));
            text.cross(cx, cy, 5.0, 2.2);
            subject.push(rect(cx - 6.0, cy - 6.0, cx + 6.0, cy + 6.0));
        }
        drawn_over.extend(subject.iter().copied());
        drawn_over.extend(points.iter().map(|p| rect(p.0 - 2.0, p.1 - 2.0, p.0 + 2.0, p.1 + 2.0)));
        let may = in_way.iter().filter_map(|&i| scene.scenery.things.get(i)).any(|t| t.along_m >= x0 && t.along_m <= x1);
        // The key names what is coloured here: a struck building gets the red line, the ground and a
        // thing with no outline of its own only the cross.
        let outlined = stop.is_some_and(|stop| stop.section.is_some());
        subject.extend(legend(s, f, (left, top), plate_x, outlined, may, &drawn_over)?);
        // The charge on its path, where it comes in, clear of what the view is about.
        if let Some(index) = arc.charge {
            let place = |(at, below): (f32, bool)| {
                let h = height_at(&path, x0 + (at + 4.0) / k)?;
                Some((left + at, (y(h) + if below { 12.0 } else { -12.0 }).clamp(top + 24.0, bottom - 22.0)))
            };
            let clear = [8.0, 36.0, 64.0, 92.0]
                .into_iter()
                .flat_map(|at| [(at, false), (at, true)])
                .filter_map(place)
                .find(|&(bx, cy)| subject.iter().all(|r| covered(rect(bx, cy - 7.0, bx + 22.0, cy + 7.0), *r) == 0.0));
            if let Some((bx, cy)) = clear.or_else(|| place((8.0, false))) {
                s.charge_bags(bx, cy, index + 1, charge_color(index));
            }
        }
        Ok(())
    })?;
    s.stroke_rect(frame, colour(ZOOM, 0.2), 1.0);
    // Metres from the gun along the bottom, every 10.
    let every = if x1 - x0 < 45.0 { 10.0 } else { 20.0 };
    let mut m = (x0 / 10.0).ceil() * 10.0;
    let mut named = false;
    while m <= x1 {
        let px = x(m);
        if px > left + 14.0 && px < left + LENS_W - 14.0 {
            s.line((px, bottom - 5.0), (px, bottom), colour(ZOOM, 0.47), 1.0);
            let mut label = thousands(f64::from(m));
            if !named {
                label.push_str(" m");
            }
            let w = text.width(&label, &f.tick)?;
            if (m / every).fract().abs() < 1e-3 && px - w / 2.0 - 5.0 > left && px + w / 2.0 + 5.0 < left + LENS_W {
                text.at(&label, &f.tick, px - w / 2.0, bottom - 11.0, colour(DIM, 1.0))?;
                named = true;
            }
        }
        m += 10.0;
    }
    s.stroke_rect(frame, colour(ZOOM, 0.94), 1.4);
    Ok(())
}

/// A tree's box in the enlarged view: its own height and crown width.
fn tree_at(chart: &Chart, thing: &SceneThing) -> D2D_RECT_F {
    let (middle, half) = ((chart.x)(thing.along_m), thing.crown_m * chart.ky / 2.0);
    rect(middle - half, (chart.y)(thing.crown_top_m), middle + half, (chart.y)(thing.foot_m))
}

/// The stretch of the line inside a thing's box, at least `least` px (px).
fn span(chart: &Chart, thing: &SceneThing, least: f32) -> (f32, f32) {
    let (a, b) = ((chart.x)(thing.run_m.0), (chart.x)(thing.run_m.1));
    if b - a >= least {
        return (a, b);
    }
    let middle = (a + b) / 2.0;
    (middle - least / 2.0, middle + least / 2.0)
}

/// The area two rectangles share.
fn covered(a: D2D_RECT_F, b: D2D_RECT_F) -> f32 {
    (a.right.min(b.right) - a.left.max(b.left)).max(0.0) * (a.bottom.min(b.bottom) - a.top.max(b.top)).max(0.0)
}

/// What the colours of the things in the way mean, once per kind in view: beside the plate on the
/// upper edge or in a corner, wherever least of the view is under it. Returns where it went.
fn legend(
    s: &Surface,
    f: &Fonts,
    (left, top): (f32, f32),
    plate_x: f32,
    blocks: bool,
    may: bool,
    drawn_over: &[D2D_RECT_F],
) -> windows::core::Result<Option<D2D_RECT_F>> {
    let text = Text { s };
    let items: Vec<((u8, u8, u8), &str)> = [blocks.then(|| (BLOCK, t("scene.blocks"))), may.then(|| (MAY, t("scene.may_block")))].into_iter().flatten().collect();
    if items.is_empty() {
        return Ok(None);
    }
    let mut widths = Vec::new();
    for (_, words) in &items {
        widths.push(13.0 + text.width(words, &f.key)?);
    }
    let all = widths.iter().sum::<f32>() + 12.0 * (items.len() - 1) as f32;
    let middle = plate_x - left;
    let key = |at: f32, y_top: f32| rect(left + at - 6.0, y_top, left + at + all + 6.0, y_top + 26.0);
    let top_row = [middle + 40.0, middle - 40.0 - all, 9.0, LENS_W - 9.0 - all]
        .into_iter()
        .chain((0..).map(|i| 13.0 + 4.0 * i as f32).take_while(|&at| at + all <= LENS_W - 9.0))
        .filter(|&at| at >= 8.9 && at + all <= LENS_W - 8.9 && !(at < middle + 34.0 && at + all > middle - 34.0))
        .map(|at| (drawn_over.iter().map(|r| covered(key(at, top), *r)).sum::<f32>(), at))
        .reduce(|best, one| if one.0 < best.0 { one } else { best });
    let (at, y_top) = match top_row {
        Some((_, at)) => (at, top),
        None => {
            let low_top = top + 12.0;
            let at = [9.0, LENS_W - 9.0 - all]
                .into_iter()
                .chain((0..).map(|i| 13.0 + 4.0 * i as f32).take_while(|&at| at + all <= LENS_W - 9.0))
                .filter(|&at| at >= 8.9 && at + all <= LENS_W - 8.9)
                .map(|at| (drawn_over.iter().map(|r| covered(key(at, low_top), *r)).sum::<f32>(), at))
                .reduce(|best, one| if one.0 < best.0 { one } else { best })
                .map_or(9.0, |best| best.1);
            (at, low_top)
        }
    };
    let mut x = left + at;
    for ((c, words), w) in items.iter().zip(widths) {
        s.rounded(rect(x, y_top + 8.0, x + 8.0, y_top + 16.0), 1.5, Some(colour(*c, 1.0)), None);
        text.at(words, &f.key, x + 13.0, y_top + 12.0, colour(GREY, 0.9))?;
        x += w + 12.0;
    }
    Ok(Some(key(at, y_top)))
}

/// On the enlarged view's upper edge, where the leader arrives: a magnifying glass and how many
/// times larger than the strip it is.
fn plate(s: &Surface, f: &Fonts, factor: f32, cx: f32, y: f32) -> windows::core::Result<()> {
    let text = Text { s };
    let label = format!("{factor:.0}\u{d7}");
    let w = 30.0 + text.width(&label, &f.plate)?;
    let line = colour(ZOOM, 0.94);
    s.rounded(rect(cx - w / 2.0, y - 9.0, cx + w / 2.0, y + 9.0), 4.0, Some(colour(CARD, 1.0)), Some((line, 1.2)));
    let (gx, gy) = (cx - w / 2.0 + 11.0, y - 1.0);
    s.ring(gx, gy, 4.2, line, 1.5);
    s.line((gx + 3.2, gy + 3.2), (gx + 6.8, gy + 6.8), line, 1.8);
    text.at(&label, &f.plate, gx + 10.0, y, line)?;
    Ok(())
}

/// A small label over what it says.
struct Fact {
    /// The charge the label names: its bags before it.
    charge: Option<u8>,
    label: String,
    value: String,
    color: D2D1_COLOR_F,
    small: Option<String>,
}

impl Fact {
    fn new(label: &str, value: String, color: D2D1_COLOR_F) -> Self {
        Self { charge: None, label: label.to_owned(), value, color, small: None }
    }
}

/// The things in a path's way as a player counts them, nearest first: the rails and posts of one
/// fence are separate objects, and one fence.
fn counted(things: &[SceneThing], may: &[usize]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for &i in may {
        let Some(thing) = things.get(i) else { continue };
        let fence = |last: &SceneThing| last.name == ThingName::Fence && thing.name == ThingName::Fence && thing.along_m - last.along_m <= FENCE_RUN_M;
        match out.last_mut() {
            Some(run) if run.last().and_then(|&j| things.get(j)).is_some_and(fence) => run.push(i),
            _ => out.push(vec![i]),
        }
    }
    out
}

/// What the enlarged view says in words about the place it shows.
fn facts(terrain: &PlanTerrain, scene: &PlanScene, places: &[Spot], current: usize) -> Vec<Fact> {
    let Some((about, arc, one)) = scene.about.and_then(|i| Some((i, terrain.arcs.get(i)?, scene.arcs.get(i)?))) else { return Vec::new() };
    let white = crate::panel::palette().white;
    let metres = |m: f32| thousands(f64::from(m));
    let things = &scene.scenery.things;
    let at = |i: usize| things.get(i).map(|t| (scenery::words(t.name).1, metres(t.along_m)));
    let mut facts = Vec::new();
    match places.get(current) {
        Some(Spot::Stop) => {
            let Some(stop) = one.meets.stop else { return facts };
            let section = stop.section.and_then(|i| scene.scenery.sections.get(i));
            let top = section.map(|c| ground_at(&c.tops, stop.x_m));
            let hits = match top {
                None if stop.name == ThingName::Ground => t("scene.the_ground").to_owned(),
                None => scenery::words(stop.name).1.to_owned(),
                Some(top) => {
                    let below = top - stop.y_m;
                    let roofed = matches!(stop.name, ThingName::House | ThingName::Barn | ThingName::Garage);
                    match (below < 0.5, roofed) {
                        (true, true) => t("scene.on_roof").to_owned(),
                        (true, false) => t("scene.on_top").to_owned(),
                        (false, true) => tf("scene.below_roof", &[&format!("{below:.1}")]),
                        (false, false) => tf("scene.below_top", &[&format!("{below:.1}")]),
                    }
                }
            };
            let loaded = matches!(terrain.note, TerrainNote::LoadedCharge { .. }) || arc.used;
            facts.push(Fact::new(if loaded { t("scene.loaded_hits") } else { t("scene.shell_hits") }, hits, colour(BLOCK, 1.0)));
            if terrain.distance_m - stop.x_m >= 1.0 {
                facts.push(Fact::new(t("scene.stops"), tf("scene.short_of", &[&metres(terrain.distance_m - stop.x_m), &scene.target]), white));
            }
            // How the arc fired with gets over it, else what comes before it.
            let used = terrain.arcs.iter().position(|a| a.used).filter(|&i| i != about && scene.arcs.get(i).is_some_and(|a| a.meets.stop.is_none()));
            let over = used.and_then(|i| {
                let by = height_at(&terrain.arcs[i].points, stop.x_m)? - top.unwrap_or_else(|| ground_at(&scene.scenery.ground, stop.x_m));
                (by > 0.0).then_some((i, by))
            });
            match over {
                Some((i, by)) => {
                    let other = &terrain.arcs[i];
                    let name = scene.arcs[i].charge.as_deref().filter(|_| other.charge != arc.charge);
                    let label = match name {
                        Some(name) => tf("scene.charge", &[&name.to_uppercase()]),
                        None => tf("scene.arc", &[&if other.high { t("common.high") } else { t("common.low") }]),
                    };
                    let color = other.charge.map_or(white, charge_color);
                    facts.push(Fact { charge: other.charge.filter(|_| name.is_some()), ..Fact::new(&label, tf("scene.clears_by", &[&metres(by)]), color) });
                }
                None => {
                    if let Some((thing, x)) = one.meets.may.first().and_then(|&i| at(i)) {
                        facts.push(Fact::new(t("scene.before_it"), tf("terrain.may_hit_thing", &[&thing, &x]), colour(MAY, 1.0)));
                    }
                }
            }
        }
        Some(Spot::May(group)) => {
            let all = counted(things, &one.meets.may);
            let Some(here) = group.first().and_then(|&i| all.iter().position(|run| run.contains(&i))) else { return facts };
            // Of a fence's parts, the one the shell passes nearest.
            let Some(thing) = all[here].iter().filter_map(|&i| things.get(i)).min_by(|a, b| a.gap_m.total_cmp(&b.gap_m)) else { return facts };
            let part = match thing.name {
                ThingName::Tree => t("scene.trunk"),
                ThingName::Fence if thing.post => t("scene.post"),
                ThingName::Fence => t("scene.fence"),
                ThingName::Wreck => t("scene.wreck"),
                other => scenery::words(other).0,
            };
            let passes = if thing.gap_m < 0.05 { tf("scene.through", &[&part]) } else { tf("scene.beside", &[&format!("{:.1}", thing.gap_m), &part]) };
            let mut first = Fact::new(t("scene.passes"), passes, colour(MAY, 1.0));
            first.small = (thing.gap_m <= scene.gun_error_m).then(|| tf("scene.gun_error", &[&format!("{:.1}", scene.gun_error_m)]));
            facts.push(first);
            // What comes after it on the way, else what came before.
            let later: Vec<usize> = all[here + 1..].iter().filter_map(|run| run.first().copied()).collect();
            let earlier = all[..here].last().and_then(|run| run.first().copied());
            let next = match later.len() {
                0 => one.meets.stop.map(|stop| (t("scene.then"), tf("terrain.hits_thing", &[&scenery::words(stop.name).1, &metres(stop.x_m)]), colour(BLOCK, 1.0))),
                1 => at(later[0]).map(|(thing, x)| (t("scene.then"), tf("scene.a_at", &[&thing, &x]), colour(MAY, 1.0))),
                n => at(later[0]).map(|(_, x)| (t("scene.then"), tf("scene.more", &[&n, &x]), colour(MAY, 1.0))),
            };
            let next = next.or_else(|| earlier.and_then(at).map(|(thing, x)| (t("scene.before_it"), tf("scene.a_at", &[&thing, &x]), colour(MAY, 1.0))));
            facts.extend(next.map(|(label, value, color)| Fact::new(label, value, color)));
        }
        None => {}
    }
    facts
}

fn draw_facts(s: &Surface, f: &Fonts, facts: &[Fact], x: f32, mut y: f32) -> windows::core::Result<()> {
    let text = Text { s };
    let right = x + WIDTH - LENS_W - FACTS_GAP;
    let grey = colour(GREY, 0.9);
    for fact in facts {
        let mut lx = x;
        if let Some(index) = fact.charge {
            s.charge_bags(x, y + 7.0, index + 1, charge_color(index));
            lx += 28.0;
        }
        s.text_on_caps(&fact.label, &f.small.format, &f.small.metrics, lx, right, y + 7.0, grey);
        let font = if text.width(&fact.value, &f.value)? <= right - x { &f.value } else { &f.name };
        s.text_on_caps(&fact.value, &font.format, &font.metrics, x, right, y + 24.0, fact.color);
        y += 40.0;
        if let Some(small) = &fact.small {
            s.text_on_caps(small, &f.small.format, &f.small.metrics, x, right, y + 2.0, grey);
            y += 20.0;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenery::{SceneSection, TreeLook};

    fn tree(along: f32) -> SceneThing {
        SceneThing { name: ThingName::Tree, look: Some(TreeLook::Pine), post: false, along_m: along, run_m: (along - 0.3, along + 0.3), gap_m: 0.2, foot_m: 0.0, top_m: 16.0, crown_m: 5.0, crown_top_m: 18.0 }
    }

    fn scene(things: Vec<SceneThing>, stop: Option<SceneStop>) -> PlanScene {
        let may = (0..things.len()).collect();
        let scenery = Scenery { id: 1, ground: vec![(0.0, 0.0), (1200.0, 0.0)], things, sections: vec![SceneSection { name: ThingName::House, look: None, object: 7, tops: vec![(610.0, 9.0), (616.0, 9.0)] }], water: Vec::new() };
        PlanScene { scenery: Arc::new(scenery), arcs: vec![SceneArc { charge: None, meets: PathMeets { stop, may } }], about: Some(0), enlarge: true, target: "B".into(), gun_error_m: 0.7, spot: 0, quiet: true }
    }

    #[test]
    fn the_parts_of_a_fence_count_once() {
        let fence = |along: f32, post: bool| SceneThing { name: ThingName::Fence, post, look: None, ..tree(along) };
        let things = vec![tree(242.0), tree(583.0), fence(652.0, true), fence(653.0, false), fence(653.0, true), fence(654.0, false), fence(700.0, false)];
        let may: Vec<usize> = (0..things.len()).collect();
        assert_eq!(counted(&things, &may), vec![vec![0], vec![1], vec![2, 3, 4, 5], vec![6]]);
    }

    #[test]
    fn things_close_together_share_a_place() {
        // Three trees: two within one view, one far on.
        let places = spots(&scene(vec![tree(300.0), tree(312.0), tree(500.0)], None));
        assert_eq!(places, vec![Spot::May(vec![0, 1]), Spot::May(vec![2])]);
    }

    #[test]
    fn the_blocker_comes_first_and_takes_what_is_near_it() {
        let stop = SceneStop { x_m: 610.0, y_m: 5.0, name: ThingName::House, section: Some(0) };
        let places = spots(&scene(vec![tree(300.0), tree(600.0)], Some(stop)));
        assert_eq!(places, vec![Spot::Stop, Spot::May(vec![0])]);
        assert!((height(&scene(Vec::new(), Some(stop))) - 234.0).abs() < 0.1);
        assert!((height(&scene(Vec::new(), None)) - 94.0).abs() < 0.1);
    }
}
