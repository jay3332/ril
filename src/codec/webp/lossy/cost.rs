//! Estimates how much space coefficients take up, and stores them until their probabilities are known.

use super::{
    arithmetic::BoolWriter,
    tables::{TokenProbabilities, BANDS, EXTRA_BITS, UPDATE_PROBABILITIES, ZIGZAG},
};

/// How much a single bit costs. All costs are multiples of a fraction of a bit.
pub const BIT: u32 = 256;

/// The highest level that can be stored.
pub const MAX_LEVEL: usize = 2047;

/// All levels starting from this one only differ in bits that have a fixed probability.
const LAST_CATEGORY: usize = 67;

/// The kinds of blocks, which all have their own probabilities.
pub const LUMA_WITHOUT_CONSTANT: usize = 0;
pub const CONSTANTS: usize = 1;
pub const CHROMA: usize = 2;
pub const LUMA: usize = 3;

/// How much it costs to write a zero with each of the probabilities.
struct BitCosts([u16; 257]);

impl BitCosts {
    fn new() -> Self {
        Self(std::array::from_fn(|p| {
            let probability = p.max(1) as f32 / 256.0;
            (-probability.log2() * BIT as f32).round() as u16
        }))
    }

    const fn get(&self, bit: bool, probability: u8) -> u32 {
        let probability = probability as usize;
        self.0[if bit { 256 - probability } else { probability }] as u32
    }
}

/// How much every level costs in one context.
pub type LevelCosts = [u16; LAST_CATEGORY + 1];

/// The costs for each kind of block, group of coefficients, and context.
type Table<T> = [[[T; 3]; 8]; 4];

pub struct Costs {
    bits: BitCosts,
    /// These include that there is another coefficient, but only if that has to be stored.
    levels: Box<Table<LevelCosts>>,
    /// The cost for whether there is another coefficient.
    has_next: Table<[u16; 2]>,
    /// The part of a level that does not depend on any probabilities that change.
    fixed: Box<[u16; MAX_LEVEL + 1]>,
}

/// The parts that a level larger than 4 is made up of.
#[inline(always)]
const fn split_level(level: usize) -> (usize, usize) {
    let category = match level {
        ..=18 => 0,
        19..=34 => 1,
        35..=66 => 2,
        _ => 3,
    };
    (category, level - 3 - (8 << category))
}

impl Costs {
    pub fn new(probabilities: &TokenProbabilities) -> Self {
        let bits = BitCosts::new();
        let fixed = std::array::from_fn(|level| {
            let extra = match level {
                0 => return 0,
                1..=4 => 0,
                5 | 6 => bits.get(level == 6, 159),
                7..=10 => bits.get(level >= 9, 165) + bits.get(level % 2 == 0, 145),
                _ => {
                    let (category, rest) = split_level(level);
                    let extra = EXTRA_BITS[category].iter().rev().enumerate();
                    extra
                        .map(|(i, &p)| bits.get(rest >> i & 1 != 0, p))
                        .sum::<u32>()
                }
            };
            (extra + BIT) as u16
        });
        let mut costs = Self {
            bits,
            levels: Box::new([[[[0; LAST_CATEGORY + 1]; 3]; 8]; 4]),
            has_next: [[[[0; 2]; 3]; 8]; 4],
            fixed: Box::new(fixed),
        };
        costs.update(probabilities);
        costs
    }

    pub const fn bit(&self, bit: bool, probability: u8) -> u32 {
        self.bits.get(bit, probability)
    }

    pub fn update(&mut self, probabilities: &TokenProbabilities) {
        for (kind, probabilities) in probabilities.iter().enumerate() {
            for (band, probabilities) in probabilities.iter().enumerate() {
                for (context, p) in probabilities.iter().enumerate() {
                    let bits = &self.bits;
                    let has_next = [false, true].map(|bit| bits.get(bit, p[0]) as u16);
                    self.has_next[kind][band][context] = has_next;
                    let start = if context > 0 { has_next[1] as u32 } else { 0 };

                    let out = &mut self.levels[kind][band][context];
                    out[0] = (start + bits.get(false, p[1])) as u16;
                    let start = start + bits.get(true, p[1]);
                    out[1] = (start + bits.get(false, p[2])) as u16 + self.fixed[1];
                    let start = start + bits.get(true, p[2]);
                    let small = start + bits.get(false, p[3]);
                    let large = start + bits.get(true, p[3]);
                    let small = [
                        small + bits.get(false, p[4]),
                        small + bits.get(true, p[4]) + bits.get(false, p[5]),
                        small + bits.get(true, p[4]) + bits.get(true, p[5]),
                    ];
                    let medium = large + bits.get(false, p[6]);
                    let medium = [false, true].map(|bit| medium + bits.get(bit, p[7]));
                    let large = large + bits.get(true, p[6]);
                    let large = [0, 1, 2, 3].map(|category| {
                        let upper = category >> 1;
                        large + bits.get(upper > 0, p[8]) + bits.get(category & 1 > 0, p[9 + upper])
                    });
                    for (level, out) in out.iter_mut().enumerate().skip(2) {
                        let cost = match level {
                            2..=4 => small[level - 2],
                            5 | 6 => medium[0],
                            7..=10 => medium[1],
                            _ => large[split_level(level).0],
                        };
                        *out = cost as u16 + self.fixed[level];
                    }
                }
            }
        }
    }

    /// Returns the costs of the coefficient at the given position.
    #[inline(always)]
    pub fn levels(&self, kind: usize, position: usize, context: usize) -> &LevelCosts {
        &self.levels[kind][BANDS[position] as usize & 7][context]
    }

    /// Returns the cost of whether there are any coefficients at or after the given position.
    #[inline(always)]
    pub const fn has_next(&self, kind: usize, position: usize, context: usize, value: bool) -> u32 {
        self.has_next[kind][BANDS[position] as usize & 7][context][value as usize] as u32
    }

    #[inline(always)]
    pub fn level(&self, costs: &LevelCosts, level: usize) -> u32 {
        costs.get(level).map_or_else(
            || {
                let extra = self.fixed[level & MAX_LEVEL] - self.fixed[LAST_CATEGORY];
                (costs[LAST_CATEGORY] + extra) as u32
            },
            |&cost| cost as u32,
        )
    }
}

/// Everything that is needed to write coefficients. It takes a lot less space than the coefficients would.
pub struct Tokens {
    /// Bits, along with the location of their probability. If [`Self::IS_FIXED`] is set, it is the
    /// probability itself.
    values: Vec<u16>,
    /// How often the bits that use each probability are not set, and how often they are.
    counts: Box<[[u32; 2]; 4 * 8 * 3 * 11]>,
    writer: BoolWriter,
}

impl Tokens {
    const IS_FIXED: u16 = 1 << 15;

    pub fn new() -> Self {
        Self {
            values: Vec::new(),
            counts: Box::new([[0; 2]; 4 * 8 * 3 * 11]),
            writer: BoolWriter::new(),
        }
    }

    #[inline(always)]
    fn add(&mut self, index: usize, bit: bool) {
        self.counts[index][bit as usize] += 1;
        self.values.push((index << 1) as u16 | bit as u16);
    }

    #[inline(always)]
    fn add_fixed(&mut self, probability: u8, bit: bool) {
        let token = Self::IS_FIXED | (probability as u16) << 1 | bit as u16;
        self.values.push(token);
    }

    /// Adds the levels between two positions, where the last one of them is not zero.
    pub fn add_block(
        &mut self,
        kind: usize,
        context: usize,
        levels: &[i16; 16],
        first: usize,
        end: usize,
    ) {
        let find_start =
            |position: usize, context| ((kind * 8 + BANDS[position] as usize) * 3 + context) * 11;
        let mut p = find_start(first, context);
        self.add(p, end > first);
        if end <= first {
            return;
        }
        for position in first..end {
            let level = levels[ZIGZAG[position] as usize];
            let magnitude = level.unsigned_abs() as usize;
            self.add(p + 1, magnitude > 0);
            if magnitude == 0 {
                p = find_start(position + 1, 0);
                continue;
            }
            self.add(p + 2, magnitude > 1);
            if magnitude > 1 {
                self.add_large(p, magnitude);
            }
            self.add_fixed(128, level < 0);
            if position < 15 {
                p = find_start(position + 1, magnitude.min(2));
                self.add(p, position + 1 < end);
            }
        }
    }

    fn add_large(&mut self, p: usize, level: usize) {
        self.add(p + 3, level > 4);
        if level <= 4 {
            self.add(p + 4, level > 2);
            if level > 2 {
                self.add(p + 5, level > 3);
            }
            return;
        }
        self.add(p + 6, level > 10);
        match level {
            ..=6 => {
                self.add(p + 7, false);
                self.add_fixed(159, level == 6);
            }
            7..=10 => {
                self.add(p + 7, true);
                self.add_fixed(165, level >= 9);
                self.add_fixed(145, level % 2 == 0);
            }
            _ => {
                let (category, rest) = split_level(level);
                let upper = category >> 1;
                self.add(p + 8, upper > 0);
                self.add(p + 9 + upper, category & 1 > 0);
                let extra = EXTRA_BITS[category];
                for (i, &p) in extra.iter().enumerate() {
                    self.add_fixed(p, rest >> (extra.len() - 1 - i) & 1 != 0);
                }
            }
        }
    }

    /// Finds the best probabilities for everything that was added, which are only different from the given
    /// ones if storing them is worth it.
    pub fn find_probabilities(
        &self,
        costs: &Costs,
        defaults: &TokenProbabilities,
    ) -> TokenProbabilities {
        let mut probabilities = *defaults;
        for (((p, &update), [zeros, ones]), &default) in flatten_mut(&mut probabilities)
            .iter_mut()
            .zip(flatten(&UPDATE_PROBABILITIES))
            .zip(*self.counts)
            .zip(flatten(defaults))
        {
            let total = zeros as u64 + ones as u64;
            if total == 0 {
                continue;
            }
            let best = (zeros as u64 * 256 / total).clamp(1, 255) as u8;
            let cost = |p| {
                zeros as u64 * costs.bit(false, p) as u64 + ones as u64 * costs.bit(true, p) as u64
            };
            let saved = cost(default).saturating_sub(cost(best));
            let extra = costs.bit(true, update) + 8 * BIT;
            if saved + costs.bit(false, update) as u64 > extra as u64 {
                *p = best;
            }
        }
        probabilities
    }

    /// Returns how many tokens are kept in memory.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Writes everything that was added so far. This always has to be called with the same probabilities.
    pub fn flush(&mut self, probabilities: &TokenProbabilities) {
        let probabilities = flatten(probabilities);
        for token in self.values.drain(..) {
            let p = if token & Self::IS_FIXED == 0 {
                probabilities[token as usize >> 1]
            } else {
                (token >> 1) as u8
            };
            self.writer.write(token & 1 != 0, p);
        }
    }

    pub fn finish(self) -> Vec<u8> {
        self.writer.finish()
    }
}

/// Writes which probabilities are different from the default ones.
pub fn write_probabilities(
    writer: &mut BoolWriter,
    probabilities: &TokenProbabilities,
    defaults: &TokenProbabilities,
) {
    let updates = flatten(&UPDATE_PROBABILITIES);
    let defaults = flatten(defaults);
    for ((&p, &update), &default) in flatten(probabilities).iter().zip(updates).zip(defaults) {
        writer.write(p != default, update);
        if p != default {
            writer.write_int(p as u32, 8);
        }
    }
}

fn flatten(probabilities: &TokenProbabilities) -> &[u8] {
    probabilities.as_flattened().as_flattened().as_flattened()
}

fn flatten_mut(probabilities: &mut TokenProbabilities) -> &mut [u8] {
    probabilities
        .as_flattened_mut()
        .as_flattened_mut()
        .as_flattened_mut()
}
