//! What stands on a line of fire over a map of our own data, and how the profiles draw it: each
//! thing where the line meets it, as the line cuts it, nothing that stands beside the line. A
//! building by its section, a fence or a wreck by the stretch of the line inside it, a tree by its
//! species' outline. Places along the line and heights are the chart's; a building's and a tree's
//! own shape is at the height scale both ways, or a flat shot's chart would draw them as needles.
//! What the path meets has a thin line of its colour: red what surely stops the shell,
//! yellow-green what may (it can be knocked down, and whether it was cannot be seen).

use std::cell::{Ref, RefCell};
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};

use crate::panel::rect;
use crate::plan::ground_at;
use crate::render::{rgba, Kept, Surface};

/// What surely stops the shell, and what may.
pub(crate) const BLOCK: (u8, u8, u8) = (255, 82, 70);
pub(crate) const MAY: (u8, u8, u8) = (205, 255, 20);
/// The silhouettes' tones, lighter at the top: conifers, snow trees, broadleaved trees, autumn
/// trees, arid trees, bare wood, buildings, fences.
const CONIFER: [(u8, u8, u8); 2] = [(92, 120, 96), (56, 78, 64)];
const SNOW_TREE: [(u8, u8, u8); 2] = [(174, 184, 190), (108, 120, 128)];
const BROADLEAF: [(u8, u8, u8); 2] = [(112, 136, 98), (70, 90, 64)];
const AUTUMN: [(u8, u8, u8); 2] = [(148, 120, 84), (96, 76, 52)];
const ARID: [(u8, u8, u8); 2] = [(126, 136, 106), (82, 92, 68)];
const DEAD: [(u8, u8, u8); 2] = [(120, 112, 104), (78, 72, 66)];
const BUILT: [(u8, u8, u8); 2] = [(184, 179, 168), (132, 128, 120)];
const FENCE: [(u8, u8, u8); 2] = [(156, 142, 122), (112, 102, 90)];

pub(crate) fn colour(c: (u8, u8, u8), a: f32) -> D2D1_COLOR_F {
    rgba(c.0, c.1, c.2, a)
}

/// What a thing is, for its words and how it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThingName {
    Ground,
    Tree,
    Fence,
    Wreck,
    House,
    Barn,
    Garage,
    Fortification,
    Truck,
    Sign,
    Base,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeLook {
    Pine,
    PineSmall,
    PineSnow,
    Poplar,
    Broadleaf,
    AutumnTree,
    Birch,
    DeadTree,
    SnowTree,
    Palm,
    Olive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildingLook {
    House,
    Townhouse,
    Barn,
    Shed,
    Garage,
    Wall,
    DesertHouse,
    VillageHouse,
    SnowHouse,
    StoneHouse,
    Industrial,
    Hangar,
    Bunker,
    Ruin,
    Church,
    Hedge,
}

/// A thing that can be knocked down, as the line meets it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneThing {
    pub name: ThingName,
    pub look: Option<TreeLook>,
    /// A fence's post rather than its wall.
    pub post: bool,
    /// Where it stands along the line, the stretch of the line inside its box, and how far its
    /// box is from the line (m).
    pub along_m: f32,
    pub run_m: (f32, f32),
    pub gap_m: f32,
    /// Its foot and top where a shell can hit it (m above the gun's floor); a tree's crown's
    /// width and top.
    pub foot_m: f32,
    pub top_m: f32,
    pub crown_m: f32,
    pub crown_top_m: f32,
}

/// What the line cuts of a thing that cannot be knocked down: the tops along the cut (m from the
/// gun, m above its floor).
#[derive(Clone, Debug, PartialEq)]
pub struct SceneSection {
    pub name: ThingName,
    pub look: Option<BuildingLook>,
    pub object: u32,
    pub tops: Vec<(f32, f32)>,
}

/// Everything on one line of fire. Compared by `id`: made once for a line and shared.
#[derive(Debug)]
pub struct Scenery {
    pub id: u64,
    /// The ground every half metre: m from the gun, m above its floor.
    pub ground: Vec<(f32, f32)>,
    pub things: Vec<SceneThing>,
    pub sections: Vec<SceneSection>,
    /// Stretches of water: from, to, and the surface.
    pub water: Vec<(f32, f32, f32)>,
}

impl PartialEq for Scenery {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

/// Where a path surely ends (m from the gun, m above its floor).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneStop {
    pub x_m: f32,
    pub y_m: f32,
    pub name: ThingName,
    /// The section struck (`Scenery::sections`).
    pub section: Option<usize>,
}

/// What one path meets: where it surely stops, and the things that can be knocked down that it
/// goes by before that (`Scenery::things`), nearest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PathMeets {
    pub stop: Option<SceneStop>,
    pub may: Vec<usize>,
}

/// A drawing of `assets/scenery.bin` (`tools/overlay/scenery_bin.py`): premultiplied BGRA.
pub(crate) struct Picture {
    pub name: String,
    pub w: u32,
    pub h: u32,
    /// The whole drawing's size, before a building's roof was cut off.
    full: (u32, u32),
    pub roof: (u8, u8, u8),
    pub bgra: Vec<u8>,
}

const GENERIC_BUILDINGS: [&str; 6] = ["house", "townhouse", "barn", "shed", "garage", "wall"];

pub(crate) fn pictures() -> &'static [Picture] {
    static PICTURES: OnceLock<Vec<Picture>> = OnceLock::new();
    PICTURES.get_or_init(|| {
        let bytes: &[u8] = include_bytes!("../assets/scenery.bin");
        assert_eq!(&bytes[..4], b"MTCN", "scenery asset");
        let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
        let mut at = 6;
        let u16_at = |at: &mut usize| {
            let v = u32::from(u16::from_le_bytes([bytes[*at], bytes[*at + 1]]));
            *at += 2;
            v
        };
        (0..count)
            .map(|_| {
                let len = usize::from(bytes[at]);
                let name = String::from_utf8(bytes[at + 1..at + 1 + len].to_vec()).expect("picture name");
                at += 1 + len;
                let (w, h, fw, fh) = (u16_at(&mut at), u16_at(&mut at), u16_at(&mut at), u16_at(&mut at));
                let roof = (bytes[at], bytes[at + 1], bytes[at + 2]);
                at += 3;
                let size = (w * h * 4) as usize;
                let bgra = bytes[at..at + size].to_vec();
                at += size;
                Picture { name, w, h, full: (fw, fh), roof, bgra }
            })
            .collect()
    })
}

fn tree_picture(look: TreeLook) -> usize {
    let name = match look {
        TreeLook::Pine => "pine",
        TreeLook::PineSmall => "pine_small",
        TreeLook::PineSnow => "pine_snow",
        TreeLook::Poplar => "poplar",
        TreeLook::Broadleaf => "broadleaf",
        TreeLook::AutumnTree => "autumn_tree",
        TreeLook::Birch => "birch",
        TreeLook::DeadTree => "dead_tree",
        TreeLook::SnowTree => "snow_tree",
        TreeLook::Palm => "palm",
        TreeLook::Olive => "olive",
    };
    pictures().iter().position(|p| p.name == name).expect("tree picture")
}

/// The drawing for an explicit building style.
pub(crate) fn building_picture(look: BuildingLook) -> &'static Picture {
    let name = match look {
        BuildingLook::House => "house",
        BuildingLook::Townhouse => "townhouse",
        BuildingLook::Barn => "barn",
        BuildingLook::Shed => "shed",
        BuildingLook::Garage => "garage",
        BuildingLook::Wall => "wall",
        BuildingLook::DesertHouse => "desert_house",
        BuildingLook::VillageHouse => "village_house",
        BuildingLook::SnowHouse => "snow_house",
        BuildingLook::StoneHouse => "stone_house",
        BuildingLook::Industrial => "industrial",
        BuildingLook::Hangar => "hangar",
        BuildingLook::Bunker => "bunker",
        BuildingLook::Ruin => "ruin",
        BuildingLook::Church => "church",
        BuildingLook::Hedge => "hedge",
    };
    pictures().iter().find(|p| p.name == name).expect("building picture")
}

/// The generic building drawing whose shape is nearest a section `width_m` wide and `height_m` high.
pub(crate) fn building_for(width_m: f32, height_m: f32) -> &'static Picture {
    let want = (width_m.max(0.1) / height_m.max(0.5)).ln();
    pictures()
        .iter()
        .filter(|p| GENERIC_BUILDINGS.contains(&p.name.as_str()))
        .min_by(|a, b| {
            let off = |p: &Picture| ((p.full.0 as f32 / p.full.1 as f32).ln() - want).abs();
            off(a).total_cmp(&off(b))
        })
        .expect("building picture")
}

/// How a tree's drawing is painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Paint {
    /// The profiles' silhouette in its kind's tone.
    Silhouette,
    /// The silhouette's shape in the colour of what may be hit: its outline, drawn around it.
    May,
    /// The enlarged view's quiet shape.
    Quiet,
    /// The drawing as it is.
    Drawing,
}

fn painted(picture: &Picture, paint: Paint, tone: [(u8, u8, u8); 2]) -> Vec<u8> {
    if paint == Paint::Drawing {
        return picture.bgra.clone();
    }
    let h = picture.h.max(2) as f32;
    let mut out = Vec::with_capacity(picture.bgra.len());
    for (i, p) in picture.bgra.chunks_exact(4).enumerate() {
        let a = f32::from(p[3]);
        let row = (i as u32 / picture.w) as f32 / (h - 1.0);
        let (c, a) = match paint {
            Paint::Silhouette => {
                let mix = |t: u8, b: u8| f32::from(t) * (1.0 - row) + f32::from(b) * row;
                ((mix(tone[0].0, tone[1].0), mix(tone[0].1, tone[1].1), mix(tone[0].2, tone[1].2)), ((a - 40.0) * 3.0).clamp(0.0, 255.0))
            }
            Paint::May => ((f32::from(MAY.0), f32::from(MAY.1), f32::from(MAY.2)), if a > 90.0 { 255.0 } else { 0.0 }),
            Paint::Quiet => ((116.0, 140.0, 112.0), a * 150.0 / 255.0),
            Paint::Drawing => unreachable!(),
        };
        let m = a / 255.0;
        out.extend([(c.2 * m) as u8, (c.1 * m) as u8, (c.0 * m) as u8, a as u8]);
    }
    out
}

fn tone_of(look: TreeLook) -> [(u8, u8, u8); 2] {
    match look {
        TreeLook::Pine | TreeLook::PineSmall => CONIFER,
        TreeLook::PineSnow | TreeLook::SnowTree => SNOW_TREE,
        TreeLook::Poplar | TreeLook::Broadleaf | TreeLook::Birch => BROADLEAF,
        TreeLook::AutumnTree => AUTUMN,
        TreeLook::Palm | TreeLook::Olive => ARID,
        TreeLook::DeadTree => DEAD,
    }
}

fn section_tone(section: &SceneSection) -> [(u8, u8, u8); 2] {
    if section.look == Some(BuildingLook::Hedge) { BROADLEAF } else { BUILT }
}

/// The trees' drawings on one surface's device, each painted once; cleared when it is made again.
#[derive(Default)]
pub(crate) struct Cache(RefCell<Vec<((TreeLook, Paint), Kept)>>);

impl Cache {
    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    fn tree(&self, s: &Surface, look: TreeLook, paint: Paint) -> windows::core::Result<Ref<'_, Kept>> {
        let index = self.0.borrow().iter().position(|(k, _)| *k == (look, paint));
        let index = match index {
            Some(i) => i,
            None => {
                let picture = &pictures()[tree_picture(look)];
                let kept = s.picture(&painted(picture, paint, tone_of(look)), picture.w, picture.h)?;
                let mut all = self.0.borrow_mut();
                all.push(((look, paint), kept));
                all.len() - 1
            }
        };
        Ok(Ref::map(self.0.borrow(), |all| &all[index].1))
    }

    /// A tree's drawing into `at`, mirrored when `flip`, `opacity` of its own.
    pub(crate) fn draw(&self, s: &Surface, look: TreeLook, paint: Paint, at: D2D_RECT_F, flip: bool, opacity: f32) -> windows::core::Result<()> {
        let kept = self.tree(s, look, paint)?;
        s.bitmap(&kept, at, opacity, flip);
        Ok(())
    }

    /// A line of `paint`'s colour a pixel wide around a tree drawn into `at`.
    pub(crate) fn outline(&self, s: &Surface, look: TreeLook, paint: Paint, at: D2D_RECT_F, flip: bool) -> windows::core::Result<()> {
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-0.7, -0.7), (0.7, -0.7), (-0.7, 0.7), (0.7, 0.7)] {
            self.draw(s, look, paint, rect(at.left + dx, at.top + dy, at.right + dx, at.bottom + dy), flip, 1.0)?;
        }
        Ok(())
    }
}

/// A chart's two scales over a stretch of the line.
pub(crate) struct Chart<'a> {
    /// px of a distance (m from the gun) and of a height (m above its floor).
    pub x: &'a dyn Fn(f32) -> f32,
    pub y: &'a dyn Fn(f32) -> f32,
    /// px a metre of height is near the ground: the widths of buildings and trees too.
    pub ky: f32,
}

impl Chart<'_> {
    /// The distance (m) at a px.
    pub(crate) fn metres(&self, px: f32) -> f32 {
        (px - (self.x)(0.0)) / ((self.x)(1.0) - (self.x)(0.0))
    }

    /// The ground's px height at a px.
    pub(crate) fn ground_px(&self, ground: &[(f32, f32)], px: f32) -> f32 {
        (self.y)(ground_at(ground, self.metres(px)))
    }

    /// The ground line's points from `from` to `to` m, about one a px.
    pub(crate) fn ground_line(&self, ground: &[(f32, f32)], from: f32, to: f32) -> Vec<(f32, f32)> {
        let (a, b) = ((self.x)(from), (self.x)(to));
        let n = ((b - a).abs().ceil() as usize).max(1);
        (0..=n).map(|i| from + (to - from) * i as f32 / n as f32).map(|m| ((self.x)(m), (self.y)(ground_at(ground, m)))).collect()
    }
}

/// What a profile shows of the scenery for one path.
pub(crate) struct Shown<'a> {
    pub meets: &'a PathMeets,
    /// The things the path passes by too (the setting; those in its way show either way).
    pub quiet: bool,
    /// The path's px height at a px, `None` past where it ends.
    pub path: &'a dyn Fn(f32) -> Option<f32>,
    /// The stretch drawn (m).
    pub from_m: f32,
    pub to_m: f32,
}

/// A section's outline: its tops at one scale both ways, the point `anchor_m` of it at
/// `anchor_px`, down to the ground as drawn, at least `least` px wide.
pub(crate) fn section_shape(chart: &Chart, ground: &[(f32, f32)], tops: &[(f32, f32)], anchor_m: f32, anchor_px: f32, ky: f32, least: f32) -> Vec<(f32, f32)> {
    let step = if tops.len() > 1 { tops[1].0 - tops[0].0 } else { 0.5 };
    let last = tops[tops.len() - 1];
    let mut xs: Vec<f32> = tops.iter().map(|t| anchor_px + (t.0 - anchor_m) * ky).collect();
    xs.push(anchor_px + (last.0 + step - anchor_m) * ky);
    let width = xs[xs.len() - 1] - xs[0];
    if width < least {
        let mid = (xs[0] + xs[xs.len() - 1]) / 2.0;
        for x in &mut xs {
            *x = mid + (*x - mid) * least / width.max(0.5);
        }
    }
    let mut shape: Vec<(f32, f32)> = xs.iter().zip(tops.iter().map(|t| t.1).chain([last.1])).map(|(&x, h)| (x, (chart.y)(h))).collect();
    let (a, b) = (xs[0], xs[xs.len() - 1]);
    let n = ((b - a) / 2.0) as usize + 2;
    shape.extend((0..n).map(|i| b - (b - a) * i as f32 / (n - 1) as f32).map(|px| (px, chart.ground_px(ground, px) + 1.0)));
    shape
}

/// A shape in its kind's tone, with a thin line of `line` around it when it is in the way.
fn shape(s: &Surface, points: &[(f32, f32)], tone: [(u8, u8, u8); 2], line: Option<(u8, u8, u8)>) -> windows::core::Result<()> {
    if let Some(c) = line {
        s.polygon(points, None, Some((colour(c, 1.0), 2.0)))?;
    }
    s.gradient_polygon(points, colour(tone[0], 1.0), colour(tone[1], 1.0))
}

/// A tree's box on a chart: its crown's width and its height at the height scale, standing on the
/// ground at its place.
pub(crate) fn tree_box(chart: &Chart, ground: &[(f32, f32)], t: &SceneThing) -> D2D_RECT_F {
    let w = (t.crown_m * chart.ky).max(3.0);
    let base = (chart.y)(ground_at(ground, t.along_m)) + 1.0;
    let h = (base - (chart.y)(t.crown_top_m)).max(4.0);
    let x = (chart.x)(t.along_m);
    rect(x - w / 2.0, base - h, x + w / 2.0, base)
}

/// A fence post, a stretch of fence or a wreck: the stretch of the line inside its box up to its
/// own top, down to the ground as drawn.
fn piece_shape(chart: &Chart, ground: &[(f32, f32)], t: &SceneThing) -> Vec<(f32, f32)> {
    let (mut a, mut b) = ((chart.x)(t.run_m.0), (chart.x)(t.run_m.1));
    let least = if t.post { 3.0 } else { 2.2 };
    if b - a < least {
        let mid = (a + b) / 2.0;
        (a, b) = (mid - least / 2.0, mid + least / 2.0);
    }
    let n = (b - a) as usize + 2;
    let xs: Vec<f32> = (0..n).map(|i| a + (b - a) * i as f32 / (n - 1) as f32).collect();
    let top = xs.iter().map(|&px| chart.ground_px(ground, px) - 2.0).fold((chart.y)(t.top_m), f32::min);
    let mut points = vec![(a, top), (b, top)];
    points.extend(xs.iter().rev().map(|&px| (px, chart.ground_px(ground, px) + 1.0)));
    points
}

/// One thing that can be knocked down, drawn on a profile; `line`: the colour around one in the
/// way.
fn thing(s: &Surface, cache: &Cache, chart: &Chart, ground: &[(f32, f32)], t: &SceneThing, index: usize, line: Option<Paint>) -> windows::core::Result<()> {
    if t.name != ThingName::Tree {
        return shape(s, &piece_shape(chart, ground, t), FENCE, line.map(|_| MAY));
    }
    let look = t.look.unwrap_or(TreeLook::Broadleaf);
    let at = tree_box(chart, ground, t);
    let flip = index % 2 == 1;
    if let Some(paint) = line {
        cache.outline(s, look, paint, at, flip)?;
    }
    cache.draw(s, look, Paint::Silhouette, at, flip, 1.0)?;
    // The trunk is the part a shell can hit, a hair at this size: no thinner than a line.
    let w = ((t.run_m.1 - t.run_m.0) * chart.ky).max(1.8).min(at.right - at.left);
    let cx = (at.left + at.right) / 2.0;
    s.fill_rect(rect(cx - w / 2.0, at.bottom - 0.2 * (at.bottom - at.top), cx + w / 2.0, at.bottom), colour(tone_of(look)[1], 1.0));
    Ok(())
}

/// The things in the way again, over what was drawn since the scenery, inside `clip`.
pub(crate) fn draw_in_way(s: &Surface, cache: &Cache, scenery: &Scenery, chart: &Chart, meets: &PathMeets, clip: D2D_RECT_F) -> windows::core::Result<()> {
    s.clipped(clip, || {
        for &i in &meets.may {
            let Some(t) = scenery.things.get(i) else { continue };
            let at = if t.name == ThingName::Tree { tree_box(chart, &scenery.ground, t) } else { rect((chart.x)(t.run_m.0) - 2.0, (chart.y)(t.top_m), (chart.x)(t.run_m.1) + 2.0, (chart.y)(t.foot_m)) };
            if at.right >= clip.left && at.left <= clip.right && at.bottom >= clip.top && at.top <= clip.bottom {
                thing(s, cache, chart, &scenery.ground, t, i, Some(Paint::May))?;
            }
        }
        Ok(())
    })
}

/// The words for a thing: on its own ("house") and in a sentence ("a house").
pub(crate) fn words(name: ThingName) -> (&'static str, &'static str) {
    use crate::lang::t;
    match name {
        ThingName::Ground => (t("thing.ground"), t("thing.the_ground")),
        ThingName::Tree => (t("thing.tree"), t("thing.a_tree")),
        ThingName::Fence => (t("thing.fence"), t("thing.a_fence")),
        ThingName::Wreck => (t("thing.wreck"), t("thing.a_wreck")),
        ThingName::House => (t("thing.house"), t("thing.a_house")),
        ThingName::Barn => (t("thing.barn"), t("thing.a_barn")),
        ThingName::Garage => (t("thing.garage"), t("thing.a_garage")),
        ThingName::Fortification => (t("thing.fortification"), t("thing.a_fortification")),
        ThingName::Truck => (t("thing.truck"), t("thing.a_truck")),
        ThingName::Sign => (t("thing.sign"), t("thing.a_sign")),
        ThingName::Base => (t("thing.base"), t("thing.a_base")),
        ThingName::Other => (t("thing.other"), t("thing.an_other")),
    }
}

/// The scenery of a profile: the buildings the line cuts (the struck one outlined), then the
/// things on the line, those in the path's way over the others; all cut off below the ground line.
pub(crate) fn draw_silhouettes(s: &Surface, cache: &Cache, scenery: &Scenery, chart: &Chart, shown: &Shown, ceiling: f32) -> windows::core::Result<()> {
    let ground = &scenery.ground;
    // Nothing reaches below the ground line.
    let line = chart.ground_line(ground, shown.from_m.max(0.0), shown.to_m);
    let (first, last) = (line[0], line[line.len() - 1]);
    let mut above = vec![(first.0 - 12.0, ceiling), (first.0 - 12.0, first.1 + 0.7)];
    above.extend(line.iter().map(|&(x, y)| (x, y + 0.7)));
    above.extend([(last.0 + 12.0, last.1 + 0.7), (last.0 + 12.0, ceiling)]);
    s.masked(&above, || {
        let struck = shown.meets.stop.and_then(|st| Some((st.section?, st.x_m)));
        if shown.quiet {
            for (i, section) in scenery.sections.iter().enumerate() {
                let (Some(a), Some(b)) = (section.tops.first(), section.tops.last()) else { continue };
                let mid = (a.0 + b.0) / 2.0;
                if Some(i) == struck.map(|s| s.0) || mid < shown.from_m || mid > shown.to_m {
                    continue;
                }
                let points = section_shape(chart, ground, &section.tops, mid, (chart.x)(mid), chart.ky, 4.0);
                // Its own shape takes more of the line than it has: one the path passes close over
                // would seem to be met, and is left out.
                let over = points.iter().take(section.tops.len() + 1).all(|&(px, py)| (shown.path)(px).is_none_or(|path| py - path >= 2.0));
                if over {
                    shape(s, &points, section_tone(section), None)?;
                }
            }
        }
        if let Some((i, x_m)) = struck
            && let Some(section) = scenery.sections.get(i)
        {
            shape(s, &section_shape(chart, ground, &section.tops, x_m, (chart.x)(x_m), chart.ky, 4.0), section_tone(section), Some(BLOCK))?;
        }
        for hot in [false, true] {
            if !hot && !shown.quiet {
                continue;
            }
            let mut things: Vec<(usize, &SceneThing)> = scenery
                .things
                .iter()
                .enumerate()
                .filter(|(i, t)| shown.meets.may.contains(i) == hot && t.along_m >= shown.from_m && t.along_m <= shown.to_m)
                .collect();
            // Fences and wrecks first, then the trees, the taller behind.
            things.sort_by(|a, b| (a.1.name == ThingName::Tree).cmp(&(b.1.name == ThingName::Tree)).then(b.1.crown_top_m.total_cmp(&a.1.crown_top_m)));
            for (i, t) in things {
                thing(s, cache, chart, ground, t, i, hot.then_some(Paint::May))?;
            }
        }
        Ok(())
    })
}

/// The water along the line up to `until` m out, where the ground line ends: from its surface down
/// to the bed, which is the ground line there.
pub(crate) fn draw_water(s: &Surface, scenery: &Scenery, chart: &Chart, until: f32) -> windows::core::Result<()> {
    for &(from_m, to_m, surface) in &scenery.water {
        let to_m = to_m.min(until);
        let (a, b) = ((chart.x)(from_m), (chart.x)(to_m));
        if b - a < 1.0 {
            continue;
        }
        let y = (chart.y)(surface);
        let bed = chart.ground_line(&scenery.ground, from_m, to_m);
        let mut hollow = vec![(a, y), (b, y)];
        hollow.extend(bed.iter().rev().map(|&(px, g)| (px, g.max(y))));
        s.polygon(&hollow, Some(crate::plan::WATER_FILL), None)?;
        s.line((a, y), (b, y), crate::plan::WATER_LINE, 1.5);
    }
    Ok(())
}

/// A struck building's section dressed as the nearest building drawing: its wall over the whole
/// section, a roof `band` px thick along the section's own top edge (`tops`: px from the box's top,
/// one a column). Premultiplied BGRA of `tops.len()` × `height`.
pub(crate) fn dressed(picture: &Picture, tops: &[f32], height: usize, band: usize) -> Vec<u8> {
    let width = tops.len();
    let mut out = vec![0u8; width * height * 4];
    let wall_h = height.saturating_sub(band).max(1);
    let sample = |u: f32, v: f32| -> [f32; 3] {
        let (x, y) = (u * (picture.w - 1) as f32, v * (picture.h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(picture.w as usize - 1), (y0 + 1).min(picture.h as usize - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize, c: usize| f32::from(picture.bgra[(y * picture.w as usize + x) * 4 + c]);
        std::array::from_fn(|c| (at(x0, y0, c) * (1.0 - fx) + at(x1, y0, c) * fx) * (1.0 - fy) + (at(x0, y1, c) * (1.0 - fx) + at(x1, y1, c) * fx) * fy)
    };
    for (x, &t) in tops.iter().enumerate() {
        let top = t.clamp(0.0, height as f32 - 1.0) as usize;
        let u = if width > 1 { x as f32 / (width - 1) as f32 } else { 0.5 };
        for y in top..height {
            let v = (y.saturating_sub(band)) as f32 / (wall_h.max(2) - 1) as f32;
            let mut bgr = sample(u, v.min(1.0));
            if y < top + band {
                // Tiles darken towards the eaves.
                let shade = 1.0 - 0.28 * ((y - top) as f32 / band.max(1) as f32).min(1.0);
                bgr = [f32::from(picture.roof.2) * shade, f32::from(picture.roof.1) * shade, f32::from(picture.roof.0) * shade];
            } else if y < top + band + (band / 5).max(1) {
                bgr = bgr.map(|c| c * 0.55);
            }
            let i = (y * width + x) * 4;
            out[i..i + 4].copy_from_slice(&[bgr[0] as u8, bgr[1] as u8, bgr[2] as u8, 255]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tree_and_a_building_of_each_shape_have_a_picture() {
        for look in [
            TreeLook::Pine,
            TreeLook::PineSmall,
            TreeLook::PineSnow,
            TreeLook::Poplar,
            TreeLook::Broadleaf,
            TreeLook::AutumnTree,
            TreeLook::Birch,
            TreeLook::DeadTree,
            TreeLook::SnowTree,
            TreeLook::Palm,
            TreeLook::Olive,
        ] {
            let p = &pictures()[tree_picture(look)];
            assert_eq!(p.bgra.len(), (p.w * p.h * 4) as usize);
        }
        for look in [
            BuildingLook::House,
            BuildingLook::Townhouse,
            BuildingLook::Barn,
            BuildingLook::Shed,
            BuildingLook::Garage,
            BuildingLook::Wall,
            BuildingLook::DesertHouse,
            BuildingLook::VillageHouse,
            BuildingLook::SnowHouse,
            BuildingLook::StoneHouse,
            BuildingLook::Industrial,
            BuildingLook::Hangar,
            BuildingLook::Bunker,
            BuildingLook::Ruin,
            BuildingLook::Church,
            BuildingLook::Hedge,
        ] {
            let p = building_picture(look);
            assert_eq!(p.bgra.len(), (p.w * p.h * 4) as usize);
        }
        // A tall narrow section, a low wide one and a house's get different drawings.
        assert_eq!(building_for(6.0, 12.0).name, "townhouse");
        assert_eq!(building_for(20.0, 6.0).name, "shed");
        assert_eq!(building_for(9.0, 9.0).name, "house");
    }

    #[test]
    fn a_dressed_wall_follows_the_sections_top() {
        let picture = building_for(9.0, 9.0);
        // A gable: the top rises towards the middle.
        let tops: Vec<f32> = (0..40).map(|x| (x as f32 - 20.0).abs()).collect();
        let bgra = dressed(picture, &tops, 40, 6);
        let alpha = |x: usize, y: usize| bgra[(y * 40 + x) * 4 + 3];
        assert_eq!((alpha(0, 5), alpha(0, 30), alpha(20, 0), alpha(20, 39)), (0, 255, 255, 255));
    }
}
