//! Smooths the edges between blocks.

use crate::codec::simd::{Bytes16, Signed16};

/// How strongly the edges of a macroblock are filtered.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Strength {
    /// How different pixels can be for the edge to still be filtered. Nothing is filtered if this is zero.
    pub limit: u8,
    /// The same, but for pixels which are on the same side.
    pub inner_limit: u8,
    /// From which difference on an edge is considered to be a part of the image.
    pub threshold: u8,
    /// Whether to filter edges that are not next to another macroblock.
    pub has_inner_edges: bool,
}

/// Rows or columns of pixels, where the edge is in the middle of these.
type Lines = [Bytes16; 8];

/// Whether the difference at the edge is small enough for it to not be a part of the image.
#[inline(always)]
fn is_flat([_, _, p1, p0, q0, q1, _, _]: &Lines, limit: u8) -> Bytes16 {
    let difference = p0.abs_diff(*q0);
    let sum = difference
        .saturating_add(difference)
        .saturating_add(p1.abs_diff(*q1).halve());
    Bytes16::splat(limit).at_least(sum)
}

/// Returns the difference at the edge, which is what the changes are based on.
#[inline(always)]
fn find_difference(
    p1: Signed16,
    p0: Signed16,
    q0: Signed16,
    q1: Signed16,
    mask: Bytes16,
) -> Signed16 {
    let difference = q0.sub(p0);
    p1.sub(q1)
        .and(mask)
        .add(difference)
        .add(difference)
        .add(difference)
}

/// Changes the two pixels at the edge.
#[inline(always)]
fn adjust(p0: Signed16, q0: Signed16, difference: Signed16) -> (Signed16, Signed16, Signed16) {
    let change = difference.add(Signed16::splat(4)).shift_right::<3>();
    let other = difference.add(Signed16::splat(3)).shift_right::<3>();
    (p0.add(other), q0.sub(change), change)
}

#[inline(always)]
fn filter_simple(lines: &mut Lines, limit: u8) {
    let mask = is_flat(lines, limit);
    let [_, _, p1, p0, q0, q1, _, _] = lines.map(Bytes16::to_signed);
    let difference = find_difference(p1, p0, q0, q1, Bytes16::splat(255)).and(mask);
    let (p0, q0, _) = adjust(p0, q0, difference);
    (lines[3], lines[4]) = (p0.to_unsigned(), q0.to_unsigned());
}

/// Filters an edge, and returns whether that changed anything.
#[inline(always)]
fn filter_normal<const IS_INNER: bool>(lines: &mut Lines, strength: &Strength) {
    let limit = strength.limit + if IS_INNER { 0 } else { 4 };
    let [p3, p2, p1, p0, q0, q1, q2, q3] = *lines;
    let (inner_p, inner_q) = (p1.abs_diff(p0), q1.abs_diff(q0));
    let inner = inner_p.max(inner_q);
    let outer_p = p3.abs_diff(p2).max(p2.abs_diff(p1));
    let outer_q = q3.abs_diff(q2).max(q2.abs_diff(q1));
    let max = inner.max(outer_p).max(outer_q);
    let mask = is_flat(lines, limit).and(Bytes16::splat(strength.inner_limit).at_least(max));
    let is_smooth = Bytes16::splat(strength.threshold).at_least(inner);

    let [_, p2, p1, p0, q0, q1, q2, _] = lines.map(Bytes16::to_signed);
    if IS_INNER {
        let is_edge = is_smooth.not();
        let difference = find_difference(p1, p0, q0, q1, is_edge).and(mask);
        let (p0, q0, change) = adjust(p0, q0, difference);
        let change = change
            .add(Signed16::splat(1))
            .shift_right::<1>()
            .and(is_smooth);
        lines[2] = p1.add(change).to_unsigned();
        lines[3] = p0.to_unsigned();
        lines[4] = q0.to_unsigned();
        lines[5] = q1.sub(change).to_unsigned();
    } else {
        let difference = find_difference(p1, p0, q0, q1, Bytes16::splat(255)).and(mask);
        // Pixels are either handled by the first or by the second part of this
        let (p0, q0, _) = adjust(p0, q0, difference.and(is_smooth.not()));
        let difference = difference.and(is_smooth);
        let [a, b, c] = difference.spread();
        lines[1] = p2.add(c).to_unsigned();
        lines[2] = p1.add(b).to_unsigned();
        lines[3] = p0.add(a).to_unsigned();
        lines[4] = q0.sub(a).to_unsigned();
        lines[5] = q1.sub(b).to_unsigned();
        lines[6] = q2.sub(c).to_unsigned();
    }
}

/// Where 16 lines of 8 pixels are found, as the starts of the first and second half of them.
type Halves = [usize; 2];

#[inline(always)]
fn load_columns(planes: [&[u8]; 2], starts: Halves, stride: usize) -> Lines {
    let [first, second] = [0, 1].map(|i| &planes[i][starts[i]..starts[i] + stride * 7 + 8]);
    Bytes16::transpose_halves(std::array::from_fn(|y| {
        let row = |half: &[u8]| *half[y * stride..].first_chunk().unwrap();
        Bytes16::from_halves(row(first), row(second))
    }))
}

#[inline(always)]
fn split_columns(lines: Lines) -> [[[u8; 8]; 2]; 8] {
    Bytes16::transpose_halves(lines).map(Bytes16::to_halves)
}

/// Filters the luminance of a macroblock.
#[inline(always)]
fn filter_luma(
    plane: &mut [u8],
    start: usize,
    stride: usize,
    (has_left, has_top): (bool, bool),
    has_inner_edges: bool,
    filter_edge: impl Fn(&mut Lines),
    filter_inner: impl Fn(&mut Lines),
) {
    // Columns are loaded in groups that start 4 pixels to the left, so that edges are either in the middle
    // of one or between two of them
    let get_starts = |index: usize| [start + index * 8 - 4, start + index * 8 - 4 + 8 * stride];
    let load = |plane: &[u8], index| load_columns([plane; 2], get_starts(index), stride);
    let store = |plane: &mut [u8], index, lines| {
        let starts = get_starts(index);
        for (y, halves) in split_columns(lines).into_iter().enumerate() {
            for (start, half) in starts.into_iter().zip(halves) {
                plane[start + y * stride..][..8].copy_from_slice(&half);
            }
        }
    };
    if has_inner_edges {
        let [mut first, mut second, mut third] = [0, 1, 2].map(|index| load(plane, index));
        let filter_between = |a: &mut Lines, b: &mut Lines| {
            let mut lines = [a[4], a[5], a[6], a[7], b[0], b[1], b[2], b[3]];
            filter_inner(&mut lines);
            [a[4], a[5], a[6], a[7], b[0], b[1], b[2], b[3]] = lines;
        };
        if has_left {
            filter_edge(&mut first);
        }
        filter_between(&mut first, &mut second);
        filter_inner(&mut second);
        filter_between(&mut second, &mut third);
        store(plane, 0, first);
        store(plane, 1, second);
        store(plane, 2, third);
    } else if has_left {
        let mut lines = load(plane, 0);
        filter_edge(&mut lines);
        store(plane, 0, lines);
    }

    let mut filter_rows = |y: usize, filter: &dyn Fn(&mut Lines)| {
        let start = start + y * stride - 4 * stride;
        let rows = &mut plane[start..start + stride * 7 + 16];
        let mut lines =
            std::array::from_fn(|i| Bytes16::new(rows[i * stride..].first_chunk().unwrap()));
        filter(&mut lines);
        for (i, line) in lines.into_iter().enumerate().skip(1).take(6) {
            rows[i * stride..][..16].copy_from_slice(line.to_halves().as_flattened());
        }
    };
    if has_top {
        filter_rows(0, &filter_edge);
    }
    if has_inner_edges {
        for y in [4, 8, 12] {
            filter_rows(y, &filter_inner);
        }
    }
}

pub fn filter_luma_simple(
    plane: &mut [u8],
    start: usize,
    stride: usize,
    neighbors: (bool, bool),
    strength: &Strength,
) {
    let limit = strength.limit;
    filter_luma(
        plane,
        start,
        stride,
        neighbors,
        strength.has_inner_edges,
        |lines| filter_simple(lines, limit + 4),
        |lines| filter_simple(lines, limit),
    );
}

pub fn filter_luma_normal(
    plane: &mut [u8],
    start: usize,
    stride: usize,
    neighbors: (bool, bool),
    strength: &Strength,
) {
    filter_luma(
        plane,
        start,
        stride,
        neighbors,
        strength.has_inner_edges,
        |lines| filter_normal::<false>(lines, strength),
        |lines| filter_normal::<true>(lines, strength),
    );
}

/// Filters both color planes of a macroblock, which are always processed at the same time.
pub fn filter_chroma(
    planes: &mut [Vec<u8>; 2],
    start: usize,
    stride: usize,
    (has_left, has_top): (bool, bool),
    strength: &Strength,
) {
    #[inline(always)]
    fn filter(lines: &mut Lines, strength: &Strength, is_inner: bool) {
        if is_inner {
            filter_normal::<true>(lines, strength);
        } else {
            filter_normal::<false>(lines, strength);
        }
    }

    for (x, is_used) in [(0, has_left), (4, strength.has_inner_edges)] {
        if is_used {
            let start = start + x - 4;
            let mut lines = load_columns([&planes[0], &planes[1]], [start; 2], stride);
            filter(&mut lines, strength, x > 0);
            for (y, halves) in split_columns(lines).into_iter().enumerate() {
                for (plane, half) in planes.iter_mut().zip(halves) {
                    plane[start + y * stride..][..8].copy_from_slice(&half);
                }
            }
        }
    }
    for (y, is_used) in [(0, has_top), (4, strength.has_inner_edges)] {
        if is_used {
            let start = start + y * stride - 4 * stride;
            let mut lines = std::array::from_fn(|i| {
                let [first, second] = [0, 1].map(|plane: usize| {
                    *planes[plane][start + i * stride..].first_chunk().unwrap()
                });
                Bytes16::from_halves(first, second)
            });
            filter(&mut lines, strength, y > 0);
            for (i, line) in lines.into_iter().enumerate().skip(1).take(6) {
                for (plane, half) in planes.iter_mut().zip(line.to_halves()) {
                    plane[start + i * stride..][..8].copy_from_slice(&half);
                }
            }
        }
    }
}
