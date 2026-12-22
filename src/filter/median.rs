//! Median filter.

use super::{apply_to_neighborhood, Filter};
use crate::{pixel::Channels, Image, ImageView};

/// Replaces each pixel with the median of all pixels in a square around it, for each channel.
///
/// This removes noise from an image, such as single pixels that are much brighter or darker than the
/// ones around them. As opposed to a blur, it does so without blurring edges.
///
/// Colors are weighted by their alpha, so transparent pixels do not affect the color of others.
///
/// # Example
/// ```
/// # use ril::prelude::*;
/// let mut image = Image::new(8, 8, Luma::new(50));
/// // This pixel does not belong here
/// image.set_pixel(3, 3, Luma::new(255));
///
/// let filtered = image.filtered(&Median::new(1));
/// assert_eq!(filtered.pixel(3, 3), &Luma::new(50));
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Median {
    radius: u32,
}

/// Counts how often each value occurs, while keeping track of their median.
struct Histogram {
    counts: [u32; 256],
    total: u32,
    median: usize,
    /// The amount of values that are smaller than `median`.
    below: u32,
}

impl Histogram {
    const fn new() -> Self {
        Self {
            counts: [0; 256],
            total: 0,
            median: 0,
            below: 0,
        }
    }

    const fn add(&mut self, value: u8, count: u32) {
        self.counts[value as usize] += count;
        self.total += count;
        if (value as usize) < self.median {
            self.below += count;
        }
    }

    const fn remove(&mut self, value: u8, count: u32) {
        self.counts[value as usize] -= count;
        self.total -= count;
        if (value as usize) < self.median {
            self.below -= count;
        }
    }

    /// Returns the smallest value for which at least half of all values are not larger than it.
    ///
    /// This starts at the previous median, which is usually close as only a few values change.
    const fn median(&mut self) -> u8 {
        while self.median > 0 && self.below * 2 >= self.total {
            self.median -= 1;
            self.below -= self.counts[self.median];
        }
        while (self.below + self.counts[self.median]) * 2 < self.total {
            self.below += self.counts[self.median];
            self.median += 1;
        }
        self.median as u8
    }
}

/// Returns the median of nine values, by only sorting them as much as needed.
#[inline]
fn median_of_9(mut v: [u8; 9]) -> u8 {
    // From "Implementing median filters in XC4000E FPGAs" by J. L. Smith. There are no branches in
    // this, so many of these can be calculated at once.
    const SWAPS: [(usize, usize); 19] = [
        (1, 2),
        (4, 5),
        (7, 8),
        (0, 1),
        (3, 4),
        (6, 7),
        (1, 2),
        (4, 5),
        (7, 8),
        (0, 3),
        (5, 8),
        (4, 7),
        (3, 6),
        (1, 4),
        (2, 5),
        (4, 7),
        (4, 2),
        (6, 4),
        (4, 2),
    ];
    for (a, b) in SWAPS {
        (v[a], v[b]) = (v[a].min(v[b]), v[a].max(v[b]));
    }
    v[4]
}

/// Applies a median filter with a radius of 1 to an image without an alpha channel.
fn apply_3x3<P: Channels>(image: ImageView<'_, P>) -> Vec<P> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let row_len = width * P::CHANNELS;

    // Each row has an additional pixel on both sides
    let load = |y: usize, dest: &mut Vec<u8>| {
        let row = image.row(y as u32);
        dest.clear();
        for pixel in row[..1].iter().chain(row).chain(&row[width - 1..]) {
            dest.extend_from_slice(pixel.as_bytes().as_ref());
        }
    };
    let mut rows: [Vec<u8>; 3] = std::array::from_fn(|_| Vec::new());
    load(0, &mut rows[0]);
    load(0, &mut rows[1]);

    let mut medians = vec![0; row_len];
    let mut data = Vec::with_capacity(width * height);
    for y in 0..height {
        load((y + 1).min(height - 1), &mut rows[2]);

        let sources: [&[u8]; 9] =
            std::array::from_fn(|i| &rows[i / 3][i % 3 * P::CHANNELS..][..row_len]);
        for (x, median) in medians.iter_mut().enumerate() {
            *median = median_of_9(sources.map(|source| source[x]));
        }
        data.extend(medians.chunks_exact(P::CHANNELS).map(P::from_bytes));
        rows.rotate_left(1);
    }
    data
}

/// Adds or removes all pixels of a column. `rows` are the rows of the window and how often to count
/// each of them, and `repeats` is how often to count the column.
#[inline]
fn update_column<P: Channels>(
    histograms: &mut [Histogram],
    rows: &[(&[P], u32)],
    x: usize,
    repeats: u32,
    update: impl Fn(&mut Histogram, u8, u32),
) {
    for (row, count) in rows {
        let bytes = row[x].as_bytes();
        let bytes = bytes.as_ref();
        let count = count * repeats;
        // Colors are weighted by their alpha, but the alpha channel is not
        let weight = if P::HAS_ALPHA {
            count * u32::from(bytes[P::CHANNELS - 1])
        } else {
            count
        };
        for (channel, (histogram, &byte)) in histograms.iter_mut().zip(bytes).enumerate() {
            let is_alpha = P::HAS_ALPHA && channel == P::CHANNELS - 1;
            update(histogram, byte, if is_alpha { count } else { weight });
        }
    }
}

impl Median {
    /// The largest possible radius.
    pub const MAX_RADIUS: u32 = 1000;

    /// Creates a new median filter. Each side of the square is `radius * 2 + 1` pixels long, so a
    /// radius of `0` does not change the image.
    ///
    /// # Panics
    /// * `radius` is larger than [`Self::MAX_RADIUS`].
    #[must_use]
    pub const fn new(radius: u32) -> Self {
        assert!(radius <= Self::MAX_RADIUS, "radius is too large");
        Self { radius }
    }

    /// Returns all unique positions that are up to `radius` away from `center`, along with how often
    /// they occur. Positions outside of the image are replaced by the closest one that is not.
    fn window(self, center: usize, last: usize) -> impl Iterator<Item = (usize, u32)> {
        let radius = self.radius as usize;
        let (start, end) = (center.saturating_sub(radius), (center + radius).min(last));
        (start..=end).map(move |i| {
            let before = if i == 0 {
                radius.saturating_sub(center)
            } else {
                0
            };
            let after = if i == last {
                (center + radius).saturating_sub(last)
            } else {
                0
            };
            (i, (1 + before + after) as u32)
        })
    }
}

impl<P: Channels> Filter<P> for Median {
    type Output = P;

    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output {
        let radius = self.radius;
        apply_to_neighborhood(self, image, (x, y), (radius, radius, radius, radius))
    }

    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        if self.radius == 1 && !P::HAS_ALPHA {
            return image.with_data(apply_3x3(image));
        }

        let (last_x, last_y) = (image.width() as usize - 1, image.height() as usize - 1);
        let radius = self.radius as usize;
        let mut data = Vec::with_capacity((last_x + 1) * (last_y + 1));
        let mut rows = Vec::with_capacity(radius * 2 + 1);

        for y in 0..=last_y {
            rows.clear();
            rows.extend(
                self.window(y, last_y)
                    .map(|(y, count)| (image.row(y as u32), count)),
            );

            let mut histograms: [_; 4] = std::array::from_fn(|_| Histogram::new());
            let histograms = &mut histograms[..P::CHANNELS];
            for (x, repeats) in self.window(0, last_x) {
                update_column(histograms, &rows, x, repeats, Histogram::add);
            }

            for x in 0..=last_x {
                let mut bytes = [0; 4];
                for (byte, histogram) in bytes.iter_mut().zip(&mut *histograms) {
                    *byte = histogram.median();
                }
                data.push(P::from_bytes(&bytes[..P::CHANNELS]));

                // Move the window to the right, there is nothing to update if both are the same
                let (removed, added) = (x.saturating_sub(radius), (x + radius + 1).min(last_x));
                if removed != added {
                    update_column(histograms, &rows, added, 1, Histogram::add);
                    update_column(histograms, &rows, removed, 1, Histogram::remove);
                }
            }
        }
        image.with_data(data)
    }
}
