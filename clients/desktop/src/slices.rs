//! Compact, synchronous layout bridge. The input and output never touch the
//! session, the network, or the audio thread. See include/Rble.h.
use crate::{FixedRegions, SliceGrid};

pub(crate) const INPUT: usize = 20;
pub(crate) const OUTPUT: usize = 2 + 17 * 8;

pub(crate) fn plan(
    data: &[i32; INPUT],
    unit: f32,
    width: f32,
    height: f32,
    out: &mut [f32; OUTPUT],
) -> usize {
    if !data.iter().all(|v| (0..=8192).contains(v))
        || ![width, height, unit]
            .iter()
            .all(|v| v.is_finite() && *v >= 0.)
    {
        return 0;
    }
    let fixed = FixedRegions {
        corners: std::array::from_fn(|i| data[6 + i] != 0),
        edges: std::array::from_fn(|i| {
            let [a, b] = [data[10 + 2 * i], data[11 + 2 * i]];
            (a != 0 || b != 0).then_some([a as u16, b as u16])
        }),
    };
    let Some(grid) = SliceGrid::new(
        [data[0] as u32, data[1] as u32],
        std::array::from_fn(|i| data[i + 2] as u16),
        fixed,
        (unit != 0.).then_some(unit),
    ) else {
        return 0;
    };
    out[..2].copy_from_slice(&grid.minimum.map(|n| n as f32));
    let mut count = 2;
    if data[18] > 0 && data[19] > 0 && width > 0. && height > 0. {
        grid.draw([width, height], |x, y| {
            let [l, r] = grid.pixels(x, 0, data[18] as u32);
            let [t, b] = grid.pixels(y, 1, data[19] as u32);
            out[count..count + 8].copy_from_slice(&[
                l as f32, t as f32, r as f32, b as f32, x[2], y[2], x[3], y[3],
            ]);
            count += 8;
        });
    }
    count
}
