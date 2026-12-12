//! Marker label images drawn in Titillium Web SemiBold with DirectWrite on the CPU: for
//! `MarkerReader::learn_labels` to build exact-size templates at any display configuration without
//! creating a graphics device.

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FONT_FACE_TYPE_TRUETYPE, DWRITE_FONT_METRICS,
    DWRITE_FONT_SIMULATIONS_NONE, DWRITE_GLYPH_METRICS, DWRITE_GLYPH_RUN, DWRITE_GRID_FIT_MODE,
    DWRITE_GRID_FIT_MODE_DISABLED, DWRITE_GRID_FIT_MODE_ENABLED, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_RENDERING_MODE1_NATURAL, DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1,
    DWRITE_TEXTURE_CLEARTYPE_3x1, DWriteCreateFactory, IDWriteFactory5, IDWriteFontFace,
    IDWriteInMemoryFontFileLoader,
};

/// Unmodified Titillium Web SemiBold (SIL OFL 1.1), embedded so non-reference configurations do not
/// depend on Roblox's local font folder (which ships only Regular and Bold).
const FONT_BYTES: &[u8] = include_bytes!("../../../assets/fonts/TitilliumWeb-SemiBold.ttf");

/// Labels rendered to teach every squad letter (A-K) and digit (0-9) at the sub-pixel positions
/// they take after different leading glyphs.
const LABEL_SET: &[&str] = &[
    "A10", "B23", "C45", "D67", "E89", "F10", "G23", "H45", "I67", "J89", "K10",
    "A1", "B2", "C3", "D4", "E5", "F6", "G7", "H8", "I9", "J1", "K2",
    "G1", "H3", "I1", "J7", "K4",
    "A46", "B57", "C68", "D79", "E80", "F91", "G10", "H21", "I32", "J43", "K54",
    "A100", "K111", "G44", "J4", "I4",
    "A77", "A88", "A99", "A66", "A55", "A33", "A22",
];

/// Em size per Roblox `TextSize` pixel for Titillium Web SemiBold.
const EM_PER_TEXT_SIZE: f32 = 0.680;
/// Left edge of label ink relative to the marked point, in map units (`map_scale * d`).
const INK_LEFT_UNITS: f64 = 6.31;
/// Baseline relative to the marked point, in map units (negative: above).
const BASELINE_UNITS: f64 = -10.82;
/// Dark stroke opacity around the green text, matching the game's marker label outline.
const STROKE_ALPHA: f32 = 0.65;
/// Alpha curve applied to DirectWrite's linear coverage to match sRGB-blended glyph edges.
const ALPHA_GAMMA: f32 = 0.65;
/// Quarter-pixel vertical baseline offsets sampled so learned templates cover every vertical phase.
const DEFAULT_Y_OFFSETS: &[f32] = &[0.0, 0.25, 0.5, 0.75];

/// One marker label rendered at a configuration's text size: straight RGBA (`width` x `height`,
/// RGB in 0-255, alpha in 0-1) and the marked point in that image (px).
#[derive(Clone, Debug)]
pub struct MarkerLabelImage {
    pub text: String,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<[f32; 4]>,
    pub point: (f64, f64),
}

/// Rendering parameters for `render_marker_labels_with`.
#[derive(Clone, Copy, Debug)]
pub struct MarkerRenderOptions {
    pub em_per_text_size: f32,
    pub grid_fit: bool,
    pub symmetric: bool,
    pub stroke_alpha: f32,
    pub gamma: f32,
    pub y_offsets: &'static [f32],
}

impl Default for MarkerRenderOptions {
    fn default() -> Self {
        Self {
            em_per_text_size: EM_PER_TEXT_SIZE,
            grid_fit: false,
            symmetric: true,
            stroke_alpha: STROKE_ALPHA,
            gamma: ALPHA_GAMMA,
            y_offsets: DEFAULT_Y_OFFSETS,
        }
    }
}

struct LoaderGuard<'a> {
    factory: &'a IDWriteFactory5,
    loader: IDWriteInMemoryFontFileLoader,
}

impl Drop for LoaderGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.factory.UnregisterFontFileLoader(&self.loader);
        }
    }
}

/// Renders the standard set of marker labels at screen text size `text_px` (px) and map unit
/// `unit_px` (`map_scale * display_scale`, px per map unit) for `MarkerReader::learn_labels`.
pub fn render_marker_labels(text_px: f32, unit_px: f64) -> windows::core::Result<Vec<MarkerLabelImage>> {
    render_marker_labels_with(text_px, unit_px, MarkerRenderOptions::default())
}

/// Renders the standard set of marker labels with explicit rasterization parameters.
pub fn render_marker_labels_with(text_px: f32, unit_px: f64, opts: MarkerRenderOptions) -> windows::core::Result<Vec<MarkerLabelImage>> {
    render_texts(LABEL_SET, text_px, unit_px, opts)
}

/// Renders `texts` in Titillium Web SemiBold on the CPU through DirectWrite.
pub fn render_texts(texts: &[&str], text_px: f32, unit_px: f64, opts: MarkerRenderOptions) -> windows::core::Result<Vec<MarkerLabelImage>> {
    unsafe {
        let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
        let loader = factory.CreateInMemoryFontFileLoader()?;
        factory.RegisterFontFileLoader(&loader)?;
        let _guard = LoaderGuard { factory: &factory, loader: loader.clone() };
        let file = loader.CreateInMemoryFontFileReference(
            &factory,
            FONT_BYTES.as_ptr().cast(),
            FONT_BYTES.len() as u32,
            None,
        )?;
        let face = factory.CreateFontFace(
            DWRITE_FONT_FACE_TYPE_TRUETYPE,
            &[Some(file)],
            0,
            DWRITE_FONT_SIMULATIONS_NONE,
        )?;
        let mut metrics = DWRITE_FONT_METRICS::default();
        face.GetMetrics(&mut metrics);
        let upem = f32::from(metrics.designUnitsPerEm);
        let em_size = text_px * opts.em_per_text_size;
        let grid_fit = if opts.grid_fit { DWRITE_GRID_FIT_MODE_ENABLED } else { DWRITE_GRID_FIT_MODE_DISABLED };
        let mut out = Vec::with_capacity(texts.len() * opts.y_offsets.len());
        for &dy in opts.y_offsets {
            for &text in texts {
                if let Some(img) = render_one(&factory, &face, upem, em_size, unit_px, text, grid_fit, dy, opts)? {
                    out.push(img);
                }
            }
        }
        Ok(out)
    }
}

unsafe fn render_one(
    factory: &IDWriteFactory5,
    face: &IDWriteFontFace,
    upem: f32,
    em_size: f32,
    unit_px: f64,
    text: &str,
    grid_fit: DWRITE_GRID_FIT_MODE,
    baseline_dy: f32,
    opts: MarkerRenderOptions,
) -> windows::core::Result<Option<MarkerLabelImage>> {
    let codepoints: Vec<u32> = text.chars().map(u32::from).collect();
    if codepoints.is_empty() {
        return Ok(None);
    }
    let mut indices = vec![0u16; codepoints.len()];
    unsafe { face.GetGlyphIndices(codepoints.as_ptr(), codepoints.len() as u32, indices.as_mut_ptr())? };
    let mut gmetrics = vec![DWRITE_GLYPH_METRICS::default(); indices.len()];
    unsafe { face.GetDesignGlyphMetrics(indices.as_ptr(), indices.len() as u32, gmetrics.as_mut_ptr(), false)? };
    let advances: Vec<f32> = gmetrics.iter().map(|m| m.advanceWidth as f32 * em_size / upem).collect();

    let mut run = DWRITE_GLYPH_RUN {
        fontFace: std::mem::ManuallyDrop::new(Some(face.clone())),
        fontEmSize: em_size,
        glyphCount: indices.len() as u32,
        glyphIndices: indices.as_ptr(),
        glyphAdvances: advances.as_ptr(),
        glyphOffsets: std::ptr::null(),
        isSideways: false.into(),
        bidiLevel: 0,
    };
    let rmode = if opts.symmetric { DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC } else { DWRITE_RENDERING_MODE1_NATURAL };
    let analysis_res = unsafe {
        factory.CreateGlyphRunAnalysis(
            &run,
            None,
            rmode,
            DWRITE_MEASURING_MODE_NATURAL,
            grid_fit,
            DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
            0.0,
            baseline_dy,
        )
    };
    unsafe { std::mem::ManuallyDrop::drop(&mut run.fontFace) };
    let analysis = analysis_res?;

    // Try 1-byte grayscale alpha first; fall back to 3-byte ClearType RGB averaged to grayscale.
    let (bounds, alpha_gray) = unsafe {
        let b1 = analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1)?;
        let (w1, h1) = ((b1.right - b1.left).max(0) as usize, (b1.bottom - b1.top).max(0) as usize);
        if w1 > 0 && h1 > 0 {
            let mut buf = vec![0u8; w1 * h1];
            analysis.CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &b1, &mut buf)?;
            (b1, buf)
        } else {
            let b3 = analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1)?;
            let (w3, h3) = ((b3.right - b3.left).max(0) as usize, (b3.bottom - b3.top).max(0) as usize);
            if w3 == 0 || h3 == 0 {
                return Ok(None);
            }
            let mut buf = vec![0u8; w3 * h3 * 3];
            analysis.CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &b3, &mut buf)?;
            let gray: Vec<u8> = buf.chunks_exact(3).map(|c| ((u16::from(c[0]) + u16::from(c[1]) + u16::from(c[2]) + 1) / 3) as u8).collect();
            (b3, gray)
        }
    };

    let (gw, gh) = ((bounds.right - bounds.left) as usize, (bounds.bottom - bounds.top) as usize);
    let pad_left = (6.0 * unit_px).ceil() as usize + 2;
    let pad_top = (6.0 * unit_px).ceil() as usize + 2;
    let width = (gw + pad_left + 4).max((32.0 * unit_px).ceil() as usize);
    let height = (gh + pad_top + 6).max((18.0 * unit_px).ceil() as usize);
    let mut fg = vec![0.0f32; width * height];
    for y in 0..gh {
        for x in 0..gw {
            let v = f32::from(alpha_gray[y * gw + x]) / 255.0;
            fg[(y + pad_top) * width + (x + pad_left)] = if (opts.gamma - 1.0).abs() > 1e-4 { v.powf(opts.gamma) } else { v };
        }
    }

    // Dark 1 px halo behind the green text: dims the background under anti-aliased glyph edges.
    let mut rgba = vec![[0.0f32; 4]; width * height];
    for y in 0..height {
        for x in 0..width {
            let g_a = fg[y * width + x];
            let stroke_a = if opts.stroke_alpha > 0.0 {
                let mut halo = 0.0f32;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if nx >= 0 && ny >= 0 && (nx as usize) < width && (ny as usize) < height {
                            let w = if dx == 0 || dy == 0 { 1.0 } else { 0.7 };
                            halo = halo.max(fg[ny as usize * width + nx as usize] * w);
                        }
                    }
                }
                (halo * opts.stroke_alpha).clamp(0.0, 1.0)
            } else {
                0.0
            };
            // Pure green (0, 255, 0) over pure black (0, 0, 0) stroke, straight RGBA.
            let a = g_a + stroke_a * (1.0 - g_a);
            let green = if a > 1e-4 { (255.0 * g_a / a).min(255.0) } else { 0.0 };
            rgba[y * width + x] = [0.0, green, 0.0, a];
        }
    }

    // In this image: the glyph ink starts at x = pad_left, baseline sits at y = pad_top - bounds.top + baseline_dy.
    // Place the marked point so the ink's left edge and baseline land at the game's offsets.
    let baseline_y = pad_top as f64 - f64::from(bounds.top) + f64::from(baseline_dy);
    let point = (pad_left as f64 - INK_LEFT_UNITS * unit_px, baseline_y - BASELINE_UNITS * unit_px);
    Ok(Some(MarkerLabelImage {
        text: text.to_owned(),
        width,
        height,
        rgba,
        point,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_semibold_renders_every_label_across_sizes() {
        for (text_px, unit_px) in [(14.0f32, 0.92f64), (18.0, 1.17), (24.0, 1.52), (28.0, 1.79)] {
            let labels = render_marker_labels(text_px, unit_px).expect("DirectWrite render");
            assert_eq!(labels.len(), LABEL_SET.len() * DEFAULT_Y_OFFSETS.len(), "size {text_px}");
            for l in &labels {
                assert!(l.width > 0 && l.height > 0 && l.rgba.len() == l.width * l.height);
                assert!(l.rgba.iter().any(|p| p[1] * p[3] > 200.0), "bright green ink in {}", l.text);
                assert!(l.rgba.iter().any(|p| p[1] < 1.0 && p[3] > 0.1), "dark outline in {}", l.text);
            }
        }
    }
}
