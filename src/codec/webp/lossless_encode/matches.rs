//! Finds repetitions of earlier pixels.

use super::{
    codes::Groups,
    histogram::{split_value, Costs},
    Rgba, NOT_CACHED,
};
use crate::codec::{matching_bytes, webp::lossless::NEAR_OFFSETS};
use std::ops::Range;

pub const MAX_LEN: usize = 4096;
/// How many pixels have to be the same as the previous one to not search for anything else.
const LONG_RUN: u16 = 6;
/// Do not search as much once there is a match that is this long.
const DECENT_LEN: usize = 24;
/// The largest distance, for which the ones with a special meaning come first.
const MAX_DISTANCE: usize = (1 << 20) - NEAR_OFFSETS.len();

/// How one or multiple pixels are stored.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Literal,
    /// The index of the pixel in the color cache.
    Cached(u16),
    Copy {
        len: u16,
        /// This is what is stored, which is different from how far away the pixels are.
        distance: u32,
    },
}

impl Token {
    /// Returns how to store a pixel based on its index in the color cache.
    #[inline(always)]
    pub const fn single(index: u16) -> Self {
        match index {
            NOT_CACHED => Self::Literal,
            _ => Self::Cached(index),
        }
    }

    /// Returns how many bits are needed in addition to the codes.
    pub const fn extra_bits(self) -> u32 {
        match self {
            Self::Copy { len, distance } => split_value(len as u32).2 + split_value(distance).2,
            _ => 0,
        }
    }

    #[inline(always)]
    pub const fn len(self) -> usize {
        match self {
            Self::Copy { len, .. } => len as usize,
            _ => 1,
        }
    }
}

/// Converts distances to how they are stored, where close pixels have the smallest values.
struct Distances {
    width: usize,
    near: [[u8; 17]; 8],
}

impl Distances {
    fn new(width: usize) -> Self {
        let mut near = [[0; 17]; 8];
        for (i, (x, y)) in NEAR_OFFSETS.into_iter().enumerate() {
            near[y as usize][(x + 8) as usize] = i as u8 + 1;
        }
        Self { width, near }
    }

    #[inline(always)]
    fn get(&self, distance: usize) -> u32 {
        let (x, y) = (distance % self.width, distance / self.width);
        let near = if x <= 8 && y < 8 {
            self.near[y][x + 8]
        } else if x + 8 >= self.width && y < 7 {
            self.near[y + 1][x + 8 - self.width]
        } else {
            0
        };
        if near > 0 {
            near.into()
        } else {
            (distance + NEAR_OFFSETS.len()) as u32
        }
    }
}

/// Returns how many pixels are the same as the ones before them by the given distance, for every position.
fn count_equal(pixels: &[Rgba], distance: usize) -> Vec<u16> {
    let mut runs = vec![0; pixels.len()];
    if distance < pixels.len() {
        let mut run = 0;
        let pairs = pixels[distance..].iter().zip(pixels);
        for (out, (a, b)) in runs[distance..].iter_mut().zip(pairs).rev() {
            run = if a == b { (run + 1).min(MAX_LEN) } else { 0 };
            *out = run as u16;
        }
    }
    runs
}

/// Splits an image into matches by only looking at the pixels to the left and above.
pub fn find_runs(pixels: &[Rgba], width: usize) -> Vec<Token> {
    /// Shorter ones are not always smaller than literals.
    const MIN_LEN: usize = 3;

    let distances = Distances::new(width);
    let (left, above) = (distances.get(1), distances.get(width));
    let mut tokens = Vec::with_capacity(pixels.len());
    tokens.push(Token::Literal);
    let mut position = 1;
    let count = |position: usize, distance: usize| {
        let pairs = pixels[position..]
            .iter()
            .zip(&pixels[position - distance..]);
        pairs.take(MAX_LEN).take_while(|(a, b)| a == b).count()
    };
    while position < pixels.len() {
        let pixel = pixels[position];
        let (mut len, mut distance) = (0, left);
        if pixel == pixels[position - 1] {
            len = count(position, 1);
        }
        if len < 64 && position >= width && pixel == pixels[position - width] {
            let above_len = count(position, width);
            if above_len > len {
                (len, distance) = (above_len, above);
            }
        }
        if len >= MIN_LEN {
            tokens.push(Token::Copy {
                len: len as u16,
                distance,
            });
            position += len;
        } else {
            tokens.push(Token::Literal);
            position += 1;
        }
    }
    tokens
}

/// The best matches for each position of an image.
pub struct Matches {
    /// How many pixels are the same as the ones to the left.
    left: Vec<u16>,
    above: Vec<u16>,
    /// The length and distance of a longer match than these, if there is one.
    others: Vec<(u16, u32)>,
}

/// The matches of a part of an image.
#[derive(Copy, Clone)]
pub struct MatchesSlice<'a> {
    left: &'a [u16],
    above: &'a [u16],
    others: &'a [(u16, u32)],
}

impl Matches {
    pub fn slice(&self, range: Range<usize>) -> MatchesSlice<'_> {
        MatchesSlice {
            left: &self.left[range.clone()],
            above: &self.above[range.clone()],
            others: &self.others[range],
        }
    }

    /// Do not search for better matches than ones that are this long.
    const GOOD_LEN: usize = 64;

    pub fn new(pixels: &[Rgba], width: usize, depth: u32) -> Self {
        let left = count_equal(pixels, 1);
        let above = count_equal(pixels, width);
        let previous = find_previous(pixels, &left);
        let mut others = vec![(0, 0); pixels.len()];
        // Most candidates can be ruled out with a single byte of each pixel, for which more of them fit into
        // the cache
        let get_tag =
            |&pixel: &Rgba| (u32::from_le_bytes(pixel).wrapping_mul(0x9E37_79B1) >> 24) as u8;
        let tags = pixels.iter().map(get_tag).collect::<Vec<_>>();

        // Going backwards means that matches can be extended by the pixels before them. Those almost always
        // are the best ones there as well, so it is enough to search once for all of these.
        let mut position = pixels.len();
        while position > 1 {
            position -= 1;
            let max_len = MAX_LEN.min(pixels.len() - position);
            let run = left[position].max(above[position]) as usize;
            // Matches that start inside of a run almost always are a part of the one from its start
            if run >= Self::GOOD_LEN.min(max_len) || left[position] >= LONG_RUN {
                continue;
            }
            let (mut best, mut distance) = (run, 0);
            let mut candidate = previous[position];
            let mut tag = tags[position + best];
            let mut remaining = depth;
            while remaining > 0 {
                remaining -= 1;
                if candidate == 0 {
                    break;
                }
                let start = candidate as usize - 1;
                if position - start > MAX_DISTANCE {
                    break;
                }
                candidate = previous[start];
                if tags[start + best] != tag {
                    continue;
                }
                let len = count_matching(&pixels[start..], &pixels[position..], max_len);
                if len > best {
                    (best, distance) = (len, position - start);
                    if len >= Self::GOOD_LEN.min(max_len) {
                        break;
                    }
                    tag = tags[position + best];
                    // Anything that is even longer does not save as much anymore
                    if len >= DECENT_LEN {
                        remaining = remaining.min(depth / 8);
                    }
                }
            }
            if distance == 0 {
                continue;
            }
            others[position] = (best as u16, distance as u32);
            while position > distance && pixels[position - 1] == pixels[position - 1 - distance] {
                position -= 1;
                best = (best + 1).min(MAX_LEN);
                if best > left[position].max(above[position]) as usize {
                    others[position] = (best as u16, distance as u32);
                }
            }
        }
        Self {
            left,
            above,
            others,
        }
    }
}

/// Returns the last position where the next few pixels most likely are the same, for every position. These
/// start at 1, as 0 means that there is none.
fn find_previous(pixels: &[Rgba], left: &[u16]) -> Vec<u32> {
    let hash_bits = (pixels.len().ilog2() + 1).clamp(6, 18);
    let mut heads = vec![0_u32; 1 << hash_bits];
    let mut previous = vec![0_u32; pixels.len()];
    for position in 0..pixels.len().saturating_sub(1) {
        if left[position] >= LONG_RUN {
            continue;
        }
        let pixel = u32::from_le_bytes(pixels[position]) as u64;
        // Long runs of the same pixel would result in many matches that all end at the same position, so
        // only find ones that are followed by the same amount of them
        let next = if left[position + 1] > 0 {
            left[position + 1] as u64 | 1 << 40
        } else {
            u32::from_le_bytes(pixels[position + 1]) as u64
        };
        let third = pixels
            .get(position + 2)
            .copied()
            .map_or(0, u32::from_le_bytes) as u64;
        let hash = (pixel << 32
            ^ pixel
            ^ next.rotate_left(17)
            ^ third.wrapping_mul(0x85EB_CA6B_27D4_EB2F))
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            >> (64 - hash_bits);
        previous[position] = std::mem::replace(&mut heads[hash as usize], position as u32 + 1);
    }
    previous
}

#[inline(always)]
fn count_matching(a: &[Rgba], b: &[Rgba], max: usize) -> usize {
    matching_bytes(a[..max].as_flattened(), b[..max].as_flattened()) / 4
}

/// The longest length for each code, as shorter ones usually are not any smaller. Lengths up to 16 are not
/// included.
const LONG_LENGTHS: [u16; 16] = [
    24, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024, 1536, 2048, 3072, 4096,
];
pub const SHORT_LEN: usize = 16;

/// The length and distance of a match, or 0 for single pixels.
const fn pack(len: usize, distance: usize) -> u32 {
    (len as u32 - 1) << 20 | distance as u32
}

/// The best way to get to each position of an image.
struct Paths {
    /// The bits that are needed for everything before a position. These can wrap around, so only the
    /// difference between two of them is known.
    totals: Vec<u32>,
    /// The token that ends at each position, see [`pack`].
    tokens: Vec<u32>,
    /// How many positions there is a path for. This includes ones with a cost of [`Self::UNREACHABLE`].
    end: usize,
}

impl Paths {
    /// This is more than the difference between any two positions that a match can cover.
    const UNREACHABLE: u32 = 1 << 30;

    fn new(len: usize) -> Self {
        // Multiple positions are always updated at once, even if there are not that many
        let len = len + 1 + SHORT_LEN;
        Self {
            totals: vec![0; len],
            tokens: vec![0; len],
            end: 1,
        }
    }

    /// Makes sure that everything up to and including this position can be updated.
    #[inline(always)]
    fn extend(&mut self, end: usize, total: u32) {
        if end >= self.end {
            self.totals[self.end..=end].fill(total.wrapping_add(Self::UNREACHABLE));
            self.end = end + 1;
        }
    }

    #[inline(always)]
    fn update(&mut self, position: usize, len: usize, distance: usize, total: u32) {
        let end = position + len;
        if (total.wrapping_sub(self.totals[end]) as i32) < 0 {
            self.totals[end] = total;
            self.tokens[end] = pack(len, distance);
        }
    }

    /// Same as [`Self::update`] for all lengths that are longer than `known`, up to `max` or [`SHORT_LEN`].
    #[allow(
        clippy::needless_bitwise_bool,
        reason = "branches would prevent this from being vectorized"
    )]
    #[inline(always)]
    fn update_short(
        &mut self,
        position: usize,
        (known, max): (usize, usize),
        distance: usize,
        total: u32,
        costs: &[u32; SHORT_LEN],
    ) {
        let range = position + 1..position + 1 + SHORT_LEN;
        let totals: &mut [u32; SHORT_LEN] = (&mut self.totals[range.clone()]).try_into().unwrap();
        let tokens: &mut [u32; SHORT_LEN] = (&mut self.tokens[range]).try_into().unwrap();
        let (known, max) = (known as i32, max as i32);
        let token = pack(1, distance);
        for i in 0..SHORT_LEN {
            let new = total.wrapping_add(costs[i]);
            let is_better = (new.wrapping_sub(totals[i]) as i32) < 0;
            let is_better = is_better & (i as i32 >= known) & ((i as i32) < max);
            totals[i] = if is_better { new } else { totals[i] };
            tokens[i] = if is_better {
                token + ((i as u32) << 20)
            } else {
                tokens[i]
            };
        }
    }
}

multiversion! {
/// Splits an image into the tokens that need the least amount of bits in total. The groups are for an image
/// that has `first_row` additional rows above this one.
pub fn parse(
    pixels: &[Rgba],
    width: usize,
    matches: MatchesSlice<'_>,
    hits: &[u16],
    groups: &Groups,
    first_row: usize,
    costs: &[Costs],
) -> Vec<Token> {
    /// Matches that are at least as long as this are always used.
    const SKIP_LEN: usize = 32;

    let distances = Distances::new(width);
    let near = [1, width].map(|distance| distances.get(distance));
    let mut paths = Paths::new(pixels.len());
    let mut skip_until = 0;
    // The last distance that was used, along with how it is stored
    let mut last_distance = (1, near[0]);
    let (mut x, mut y) = (width - 1, usize::MAX);
    for (position, &pixel) in pixels.iter().enumerate() {
        x += 1;
        if x == width {
            x = 0;
            y = y.wrapping_add(1);
        }
        if position < skip_until {
            continue;
        }
        let costs = &costs[groups.get(x, y + first_row, width)];
        let total = paths.totals[position];

        let mut literal = costs.literal(pixel);
        if hits[position] != NOT_CACHED {
            literal = literal.min(costs.cached(hits[position]));
        }
        paths.extend(position + 1, total);
        paths.update(position, 1, 0, total.wrapping_add(literal));
        let (other_len, other) = matches.others[position];
        let left = matches.left[position] as usize;
        let above = matches.above[position] as usize;
        if left + above + other_len as usize == 0 {
            continue;
        }
        let candidates = [
            (left, 1, costs.distance(near[0])),
            (above, width, costs.distance(near[1])),
            (other_len as usize, other as usize, 0),
        ];
        // Only lengths that no cheaper candidate has are needed
        let mut covered: [(usize, u32); 3] = [(0, u32::MAX); 3];
        for (i, (max, distance, mut cost)) in candidates.into_iter().enumerate() {
            let max = max.min(pixels.len() - position);
            if max == 0 {
                continue;
            }
            if i == 2 {
                if last_distance.0 != distance {
                    last_distance = (distance, distances.get(distance));
                }
                cost = costs.distance(last_distance.1);
            }
            let known = covered
                .iter()
                .map(|other| if other.1 <= cost { other.0 } else { 0 });
            let known = known.max().unwrap_or(0);
            if max <= known {
                continue;
            }
            covered[i] = (max, cost);
            let total = total.wrapping_add(cost);
            paths.extend(position + max, total);
            if max < SKIP_LEN {
                if max <= known + 4 {
                    // Matches are rarely any longer than this in photos
                    for len in known + 1..max {
                        let total = total.wrapping_add(costs.len(len));
                        paths.update(position, len, distance, total);
                    }
                } else if known < SHORT_LEN {
                    let costs = costs.short_lens();
                    paths.update_short(position, (known, max), distance, total, costs);
                }
                let long = if max > known + 4 { &LONG_LENGTHS[..] } else { &[] };
                for len in long.iter().copied().map(usize::from) {
                    if len >= max {
                        break;
                    }
                    if len > known {
                        let total = total.wrapping_add(costs.len(len));
                        paths.update(position, len, distance, total);
                    }
                }
            }
            paths.update(position, max, distance, total.wrapping_add(costs.len(max)));
            if max >= SKIP_LEN {
                skip_until = skip_until.max(position + max);
            }
        }
    }

    let mut tokens = Vec::new();
    let mut position = pixels.len();
    while position > 0 {
        let token = paths.tokens[position];
        let (len, distance) = ((token >> 20) as u16 + 1, token & 0xF_FFFF);
        position -= len as usize;
        tokens.push(if distance > 0 {
            Token::Copy {
                len,
                distance: distances.get(distance as usize),
            }
        } else {
            Token::single(hits[position])
        });
    }
    tokens.reverse();
    tokens
}
}

/// Uses the color cache for all literals that are found in there.
pub fn replace_cached(tokens: &mut [Token], hits: &[u16]) {
    let mut position = 0;
    for token in tokens {
        if !matches!(token, Token::Copy { .. }) {
            *token = Token::single(hits[position]);
        }
        position += token.len();
    }
}
