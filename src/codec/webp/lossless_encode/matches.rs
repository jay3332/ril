//! Finds repetitions of earlier pixels.

use super::{
    histogram::{split_value, Costs},
    Rgba, NOT_CACHED,
};
use crate::codec::webp::lossless::NEAR_OFFSETS;
use std::ops::Range;

pub const MAX_LEN: usize = 4096;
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
    /// Only look for matches that start later than the previous one if it is shorter than this.
    const LAZY_LEN: usize = 32;

    pub fn new(pixels: &[Rgba], width: usize, depth: u32) -> Self {
        let left = count_equal(pixels, 1);
        let above = count_equal(pixels, width);
        let mut others = vec![(0, 0); pixels.len()];
        let hash_bits = (pixels.len().ilog2() + 1).clamp(6, 18);
        // Positions start at 1 in here, so that 0 is the end
        let mut heads = vec![0_u32; 1 << hash_bits];
        let mut previous = vec![0_u32; pixels.len()];
        let mut last = (0, 0);
        for position in 0..pixels.len().saturating_sub(1) {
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
            let mut candidate = std::mem::replace(&mut heads[hash as usize], position as u32 + 1);
            previous[position] = candidate;

            let (last_len, distance) = last;
            if last_len > Self::LAZY_LEN {
                last = (last_len - 1, distance);
                others[position] = (last.0 as u16, distance as u32);
                continue;
            }
            last = (0, 0);
            let max_len = MAX_LEN.min(pixels.len() - position);
            let mut best = left[position].max(above[position]) as usize;
            // Matches that start inside of a run almost always are a part of the one from its start
            if best >= Self::GOOD_LEN.min(max_len) || left[position] >= 6 {
                continue;
            }
            for _ in 0..depth {
                if candidate == 0 {
                    break;
                }
                let start = candidate as usize - 1;
                if position - start > MAX_DISTANCE {
                    break;
                }
                candidate = previous[start];
                if pixels[start + best] != pixels[position + best]
                    || pixels[start] != pixels[position]
                {
                    continue;
                }
                let len = count_matching(&pixels[start..], &pixels[position..], max_len);
                if len > best {
                    best = len;
                    last = (len, position - start);
                    if len >= Self::GOOD_LEN.min(max_len) {
                        break;
                    }
                }
            }
            others[position] = (last.0 as u16, last.1 as u32);
        }
        Self {
            left,
            above,
            others,
        }
    }
}

#[inline(always)]
fn count_matching(a: &[Rgba], b: &[Rgba], max: usize) -> usize {
    let pairs = a[..max].iter().zip(&b[..max]);
    pairs.take_while(|(a, b)| a == b).count()
}

/// The longest length for each code, as shorter ones usually are not any smaller. Lengths up to 16 are not
/// included.
const LONG_LENGTHS: [u16; 16] = [
    24, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024, 1536, 2048, 3072, 4096,
];
const SHORT_LEN: usize = 16;

/// Splits an image into the tokens that need the least amount of bits in total.
pub fn parse(
    pixels: &[Rgba],
    width: usize,
    matches: MatchesSlice<'_>,
    hits: &[u16],
    get_group: impl Fn(usize, usize) -> usize,
    costs: &[Costs],
) -> Vec<Token> {
    /// Matches that are at least as long as this are always used.
    const SKIP_LEN: usize = 64;

    let distances = Distances::new(width);
    let near = [1, width].map(|distance| distances.get(distance));
    // The bits that are needed for everything before a position. These can wrap around, so only the
    // difference between two of them is known.
    let mut totals = vec![0_u32; pixels.len() + 1];
    // The best token that ends at each position, as its length and distance, where the latter is 0 for
    // single pixels. A length of 0 means that there is none yet.
    let mut best = vec![(0_u16, 0_u32); pixels.len() + 1];
    let mut skip_until = 0;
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
        let costs = &costs[get_group(x, y)];
        let total = totals[position];
        let mut update = |len: usize, distance: usize, cost: u32| {
            let end = position + len;
            let new = total.wrapping_add(cost);
            if best[end].0 == 0 || (new.wrapping_sub(totals[end]) as i32) < 0 {
                totals[end] = new;
                best[end] = (len as u16, distance as u32);
            }
        };

        let mut literal = costs.literal(pixel);
        if hits[position] != NOT_CACHED {
            literal = literal.min(costs.cached(hits[position]));
        }
        update(1, 0, literal);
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
                cost = costs.distance(distances.get(distance));
            }
            let known = covered
                .iter()
                .filter(|other| other.1 <= cost)
                .map(|other| other.0);
            let known = known.max().unwrap_or(0);
            if max <= known {
                continue;
            }
            covered[i] = (max, cost);
            if max < SKIP_LEN {
                for len in known + 1..=max.min(SHORT_LEN) {
                    update(len, distance, cost + costs.len(len));
                }
                for len in LONG_LENGTHS {
                    if len as usize >= max {
                        break;
                    }
                    if len as usize <= known {
                        continue;
                    }
                    update(len as usize, distance, cost + costs.len(len as usize));
                }
            }
            update(max, distance, cost + costs.len(max));
            if max >= SKIP_LEN {
                skip_until = skip_until.max(position + max);
            }
        }
    }

    let mut tokens = Vec::new();
    let mut position = pixels.len();
    while position > 0 {
        let (len, distance) = best[position];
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
