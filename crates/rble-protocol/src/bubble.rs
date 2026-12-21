//! A single upright glyph on the original right-facing bubble, in source
//! pixels. This guide never becomes part of a message or of the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BubbleTextBox {
    pub x: u16,
    pub y: u16,
    pub size: u16,
}

impl BubbleTextBox {
    pub fn centered(width: u32, height: u32) -> Self {
        let size = (width.min(height) * 2 / 5).max(1);
        Self {
            x: (width.saturating_sub(size) / 2) as u16,
            y: (height.saturating_sub(size) / 2) as u16,
            size: size as u16,
        }
    }

    pub fn fits(self, width: u32, height: u32) -> bool {
        self.size != 0
            && u32::from(self.x) + u32::from(self.size) <= width
            && u32::from(self.y) + u32::from(self.size) <= height
    }

    /// Calibrate the whole template to one 16-unit em. Limit the footprint
    /// of extreme art, independent of message length or line count.
    pub fn projection(self, width: u32, height: u32) -> Option<([u16; 4], f32)> {
        if !self.fits(width, height) {
            return None;
        }
        let [x, y, size] = [self.x, self.y, self.size].map(u32::from);
        let scale = (16. / size as f32)
            .min(128. / width as f32)
            .min(96. / height as f32);
        let sides = [y, width - x - size, height - y - size, x];
        Some((sides.map(|v| (v as f32 * scale).round() as u16), scale))
    }
}

/// Logical edge sizes are derived once per template. A renderer must reserve
/// (left + right) * scale and (top + bottom) * scale plus a stretchable center
/// before laying out any content. Message measurements are deliberately absent.
pub fn bubble_layout(
    text_box: Option<BubbleTextBox>,
    size: [u32; 2],
    insets: [u16; 4],
    padding: [u16; 4],
) -> ([u16; 4], f32) {
    if let Some(layout) = text_box.and_then(|cell| cell.projection(size[0], size[1])) {
        return layout;
    }
    let [t, r, b, l] = insets.map(f32::from);
    let scale = 1f32.min(128. / (l + r).max(1.)).min(96. / (t + b).max(1.));
    (padding.map(|v| v.min(32)), scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_is_independent_of_stretch_guides_and_legacy_padding() {
        let cell = Some(BubbleTextBox {
            x: 50,
            y: 12,
            size: 32,
        });
        let layout = |cuts| bubble_layout(cell, [160, 96], cuts, [0; 4]);
        assert_eq!(layout([2, 2, 2, 2]), ([6, 39, 26, 25], 0.5));
        assert_eq!(layout([28, 41, 52, 86]), layout([2; 4]));
        assert_eq!(
            bubble_layout(None, [300, 192], [48, 128, 48, 128], [4, 64, 2, 9]),
            ([4, 32, 2, 9], 0.5)
        );
        for dimensions in [[1, 1], [1, 8192], [113, 64], [8192, 512]] {
            let [w, h] = dimensions;
            assert!(BubbleTextBox::centered(w, h).fits(w, h));
        }
    }

    #[test]
    fn position_and_size_use_the_original_art_and_never_the_stretch_lines() {
        let cell = BubbleTextBox {
            x: 30,
            y: 12,
            size: 32,
        };
        assert_eq!(cell.projection(128, 80), Some(([6, 33, 18, 15], 0.5)));
        let moved = BubbleTextBox { x: 40, ..cell };
        assert_eq!(moved.projection(128, 80), Some(([6, 28, 18, 20], 0.5)));
        let larger = BubbleTextBox { size: 64, ..cell };
        assert_eq!(larger.projection(128, 80), Some(([3, 9, 1, 8], 0.25)));
        assert!(
            BubbleTextBox { size: 0, ..cell }
                .projection(128, 80)
                .is_none()
        );
        assert!(
            BubbleTextBox {
                x: u16::MAX,
                ..cell
            }
            .projection(128, 80)
            .is_none()
        );
        assert!(cell.projection(128, 43).is_none());
        assert!(cell.fits(62, 44));
    }
}
