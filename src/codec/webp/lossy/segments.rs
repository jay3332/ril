//! Splits images into parts with a different quality, as errors are easier to see where there is little else.

use super::tables::AC_FACTORS;

/// How many segments there can be.
pub const COUNT: usize = 4;

/// Which segment every macroblock belongs to, and the quality of each.
pub struct Segments {
    pub quality_indices: [usize; COUNT],
    /// This is empty if everything has the same quality.
    pub map: Vec<u8>,
}

/// How many steps there are for each power of 2 in the variance.
const STEPS: f32 = 4.0;
const LEVELS: usize = 14 * STEPS as usize;

/// Returns the logarithm of how different the pixels of a macroblock are from each other.
fn find_activity(rows: &[u8], x: usize, stride: usize, channels: usize) -> f32 {
    // Only look at one of 4 pixels, and only at their green value as it is the most important one
    let mut variance = 0;
    for start in [(0, 0), (8, 0), (0, 8), (8, 8)] {
        let (mut sum, mut squares) = (0, 0);
        for y in (start.1..start.1 + 8).step_by(2) {
            let start = y * stride + (x * 16 + start.0) * channels;
            let row = &rows[start..start + 7 * channels];
            for x in 0..4 {
                let value = row[x * 2 * channels + 1] as u32;
                sum += value;
                squares += value * value;
            }
        }
        variance += squares - sum * sum / 16;
    }
    // Differences that are too small to be seen should not matter
    (variance as f32 / 64.0 + 4.0).log2()
}

impl Segments {
    /// Uses the same quality for everything.
    pub const fn new(quality_index: usize) -> Self {
        Self {
            quality_indices: [quality_index; COUNT],
            map: Vec::new(),
        }
    }

    /// Finds segments for an image that has the given average quality.
    pub fn find(
        data: &[u8],
        channels: usize,
        width: usize,
        height: usize,
        quality_index: usize,
    ) -> Self {
        let (columns, row_count) = (width.div_ceil(16), height.div_ceil(16));
        let stride = width * channels;
        let mut levels = vec![0_u8; columns * row_count];
        let mut histogram = [0_u32; LEVELS];
        for (y, levels) in levels.chunks_exact_mut(columns).enumerate() {
            // Macroblocks that are cut off use the last ones that are not
            let rows = &data[y.min((height / 16).max(1) - 1) * 16 * stride..];
            for (x, level) in levels.iter_mut().enumerate() {
                let x = x.min((width / 16).max(1) - 1);
                let activity = find_activity(rows, x, stride, channels);
                *level = ((activity * STEPS) as usize).min(LEVELS - 1) as u8;
                histogram[*level as usize] += 1;
            }
        }

        let used = |level: &usize| histogram[*level] > 0;
        let (Some(min), Some(max)) = ((0..LEVELS).find(used), (0..LEVELS).rfind(used)) else {
            return Self::new(quality_index);
        };
        if max - min < 4 {
            return Self::new(quality_index);
        }
        let average = |range: std::ops::Range<usize>| {
            let (mut sum, mut count) = (0.0, 0.0);
            for level in range {
                sum += level as f32 * histogram[level] as f32;
                count += histogram[level] as f32;
            }
            (count > 0.0).then_some(sum / count)
        };

        // Repeatedly move the centers to the average of everything that is closest to them
        let mut centers =
            [0, 1, 2, 3].map(|i| min as f32 + (max - min) as f32 * (i as f32 + 0.5) / 4.0);
        let mut limits = [0; COUNT + 1];
        for _ in 0..8 {
            limits = [0, 1, 2, 3, 4].map(|i| match i {
                0 => 0,
                COUNT => LEVELS,
                _ => ((centers[i - 1] + centers[i]) / 2.0).ceil() as usize,
            });
            for (i, center) in centers.iter_mut().enumerate() {
                *center = average(limits[i]..limits[i + 1]).unwrap_or(*center);
            }
        }
        let total = average(0..LEVELS).unwrap_or(0.0);
        let quality_indices = centers.map(|center| {
            let change = (center - total) / STEPS * 0.15 * (quality_index as f32 / 8.0).min(1.0);
            let factor = AC_FACTORS[quality_index] as f32 * change.exp2();
            AC_FACTORS
                .partition_point(|&other| (other as f32) < factor)
                .min(127)
        });
        if quality_indices == [quality_indices[0]; COUNT] {
            return Self::new(quality_index);
        }
        for level in &mut levels {
            let limits = &limits[1..COUNT];
            *level = limits
                .iter()
                .filter(|&&limit| *level as usize >= limit)
                .count() as u8;
        }
        Self {
            quality_indices,
            map: levels,
        }
    }
}
