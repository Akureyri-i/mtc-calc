//! The view from above of a place on a map whose ground and obstacles we have, as the flight card
//! shows it: the ground lit by its slopes, roads, buildings with their own outlines and roofs, other
//! standing things, trees as wide as their crowns with their shadows, and water.

use mtc_maps::world::ThingKind;
use mtc_maps::World;

use crate::fire::{THING_MIN_M, TOP_GROUND, TOP_HOUSE_SHADOW, TOP_OTHER, TOP_RELIEF, TOP_SHADE, TOP_SHORE, TOP_WATER, box_blur, top_tone};

const ROAD: [f32; 3] = [132.0, 128.0, 116.0];
const ROAD_SHADE: f32 = 30.0;
const ROOF: [f32; 3] = [186.0, 182.0, 170.0];
const ROOF_EDGE: [f32; 3] = [104.0, 102.0, 96.0];
/// How much a roof's slope to the north-west brightens it.
const ROOF_SLOPE: f32 = 0.55;
const ROOF_LIGHT: f32 = 38.0;
/// The slope of a roof is taken over this far (m), so that its faces read rather than its steps.
const ROOF_STEP_M: f64 = 1.2;
const HOUSE_SHADOW_M: f64 = 1.0;
const CONIFER: [f32; 3] = [44.0, 78.0, 58.0];
const BROADLEAF: [f32; 3] = [84.0, 112.0, 54.0];
const TREE_SHADOW: f32 = 0.74;
/// A tree's shadow falls this share of its height to the south-east.
const SHADOW_PER_METRE: f64 = 0.16;
/// A crown's rim is darker; the side towards the light brighter, the other darker.
const CROWN_RIM: f32 = 0.80;
const CROWN_LIT: f32 = 20.0;
const CROWN_UNLIT: f32 = -18.0;

#[derive(Clone, Copy, PartialEq)]
enum Pixel {
    Ground,
    Road,
    /// A building's roof, and its height there (m).
    Roof(f32),
    Other,
}

/// The place around `centre` (normalised map coordinates) `view_m` m each way, north up, as
/// `side` × `side` BGRA pixels, on a map `size_m` across.
pub fn render(world: &World, size_m: f64, centre: (f64, f64), view_m: f64, side: usize) -> Vec<u8> {
    let n = side;
    let mpp = 2.0 * view_m / n as f64;
    let step = mpp / size_m;
    let half = n as f64 / 2.0;
    let at = |k: usize| (centre.0 + ((k % n) as f64 + 0.5 - half) * step, centre.1 + ((k / n) as f64 + 0.5 - half) * step);
    let idx = |i: i64, j: i64| (j.clamp(0, n as i64 - 1) as usize) * n + i.clamp(0, n as i64 - 1) as usize;

    // The ground, a floor of parts standing in where there is none, lit from the north-west.
    let heights: Vec<Option<f64>> = (0..n * n).map(|k| { let (u, v) = at(k); world.ground_m(u, v).or_else(|| world.surface_m(u, v)) }).collect();
    let known: Vec<f64> = heights.iter().flatten().copied().collect();
    let mean = known.iter().sum::<f64>() / known.len().max(1) as f64;
    let ground: Vec<f32> = heights.iter().map(|h| h.unwrap_or(mean) as f32).collect();
    let mut smooth = ground.clone();
    let radius = ((1.0 / mpp).round() as usize).clamp(1, 6);
    for _ in 0..2 {
        smooth = box_blur(&smooth, n, radius);
    }
    let mut light = vec![0f32; n * n];
    for k in 0..n * n {
        let (i, j) = ((k % n) as i64, (k / n) as i64);
        let gx = (smooth[idx(i + 1, j)] - smooth[idx(i - 1, j)]) / (2.0 * mpp as f32);
        let gy = (smooth[idx(i, j + 1)] - smooth[idx(i, j - 1)]) / (2.0 * mpp as f32);
        light[k] = (0.5 - (gx + gy) * TOP_RELIEF).clamp(0.0, 1.0) - 0.5;
    }

    let above = world.above(centre, step, n);
    let pixels: Vec<Pixel> = above
        .things
        .iter()
        .zip(&ground)
        .map(|(thing, &g)| match *thing {
            Some((_, ThingKind::Road)) => Pixel::Road,
            Some((top, kind)) if top - g >= THING_MIN_M as f32 => match kind {
                ThingKind::House | ThingKind::Barn | ThingKind::Garage => Pixel::Roof(top),
                _ => Pixel::Other,
            },
            _ => Pixel::Ground,
        })
        .collect();
    let roof = |q: usize| match pixels[q] {
        Pixel::Roof(h) => Some(h),
        _ => None,
    };
    let reach = ((ROOF_STEP_M / mpp) as i64).max(1);
    let shadow = ((HOUSE_SHADOW_M / mpp).round() as i64).max(1);
    let mut rgb: Vec<[f32; 3]> = (0..n * n)
        .map(|k| {
            let (i, j) = ((k % n) as i64, (k / n) as i64);
            let mut colour = match pixels[k] {
                Pixel::Ground => TOP_GROUND.map(|c| c + light[k] * TOP_SHADE),
                Pixel::Road => ROAD.map(|c| c + light[k] * ROAD_SHADE),
                Pixel::Other => TOP_OTHER,
                Pixel::Roof(_) => {
                    let slope = |a: usize, b: usize| match (roof(a), roof(b)) {
                        (Some(x), Some(y)) => (y - x) / (2.0 * reach as f32 * mpp as f32),
                        _ => 0.0,
                    };
                    let (gx, gy) = (slope(idx(i - reach, j), idx(i + reach, j)), slope(idx(i, j - reach), idx(i, j + reach)));
                    let lit = (-(gx + gy) * ROOF_SLOPE).clamp(-1.0, 1.0);
                    let edge = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|&(di, dj)| roof(idx(i + di, j + dj)).is_none());
                    if edge { ROOF_EDGE } else { ROOF.map(|c| c + lit * ROOF_LIGHT) }
                }
            };
            // A building to the north-west casts its shadow here.
            if roof(k).is_none() && (1..=shadow).any(|t| i >= t && j >= t && roof(idx(i - t, j - t)).is_some()) {
                colour = colour.map(|c| c * TOP_HOUSE_SHADOW);
            }
            colour
        })
        .collect();

    // Water over the ground, its edge lighter.
    if world.has_water() {
        let wet: Vec<bool> = (0..n * n).map(|k| { let (u, v) = at(k); world.water_m(u, v).is_some() }).collect();
        for k in 0..n * n {
            if !wet[k] || pixels[k] != Pixel::Ground {
                continue;
            }
            let (i, j) = ((k % n) as i64, (k / n) as i64);
            let shore = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|&(di, dj)| !wet[idx(i + di, j + dj)]);
            rgb[k] = if shore { TOP_SHORE } else { TOP_WATER };
        }
    }

    // Trees: shadows first, then the crowns, the taller over the lower.
    let mut shaded = vec![false; n * n];
    let mut crown: Vec<Option<(bool, f64)>> = vec![None; n * n];
    for tree in &above.trees {
        let x = (tree.at.0 - centre.0) / step + half - 0.5;
        let y = (tree.at.1 - centre.1) / step + half - 0.5;
        let r = (tree.crown_m / 2.0 / mpp).max(1.0);
        let far = SHADOW_PER_METRE * tree.height_m / mpp;
        let disc = |(cx, cy): (f64, f64), each: &mut dyn FnMut(usize)| {
            let span = |c: f64| ((c - r).floor().max(0.0) as usize)..=((c + r).ceil().max(0.0) as usize).min(n - 1);
            for j in span(cy) {
                for i in span(cx) {
                    if (i as f64 - cx).powi(2) + (j as f64 - cy).powi(2) <= r * r {
                        each(j * n + i);
                    }
                }
            }
        };
        disc((x + far, y + far), &mut |q| shaded[q] = true);
        disc((x, y), &mut |q| {
            if crown[q].is_none_or(|(_, tall)| tree.height_m > tall) {
                crown[q] = Some((tree.conifer, tree.height_m));
            }
        });
    }
    for k in 0..n * n {
        if shaded[k] && crown[k].is_none() {
            rgb[k] = rgb[k].map(|c| c * TREE_SHADOW);
        }
    }
    let open = |i: i64, j: i64| crown[idx(i, j)].is_none();
    for k in 0..n * n {
        // No crown over a building or another standing thing.
        let Some((conifer, _)) = crown[k] else { continue };
        if matches!(pixels[k], Pixel::Roof(_) | Pixel::Other) {
            continue;
        }
        let (i, j) = ((k % n) as i64, (k / n) as i64);
        let rim = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|&(di, dj)| open(i + di, j + dj));
        let base = if conifer { CONIFER } else { BROADLEAF };
        let lit = if open(i - 2, j - 2) { CROWN_LIT } else if open(i + 2, j + 2) { CROWN_UNLIT } else { 0.0 };
        rgb[k] = if rim { base.map(|c| c * CROWN_RIM + lit * 0.5) } else { base.map(|c| c + lit) };
    }
    rgb.iter().flat_map(|&c| top_tone(c)).collect()
}
