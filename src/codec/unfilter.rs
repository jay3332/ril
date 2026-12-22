//! Undoes the filters of PNG images.

use super::{simd::Bytes8, DecodeResult};

/// Undoes the filters of rows which are each preceded by the type of their filter.
///
/// `distance` is how many bytes apart the values are that filters compare to each other. The result is at the
/// start of `data`, and does not have any gaps in between rows.
pub fn unfilter_rows(data: &mut [u8], distance: usize, row_len: usize) -> DecodeResult<()> {
    match distance {
        1 => unfilter::<1>(data, row_len),
        2 => unfilter::<2>(data, row_len),
        3 => unfilter::<3>(data, row_len),
        4 => unfilter::<4>(data, row_len),
        6 => unfilter::<6>(data, row_len),
        8 => unfilter::<8>(data, row_len),
        _ => unreachable!("pixels of a PNG cannot have {distance} bytes"),
    }
}

fn unfilter<const N: usize>(data: &mut [u8], row_len: usize) -> DecodeResult<()> {
    let height = data.len() / (row_len + 1);
    // This is what comes before the first row
    let zeros = vec![0; row_len];
    // Clearing this for every row would take a noticeable amount of time
    let mut ranges = PaethRanges::new();

    for y in 0..height {
        let source = y * (row_len + 1) + 1;
        let target = y * row_len;
        let filter = data[source - 1];

        // Rows end up closer to the start than they were, so everything before that is finished
        let (finished, rest) = data.split_at_mut(target);
        let above = if y == 0 {
            &zeros
        } else {
            &finished[target - row_len..]
        };
        let row = &mut rest[..source - target + row_len];
        let shift = source - target;
        match filter {
            0 => row.copy_within(shift.., 0),
            1 => unfilter_sub::<N>(row, shift),
            2 => unfilter_up(row, shift, above),
            3 => unfilter_average::<N>(row, shift, above),
            4 => unfilter_paeth::<N>(row, shift, above, &mut ranges),
            _ => return Err("invalid PNG filter"),
        }
    }
    Ok(())
}

/// Reads as many bytes as there are, up to 8.
#[inline(always)]
fn load(bytes: &[u8], position: usize) -> Bytes8 {
    Bytes8::new(bytes.get(position..position + 8).map_or_else(
        || {
            let mut padded = [0; 8];
            let rest = &bytes[position..];
            padded[..rest.len()].copy_from_slice(rest);
            padded
        },
        |bytes| bytes.try_into().unwrap(),
    ))
}

/// Calls the function for each pixel of a row, with the previous result, the position and the filtered value.
/// The filtered row starts at `shift`, and the result at the start.
#[inline(always)]
fn for_each_pixel<const N: usize>(
    row: &mut [u8],
    shift: usize,
    f: impl Fn(Bytes8, usize, Bytes8) -> Bytes8,
) {
    let len = row.len() - shift;
    let mut left = Bytes8::new([0; 8]);
    let mut position = 0;
    // `position + N` is still a part of what was just read, so there is no harm in overwriting it
    while position + N <= len {
        let source = load(row, position + shift);
        left = f(left, position, source);
        let bytes = left.to_array();
        if N == 3 {
            // Writing 4 bytes only needs a single instruction, and the next one was read already as `shift` is
            // at least 1
            row[position..position + 4].copy_from_slice(&bytes[..4]);
        } else {
            row[position..position + N].copy_from_slice(&bytes[..N]);
        }
        position += N;
    }
}

fn unfilter_sub<const N: usize>(row: &mut [u8], shift: usize) {
    for_each_pixel::<N>(row, shift, |left, _, source| source.add(left));
}

fn unfilter_up(row: &mut [u8], shift: usize, above: &[u8]) {
    const LANES: usize = 32;

    let len = above.len();
    let mut position = 0;
    // The source overlaps with the target, but not with anything that comes after what is read here
    while position + LANES <= len {
        let source: [u8; LANES] = *row[position + shift..].first_chunk().unwrap();
        let above: &[u8; LANES] = above[position..].first_chunk().unwrap();
        let target: &mut [u8; LANES] = row[position..].first_chunk_mut().unwrap();
        for i in 0..LANES {
            target[i] = source[i].wrapping_add(above[i]);
        }
        position += LANES;
    }
    for i in position..len {
        row[i] = row[i + shift].wrapping_add(above[i]);
    }
}

fn unfilter_average<const N: usize>(row: &mut [u8], shift: usize, above: &[u8]) {
    for_each_pixel::<N>(row, shift, |left, position, source| {
        source.add(left.average(load(above, position)))
    });
}

/// How many bytes are prepared at once by [`unfilter_paeth`], which is a multiple of all possible distances.
const BLOCK: usize = 1536;

/// The result of the filter depending on the value on the left.
///
/// Everything here only depends on values that are known beforehand, so it is calculated for many pixels at
/// once. What remains to be done is choosing one of these after the previous pixel is known.
struct PaethRanges {
    /// The value on the left is chosen when it is smaller than this.
    start: [u8; BLOCK + 8],
    /// The value on the left is chosen when it is larger than this.
    end: [u8; BLOCK + 8],
    /// `upper` is chosen when the value on the left is at least this.
    middle: [u8; BLOCK + 8],
    /// Either the value above or above on the left, with the filtered value already being added.
    lower: [u8; BLOCK + 8],
    upper: [u8; BLOCK + 8],
}

impl PaethRanges {
    const fn new() -> Self {
        Self {
            start: [0; BLOCK + 8],
            end: [0; BLOCK + 8],
            middle: [0; BLOCK + 8],
            lower: [0; BLOCK + 8],
            upper: [0; BLOCK + 8],
        }
    }

    #[inline(always)]
    const fn calculate(above: u8, above_left: u8) -> (u8, u8, u8, u8, u8) {
        // With `b` and `c` being the values above and above on the left, and `d` the distance between them,
        // `c` is the closest if the value on the left is from `c - d / 2` to `c`, and so on
        let distance = above.abs_diff(above_left);
        let half = distance / 2;
        if above >= above_left {
            let start = above_left
                .saturating_add(1)
                .saturating_sub(distance)
                .saturating_sub(distance);
            let middle = above_left.saturating_sub(half);
            (start, above, middle, above_left, above)
        } else {
            let end = above_left
                .wrapping_sub(1)
                .saturating_add(distance)
                .saturating_add(distance);
            let last = above_left.saturating_add(half);
            // There is nothing above 255, so this has to be the same as `lower` in that case
            let upper = if last == 255 { above } else { above_left };
            (above, end, last.saturating_add(1), above, upper)
        }
    }

    /// Prepares everything starting from the given index.
    fn fill(&mut self, first: usize, source: &[u8], above: &[u8], above_left: &[u8]) {
        let len = source.len();
        let (above, above_left) = (&above[..len], &above_left[..len]);
        let start = &mut self.start[first..first + len];
        let end = &mut self.end[first..first + len];
        let middle = &mut self.middle[first..first + len];
        let lower = &mut self.lower[first..first + len];
        let upper = &mut self.upper[first..first + len];
        for i in 0..len {
            let ranges = Self::calculate(above[i], above_left[i]);
            start[i] = ranges.0;
            end[i] = ranges.1;
            middle[i] = ranges.2;
            lower[i] = ranges.3.wrapping_add(source[i]);
            upper[i] = ranges.4.wrapping_add(source[i]);
        }
    }
}

fn unfilter_paeth<const N: usize>(
    row: &mut [u8],
    shift: usize,
    above: &[u8],
    ranges: &mut PaethRanges,
) {
    let len = above.len();
    let mut left = Bytes8::new([0; 8]);
    let mut start = 0;
    while start < len {
        let block = BLOCK.min(len - start);
        let source = &row[start + shift..start + shift + block];
        if start == 0 {
            // There is nothing on the left of the first pixel
            ranges.fill(0, &source[..N], above, &[0; N]);
            ranges.fill(N, &source[N..], &above[N..], above);
        } else {
            ranges.fill(0, source, &above[start..], &above[start - N..]);
        }

        let mut position = 0;
        while position < block {
            let [from, to, middle, lower, upper] = [
                &ranges.start,
                &ranges.end,
                &ranges.middle,
                &ranges.lower,
                &ranges.upper,
            ]
            .map(|values| Bytes8::new(*values[position..].first_chunk().unwrap()));
            let source = load(row, start + position + shift);
            let nearest = left.at_least(middle).select(upper, lower);
            let is_inside = left.at_least(from).and(to.at_least(left));
            left = is_inside.select(nearest, source.add(left));

            let bytes = left.to_array();
            let target = start + position;
            // See `for_each_pixel`
            if N == 3 {
                row[target..target + 4].copy_from_slice(&bytes[..4]);
            } else {
                row[target..target + N].copy_from_slice(&bytes[..N]);
            }
            position += N;
        }
        start += block;
    }
}

/// The filter as it is described by the specification.
#[cfg(test)]
pub fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let estimate = a as i32 + b as i32 - c as i32;
    let [to_a, to_b, to_c] = [a, b, c].map(|value| (estimate - value as i32).abs());
    if to_a <= to_b && to_a <= to_c {
        a
    } else if to_b <= to_c {
        b
    } else {
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_paeth_ranges() {
        for above in 0..=255 {
            for above_left in 0..=255 {
                let (start, end, middle, lower, upper) = PaethRanges::calculate(above, above_left);
                for left in 0..=255 {
                    let result = match left {
                        _ if left < start || left > end => left,
                        _ if left >= middle => upper,
                        _ => lower,
                    };
                    assert_eq!(result, paeth(left, above, above_left));
                }
            }
        }
    }

    #[test]
    fn test_unfilter() {
        let mut state = 1_u32;
        let mut random = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        for distance in [1, 2, 3, 4, 6, 8] {
            for width in [1, 2, 3, 5, 8, 9, 33, 300, 1000] {
                let row_len = width * distance;
                let mut filtered = Vec::new();
                let mut expected = Vec::<u8>::new();
                for y in 0..20_usize {
                    let filter = random() % 5;
                    filtered.push(filter);
                    for x in 0..row_len {
                        let value = random();
                        let start = y * row_len;
                        let get = |x: Option<usize>, start: Option<usize>| {
                            x.zip(start).map_or(0, |(x, start)| expected[start + x])
                        };
                        let previous = start.checked_sub(row_len);
                        let a = get(x.checked_sub(distance), Some(start));
                        let b = get(Some(x), previous);
                        let c = get(x.checked_sub(distance), previous);
                        filtered.push(value);
                        expected.push(value.wrapping_add(match filter {
                            0 => 0,
                            1 => a,
                            2 => b,
                            3 => ((a as u16 + b as u16) / 2) as u8,
                            _ => paeth(a, b, c),
                        }));
                    }
                }
                unfilter_rows(&mut filtered, distance, row_len).unwrap();
                assert_eq!(&filtered[..expected.len()], expected, "{distance} {width}");
            }
        }
    }
}
