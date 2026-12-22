//! Fixed motifs on the rim of a resizable image. Always compute in original
//! pixels first. A smaller decoded frame changes sampling, never layout.
pub use rble_protocol::slices::{FixedRegions, frame_insets};

#[derive(Clone, Copy, Debug)]
pub struct SliceGrid {
    size: [u32; 2],
    caps: [u32; 4],
    corners: [bool; 4],
    motifs: [Option<[u32; 2]>; 4],
    pub unit: f32,
    pub minimum: [u32; 2],
}

type Span = [f32; 4]; // source start/end, destination start/end

impl SliceGrid {
    /// Supply the one-glyph scale for a bubble. A profile frame's scale
    /// depends only on its template, never on the card or message size.
    pub fn new(
        size: [u32; 2],
        insets: [u16; 4],
        fixed: FixedRegions,
        bubble: Option<f32>,
    ) -> Option<Self> {
        let [w, h] = size;
        if w > 8192 || h > 8192 || !fixed.fits(size, insets) {
            return None;
        }
        let [t, r, b, l] = insets.map(u32::from);
        let corners = fixed.corners;
        // An unlocked corner belongs to its adjacent stretch strip. When
        // every switch is off this collapses to one ordinary image patch.
        let caps = std::array::from_fn(|i| {
            if corners[i] || corners[(i + 1) % 4] || fixed.edges[i].is_some() {
                u32::from(insets[i])
            } else {
                0
            }
        });
        let motifs = std::array::from_fn(|i| {
            let [a, z] = fixed.edges[i]?;
            let (origin, span) = if i % 2 == 0 {
                (l, w - l - r)
            } else {
                (t, h - t - b)
            };
            let at = |v| (u32::from(v) * span + 500) / 1000;
            let start = at(a).clamp(1, span - 2);
            let end = at(z).clamp(start + 1, span - 1);
            Some([origin + start, origin + end])
        });
        let len = |i: usize| motifs[i].map_or(0, |[a, z]| z - a);
        let locked_w = (caps[3] + caps[1] + len(0).max(len(2))) as f32;
        let locked_h = (caps[0] + caps[2] + len(1).max(len(3))) as f32;
        let (scale, max_w, max_h) = match bubble {
            Some(unit) if unit.is_finite() && unit > 0. => (unit, 128., 96.),
            Some(_) => return None,
            None => (256. / w.min(h) as f32, 208., 208.),
        };
        let unit = scale
            .min(max_w / locked_w.max(1.))
            .min(max_h / locked_h.max(1.));
        let minimum = [locked_w, locked_h].map(|n| (n * unit).ceil() as u32 + 2);
        Some(Self {
            size,
            caps,
            corners,
            motifs,
            unit,
            minimum,
        })
    }

    /// At most 17 patches. Two end coordinates are shared by adjacent
    /// patches so pixel snapping cannot leave hairline gaps between them.
    pub fn draw(self, [width, height]: [f32; 2], mut emit: impl FnMut(Span, Span)) {
        let [w, h] = self.size.map(|n| n as f32);
        let [t, r, b, l] = self.caps.map(|n| n as f32);
        let u = self.unit;
        let dw = width.max(self.minimum[0] as f32);
        let dh = height.max(self.minimum[1] as f32);
        let left = [0., l, 0., l * u];
        let right = [w - r, w, dw - r * u, dw];
        let top = [0., t, 0., t * u];
        let bottom = [h - b, h, dh - b * u, dh];
        let center_x = [l, w - r, l * u, dw - r * u];
        let center_y = [t, h - b, t * u, dh - b * u];
        let mut patch = |x: Span, y: Span| {
            if x[1] > x[0] && y[1] > y[0] && x[3] > x[2] && y[3] > y[2] {
                emit(x, y)
            }
        };
        let row = |i: usize,
                   y: Span,
                   left_fixed: bool,
                   right_fixed: bool,
                   draw: &mut dyn FnMut(Span, Span)| {
            if y[0] == y[1] {
                return;
            }
            if left_fixed {
                draw(left, y);
            }
            let inside = [
                if left_fixed { l } else { 0. },
                if right_fixed { w - r } else { w },
                if left_fixed { l * u } else { 0. },
                if right_fixed { dw - r * u } else { dw },
            ];
            self.split(i, inside, |x| draw(x, y));
            if right_fixed {
                draw(right, y);
            }
        };
        let [tl, tr, br, bl] = self.corners;
        row(0, top, tl, tr, &mut patch);
        self.split(3, center_y, |y| patch(left, y));
        patch(center_x, center_y);
        self.split(1, center_y, |y| patch(right, y));
        row(2, bottom, bl, br, &mut patch);
    }

    fn split(&self, i: usize, span: Span, mut emit: impl FnMut(Span)) {
        let Some([a, z]) = self.motifs[i] else {
            return emit(span);
        };
        let [s0, s1, d0, d1] = span;
        let (a, z) = (a as f32, z as f32);
        let locked = (z - a) * self.unit;
        let space = (d1 - d0 - locked).max(0.);
        let start = d0 + space * (a - s0) / ((a - s0) + (s1 - z));
        let end = start + locked;
        emit([s0, a, d0, start]);
        emit([a, z, start, end]);
        emit([z, s1, end, d1]);
    }

    /// Snap sampling bounds once against the decoded tile (not the sheet).
    /// A narrow motif always retains at least one decoded pixel.
    pub fn pixels(&self, span: Span, axis: usize, decoded: u32) -> [u32; 2] {
        let ratio = decoded as f32 / self.size[axis] as f32;
        let start = ((span[0] * ratio).round() as u32).min(decoded.saturating_sub(1));
        let end = ((span[1] * ratio).round() as u32)
            .max(start + 1)
            .min(decoded);
        [start, end]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_switch_combinations_tile_without_moving_fixed_art() {
        for mask in 0u16..256 {
            let fixed = FixedRegions {
                corners: std::array::from_fn(|i| mask & (1 << i) != 0),
                edges: std::array::from_fn(|i| (mask & (16 << i) != 0).then_some([111, 733])),
            };
            let grid = SliceGrid::new([160, 96], [9, 15, 14, 21], fixed, Some(0.5)).unwrap();
            let mut sizes = Vec::new();
            for [w, h] in [[105., 74.], [427., 275.]] {
                let mut area = 0.;
                let mut locked = Vec::new();
                let mut count = 0;
                grid.draw([w, h], |x, y| {
                    count += 1;
                    assert!(x[0] >= 0. && x[1] <= 160. && y[0] >= 0. && y[1] <= 96.);
                    let (dx, dy) = (x[3] - x[2], y[3] - y[2]);
                    area += dx * dy;
                    if ((x[1] - x[0]) * 0.5 - dx).abs() < 0.001
                        && ((y[1] - y[0]) * 0.5 - dy).abs() < 0.001
                    {
                        locked.push([x[0], y[0], x[1], y[1]]);
                    }
                });
                assert_eq!(locked.len(), mask.count_ones() as usize, "mask {mask}");
                if mask == 0 {
                    assert_eq!(count, 1);
                }
                if mask == 255 {
                    assert_eq!(count, 17);
                }
                assert!((area - w * h).abs() < 0.02);
                sizes.push(locked);
            }
            assert_eq!(sizes[0], sizes[1]);
        }
    }
}
