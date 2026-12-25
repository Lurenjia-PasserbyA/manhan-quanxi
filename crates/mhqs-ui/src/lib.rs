// SPDX-License-Identifier: Apache-2.0
//! Minimal HUD layer: fontdue glyph rasterization into a single texture atlas,
//! text layout into `UiDrawList`, and HUD composition (hints, carried items,
//! view/quality labels). Deliberately contains no score, rating, timer bar or
//! settlement widgets.

use std::collections::BTreeMap;

use fontdue::{Font, FontSettings};
use mhqs_render::UiDrawList;
use thiserror::Error;

pub const ATLAS_SIZE: u32 = 1024;
pub const DEFAULT_FONT_PX: f32 = 20.0;

#[derive(Debug, Error)]
pub enum UiError {
    #[error("failed to parse font data: {0}")]
    Font(String),
    #[error("glyph atlas overflow: {0}")]
    AtlasOverflow(String),
    #[error("io error at `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// The full character set the HUD needs: printable ASCII plus the project's
/// Chinese UI/game strings baked into the subset font.
pub const UI_CHARSET: &str = " !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~·「」、，。：；！？（）《》—…";

#[derive(Debug, Clone, Copy)]
pub struct GlyphInfo {
    pub uv: [f32; 4],
    pub width: f32,
    pub height: f32,
    pub xmin: f32,
    pub ymin: f32,
    pub advance: f32,
}

/// A rasterized font atlas plus per-glyph metrics.
pub struct UiFont {
    px: f32,
    atlas_width: u32,
    atlas_height: u32,
    pixels: Vec<u8>,
    glyphs: BTreeMap<char, GlyphInfo>,
    line_height: f32,
    ascent: f32,
}

impl UiFont {
    /// Rasterize every unique character of `charset` from `font_bytes`.
    pub fn from_bytes(font_bytes: &[u8], charset: &str, px: f32) -> Result<Self, UiError> {
        let font = Font::from_bytes(font_bytes, FontSettings::default())
            .map_err(|err| UiError::Font(err.to_string()))?;
        let px = px.max(4.0);
        let mut pixels = vec![0u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize];
        let mut glyphs = BTreeMap::new();
        let mut cursor_x: u32 = 1;
        let mut cursor_y: u32 = 1;
        let mut row_height: u32 = 0;

        let mut unique: Vec<char> = charset.chars().collect();
        unique.sort_unstable();
        unique.dedup();

        for ch in unique {
            let (metrics, bitmap) = font.rasterize(ch, px);
            let gw = metrics.width as u32;
            let gh = metrics.height as u32;
            if gw == 0 || gh == 0 {
                // Whitespace or unsupported glyph: record advance only.
                glyphs.insert(
                    ch,
                    GlyphInfo {
                        uv: [0.0, 0.0, 1.0, 1.0],
                        width: 0.0,
                        height: 0.0,
                        xmin: 0.0,
                        ymin: 0.0,
                        advance: metrics.advance_width,
                    },
                );
                continue;
            }
            if cursor_x + gw + 1 > ATLAS_SIZE {
                cursor_x = 1;
                cursor_y += row_height + 1;
                row_height = 0;
            }
            if cursor_y + gh + 1 > ATLAS_SIZE {
                // Out of room: stop adding glyphs rather than corrupt the atlas.
                if glyphs.len() < 64 {
                    return Err(UiError::AtlasOverflow(format!(
                        "font atlas {ATLAS_SIZE}x{ATLAS_SIZE} cannot hold the charset at {px}px"
                    )));
                }
                break;
            }
            for gy in 0..gh {
                for gx in 0..gw {
                    let coverage = bitmap[(gy * gw + gx) as usize];
                    let index = (((cursor_y + gy) * ATLAS_SIZE + (cursor_x + gx)) * 4) as usize;
                    pixels[index] = 255;
                    pixels[index + 1] = 255;
                    pixels[index + 2] = 255;
                    pixels[index + 3] = coverage;
                }
            }
            glyphs.insert(
                ch,
                GlyphInfo {
                    uv: [
                        cursor_x as f32,
                        cursor_y as f32,
                        (cursor_x + gw) as f32,
                        (cursor_y + gh) as f32,
                    ],
                    width: gw as f32,
                    height: gh as f32,
                    xmin: metrics.xmin as f32,
                    ymin: metrics.ymin as f32,
                    advance: metrics.advance_width,
                },
            );
            cursor_x += gw + 1;
            row_height = row_height.max(gh);
        }

        let line = font.horizontal_line_metrics(px);
        let (line_height, ascent) = match line {
            Some(metrics) => (metrics.new_line_size, metrics.ascent),
            None => (px * 1.4, px * 0.8),
        };

        Ok(Self {
            px,
            atlas_width: ATLAS_SIZE,
            atlas_height: ATLAS_SIZE,
            pixels,
            glyphs,
            line_height,
            ascent,
        })
    }

    pub fn atlas_rgba(&self) -> (&[u8], u32, u32) {
        (&self.pixels, self.atlas_width, self.atlas_height)
    }

    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }

    pub fn font_px(&self) -> f32 {
        self.px
    }

    pub fn line_height(&self, scale: f32) -> f32 {
        self.line_height * scale
    }

    pub fn has_char(&self, ch: char) -> bool {
        self.glyphs.contains_key(&ch)
    }

    /// Measure rendered width and height of a single line.
    pub fn measure_text(&self, text: &str, scale: f32) -> (f32, f32) {
        let mut width = 0.0;
        for ch in text.chars() {
            let advance = self
                .glyphs
                .get(&ch)
                .map(|g| g.advance)
                .unwrap_or(self.px * 0.6);
            width += advance * scale;
        }
        (width, self.line_height * scale)
    }

    /// Draw a single line of text with its top-left at `(x, y)`. Returns the
    /// advanced width in pixels.
    pub fn draw_text(
        &self,
        list: &mut UiDrawList,
        x: f32,
        y: f32,
        text: &str,
        color: [f32; 4],
        scale: f32,
    ) -> f32 {
        list.atlas_size = [self.atlas_width as f32, self.atlas_height as f32];
        let mut pen_x = x;
        let baseline = y + self.ascent * scale;
        for ch in text.chars() {
            let Some(glyph) = self.glyphs.get(&ch) else {
                pen_x += self.px * 0.6 * scale;
                continue;
            };
            if glyph.width > 0.0 && glyph.height > 0.0 {
                let gx = pen_x + glyph.xmin * scale;
                // fontdue ymin is the bottom of the bitmap relative to the baseline.
                let gy = baseline - glyph.ymin * scale - glyph.height * scale;
                list.textured(
                    gx,
                    gy,
                    glyph.width * scale,
                    glyph.height * scale,
                    color,
                    glyph.uv,
                );
            }
            pen_x += glyph.advance * scale;
        }
        pen_x - x
    }

    /// Draw text truncated to `max_width` with an ellipsis when needed.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_clipped(
        &self,
        list: &mut UiDrawList,
        x: f32,
        y: f32,
        text: &str,
        color: [f32; 4],
        scale: f32,
        max_width: f32,
    ) -> f32 {
        let (width, _) = self.measure_text(text, scale);
        if width <= max_width {
            return self.draw_text(list, x, y, text, color, scale);
        }
        let mut out = String::new();
        let mut acc = 0.0;
        let limit = (max_width - self.px * scale).max(0.0);
        for ch in text.chars() {
            let advance = self
                .glyphs
                .get(&ch)
                .map(|g| g.advance)
                .unwrap_or(self.px * 0.6)
                * scale;
            if acc + advance > limit {
                break;
            }
            acc += advance;
            out.push(ch);
        }
        out.push('…');
        self.draw_text(list, x, y, &out, color, scale)
    }
}

/// Data shown by the HUD. All values are descriptive labels.
#[derive(Debug, Clone, Default)]
pub struct HudState {
    pub title: String,
    pub view_label: String,
    pub quality_label: String,
    pub hint: String,
    pub message: String,
    pub carried: Vec<String>,
    pub selected_ingredient: String,
    pub dish: Option<String>,
    pub recipe_note: Option<String>,
    pub controls: String,
}

const PANEL_BG: [f32; 4] = [0.06, 0.05, 0.05, 0.72];
const PANEL_BORDER: [f32; 4] = [0.85, 0.68, 0.35, 0.9];
const TEXT_MAIN: [f32; 4] = [0.97, 0.94, 0.86, 1.0];
const TEXT_DIM: [f32; 4] = [0.80, 0.76, 0.68, 0.95];
const TEXT_GOLD: [f32; 4] = [1.0, 0.82, 0.45, 1.0];

fn panel(list: &mut UiDrawList, x: f32, y: f32, w: f32, h: f32) {
    list.rect(x, y, w, h, PANEL_BG);
    list.rect_outline(x, y, w, h, 1.0, PANEL_BORDER);
}

/// Compose the whole HUD for a `width` x `height` logical viewport.
pub fn draw_hud(font: &UiFont, state: &HudState, list: &mut UiDrawList, width: f32, height: f32) {
    list.atlas_size = [font.atlas_width as f32, font.atlas_height as f32];
    // Top-left: title, view and quality labels.
    let title_scale = 1.35;
    let body = 1.0;
    let small = 0.85;

    let title_w = font.measure_text(&state.title, title_scale).0;
    let meta = format!(
        "视角：{}    画质：{}",
        state.view_label, state.quality_label
    );
    let meta_w = font.measure_text(&meta, body).0;
    let controls_w = if state.controls.is_empty() {
        0.0
    } else {
        font.measure_text(&state.controls, small).0
    };
    let panel_w = (title_w.max(meta_w).max(controls_w) + 32.0).min(width - 32.0);
    let panel_h = if state.controls.is_empty() {
        78.0
    } else {
        104.0
    };
    panel(list, 16.0, 16.0, panel_w, panel_h);
    font.draw_text_clipped(
        list,
        30.0,
        22.0,
        &state.title,
        TEXT_GOLD,
        title_scale,
        panel_w - 28.0,
    );
    font.draw_text_clipped(list, 30.0, 58.0, &meta, TEXT_DIM, body, panel_w - 28.0);
    if !state.controls.is_empty() {
        font.draw_text_clipped(
            list,
            30.0,
            86.0,
            &state.controls,
            TEXT_DIM,
            small,
            panel_w - 28.0,
        );
    }

    // Top-right: latest message line.
    if !state.message.is_empty() {
        let msg_w = font.measure_text(&state.message, body).0.min(width * 0.42);
        let x = width - msg_w - 46.0;
        panel(list, x, 16.0, msg_w + 30.0, 44.0);
        font.draw_text_clipped(list, x + 15.0, 27.0, &state.message, TEXT_MAIN, body, msg_w);
    }

    // Bottom-center: interaction hint + carried inventory.
    let carried_line = if let Some(dish) = &state.dish {
        format!("手持菜盘「{dish}」")
    } else if state.carried.is_empty() {
        "尚空手".to_string()
    } else {
        format!("手提食材：{}", state.carried.join("、"))
    };
    let select_line = format!("备选食材：{}", state.selected_ingredient);
    let hint_text = if state.hint.is_empty() {
        "走近工位或餐桌查看可做的事".to_string()
    } else {
        state.hint.clone()
    };
    let lines = [
        hint_text.as_str(),
        carried_line.as_str(),
        select_line.as_str(),
    ];
    let max_text_w = lines
        .iter()
        .map(|line| font.measure_text(line, body).0)
        .fold(0.0_f32, f32::max);
    let box_w = (max_text_w + 36.0).min(width - 32.0);
    let box_h = 96.0;
    let box_x = (width - box_w) * 0.5;
    let box_y = height - box_h - 18.0;
    panel(list, box_x, box_y, box_w, box_h);
    font.draw_text_clipped(
        list,
        box_x + 18.0,
        box_y + 10.0,
        &hint_text,
        TEXT_GOLD,
        body,
        box_w - 36.0,
    );
    font.draw_text_clipped(
        list,
        box_x + 18.0,
        box_y + 38.0,
        &carried_line,
        TEXT_MAIN,
        body,
        box_w - 36.0,
    );
    font.draw_text_clipped(
        list,
        box_x + 18.0,
        box_y + 66.0,
        &select_line,
        TEXT_DIM,
        body,
        box_w - 36.0,
    );

    // Optional recipe note (descriptive tags only, no numbers).
    if let Some(note) = &state.recipe_note {
        let note_w = font.measure_text(note, body).0.min(width * 0.6);
        let x = (width - note_w - 30.0) * 0.5;
        let y = box_y - 52.0;
        panel(list, x, y, note_w + 30.0, 42.0);
        font.draw_text_clipped(list, x + 15.0, y + 11.0, note, TEXT_MAIN, body, note_w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system_font() -> Option<Vec<u8>> {
        let candidates = [
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/official/ui/NotoSansSC-subset.otf"
            ),
            "/usr/share/fonts/opentype/noto-cjk-otf/NotoSansCJKsc-Regular.otf",
        ];
        candidates.iter().find_map(|path| std::fs::read(path).ok())
    }

    #[test]
    fn atlas_and_text_layout_cover_hud_charset() {
        let Some(bytes) = system_font() else {
            eprintln!("no CJK font available, skipping UI atlas test");
            return;
        };
        let charset = format!(
            "{UI_CHARSET}满汉全席基础厨房视角画质中式飘香鸡葱姜蒜手持菜盘尚空手切配完成出锅装盘上桌入席落座"
        );
        let font = UiFont::from_bytes(&bytes, &charset, DEFAULT_FONT_PX).unwrap();
        assert!(font.glyph_count() > 60);
        assert!(font.has_char('满'));
        let (pixels, w, h) = font.atlas_rgba();
        assert_eq!((w, h), (ATLAS_SIZE, ATLAS_SIZE));
        assert_eq!(pixels.len(), (w * h * 4) as usize);
        assert!(pixels.iter().any(|&p| p > 0));
        let (tw, th) = font.measure_text("满汉全席", 1.0);
        assert!(tw > 40.0 && th > 10.0);

        let mut list = UiDrawList::new();
        font.draw_text(&mut list, 10.0, 10.0, "满汉全席 HUD", [1.0; 4], 1.0);
        assert!(list.quad_count() >= 6);
        // Clipping must not exceed the requested width.
        let mut clipped = UiDrawList::new();
        font.draw_text_clipped(
            &mut clipped,
            0.0,
            0.0,
            "满汉全席满汉全席满汉全席",
            [1.0; 4],
            1.0,
            40.0,
        );
        assert!(clipped.quad_count() > 0 && clipped.quad_count() < 10);
    }

    #[test]
    fn hud_draws_without_score_widgets() {
        let Some(bytes) = system_font() else {
            eprintln!("no CJK font available, skipping HUD test");
            return;
        };
        let font = UiFont::from_bytes(&bytes, UI_CHARSET, DEFAULT_FONT_PX).unwrap();
        let state = HudState {
            title: "满汉全席".into(),
            view_label: "third_person".into(),
            quality_label: "medium".into(),
            hint: "按 E 切配".into(),
            message: "已上桌".into(),
            carried: vec!["鸡".into()],
            selected_ingredient: "鸡".into(),
            ..Default::default()
        };
        let mut list = UiDrawList::new();
        draw_hud(&font, &state, &mut list, 1280.0, 720.0);
        assert!(list.quad_count() > 20);
        // Widgets must stay inside the viewport.
        for q in &list.quads {
            assert!(q.x >= 0.0 && q.y >= 0.0, "quad out of viewport: {q:?}");
            assert!(q.x + q.width <= 1280.5 && q.y + q.height <= 720.5);
        }
    }
}
