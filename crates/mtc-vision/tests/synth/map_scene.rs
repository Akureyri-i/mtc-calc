//! Synthetic renderers for map views (V1 full, V2 scope, V3 minimap), UI cues, grid lines,
//! player arrows, target markers (A1-K6), yellow impact Xs, and adversarial HUD clutter.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use mtc_maps::MapInfo;
use mtc_overlay::{MarkerLabelImage, MarkerRenderOptions, render_marker_labels, render_texts};
use mtc_vision::game_font::Weight;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::map::arrow::template as arrow_template;
use mtc_vision::map::markers::{DrawnLabel, MarkerReader};
use mtc_vision::map::zoom::grid_origin_m;
use mtc_vision::map::{MapIdentifier, MapReference, MapView, Objective};
use serde::Deserialize;

use super::{SpriteBank, blend_px, draw_text_left_box, fill_rect, stroke_rect};

/// Cached reference data for all active rotation maps.
pub struct RotationMap {
    pub info: &'static MapInfo,
    pub width: u32,
    pub height: u32,
    /// Official reference RGBA image with map-service calculator grid lines cleaned out.
    pub rgba: Vec<u8>,
    pub reference: MapReference,
}

pub struct MapBank {
    pub maps: Vec<RotationMap>,
    pub identifier: MapIdentifier,
}

impl MapBank {
    /// Loads all 12 active rotation maps whose reference PNGs are present in the local cache.
    pub fn get() -> &'static Self {
        static BANK: OnceLock<MapBank> = OnceLock::new();
        BANK.get_or_init(|| {
            let mut maps = Vec::new();
            let mut identifier = MapIdentifier::new(&[]);
            for info in mtc_maps::all().iter().filter(|m| m.in_rotation) {
                let Ok(img) = mtc_maps::load_reference(info) else {
                    continue;
                };
                let reference = MapReference::from_rgba(&info.id, info.size_m(), img.width, img.height, &img.data);
                let layout: Vec<Objective> = mtc_maps::objectives(&info.id)
                    .iter()
                    .map(|o| Objective { letter: o.letter.chars().next().expect("letter"), u: o.u, v: o.v })
                    .collect();
                identifier.push(&reference, &layout);
                maps.push(RotationMap {
                    info,
                    width: img.width,
                    height: img.height,
                    rgba: img.data,
                    reference,
                });
            }
            Self { maps, identifier }
        })
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.maps.iter().position(|m| m.info.id == id)
    }
}

#[derive(Deserialize)]
struct CueFile {
    ping: CueAsset,
    m_key: CueAsset,
    hint_add: CueAsset,
    hint_remove: CueAsset,
}

#[derive(Deserialize)]
struct CueAsset {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    gray: Vec<u8>,
    mask: Vec<u8>,
}

fn cue_assets() -> &'static CueFile {
    static CUES: OnceLock<CueFile> = OnceLock::new();
    CUES.get_or_init(|| serde_json::from_str(include_str!("../../assets/map_cues.json")).expect("map_cues.json"))
}

#[derive(Deserialize)]
struct MarkerGlyphsFile {
    height: usize,
    glyphs: HashMap<char, Vec<MarkerGlyph>>,
}

#[derive(Deserialize)]
struct MarkerGlyph {
    width: usize,
    rows: Vec<f32>,
}

fn marker_glyphs() -> &'static MarkerGlyphsFile {
    static GLYPHS: OnceLock<MarkerGlyphsFile> = OnceLock::new();
    GLYPHS.get_or_init(|| serde_json::from_str(include_str!("../../assets/marker_glyphs.json")).expect("marker_glyphs.json"))
}

/// Draws the sniper/gunner scope black surround outside the central circular sight picture.
pub fn draw_scope_surround(buf: &mut [u8], layout: &UiLayout) {
    let (w, h) = (layout.width, layout.height);
    let cx = f64::from(w) / 2.0;
    let cy = f64::from(h) / 2.0;
    let radius = f64::from(h) / 2.0;
    for y in 0..h as i32 {
        let dy = f64::from(y) + 0.5 - cy;
        for x in 0..w as i32 {
            let dx = f64::from(x) + 0.5 - cx;
            let dist = dx.hypot(dy);
            if dist > radius - 1.0 {
                let a = (dist - (radius - 1.0)).clamp(0.0, 1.0);
                blend_px(buf, w, h, x, y, [0.0, 0.0, 0.0], a);
            }
        }
    }
}

/// Draws a map view container (translucent dark square backdrop + real map texture + optional
/// in-game V1 dark grid lines).
pub fn draw_map_container(
    buf: &mut [u8],
    layout: &UiLayout,
    view: MapView,
    map: &RotationMap,
    zoom: f64,
    origin: (f64, f64),
    draw_grid: bool,
    map_opacity: f64,
) {
    let (w, h) = (layout.width, layout.height);
    let (left, top, side) = layout.map_container(view);
    let x0 = left.floor().max(0.0) as i32;
    let y0 = top.floor().max(0.0) as i32;
    let x1 = (left + side).ceil().min(f64::from(w)) as i32;
    let y1 = (top + side).ceil().min(f64::from(h)) as i32;

    // 1. Translucent dark square container backdrop (inside brightness ~0.53 of outside scene).
    for y in y0..y1 {
        let cov_y = (f64::from(y + 1).min(top + side) - f64::from(y).max(top)).clamp(0.0, 1.0);
        for x in x0..x1 {
            let cov_x = (f64::from(x + 1).min(left + side) - f64::from(x).max(left)).clamp(0.0, 1.0);
            let cov = cov_x * cov_y;
            if cov > 0.004 {
                blend_px(buf, w, h, x, y, [0.0, 0.0, 0.0], 0.47 * cov);
            }
        }
    }

    // 2. Map reference picture composited inside the container.
    let (mw, mh) = (map.width as usize, map.height as usize);
    let scale = side * zoom;
    let texels_per_px = (f64::from(map.width) / scale).max(1.0);
    let radius = if texels_per_px >= 2.0 { 1 } else { 0 };
    for y in y0..y1 {
        let v = origin.1 + (f64::from(y) + 0.5 - top) / scale;
        if !(0.0..1.0).contains(&v) {
            continue;
        }
        let fy = v * mh as f64 - 0.5;
        for x in x0..x1 {
            let u = origin.0 + (f64::from(x) + 0.5 - left) / scale;
            if !(0.0..1.0).contains(&u) {
                continue;
            }
            let fx = u * mw as f64 - 0.5;
            let (r, g, b, a) = if radius == 0 {
                sample_rgba_bilinear(&map.rgba, mw, mh, fx, fy)
            } else {
                sample_rgba_box(&map.rgba, mw, mh, fx, fy, texels_per_px)
            };
            let eff_a = (a / 255.0) * map_opacity;
            if eff_a > 0.004 {
                blend_px(buf, w, h, x, y, [r, g, b], eff_a);
            }
        }
    }

    // 3. V1 in-game dark grid lines spaced by cell_m over opaque map regions.
    if draw_grid && view == MapView::Full {
        let cell_m = map.info.grid_cell_m.unwrap_or(100.0);
        let map_m = map.info.size_m();
        let step_u = cell_m / map_m;
        let first_u = grid_origin_m(map_m, cell_m) / map_m;
        let period_px = step_u * scale;
        if period_px >= 18.0 {
            // Vertical lines.
            let mut k = ((origin.0 - first_u) / step_u).floor() as i32;
            loop {
                let u = first_u + f64::from(k) * step_u;
                let px = left + (u - origin.0) * scale;
                if px >= left + side {
                    break;
                }
                let ix = px.floor() as i32;
                if ix >= x0 && ix < x1 {
                    for y in y0..y1 {
                        let v = origin.1 + (f64::from(y) + 0.5 - top) / scale;
                        if (0.0..1.0).contains(&v) && alpha_at(&map.rgba, mw, mh, u, v) > 200 {
                            blend_px(buf, w, h, ix, y, [0.0, 0.0, 0.0], 0.30);
                        }
                    }
                }
                k += 1;
            }
            // Horizontal lines.
            let mut j = ((origin.1 - first_u) / step_u).floor() as i32;
            loop {
                let v = first_u + f64::from(j) * step_u;
                let py = top + (v - origin.1) * scale;
                if py >= top + side {
                    break;
                }
                let iy = py.floor() as i32;
                if iy >= y0 && iy < y1 {
                    for x in x0..x1 {
                        let u = origin.0 + (f64::from(x) + 0.5 - left) / scale;
                        if (0.0..1.0).contains(&u) && alpha_at(&map.rgba, mw, mh, u, v) > 200 {
                            blend_px(buf, w, h, x, iy, [0.0, 0.0, 0.0], 0.30);
                        }
                    }
                }
                j += 1;
            }
        }
    }
}

fn alpha_at(rgba: &[u8], w: usize, h: usize, u: f64, v: f64) -> u8 {
    let x = ((u * w as f64) as usize).min(w - 1);
    let y = ((v * h as f64) as usize).min(h - 1);
    rgba[(y * w + x) * 4 + 3]
}

fn sample_rgba_bilinear(rgba: &[u8], w: usize, h: usize, fx: f64, fy: f64) -> (f64, f64, f64, f64) {
    let x0 = fx.floor().clamp(0.0, (w - 1) as f64) as usize;
    let y0 = fy.floor().clamp(0.0, (h - 1) as f64) as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = (fx - x0 as f64).clamp(0.0, 1.0);
    let ty = (fy - y0 as f64).clamp(0.0, 1.0);
    let at = |x: usize, y: usize, c: usize| f64::from(rgba[(y * w + x) * 4 + c]);
    let lerp = |c: usize| {
        let top = at(x0, y0, c) * (1.0 - tx) + at(x1, y0, c) * tx;
        let bot = at(x0, y1, c) * (1.0 - tx) + at(x1, y1, c) * tx;
        top * (1.0 - ty) + bot * ty
    };
    (lerp(0), lerp(1), lerp(2), lerp(3))
}

fn sample_rgba_box(rgba: &[u8], w: usize, h: usize, fx: f64, fy: f64, span: f64) -> (f64, f64, f64, f64) {
    let half = (span * 0.5).max(0.5);
    let x0 = (fx - half).floor().clamp(0.0, (w - 1) as f64) as usize;
    let x1 = (fx + half).ceil().clamp(1.0, w as f64) as usize;
    let y0 = (fy - half).floor().clamp(0.0, (h - 1) as f64) as usize;
    let y1 = (fy + half).ceil().clamp(1.0, h as f64) as usize;
    let step = ((x1 - x0) / 3).max(1);
    let (mut sr, mut sg, mut sb, mut sa, mut n) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let i = (y * w + x) * 4;
            let a = f64::from(rgba[i + 3]);
            sr += f64::from(rgba[i]) * a;
            sg += f64::from(rgba[i + 1]) * a;
            sb += f64::from(rgba[i + 2]) * a;
            sa += a;
            n += 1.0;
            x += step;
        }
        y += step;
    }
    if sa > 1e-3 && n > 0.0 {
        (sr / sa, sg / sa, sb / sa, sa / n)
    } else {
        (0.0, 0.0, 0.0, 0.0)
    }
}

fn draw_cue_asset(buf: &mut [u8], w: u32, h: u32, asset: &CueAsset, at: (f64, f64), scale: f64, alpha: f64) {
    let (aw, ah) = (asset.width as usize, asset.height as usize);
    let nw = ((aw as f64 * scale).round() as usize).max(3);
    let nh = ((ah as f64 * scale).round() as usize).max(3);
    let (kx, ky) = (nw as f64 / aw as f64, nh as f64 / ah as f64);
    let ox = at.0.round() as i32;
    let oy = at.1.round() as i32;
    for j in 0..nh {
        let (y0, y1) = (j as f64 / ky, (j + 1) as f64 / ky);
        for i in 0..nw {
            let (x0, x1) = (i as f64 / kx, (i + 1) as f64 / kx);
            let (mut sum, mut msum, mut wsum) = (0.0, 0.0, 0.0);
            for sy in y0.floor() as usize..(y1.ceil() as usize).min(ah) {
                let wy = (y1.min(sy as f64 + 1.0) - y0.max(sy as f64)).max(0.0);
                for sx in x0.floor() as usize..(x1.ceil() as usize).min(aw) {
                    let a = wy * (x1.min(sx as f64 + 1.0) - x0.max(sx as f64)).max(0.0);
                    let m = if asset.mask[sy * aw + sx] != 0 { 1.0 } else { 0.0 };
                    sum += a * m * f64::from(asset.gray[sy * aw + sx]);
                    msum += a * m;
                    wsum += a;
                }
            }
            if wsum > 0.0 && msum > 0.0 {
                let g = (sum / msum).clamp(0.0, 255.0);
                let cov = (msum / wsum).clamp(0.0, 1.0);
                blend_px(buf, w, h, ox + i as i32, oy + j as i32, [g, g, g], cov * alpha);
            }
        }
    }
}

/// Draws the UI cues for a map view (`Ping` + marker hint row under V1, or `M` key box under V3).
pub fn draw_map_cues(buf: &mut [u8], layout: &UiLayout, view: MapView, remove_hint: bool, hint_dimmed: bool) {
    let cues = cue_assets();
    let (w, h) = (layout.width, layout.height);
    match view {
        MapView::Mini => {
            let mini = layout.map_similarity(MapView::Mini);
            let at = mini.to_client((f64::from(cues.m_key.x), f64::from(cues.m_key.y)));
            draw_cue_asset(buf, w, h, &cues.m_key, at, mini.s, 0.88);
        }
        MapView::Full => {
            let game = layout.game();
            let s = layout.map_group_scale(MapView::Full);
            let b = game.ping_icon(185.0);
            let at = (b.left, b.top);
            draw_cue_asset(buf, w, h, &cues.ping, at, s, 0.90);
            // Opaque "Ping" word beside the Ping icon for hint brightness comparison.
            let line_px = (18.0 * s).round().max(10.0) as i32;
            draw_text_left_box(
                buf,
                w,
                h,
                Weight::Medium,
                "Ping",
                line_px,
                (at.0 + 44.0 * s).round() as i32,
                (at.1 + 8.0 * s).round() as i32,
                (at.1 + 34.0 * s).round() as i32,
                [245.0, 245.0, 248.0],
                0.96,
                true,
            );
            let hint_asset = if remove_hint { &cues.hint_remove } else { &cues.hint_add };
            let hat = (
                at.0 + f64::from(hint_asset.x - cues.ping.x) * s,
                at.1 + f64::from(hint_asset.y - cues.ping.y) * s,
            );
            let hint_alpha = if hint_dimmed { 0.48 } else { 0.92 };
            draw_cue_asset(buf, w, h, hint_asset, hat, s, hint_alpha);
        }
        MapView::Scope => {}
    }
}

/// Draws the player's white arrow at normalized map `(u, v)` and heading `heading_deg` (degrees
/// clockwise from north), optionally over a cyan friendly vehicle icon, clipped to the container.
pub fn draw_player_arrow(
    buf: &mut [u8],
    layout: &UiLayout,
    view: MapView,
    zoom: f64,
    origin: (f64, f64),
    u: f64,
    v: f64,
    heading_deg: f64,
    mounted: bool,
) {
    let (w, h) = (layout.width, layout.height);
    let (left, top, side) = layout.map_container(view);
    let scale = side * zoom;
    let cx = left + (u - origin.0) * scale;
    let cy = top + (v - origin.1) * scale;
    let k = layout.map_group_scale(view);

    let bx0 = left.floor().max(0.0) as i32;
    let by0 = top.floor().max(0.0) as i32;
    let bx1 = (left + side).ceil().min(f64::from(w)) as i32;
    let by1 = (top + side).ceil().min(f64::from(h)) as i32;

    if mounted {
        let r = 10.5 * k;
        let x0 = (cx - r - 1.0).floor().max(f64::from(bx0)) as i32;
        let x1 = (cx + r + 1.0).ceil().min(f64::from(bx1 - 1)) as i32;
        let y0 = (cy - r - 1.0).floor().max(f64::from(by0)) as i32;
        let y1 = (cy + r + 1.0).ceil().min(f64::from(by1 - 1)) as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = (f64::from(x) + 0.5 - cx).hypot(f64::from(y) + 0.5 - cy);
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.01 {
                    blend_px(buf, w, h, x, y, [42.0, 205.0, 232.0], cov * 0.90);
                }
            }
        }
    }

    let tmpl = arrow_template();
    let rad = heading_deg.to_radians();
    let (fx, fy) = (rad.sin(), -rad.cos());
    let cell = tmpl.cell * k;
    let half = tmpl.half as f64;
    let side_t = tmpl.side();
    let reach = (half * cell + 2.0).ceil() as i32;
    let x0 = (cx.floor() as i32 - reach).max(bx0);
    let x1 = (cx.ceil() as i32 + reach).min(bx1 - 1);
    let y0 = (cy.floor() as i32 - reach).max(by0);
    let y1 = (cy.ceil() as i32 + reach).min(by1 - 1);
    for y in y0..=y1 {
        let dy = f64::from(y) + 0.5 - cy;
        for x in x0..=x1 {
            let dx = f64::from(x) + 0.5 - cx;
            // Transform into arrow template space (u right, v forward).
            let au = -dx * fy + dy * fx;
            let av = dx * fx + dy * fy;
            let col = au / cell + half - 0.5;
            let row = half - av / cell - 0.5;
            if col < -0.5 || row < -0.5 || col >= side_t as f64 - 0.5 || row >= side_t as f64 - 0.5 {
                continue;
            }
            let c0 = col.floor().clamp(0.0, (side_t - 1) as f64) as usize;
            let r0 = row.floor().clamp(0.0, (side_t - 1) as f64) as usize;
            let c1 = (c0 + 1).min(side_t - 1);
            let r1 = (r0 + 1).min(side_t - 1);
            let tc = (col - c0 as f64).clamp(0.0, 1.0);
            let tr = (row - r0 as f64).clamp(0.0, 1.0);
            let at = |rr: usize, cc: usize| f64::from(tmpl.values[rr * side_t + cc]);
            let val = (at(r0, c0) * (1.0 - tc) + at(r0, c1) * tc) * (1.0 - tr)
                + (at(r1, c0) * (1.0 - tc) + at(r1, c1) * tc) * tr;
            // Sharpen soft template slightly so the core reaches pure white >= 240 just like in-game.
            let a = ((val - 0.12) / 0.72).clamp(0.0, 1.0);
            if a > 0.01 {
                blend_px(buf, w, h, x, y, [255.0, 255.0, 255.0], a);
            }
        }
    }
}

/// Screen-pixel font size used by the game for marker labels on `layout`.
pub fn marker_label_px(layout: UiLayout) -> f32 {
    ((16.0 * layout.game().map_scale()).floor() * layout.d()).floor() as f32
}

fn cached_marker_label(text: &str, text_px: f32, unit_px: f64) -> Option<MarkerLabelImage> {
    static CACHE: OnceLock<Mutex<HashMap<(u32, u64, String), MarkerLabelImage>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (text_px.to_bits(), unit_px.to_bits(), text.to_owned());
    if let Some(hit) = cache.lock().unwrap().get(&key) {
        return Some(hit.clone());
    }
    let opts = MarkerRenderOptions { y_offsets: &[0.0], ..MarkerRenderOptions::default() };
    let img = render_texts(&[text], text_px, unit_px, opts).ok()?.into_iter().next()?;
    cache.lock().unwrap().insert(key, img.clone());
    Some(img)
}

/// Teaches `reader` configuration-specific Titillium Web SemiBold marker templates for `view`,
/// matching the live HUD's startup learning path.
pub fn teach_marker_reader(placement: &Placement, view: MapView, reader: &mut MarkerReader) {
    if placement.is_reference() {
        return;
    }
    let text_px = marker_label_px(placement.layout);
    let unit_px = placement.layout.game().map_scale() * placement.layout.d();
    if let Ok(rendered) = render_marker_labels(text_px, unit_px) {
        let labels: Vec<DrawnLabel> = rendered
            .into_iter()
            .map(|d| DrawnLabel { text: d.text, width: d.width, height: d.height, rgba: d.rgba, point: d.point })
            .collect();
        let _ = reader.learn_labels_for(placement, view, &labels);
    }
}

/// Draws a target marker (pure-green hollow 45-degree diamond + optional `A1`-`K6` Titillium Web
/// SemiBold label in V1/V2) at normalized map `(u, v)`, clipped to the map container.
pub fn draw_marker(
    buf: &mut [u8],
    layout: &UiLayout,
    view: MapView,
    zoom: f64,
    origin: (f64, f64),
    u: f64,
    v: f64,
    label: Option<&str>,
) {
    let (w, h) = (layout.width, layout.height);
    let (left, top, side) = layout.map_container(view);
    let scale = side * zoom;
    let mx = left + (u - origin.0) * scale;
    let my = top + (v - origin.1) * scale;
    let k = layout.map_group_scale(view);

    let bx0 = left.floor().max(0.0) as i32;
    let by0 = top.floor().max(0.0) as i32;
    let bx1 = (left + side).ceil().min(f64::from(w)) as i32;
    let by1 = (top + side).ceil().min(f64::from(h)) as i32;

    let (icon_off, diamond_side, thickness, aa_pad) = match view {
        MapView::Mini => ((-0.7, -0.7), 12.0 * k, (1.25 * k).max(1.15), 0.25),
        MapView::Full | MapView::Scope => ((-1.1, -0.7), 29.5 * k, (2.0 * k).max(1.5), 0.50),
    };
    let dcx = mx + icon_off.0 * k;
    let dcy = my + icon_off.1 * k;
    let r_outer = match view {
        MapView::Mini => diamond_side / 2.0,
        MapView::Full | MapView::Scope => (diamond_side - 1.0) / 2.0,
    };
    let r_mid = r_outer - thickness * 0.5;
    let half_t = thickness * 0.5;

    let reach = (r_outer + 2.5).ceil() as i32;
    let x0 = (dcx.floor() as i32 - reach).max(bx0);
    let x1 = (dcx.ceil() as i32 + reach).min(bx1 - 1);
    let y0 = (dcy.floor() as i32 - reach).max(by0);
    let y1 = (dcy.ceil() as i32 + reach).min(by1 - 1);
    // Subtle dark backing halo around the hollow green diamond, matching the game's marker border.
    for y in y0..=y1 {
        let dy = (f64::from(y) + 0.5 - dcy).abs();
        for x in x0..=x1 {
            let dx = (f64::from(x) + 0.5 - dcx).abs();
            let perp = ((dx + dy) - r_mid).abs() * std::f64::consts::FRAC_1_SQRT_2;
            let halo = (half_t + aa_pad + 1.0 - perp).clamp(0.0, 1.0);
            if halo > 0.02 {
                blend_px(buf, w, h, x, y, [0.0, 0.0, 0.0], halo * 0.35);
            }
        }
    }
    for y in y0..=y1 {
        let dy = (f64::from(y) + 0.5 - dcy).abs();
        for x in x0..=x1 {
            let dx = (f64::from(x) + 0.5 - dcx).abs();
            // L1 distance scaled by 1/sqrt(2) gives perpendicular distance to the 45-degree edge.
            let perp = ((dx + dy) - r_mid).abs() * std::f64::consts::FRAC_1_SQRT_2;
            let cov = (half_t + aa_pad - perp).clamp(0.0, 1.0);
            if cov > 0.02 {
                blend_px(buf, w, h, x, y, [0.0, 255.0, 0.0], cov);
            }
        }
    }

    if view == MapView::Mini {
        return;
    }
    let Some(text) = label else {
        return;
    };
    if !layout.is_reference() {
        // Render authentic screen-size Titillium Web SemiBold label via DirectWrite.
        let text_px = marker_label_px(*layout);
        let unit_px = layout.game().map_scale() * layout.d();
        if let Some(img) = cached_marker_label(text, text_px, unit_px) {
            let ix0 = (mx - img.point.0).round() as i32;
            let iy0 = (my - img.point.1).round() as i32;
            for dy in 0..img.height {
                let py = iy0 + dy as i32;
                if py < by0 || py >= by1 {
                    continue;
                }
                for dx in 0..img.width {
                    let px = ix0 + dx as i32;
                    if px < bx0 || px >= bx1 {
                        continue;
                    }
                    let [r, g, b, a] = img.rgba[dy * img.width + dx];
                    if a > 0.004 {
                        blend_px(buf, w, h, px, py, [f64::from(r), f64::from(g), f64::from(b)], f64::from(a));
                    }
                }
            }
            return;
        }
    }

    let glyphs = marker_glyphs();
    let gh = glyphs.height;
    let mut cursor_x = mx + 9.32 * k;
    let top_y = my - 26.96 * k;

    for (idx, ch) in text.chars().enumerate() {
        let Some(shapes) = glyphs.glyphs.get(&ch) else {
            continue;
        };
        let shape = &shapes[0];
        let gw = shape.width;
        let dw = (gw as f64 * k).round().max(1.0) as i32;
        let dh = (gh as f64 * k).round().max(1.0) as i32;
        let gx0 = cursor_x.round() as i32;
        let gy0 = top_y.round() as i32;

        // 1-px black TextStroke halo behind the green glyph.
        for dy in -1..=dh {
            for dx in -1..=dw {
                let px = gx0 + dx;
                let py = gy0 + dy;
                if px < bx0 || px >= bx1 || py < by0 || py >= by1 {
                    continue;
                }
                let mut max_ink = 0.0f64;
                for oy in -1..=1 {
                    for ox in -1..=1 {
                        let sx = (f64::from(dx + ox) + 0.5) / k - 0.5;
                        let sy = (f64::from(dy + oy) + 0.5) / k - 0.5;
                        if sx >= -0.5 && sy >= -0.5 && sx < gw as f64 - 0.5 && sy < gh as f64 - 0.5 {
                            let v = sample_glyph(shape, gw, gh, sx, sy);
                            if v > max_ink {
                                max_ink = v;
                            }
                        }
                    }
                }
                let sa = (max_ink / 155.0).clamp(0.0, 1.0) * 0.60;
                if sa > 0.01 {
                    blend_px(buf, w, h, px, py, [0.0, 0.0, 0.0], sa);
                }
            }
        }
        // Pure green glyph foreground.
        for dy in 0..dh {
            let sy = (f64::from(dy) + 0.5) / k - 0.5;
            for dx in 0..dw {
                let px = gx0 + dx;
                let py = gy0 + dy;
                if px < bx0 || px >= bx1 || py < by0 || py >= by1 {
                    continue;
                }
                let sx = (f64::from(dx) + 0.5) / k - 0.5;
                let v = sample_glyph(shape, gw, gh, sx, sy);
                let a = (v / 155.0).clamp(0.0, 1.0);
                if a > 0.01 {
                    blend_px(buf, w, h, px, py, [0.0, 255.0, 0.0], a);
                }
            }
        }
        let gap = if idx == 0 { 1.3 * k } else { 1.1 * k };
        cursor_x += f64::from(dw) + gap;
    }
}

fn sample_glyph(g: &MarkerGlyph, gw: usize, gh: usize, sx: f64, sy: f64) -> f64 {
    let x0 = sx.floor().clamp(0.0, (gw - 1) as f64) as usize;
    let y0 = sy.floor().clamp(0.0, (gh - 1) as f64) as usize;
    let x1 = (x0 + 1).min(gw - 1);
    let y1 = (y0 + 1).min(gh - 1);
    let tx = (sx - x0 as f64).clamp(0.0, 1.0);
    let ty = (sy - y0 as f64).clamp(0.0, 1.0);
    let at = |x: usize, y: usize| f64::from(g.rows[y * gw + x]);
    (at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx) * (1.0 - ty)
        + (at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx) * ty
}

/// Draws a marker directly from one of the captured RGBA calibration sprites
/// (`marker_A1` or `marker_K6`) at normalized map `(u, v)` in V1/V2.
pub fn draw_marker_sprite(
    buf: &mut [u8],
    layout: &UiLayout,
    view: MapView,
    zoom: f64,
    origin: (f64, f64),
    u: f64,
    v: f64,
    sprite_key: &str,
) -> bool {
    let Some(sprite) = SpriteBank::get().and_then(|b| b.ui_sprites.get(sprite_key)) else {
        return false;
    };
    let (w, h) = (layout.width, layout.height);
    let (left, top, side) = layout.map_container(view);
    let scale = side * zoom;
    let mx = left + (u - origin.0) * scale;
    let my = top + (v - origin.1) * scale;
    let k = layout.map_group_scale(view);
    // Calibration sprite bbox: (120..166, 31..75), diamond center at (134.5, 59.0) => (14.5, 28.0)
    // relative to crop (120, 31). Sprite size 46x44 at 150% DPI.
    let dcx = mx - 1.1 * k;
    let dcy = my - 0.7 * k;
    let dst_w = 46.0 * k;
    let dst_h = 44.0 * k;
    let x0 = dcx - 14.5 * k;
    let y0 = dcy - 28.0 * k;
    let bx0 = left.floor().max(0.0) as i32;
    let by0 = top.floor().max(0.0) as i32;
    let bx1 = (left + side).ceil().min(f64::from(w)) as i32;
    let by1 = (top + side).ceil().min(f64::from(h)) as i32;

    let dw = dst_w.round().max(2.0) as i32;
    let dh = dst_h.round().max(2.0) as i32;
    let ix0 = x0.round() as i32;
    let iy0 = y0.round() as i32;
    for dy in 0..dh {
        let py = iy0 + dy;
        if py < by0 || py >= by1 {
            continue;
        }
        let sy = ((f64::from(dy) + 0.5) * 44.0 / dst_h - 0.5).clamp(0.0, 43.0);
        let sy0 = sy.floor() as usize;
        let sy1 = (sy0 + 1).min(43);
        let fy = sy - sy0 as f64;
        for dx in 0..dw {
            let px = ix0 + dx;
            if px < bx0 || px >= bx1 {
                continue;
            }
            let sx = ((f64::from(dx) + 0.5) * 46.0 / dst_w - 0.5).clamp(0.0, 45.0);
            let sx0 = sx.floor() as usize;
            let sx1 = (sx0 + 1).min(45);
            let fx = sx - sx0 as f64;
            let weights = [
                (sx0, sy0, (1.0 - fx) * (1.0 - fy)),
                (sx1, sy0, fx * (1.0 - fy)),
                (sx0, sy1, (1.0 - fx) * fy),
                (sx1, sy1, fx * fy),
            ];
            // Premultiplied-alpha bilinear interpolation avoids dark halos on thin green lines.
            let (mut pr, mut pg, mut pb, mut pa) = (0.0, 0.0, 0.0, 0.0);
            for (xx, yy, wt) in weights {
                let i = ((31 + yy) * sprite.width as usize + (120 + xx)) * 4;
                let a = f64::from(sprite.data[i + 3]) / 255.0;
                pr += f64::from(sprite.data[i]) * a * wt;
                pg += f64::from(sprite.data[i + 1]) * a * wt;
                pb += f64::from(sprite.data[i + 2]) * a * wt;
                pa += a * wt;
            }
            if pa > 0.01 {
                let rgb = [(pr / pa).clamp(0.0, 255.0), (pg / pa).clamp(0.0, 255.0), (pb / pa).clamp(0.0, 255.0)];
                blend_px(buf, w, h, px, py, rgb, pa.clamp(0.0, 1.0));
            }
        }
    }
    true
}

/// The authentic 30x30 yellow impact X shape (`#` = arm, `+` = anti-aliased edge, `.` = gap).
const IMPACT_SHAPE: [&str; 30] = [
    "#####....................#####",
    "######..................######",
    "#######................#######",
    "#######+..............+#######",
    "########+............+########",
    ".#########..........#########.",
    "..#########........#########..",
    "...+########......########+...",
    "....+########....#########....",
    ".....########+..+########.....",
    "......##################......",
    ".......################.......",
    "........##############........",
    ".........+##########+.........",
    "..........##########..........",
    "..........##########..........",
    ".........+##########+.........",
    "........##############........",
    ".......################.......",
    "......##################......",
    ".....########+..+########.....",
    "....+########....########+....",
    "...+########......########+...",
    "..#########........#########..",
    ".#########..........#########.",
    "########+............#########",
    "#######+..............+#######",
    "#######................#######",
    "######..................######",
    "#####....................#####",
];

/// Draws a yellow impact X (`(255, 217, 0)`) at normalized map `(u, v)` with opacity `0.0..=1.0`,
/// scaled by `layout.map_group_scale(view)` and clipped to the map container.
pub fn draw_impact_x(
    buf: &mut [u8],
    layout: &UiLayout,
    view: MapView,
    zoom: f64,
    origin: (f64, f64),
    u: f64,
    v: f64,
    opacity: f64,
) {
    let (w, h) = (layout.width, layout.height);
    let (left, top, side) = layout.map_container(view);
    let scale = side * zoom;
    let cx = left + (u - origin.0) * scale;
    let cy = top + (v - origin.1) * scale;
    let n = (30.0 * layout.map_group_scale(view)).round().max(10.0) as i32;
    let x0 = (cx - f64::from(n) / 2.0).round() as i32;
    let y0 = (cy - f64::from(n) / 2.0).round() as i32;

    let bx0 = left.floor().max(0.0) as i32;
    let by0 = top.floor().max(0.0) as i32;
    let bx1 = (left + side).ceil().min(f64::from(w)) as i32;
    let by1 = (top + side).ceil().min(f64::from(h)) as i32;

    let shape_val = |sx: usize, sy: usize| -> f64 {
        match IMPACT_SHAPE[sy].as_bytes()[sx] {
            b'#' => 1.0,
            b'+' => 0.5,
            _ => 0.0,
        }
    };

    for dy in 0..n {
        let py = y0 + dy;
        if py < by0 || py >= by1 {
            continue;
        }
        let sy = ((f64::from(dy) + 0.5) * 30.0 / f64::from(n) - 0.5).clamp(0.0, 29.0);
        let sy0 = sy.floor() as usize;
        let sy1 = (sy0 + 1).min(29);
        let fy = sy - sy0 as f64;
        for dx in 0..n {
            let px = x0 + dx;
            if px < bx0 || px >= bx1 {
                continue;
            }
            let sx = ((f64::from(dx) + 0.5) * 30.0 / f64::from(n) - 0.5).clamp(0.0, 29.0);
            let sx0 = sx.floor() as usize;
            let sx1 = (sx0 + 1).min(29);
            let fx = sx - sx0 as f64;
            let cov = (shape_val(sx0, sy0) * (1.0 - fx) + shape_val(sx1, sy0) * fx) * (1.0 - fy)
                + (shape_val(sx0, sy1) * (1.0 - fx) + shape_val(sx1, sy1) * fx) * fy;
            let a = cov * opacity;
            if a > 0.004 {
                blend_px(buf, w, h, px, py, [255.0, 217.0, 0.0], a);
            }
        }
    }
}

/// Draws a translucent dark scoreboard/spawn panel over the screen center and top-right strip
/// (non-square rectangular HUD clutter) to test anti-false-lock behavior of `locate::container`
/// and `CueReader`.
pub fn draw_scoreboard_clutter(buf: &mut [u8], layout: &UiLayout) {
    let (w, h) = (layout.width, layout.height);
    let sw = (f64::from(w) * 0.58) as i32;
    let sh = (f64::from(h) * 0.54) as i32;
    let sx0 = (w as i32 - sw) / 2;
    let sy0 = (h as i32 - sh) / 2;
    fill_rect(buf, w, h, sx0, sy0, sx0 + sw, sy0 + sh, [0.0, 0.0, 0.0], 0.47);
    stroke_rect(buf, w, h, sx0, sy0, sx0 + sw, sy0 + sh, 1, [200.0, 200.0, 210.0], 0.35);
    // Kill-feed dark strip in the top-right corner (non-square).
    let kw = (f64::from(w) * 0.20) as i32;
    let kh = (f64::from(h) * 0.09) as i32;
    fill_rect(buf, w, h, w as i32 - kw - 12, 48, w as i32 - 12, 48 + kh, [0.0, 0.0, 0.0], 0.47);
}
