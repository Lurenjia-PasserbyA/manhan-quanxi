// SPDX-License-Identifier: Apache-2.0
//! Immediate-mode 2D UI draw list (pixel coordinates, origin at top-left).

/// One textured/colored quad. `uv` is in atlas pixel coordinates; when no
/// custom UV is needed use [`UiDrawList::WHITE_UV`] (maps to the 1x1 white texel).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiQuad {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// sRGB color with alpha.
    pub color: [f32; 4],
    /// Atlas UV rectangle in pixels: `[u0, v0, u1, v1]`.
    pub uv_rect: [f32; 4],
}

/// Ordered list of UI quads for one frame.
#[derive(Debug, Clone, Default)]
pub struct UiDrawList {
    pub quads: Vec<UiQuad>,
    /// Size of the bound font atlas in pixels, used to normalize UVs.
    pub atlas_size: [f32; 2],
}

impl UiDrawList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.quads.clear();
    }

    /// Solid color rectangle.
    pub fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: [f32; 4]) {
        let white = self.atlas_size[0].max(1.0) - 0.5;
        let white_y = self.atlas_size[1].max(1.0) - 0.5;
        self.quads.push(UiQuad {
            x,
            y,
            width,
            height,
            color,
            uv_rect: [white, white_y, white, white_y],
        });
    }

    /// Outlined rectangle drawn as four thin solid rects.
    pub fn rect_outline(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        thickness: f32,
        color: [f32; 4],
    ) {
        self.rect(x, y, width, thickness, color);
        self.rect(x, y + height - thickness, width, thickness, color);
        self.rect(x, y + thickness, thickness, height - thickness * 2.0, color);
        self.rect(
            x + width - thickness,
            y + thickness,
            thickness,
            height - thickness * 2.0,
            color,
        );
    }

    pub fn textured(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: [f32; 4],
        uv_rect: [f32; 4],
    ) {
        self.quads.push(UiQuad {
            x,
            y,
            width,
            height,
            color,
            uv_rect,
        });
    }

    pub fn quad_count(&self) -> usize {
        self.quads.len()
    }

    pub fn is_empty(&self) -> bool {
        self.quads.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_list_collects_quads_in_order() {
        let mut list = UiDrawList::new();
        list.atlas_size = [256.0, 256.0];
        list.rect(0.0, 0.0, 100.0, 20.0, [1.0, 0.0, 0.0, 1.0]);
        list.rect_outline(10.0, 10.0, 50.0, 30.0, 2.0, [1.0; 4]);
        assert_eq!(list.quad_count(), 5);
        assert_eq!(list.quads[0].uv_rect, [255.5, 255.5, 255.5, 255.5]);
        assert_eq!(list.quads[1].x, 10.0);
    }
}
