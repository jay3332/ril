//! Reduces images to a few colors.
//!
//! Similar colors are combined into cells first, as there are far fewer of those than there are pixels. The
//! cells are split into as many groups as there can be colors, always at the point that reduces the error by
//! the most. The average colors of these groups are then improved by a few iterations of k-means.

#![allow(
    clippy::inline_always,
    clippy::suboptimal_flops // `mul_add` is slow without hardware support for it
)]

type Color = [f32; 4];

/// How many pixels are looked at for finding the colors, as more of them hardly make a difference.
const MAX_SAMPLES: usize = 1 << 19;
/// The amount of bits that are used to look up the cell of a color.
const KEY_BITS: u32 = 18;
const NONE: u16 = u16::MAX;

/// Many similar colors.
#[derive(Copy, Clone)]
struct Cell {
    /// The average of all colors.
    color: Color,
    weight: f32,
}

/// A group of cells, all of which are next to each other.
struct Group {
    start: usize,
    end: usize,
    /// The channel and the value at which this should be split.
    channel: usize,
    threshold: f32,
    /// By how much splitting this reduces the squared error.
    gain: f32,
}

fn sum(cells: &[Cell]) -> (Color, f32) {
    let mut sum = [0.0; 4];
    let mut weight = 0.0;
    for cell in cells {
        for (sum, value) in sum.iter_mut().zip(cell.color) {
            *sum += value * cell.weight;
        }
        weight += cell.weight;
    }
    (sum, weight)
}

impl Group {
    /// Finds out how the cells are split best.
    fn new(cells: &[Cell], start: usize, end: usize) -> Self {
        const BUCKETS: usize = 64;

        let mut group = Self {
            start,
            end,
            channel: 0,
            threshold: 0.0,
            gain: 0.0,
        };
        let cells = &cells[start..end];
        if cells.len() < 2 {
            return group;
        }

        let (total, weight) = sum(cells);
        let average = total.map(|value| value / weight);
        let mut variance = [0.0; 4];
        let mut min = [f32::MAX; 4];
        let mut max = [f32::MIN; 4];
        for cell in cells {
            for i in 0..4 {
                let value = cell.color[i];
                variance[i] += (value - average[i]) * (value - average[i]) * cell.weight;
                min[i] = if value < min[i] { value } else { min[i] };
                max[i] = if value > max[i] { value } else { max[i] };
            }
        }
        let channel = (0..4).fold(0, |best, i| {
            if variance[i] > variance[best] {
                i
            } else {
                best
            }
        });
        let (min, max) = (min[channel], max[channel]);
        if max <= min {
            return group;
        }

        let scale = BUCKETS as f32 / (max - min);
        let mut buckets = [([0.0; 4], 0.0); BUCKETS];
        for cell in cells {
            let index = ((cell.color[channel] - min) * scale) as usize;
            let (sum, weight) = &mut buckets[index.min(BUCKETS - 1)];
            for (sum, value) in sum.iter_mut().zip(cell.color) {
                *sum += value * cell.weight;
            }
            *weight += cell.weight;
        }

        let mut left = [0.0; 4];
        let mut left_weight = 0.0;
        for (i, (sum, bucket_weight)) in buckets[..BUCKETS - 1].iter().enumerate() {
            for (left, value) in left.iter_mut().zip(sum) {
                *left += value;
            }
            left_weight += bucket_weight;
            let right_weight = weight - left_weight;
            if left_weight <= 0.0 || right_weight <= 0.0 {
                continue;
            }
            let distance = (0..4)
                .map(|i| left[i] / left_weight - (total[i] - left[i]) / right_weight)
                .map(|difference| difference * difference)
                .sum::<f32>();
            let gain = distance * (left_weight * right_weight / weight);
            if gain > group.gain {
                group.gain = gain;
                group.channel = channel;
                group.threshold = min + (i + 1) as f32 / scale;
            }
        }
        group
    }
}

/// Moves all cells that are less than the threshold to the start, and returns how many there are.
fn partition(cells: &mut [Cell], channel: usize, threshold: f32) -> usize {
    let mut count = 0;
    for i in 0..cells.len() {
        let is_less = cells[i].color[channel] < threshold;
        cells.swap(i, count);
        count += usize::from(is_less);
    }
    count
}

/// Splits the cells into groups, and returns the average color of each one.
fn split(cells: &mut [Cell], max: usize) -> Vec<Color> {
    let mut groups = Vec::with_capacity(max);
    groups.push(Group::new(cells, 0, cells.len()));
    while groups.len() < max {
        let (index, group) = groups
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.gain.total_cmp(&b.gain))
            .unwrap();
        let (start, end) = (group.start, group.end);
        if group.gain <= 0.0 {
            break;
        }
        let count = partition(&mut cells[start..end], group.channel, group.threshold);
        if count == 0 || count == end - start {
            // Only possible because of rounding errors
            groups[index].gain = 0.0;
            continue;
        }
        groups[index] = Group::new(cells, start, start + count);
        groups.push(Group::new(cells, start + count, end));
    }

    groups
        .iter()
        .map(|group| {
            let (sum, weight) = sum(&cells[group.start..group.end]);
            sum.map(|value| value / weight)
        })
        .collect()
}

/// Finds the closest color of a palette.
struct Palette {
    /// The colors, with all values of a channel next to each other.
    channels: [[i32; Self::LEN]; 4],
}

impl Palette {
    const LEN: usize = 256;

    fn new(colors: &[Color]) -> Self {
        // Everything that is not used has to be further away than any color, without causing an overflow
        let mut channels = [[1000; Self::LEN]; 4];
        for (i, color) in colors.iter().enumerate() {
            for (channel, value) in channels.iter_mut().zip(color) {
                channel[i] = (value + 0.5) as i32;
            }
        }
        Self { channels }
    }
}

multiversion! {
/// Returns the index of the closest color.
fn find(palette: &Palette, color: [i32; 4]) -> usize {
    let [r, g, b, a] = &palette.channels;
    let mut distances = [0; Palette::LEN];
    for i in 0..Palette::LEN {
        let (r, g) = (r[i] - color[0], g[i] - color[1]);
        let (b, a) = (b[i] - color[2], a[i] - color[3]);
        // Storing the index in the lowest bits allows for finding it without any branches
        distances[i] = ((r * r + g * g + b * b + a * a) as u32) << 8 | i as u32;
    }
    let min = distances
        .iter()
        .fold(u32::MAX, |min, &value| min.min(value));
    (min & 255) as usize
}
}

/// Moves colors to the average of everything that is closest to them.
fn improve(cells: &[Cell], colors: &mut [Color]) {
    let palette = Palette::new(colors);
    let mut sums = vec![([0.0; 4], 0.0); Palette::LEN];
    for cell in cells {
        let index = find(&palette, cell.color.map(|value| (value + 0.5) as i32));
        let (sum, weight) = &mut sums[index];
        for (sum, value) in sum.iter_mut().zip(cell.color) {
            *sum += value * cell.weight;
        }
        *weight += cell.weight;
    }
    for (color, (sum, weight)) in colors.iter_mut().zip(sums) {
        if weight > 0.0 {
            *color = sum.map(|value| value / weight);
        }
    }
}

/// Returns a palette of up to `max` colors, along with the index of each pixel.
///
/// Transparent pixels always get a color of their own if there is any space for it. Every iteration takes
/// more time, but improves the quality.
pub fn quantize(
    len: usize,
    get: impl Fn(usize) -> [u8; 4],
    max: usize,
    iterations: usize,
) -> (Vec<[u8; 4]>, Vec<u8>) {
    let max = max.clamp(1, Palette::LEN);
    let mut has_transparent = false;
    let mut has_translucent = false;
    for i in 0..len {
        let alpha = get(i)[3];
        has_transparent |= alpha == 0;
        has_translucent |= alpha != 0 && alpha != 255;
    }
    let reserve = has_transparent && max > 1;

    // Alpha only needs to be a part of this if there is something other than fully opaque pixels
    let key = |[r, g, b, a]: [u8; 4]| {
        let [r, g, b, a] = [r, g, b, a].map(usize::from);
        if has_translucent || !reserve && has_transparent {
            (r >> 3) << 13 | (g >> 3) << 8 | (b >> 3) << 3 | a >> 5
        } else {
            (r >> 2) << 12 | (g >> 2) << 6 | b >> 2
        }
    };

    let mut cells = Vec::<([u32; 4], u32)>::new();
    let mut lookup = vec![0_u32; 1 << KEY_BITS];
    let step = len.div_ceil(MAX_SAMPLES).max(1);
    for i in 0..len / step {
        // Vary which pixels are picked, as all of them could be in the same few columns otherwise
        let color = get(i * step + i.wrapping_mul(7919) % step);
        if reserve && color[3] == 0 {
            continue;
        }
        let index = &mut lookup[key(color) & ((1 << KEY_BITS) - 1)];
        if *index == 0 {
            cells.push(([0; 4], 0));
            *index = cells.len() as u32;
        }
        let (sum, weight) = &mut cells[*index as usize - 1];
        for (sum, value) in sum.iter_mut().zip(color) {
            *sum += u32::from(value);
        }
        *weight += 1;
    }
    let mut cells = cells
        .into_iter()
        .map(|(sum, weight)| Cell {
            color: sum.map(|value| value as f32 / weight as f32),
            weight: weight as f32,
        })
        .collect::<Vec<_>>();

    let mut colors = if cells.is_empty() {
        Vec::new()
    } else {
        split(&mut cells, max - usize::from(reserve))
    };
    for _ in 0..iterations {
        improve(&cells, &mut colors);
    }

    let palette = Palette::new(&colors);
    let mut out = colors
        .iter()
        .map(|color| color.map(|value| (value + 0.5) as u8))
        .collect::<Vec<_>>();
    let transparent = out.len() as u8;
    if reserve || out.is_empty() {
        out.push([0; 4]);
    }

    let mut lookup = vec![NONE; 1 << KEY_BITS];
    let indices = (0..len)
        .map(|i| {
            let color = get(i);
            if reserve && color[3] == 0 {
                return transparent;
            }
            let index = &mut lookup[key(color) & ((1 << KEY_BITS) - 1)];
            if *index == NONE {
                *index = find(&palette, color.map(i32::from)) as u16;
            }
            *index as u8
        })
        .collect();
    (out, indices)
}

#[cfg(test)]
mod tests {
    use super::quantize;

    /// Returns colors that change smoothly, some of which are transparent.
    fn create_colors(len: usize, alpha: impl Fn(usize) -> u8) -> Vec<[u8; 4]> {
        (0..len)
            .map(|i| {
                let (x, y) = (i % 251, i / 251);
                [x as u8, (y * 2) as u8, (x + y) as u8, alpha(i)]
            })
            .collect()
    }

    #[test]
    fn test_error_is_small() {
        let opaque = create_colors(251 * 120, |_| 255);
        let translucent = create_colors(251 * 120, |i| (i % 251) as u8 / 2 + 100);
        for colors in [opaque, translucent] {
            let mut previous = f64::MAX;
            for iterations in [0, 2, 8] {
                let (palette, indices) = quantize(colors.len(), |i| colors[i], 256, iterations);
                assert_eq!((palette.len(), indices.len()), (256, colors.len()));
                let error = colors.iter().zip(&indices).flat_map(|(color, &index)| {
                    let other = palette[index as usize];
                    (0..4).map(move |i| f64::from(color[i].abs_diff(other[i])).powi(2))
                });
                let error = error.sum::<f64>() / colors.len() as f64;
                assert!(error < 250.0, "{error}");
                assert!(error <= previous * 1.01, "{error} {previous}");
                previous = error;
            }
        }
    }

    #[test]
    fn test_transparent_pixels_are_kept() {
        let colors = create_colors(10_000, |i| if i % 7 == 0 { 0 } else { 255 });
        for max in [2, 3, 16, 256] {
            let (palette, indices) = quantize(colors.len(), |i| colors[i], max, 2);
            assert!(palette.len() <= max);
            for (color, &index) in colors.iter().zip(&indices) {
                assert_eq!(palette[index as usize][3], color[3]);
            }
        }
    }

    #[test]
    fn test_few_pixels() {
        assert_eq!(quantize(0, |_| unreachable!(), 256, 2).1, []);
        for color in [[0; 4], [1, 2, 3, 255], [1, 2, 3, 100], [1, 2, 3, 0]] {
            for max in [1, 2, 256] {
                let (palette, indices) = quantize(3, |_| color, max, 2);
                assert_eq!(palette[indices[0] as usize][3], color[3]);
                assert!(indices.iter().all(|&index| index == indices[0]));
            }
        }
    }
}
