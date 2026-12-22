//! Optional fixed artwork for speech bubbles and profile frames.
//! The four guides always use source pixels. Each edge interval is measured
//! between the two perpendicular guides, in thousandths from the left/top.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedRegions {
    /// Top left, top right, bottom right, bottom left.
    pub corners: [bool; 4],
    /// Top, right, bottom, left. None stretches the whole available strip.
    pub edges: [Option<[u16; 2]>; 4],
}

impl Default for FixedRegions {
    fn default() -> Self {
        Self {
            corners: [true; 4],
            edges: [None; 4],
        }
    }
}

impl FixedRegions {
    /// An edge needs a nonempty thickness, its fixed motif, and one source
    /// pixel of stretch material on *each* side of the motif.
    pub fn fits(self, [w, h]: [u32; 2], insets: [u16; 4]) -> bool {
        let [t, r, b, l] = insets.map(u32::from);
        if l + r >= w || t + b >= h {
            return false;
        }
        self.edges.iter().enumerate().all(|(i, edge)| {
            edge.is_none_or(|[start, end]| {
                let span = if i % 2 == 0 { w - l - r } else { h - t - b };
                insets[i] > 0 && span >= 3 && 0 < start && start < end && end < 1000
            })
        })
    }
}

/// Legacy frames have no guides. Keep this default consistent in all editors.
pub fn frame_insets([w, h]: [u32; 2]) -> [u16; 4] {
    [(w.min(h) / 8) as u16; 4]
}
