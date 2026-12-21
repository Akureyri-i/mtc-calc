//! Shared synthetic game-frame compositor over real 3D map backdrops and native UI assets.
//!
//! Renders authentic MTC HUD elements in memory across display resolutions and Windows DPI
//! scalings without persisting large test frames to disk.

#![allow(dead_code)]

pub mod gunner;
pub mod loading_menu;
pub mod map_scene;
pub mod widgets;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use mtc_dataset::image::{RgbImage, RgbaImage};
use mtc_vision::game_font::{Drawn, GameFont, Weight};
use mtc_vision::layout::UiLayout;

pub const UNIT: f64 = 1.595_556;

/// Display configuration with a readable label.
#[derive(Clone, Copy, Debug)]
pub struct DisplayConfig {
    pub name: &'static str,
    pub layout: UiLayout,
}

/// Seven representative display configurations spanning 100% through 250% DPI scaling for fast
/// daily runs.
pub const FAST_CONFIGS: &[DisplayConfig] = &[
    DisplayConfig { name: "1280x720@100", layout: UiLayout { width: 1280, height: 720, dpi: 96 } },
    DisplayConfig { name: "1920x1080@100", layout: UiLayout { width: 1920, height: 1080, dpi: 96 } },
    DisplayConfig { name: "1920x1080@125", layout: UiLayout { width: 1920, height: 1080, dpi: 120 } },
    DisplayConfig { name: "2560x1334@150", layout: UiLayout { width: 2560, height: 1334, dpi: 144 } },
    DisplayConfig { name: "2560x1440@175", layout: UiLayout { width: 2560, height: 1440, dpi: 168 } },
    DisplayConfig { name: "2880x1800@200", layout: UiLayout { width: 2880, height: 1800, dpi: 192 } },
    DisplayConfig { name: "3840x2160@250", layout: UiLayout { width: 3840, height: 2160, dpi: 240 } },
];

/// Full 15-configuration display matrix covering common resolutions and DPI scalings.
pub const FULL_CONFIGS: &[DisplayConfig] = &[
    DisplayConfig { name: "1280x720@100", layout: UiLayout { width: 1280, height: 720, dpi: 96 } },
    DisplayConfig { name: "1920x1000@100", layout: UiLayout { width: 1920, height: 1000, dpi: 96 } },
    DisplayConfig { name: "1920x1080@100", layout: UiLayout { width: 1920, height: 1080, dpi: 96 } },
    DisplayConfig { name: "2560x1440@100", layout: UiLayout { width: 2560, height: 1440, dpi: 96 } },
    DisplayConfig { name: "1920x1000@125", layout: UiLayout { width: 1920, height: 1000, dpi: 120 } },
    DisplayConfig { name: "1920x1080@125", layout: UiLayout { width: 1920, height: 1080, dpi: 120 } },
    DisplayConfig { name: "2560x1440@125", layout: UiLayout { width: 2560, height: 1440, dpi: 120 } },
    DisplayConfig { name: "2560x1334@150", layout: UiLayout { width: 2560, height: 1334, dpi: 144 } },
    DisplayConfig { name: "2560x1494@150", layout: UiLayout { width: 2560, height: 1494, dpi: 144 } },
    DisplayConfig { name: "2560x1600@150", layout: UiLayout { width: 2560, height: 1600, dpi: 144 } },
    DisplayConfig { name: "3840x2160@150", layout: UiLayout { width: 3840, height: 2160, dpi: 144 } },
    DisplayConfig { name: "2560x1440@175", layout: UiLayout { width: 2560, height: 1440, dpi: 168 } },
    DisplayConfig { name: "2880x1800@200", layout: UiLayout { width: 2880, height: 1800, dpi: 192 } },
    DisplayConfig { name: "3840x2160@200", layout: UiLayout { width: 3840, height: 2160, dpi: 192 } },
    DisplayConfig { name: "3840x2160@250", layout: UiLayout { width: 3840, height: 2160, dpi: 240 } },
];

/// Returns true when the full release matrix is requested via `MTC_SYNTH_FULL=1`.
/// The game's default "Action bar color".
pub const AMBER: [f64; 3] = [240.0, 183.0, 74.0];

/// The text the game writes on the action-bar colour: the colour 90 % of the way to black (for the
/// default amber, as measured on recordings).
pub fn text_on(primary: [f64; 3]) -> [f64; 3] {
    if primary == AMBER { [26.0, 18.0, 5.0] } else { primary.map(|c| c * 0.1) }
}

pub fn full_mode() -> bool {
    std::env::var("MTC_SYNTH_FULL").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

pub fn active_configs() -> &'static [DisplayConfig] {
    if full_mode() { FULL_CONFIGS } else { FAST_CONFIGS }
}

/// Repository root resolved from `CARGO_MANIFEST_DIR` (`crates/mtc-vision`).
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf()
}

pub struct Backdrop {
    pub map: String,
    pub name: String,
    pub image: RgbImage,
}

impl Backdrop {
    pub fn id(&self) -> String {
        format!("{}/{}", self.map, self.name)
    }
}

pub struct SpriteBank {
    pub shells: HashMap<String, RgbaImage>,
    pub charges: [RgbaImage; 3],
    pub ui_sprites: HashMap<String, RgbaImage>,
}

impl SpriteBank {
    pub fn get() -> Option<&'static Self> {
        static BANK: OnceLock<Option<SpriteBank>> = OnceLock::new();
        BANK.get_or_init(|| {
            let root = repo_root();
            let mut shells = HashMap::new();
            let shell_dir = root.join("reference/shell_icons");
            if let Ok(entries) = std::fs::read_dir(&shell_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("png") {
                        let name = p.file_stem().unwrap().to_string_lossy().into_owned();
                        if let Ok(img) = RgbaImage::load_png(&p) {
                            shells.insert(name, img);
                        }
                    }
                }
            }
            let charges = [
                RgbaImage::load_png(&root.join("reference/charge_icons/low.png")).ok()?,
                RgbaImage::load_png(&root.join("reference/charge_icons/medium.png")).ok()?,
                RgbaImage::load_png(&root.join("reference/charge_icons/high.png")).ok()?,
            ];
            let mut ui_sprites = HashMap::new();
            let ui_dir = root.join("datasets/calibration/ui_sprites");
            if let Ok(entries) = std::fs::read_dir(&ui_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("png") {
                        let name = p.file_stem().unwrap().to_string_lossy().into_owned();
                        if let Ok(img) = RgbaImage::load_png(&p) {
                            ui_sprites.insert(name, img);
                        }
                    }
                }
            }
            Some(Self { shells, charges, ui_sprites })
        })
        .as_ref()
    }
}

/// Loads all clean 3D map backdrops from `datasets/backdrops/<map>/*.png`.
pub fn all_backdrops() -> &'static [Backdrop] {
    static ALL: OnceLock<Vec<Backdrop>> = OnceLock::new();
    ALL.get_or_init(|| {
        let dir = repo_root().join("datasets/backdrops");
        let mut maps: Vec<PathBuf> = std::fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.file_name().and_then(|s| s.to_str()) != Some("pilot"))
            .collect();
        maps.sort();
        let mut out = Vec::new();
        for mdir in maps {
            let map = mdir.file_name().unwrap().to_string_lossy().into_owned();
            let mut files: Vec<PathBuf> = std::fs::read_dir(&mdir)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("png"))
                .collect();
            files.sort();
            for f in files {
                let name = f.file_stem().unwrap().to_string_lossy().into_owned();
                if let Ok(image) = RgbImage::load_png(&f) {
                    out.push(Backdrop { map: map.clone(), name, image });
                }
            }
        }
        out
    })
}

/// Curated fast subset: one diverse representative scene per active map (12 total), emphasizing
/// difficult lighting (bright snow, desert glare, shadow splits, autumn clutter, dusk).
const FAST_PICKS: &[(&str, &str)] = &[
    ("arctic_airbase", "03_noon_buildings"),
    ("dustbowl_ii_rework", "01_open_sand"),
    ("dustbowl_ii_rework", "04_glare_water"),
    ("fulvia_gap", "05_sunset_panoramic"),
    ("muddy_fields", "02_noon_elevated"),
    ("normandy", "05_sunset_panoramic"),
    ("rohkshort", "04_noon_foliage"),
    ("rohkstov", "06_sunset_shadow"),
    ("roinburg", "01_noon_open"),
    ("snowy_fields", "03_noon_snowfield"),
    ("snowy_fields", "01_dusk_shadow_split"),
    ("sokolovka", "05_sunset_panoramic"),
    ("villers_sommeil", "02_noon_elevated"),
    ("zone_11", "05_sunset_panoramic"),
];

/// Returns representative backdrops for fast runs, or all 90 backdrops when `MTC_SYNTH_FULL=1`.
pub fn active_backdrops() -> Vec<&'static Backdrop> {
    let all = all_backdrops();
    // `MTC_SYNTH_BACKDROP`: only the backdrops whose id contains it (a targeted rerun).
    if let Ok(part) = std::env::var("MTC_SYNTH_BACKDROP") {
        return all.iter().filter(|b| b.id().contains(&part)).collect();
    }
    if full_mode() {
        return all.iter().collect();
    }
    let mut picked: Vec<&Backdrop> = FAST_PICKS
        .iter()
        .filter_map(|(m, n)| all.iter().find(|b| b.map == *m && b.name == *n))
        .collect();
    if picked.is_empty() {
        picked = all.iter().take(12).collect();
    }
    picked
}

/// Generates a solid-color backdrop buffer (for extreme uniform stress tests).
pub fn solid_frame(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 3) as usize];
    for px in out.chunks_exact_mut(3) {
        px.copy_from_slice(&rgb);
    }
    out
}

/// Scales a backdrop with cover-crop bilinear interpolation to fill `(dst_w, dst_h)`.
pub fn resize_backdrop(src: &RgbImage, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w * dst_h * 3) as usize];
    let (sw, sh) = (src.width as f64, src.height as f64);
    let (dw, dh) = (dst_w as f64, dst_h as f64);
    let scale = (dw / sw).max(dh / sh);
    let ox = (sw - dw / scale) * 0.5;
    let oy = (sh - dh / scale) * 0.5;
    for y in 0..dst_h {
        let sy = (oy + (y as f64 + 0.5) / scale - 0.5).clamp(0.0, sh - 1.0);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src.height as usize - 1);
        let fy = sy - y0 as f64;
        for x in 0..dst_w {
            let sx = (ox + (x as f64 + 0.5) / scale - 0.5).clamp(0.0, sw - 1.0);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src.width as usize - 1);
            let fx = sx - x0 as f64;
            let i00 = (y0 * src.width as usize + x0) * 3;
            let i10 = (y0 * src.width as usize + x1) * 3;
            let i01 = (y1 * src.width as usize + x0) * 3;
            let i11 = (y1 * src.width as usize + x1) * 3;
            let dst = (y as usize * dst_w as usize + x as usize) * 3;
            for c in 0..3 {
                let top = src.data[i00 + c] as f64 * (1.0 - fx) + src.data[i10 + c] as f64 * fx;
                let bot = src.data[i01 + c] as f64 * (1.0 - fx) + src.data[i11 + c] as f64 * fx;
                out[dst + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Applies an additive/gain overexposure shift in place to simulate bright HDR glare.
pub fn apply_overexpose(buf: &mut [u8], gain: f64, lift: f64) {
    for v in buf.iter_mut() {
        *v = (*v as f64 * gain + lift).round().clamp(0.0, 255.0) as u8;
    }
}

#[inline]
pub fn blend_px(buf: &mut [u8], w: u32, h: u32, x: i32, y: i32, rgb: [f64; 3], a: f64) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a <= 0.0 {
        return;
    }
    let a = a.clamp(0.0, 1.0);
    let i = (y as usize * w as usize + x as usize) * 3;
    for c in 0..3 {
        let v = buf[i + c] as f64 * (1.0 - a) + rgb[c] * a;
        buf[i + c] = v.round().clamp(0.0, 255.0) as u8;
    }
}

pub fn fill_rect(buf: &mut [u8], w: u32, h: u32, x0: i32, y0: i32, x1: i32, y1: i32, rgb: [f64; 3], a: f64) {
    for y in y0.max(0)..=y1.min(h as i32 - 1) {
        for x in x0.max(0)..=x1.min(w as i32 - 1) {
            blend_px(buf, w, h, x, y, rgb, a);
        }
    }
}

pub fn stroke_rect(buf: &mut [u8], w: u32, h: u32, x0: i32, y0: i32, x1: i32, y1: i32, stroke: i32, rgb: [f64; 3], a: f64) {
    for d in 0..stroke {
        for x in x0..=x1 {
            blend_px(buf, w, h, x, y0 + d, rgb, a);
            blend_px(buf, w, h, x, y1 - d, rgb, a);
        }
        for y in (y0 + stroke)..=(y1 - stroke) {
            blend_px(buf, w, h, x0 + d, y, rgb, a);
            blend_px(buf, w, h, x1 - d, y, rgb, a);
        }
    }
}

/// Draws an engine-style UIStroke border with fractional thickness (solid inner rings plus
/// an anti-aliased outer halo when scaled above 100%).
pub fn stroke_rect_aa(
    buf: &mut [u8],
    w: u32,
    h: u32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    thickness: f64,
    rgb: [f64; 3],
    a: f64,
) {
    let solid = (thickness.floor() as i32).max(1);
    let frac = (thickness - thickness.floor()).clamp(0.0, 1.0);
    stroke_rect(buf, w, h, x0, y0, x1, y1, solid, rgb, a);
    if frac > 0.08 {
        let oa = a * frac;
        for x in x0..=x1 {
            blend_px(buf, w, h, x, y0 - 1, rgb, oa);
            blend_px(buf, w, h, x, y1 + 1, rgb, oa);
        }
        for y in y0..=y1 {
            blend_px(buf, w, h, x0 - 1, y, rgb, oa);
            blend_px(buf, w, h, x1 + 1, y, rgb, oa);
        }
    }
}

/// Area-averages an RGBA sprite into a rectangle `(dst_w, dst_h)` at `(x0, y0)` with
/// premultiplied-alpha compositing to avoid dark halos when downsampling high-res art.
pub fn draw_rgba_sprite_rect(
    buf: &mut [u8],
    w: u32,
    h: u32,
    sprite: &RgbaImage,
    x0: f64,
    y0: f64,
    dst_wf: f64,
    dst_hf: f64,
    opacity: f64,
) {
    let dst_w = dst_wf.round().max(2.0) as i32;
    let dst_h = dst_hf.round().max(2.0) as i32;
    let ix0 = x0.round() as i32;
    let iy0 = y0.round() as i32;
    let scale_x = sprite.width as f64 / dst_w as f64;
    let scale_y = sprite.height as f64 / dst_h as f64;
    for dy in 0..dst_h {
        let sy0 = (dy as f64 * scale_y).floor().max(0.0) as usize;
        let sy1 = (((dy + 1) as f64 * scale_y).ceil() as usize).clamp(sy0 + 1, sprite.height as usize);
        for dx in 0..dst_w {
            let sx0 = (dx as f64 * scale_x).floor().max(0.0) as usize;
            let sx1 = (((dx + 1) as f64 * scale_x).ceil() as usize).clamp(sx0 + 1, sprite.width as usize);
            let (mut pr, mut pg, mut pb, mut pa) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            let mut n = 0.0f64;
            let step = if (sy1 - sy0) >= 6 { 2 } else { 1 };
            let mut sy = sy0;
            while sy < sy1 {
                let mut sx = sx0;
                while sx < sx1 {
                    let i = (sy * sprite.width as usize + sx) * 4;
                    let a = f64::from(sprite.data[i + 3]) / 255.0;
                    pr += f64::from(sprite.data[i]) * a;
                    pg += f64::from(sprite.data[i + 1]) * a;
                    pb += f64::from(sprite.data[i + 2]) * a;
                    pa += a;
                    n += 1.0;
                    sx += step;
                }
                sy += step;
            }
            if pa > 1e-4 && n > 0.0 {
                let avg_a = (pa / n).clamp(0.0, 1.0);
                let out_a = avg_a * opacity;
                let rgb = [
                    (pr / pa).clamp(0.0, 255.0),
                    (pg / pa).clamp(0.0, 255.0),
                    (pb / pa).clamp(0.0, 255.0),
                ];
                blend_px(buf, w, h, ix0 + dx, iy0 + dy, rgb, out_a);
            }
        }
    }
}

pub fn draw_rgba_sprite(
    buf: &mut [u8],
    w: u32,
    h: u32,
    sprite: &RgbaImage,
    x0: f64,
    y0: f64,
    side_px: f64,
    opacity: f64,
) {
    draw_rgba_sprite_rect(buf, w, h, sprite, x0, y0, side_px, side_px, opacity);
}

/// Draws text centered at `(cx, bottom_y)` with an offset black drop shadow.
pub fn draw_text_shadow(
    buf: &mut [u8],
    w: u32,
    h: u32,
    weight: Weight,
    text: &str,
    line_px: i32,
    cx: f64,
    bottom_y: f64,
    rgb: [f64; 3],
    alpha: f64,
    sdx: i32,
    sdy: i32,
    shadow_alpha: f64,
) {
    let Some(drawn) = GameFont::get().text(weight, text, line_px, 0) else { return };
    let x0 = (cx - drawn.width as f64 / 2.0).round() as i32;
    let y0 = (bottom_y - drawn.height as f64).round() as i32;
    if shadow_alpha > 0.0 {
        for r in 0..drawn.height {
            for c in 0..drawn.width {
                let a = f64::from(drawn.ink[r * drawn.width + c]) * shadow_alpha * alpha;
                if a > 0.004 {
                    blend_px(buf, w, h, x0 + c as i32 + sdx, y0 + r as i32 + sdy, [0.0, 0.0, 0.0], a);
                }
            }
        }
    }
    for r in 0..drawn.height {
        for c in 0..drawn.width {
            let a = f64::from(drawn.ink[r * drawn.width + c]) * alpha;
            if a > 0.004 {
                blend_px(buf, w, h, x0 + c as i32, y0 + r as i32, rgb, a);
            }
        }
    }
}

/// Draws pre-rasterized ink with a single-pass max-dilated black outline (matching engine
/// TextStroke without multi-pass dark compounding).
pub fn draw_ink_with_stroke(
    buf: &mut [u8],
    w: u32,
    h: u32,
    drawn: &Drawn,
    x0: i32,
    y0: i32,
    rgb: [f64; 3],
    alpha: f64,
    stroke_r: i32,
    stroke_alpha: f64,
) {
    if stroke_alpha > 0.0 && stroke_r > 0 {
        let r = stroke_r as usize;
        let sw = drawn.width + 2 * r;
        let sh = drawn.height + 2 * r;
        let mut cov = vec![0.0f64; sw * sh];
        for gr in 0..drawn.height {
            for gc in 0..drawn.width {
                let ink = f64::from(drawn.ink[gr * drawn.width + gc]);
                if ink <= 0.01 {
                    continue;
                }
                for oy in -stroke_r..=stroke_r {
                    for ox in -stroke_r..=stroke_r {
                        let d2 = ox * ox + oy * oy;
                        if d2 == 0 {
                            continue;
                        }
                        let dist = (d2 as f64).sqrt();
                        if dist > stroke_r as f64 + 0.45 {
                            continue;
                        }
                        let falloff = if dist <= stroke_r as f64 { 1.0 } else { 0.65 };
                        let sr = (gr as i32 + stroke_r + oy) as usize;
                        let sc = (gc as i32 + stroke_r + ox) as usize;
                        let idx = sr * sw + sc;
                        let v = ink * falloff;
                        if v > cov[idx] {
                            cov[idx] = v;
                        }
                    }
                }
            }
        }
        let eff_stroke = stroke_alpha * alpha;
        for sr in 0..sh {
            for sc in 0..sw {
                let a = cov[sr * sw + sc] * eff_stroke;
                if a > 0.004 {
                    blend_px(buf, w, h, x0 + sc as i32 - stroke_r, y0 + sr as i32 - stroke_r, [0.0, 0.0, 0.0], a);
                }
            }
        }
    }
    for r in 0..drawn.height {
        for c in 0..drawn.width {
            let a = f64::from(drawn.ink[r * drawn.width + c]) * alpha;
            if a > 0.004 {
                blend_px(buf, w, h, x0 + c as i32, y0 + r as i32, rgb, a);
            }
        }
    }
}

pub fn draw_text_centred_box(
    buf: &mut [u8],
    w: u32,
    h: u32,
    weight: Weight,
    text: &str,
    line_px: i32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    rgb: [f64; 3],
    alpha: f64,
    stroke_outline: bool,
) {
    let Some(drawn) = GameFont::get().text(weight, text, line_px, 0) else { return };
    let tx0 = (x0 + x1 - drawn.width as i32) / 2;
    let mid_y = f64::from(y0 + y1) / 2.0;
    let base_y = (mid_y + GameFont::baseline_below_middle(line_px)).round() as i32;
    let ty0 = base_y + drawn.top;
    let stroke_alpha = if stroke_outline { 0.35 } else { 0.0 };
    draw_ink_with_stroke(buf, w, h, &drawn, tx0, ty0, rgb, alpha, 1, stroke_alpha);
}

pub fn draw_text_left_box(
    buf: &mut [u8],
    w: u32,
    h: u32,
    weight: Weight,
    text: &str,
    line_px: i32,
    x0: i32,
    y0: i32,
    y1: i32,
    rgb: [f64; 3],
    alpha: f64,
    stroke_outline: bool,
) {
    let Some(drawn) = GameFont::get().text(weight, text, line_px, 0) else { return };
    let mid_y = f64::from(y0 + y1) / 2.0;
    let base_y = (mid_y + GameFont::baseline_below_middle(line_px)).round() as i32;
    let ty0 = base_y + drawn.top;
    let stroke_alpha = if stroke_outline { 0.35 } else { 0.0 };
    draw_ink_with_stroke(buf, w, h, &drawn, x0, ty0, rgb, alpha, 1, stroke_alpha);
}

pub fn draw_text_right_box(
    buf: &mut [u8],
    w: u32,
    h: u32,
    weight: Weight,
    text: &str,
    line_px: i32,
    x1: i32,
    y0: i32,
    y1: i32,
    rgb: [f64; 3],
    alpha: f64,
    stroke_outline: bool,
) {
    let Some(drawn) = GameFont::get().text(weight, text, line_px, 0) else { return };
    let tx0 = x1 - drawn.width as i32;
    let mid_y = f64::from(y0 + y1) / 2.0;
    let base_y = (mid_y + GameFont::baseline_below_middle(line_px)).round() as i32;
    let ty0 = base_y + drawn.top;
    let stroke_alpha = if stroke_outline { 0.35 } else { 0.0 };
    draw_ink_with_stroke(buf, w, h, &drawn, tx0, ty0, rgb, alpha, 1, stroke_alpha);
}
