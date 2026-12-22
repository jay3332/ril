//! Convolutions of images with kernels.

use super::{apply_to_neighborhood, Filter, Kernel, StaticKernel};
use crate::{pixel::Channels, Image, ImageView};

/// How the alpha channel is treated. This has no effect on pixels that do not have one.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum AlphaMode {
    /// Filter the alpha channel as well. Colors are weighted by their alpha while doing so, as the
    /// color of a transparent pixel is not visible and must not bleed into the ones around it.
    Weighted,
    /// Do not change the alpha channel.
    Preserved,
}

/// Reads the channels of a row of pixels. The edges are repeated `left` times on the left, and for
/// however much of `dest` is remaining on the right.
fn load_row<P: Channels>(source: &[P], left: usize, alpha: AlphaMode, dest: &mut [f32]) {
    let channels = P::CHANNELS;
    let (before, rest) = dest.split_at_mut(left * channels);
    let (row, after) = rest.split_at_mut(source.len() * channels);

    for (dest, pixel) in row.chunks_exact_mut(channels).zip(source) {
        let bytes = pixel.as_bytes();
        for (dest, &byte) in dest.iter_mut().zip(bytes.as_ref()) {
            *dest = f32::from(byte);
        }
        if P::HAS_ALPHA && alpha == AlphaMode::Weighted {
            let (alpha, colors) = dest.split_last_mut().unwrap();
            let factor = *alpha / 255.0;
            for color in colors {
                *color *= factor;
            }
        }
    }

    for pixel in before.chunks_exact_mut(channels) {
        pixel.copy_from_slice(&row[..channels]);
    }
    for pixel in after.chunks_exact_mut(channels) {
        pixel.copy_from_slice(&row[row.len() - channels..]);
    }
}

/// Undoes the weighting of colors by [`load_row`].
pub(super) fn unweight_row<P: Channels>(row: &mut [f32]) {
    if P::HAS_ALPHA {
        for pixel in row.chunks_exact_mut(P::CHANNELS) {
            let (alpha, colors) = pixel.split_last_mut().unwrap();
            *alpha = alpha.clamp(0.0, 255.0);
            let factor = if *alpha > 0.0 { 255.0 / *alpha } else { 0.0 };
            for color in colors {
                *color *= factor;
            }
        }
    }
}

/// Turns channels that were read using [`load_row`] back into pixels. `source` are the pixels before
/// filtering them.
pub(super) fn store_row<P: Channels>(
    row: &mut [f32],
    source: &[P],
    alpha: AlphaMode,
    bias: f32,
    out: &mut Vec<P>,
) {
    if alpha == AlphaMode::Weighted {
        unweight_row::<P>(row);
    }

    out.extend(
        row.chunks_exact(P::CHANNELS)
            .zip(source)
            .map(|(pixel, source)| {
                let mut bytes = [0; 4];
                let bytes = &mut bytes[..P::CHANNELS];
                for (byte, &value) in bytes.iter_mut().zip(pixel) {
                    // Casts from floats are saturating, so this rounds to the nearest valid value
                    *byte = (value + bias + 0.5) as u8;
                }
                if P::HAS_ALPHA {
                    bytes[P::CHANNELS - 1] = match alpha {
                        AlphaMode::Weighted => (pixel[P::CHANNELS - 1] + 0.5) as u8,
                        AlphaMode::Preserved => source.as_bytes().as_ref()[P::CHANNELS - 1],
                    };
                }
                P::from_bytes(bytes)
            }),
    );
}

/// Stores the last few rows that were used, so that they do not have to be loaded multiple times.
///
/// Row `y` is stored in slot `y % capacity`, which means that moving down by a row only replaces a
/// single slot.
struct RowCache {
    rows: Vec<f32>,
    row_len: usize,
    indices: Vec<usize>,
}

impl RowCache {
    fn new(row_len: usize, capacity: usize) -> Self {
        Self {
            rows: vec![0.0; row_len * capacity],
            row_len,
            indices: vec![usize::MAX; capacity],
        }
    }

    /// Makes sure that the given row is stored, using `load` to load it if it is not.
    fn load(&mut self, y: usize, load: impl FnOnce(&mut [f32])) {
        let slot = y % self.indices.len();
        if self.indices[slot] != y {
            self.indices[slot] = y;
            load(&mut self.rows[slot * self.row_len..][..self.row_len]);
        }
    }

    fn get(&self, y: usize) -> &[f32] {
        let slot = y % self.indices.len();
        debug_assert_eq!(self.indices[slot], y, "row was not loaded");
        &self.rows[slot * self.row_len..][..self.row_len]
    }
}

/// A single weight of a kernel.
#[derive(Copy, Clone)]
struct Tap {
    weight: f32,
    row: usize,
    /// How far away the pixel is from the start of the row, in channels.
    offset: usize,
}

/// Returns all weights of a kernel that affect the image.
fn collect_taps(kernel: &impl Kernel, channels: usize) -> Vec<Tap> {
    (0..kernel.height())
        .flat_map(|row| (0..kernel.width()).map(move |column| (row, column)))
        .map(|(row, column)| Tap {
            weight: kernel.weight(row, column),
            row,
            offset: column * channels,
        })
        .filter(|tap| tap.weight != 0.0)
        .collect()
}

/// Calculates the weighted sum of each value in a row.
///
/// Applying each weight to the entire row at once is what allows for this to be vectorized. This
/// applies a few of them at the same time to spend less time on loading and storing the sums.
// `mul_add` is a slow function call on processors that are not guaranteed to have an instruction for it
#[allow(clippy::suboptimal_flops)]
fn apply_taps<'a>(taps: &[Tap], row: impl Fn(usize) -> &'a [f32], sums: &mut [f32]) {
    const GROUP: usize = 4;

    let len = sums.len();
    let source = |tap: Tap| &row(tap.row)[tap.offset..][..len];

    sums.fill(0.0);
    let mut groups = taps.chunks_exact(GROUP);
    for group in &mut groups {
        let weights: [f32; GROUP] = std::array::from_fn(|i| group[i].weight);
        let sources: [&[f32]; GROUP] = std::array::from_fn(|i| source(group[i]));

        for (x, sum) in sums.iter_mut().enumerate() {
            for i in 0..GROUP {
                *sum += sources[i][x] * weights[i];
            }
        }
    }
    for &tap in groups.remainder() {
        for (sum, value) in sums.iter_mut().zip(source(tap)) {
            *sum += value * tap.weight;
        }
    }
}

/// Convolves an image with multiple kernels of the same size. `f` is called on each row, with the
/// index of the row and the result of each of the kernels.
pub(super) fn convolve_rows<P: Channels, K: Kernel, const N: usize>(
    image: ImageView<'_, P>,
    kernels: [&K; N],
    alpha: AlphaMode,
    mut f: impl FnMut(u32, &mut [Vec<f32>; N]),
) {
    let (kernel_width, kernel_height) = (kernels[0].width(), kernels[0].height());
    let (left, up) = (kernel_width / 2, kernel_height / 2);
    let width = image.width() as usize;

    let taps = kernels.map(|kernel| collect_taps(kernel, P::CHANNELS));
    let mut sums: [_; N] = std::array::from_fn(|_| vec![0.0; width * P::CHANNELS]);
    let mut rows = RowCache::new(
        (width + kernel_width - 1) * P::CHANNELS,
        kernel_height.min(image.height() as usize),
    );

    let last = image.height() as usize - 1;
    for y in 0..image.height() {
        // The first and last rows are repeated for everything outside of the image
        let resolve = |row: usize| (y as usize + row).saturating_sub(up).min(last);

        for row in 0..kernel_height {
            let row = resolve(row);
            rows.load(row, |dest| {
                load_row(image.row(row as u32), left, alpha, dest);
            });
        }
        for (taps, sums) in taps.iter().zip(&mut sums) {
            apply_taps(taps, |row| rows.get(resolve(row)), sums);
        }
        f(y, &mut sums);
    }
}

/// Weights which are the same in both directions, along with the values that each one applies to.
///
/// Values with the same weight are added together first, which takes half as many multiplications.
struct SymmetricTaps<'a> {
    center: (f32, &'a [f32]),
    pairs: Vec<(f32, &'a [f32], &'a [f32])>,
}

impl<'a> SymmetricTaps<'a> {
    /// There must be an odd amount of weights. `source` returns the `len` values to multiply with the
    /// weight at the given index.
    fn new(weights: &[f32], len: usize, source: impl Fn(usize) -> &'a [f32]) -> Self {
        let radius = weights.len() / 2;
        let source = |i: usize| &source(i)[..len];
        Self {
            center: (weights[radius], source(radius)),
            pairs: weights[..radius]
                .iter()
                .enumerate()
                .map(|(i, &weight)| (weight, source(i), source(weights.len() - 1 - i)))
                .collect(),
        }
    }

    /// Calculates the weighted sums of the values that start at `x`.
    fn apply(&self, mut x: usize, sums: &mut [f32]) {
        /// Small enough to keep all sums of a block in registers.
        const BLOCK: usize = 32;

        let (center_weight, center) = self.center;
        let mut blocks = sums.chunks_exact_mut(BLOCK);
        for block in &mut blocks {
            let mut totals = [0.0; BLOCK];
            for (total, value) in totals.iter_mut().zip(&center[x..x + BLOCK]) {
                *total = value * center_weight;
            }
            for (weight, left, right) in &self.pairs {
                let (left, right) = (&left[x..x + BLOCK], &right[x..x + BLOCK]);
                for i in 0..BLOCK {
                    totals[i] = multiply_add(left[i] + right[i], *weight, totals[i]);
                }
            }
            block.copy_from_slice(&totals);
            x += BLOCK;
        }
        for (sum, x) in blocks.into_remainder().iter_mut().zip(x..) {
            *sum = center[x] * center_weight;
            for (weight, left, right) in &self.pairs {
                *sum = multiply_add(left[x] + right[x], *weight, *sum);
            }
        }
    }
}

/// Calculates `a * b + c`, using a single instruction if there is one. [`f32::mul_add`] is a slow
/// function call otherwise.
#[allow(clippy::suboptimal_flops)]
#[inline]
fn multiply_add(a: f32, b: f32, c: f32) -> f32 {
    if cfg!(any(target_arch = "aarch64", target_feature = "fma")) {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

/// Convolves each axis of an image with the same weights, one after the other. This is the same as
/// convolving it with a kernel of `weights.len()` rows and columns, but a lot less work.
///
/// There must be an odd amount of weights, which have to be the same in both directions.
/// Colors are weighted by their alpha.
pub(super) fn convolve_axes<P: Channels>(
    image: ImageView<'_, P>,
    weights: &[f32],
    mut f: impl FnMut(u32, &mut [f32]),
) {
    let radius = weights.len() / 2;
    let (width, height) = (image.width() as usize, image.height() as usize);

    // Many rows are needed for each one, which would be loaded from slower caches every time. Instead, this
    // finishes narrow strips of a few rows at a time so that everything stays in the fastest one.
    #[allow(clippy::items_after_statements)]
    const ROWS: usize = 32;
    #[allow(clippy::items_after_statements)]
    const STRIP: usize = 256;

    let len = width * P::CHANNELS;
    let mut source = vec![0.0; (width + weights.len() - 1) * P::CHANNELS];
    let mut sums = vec![0.0; len * ROWS.min(height)];
    // Rows that were already convolved horizontally
    let mut rows = RowCache::new(len, (weights.len() + ROWS - 1).min(height));

    for start in (0..height).step_by(ROWS) {
        let batch = start..(start + ROWS).min(height);
        // The first and last rows are repeated for everything outside of the image
        let resolve = |row: usize| row.saturating_sub(radius).min(height - 1);

        for row in resolve(batch.start)..=resolve(batch.end - 1 + weights.len() - 1) {
            rows.load(row, |dest| {
                let pixels = image.row(row as u32);
                load_row(pixels, radius, AlphaMode::Weighted, &mut source);
                SymmetricTaps::new(weights, len, |i| &source[i * P::CHANNELS..]).apply(0, dest);
            });
        }

        let taps = batch
            .clone()
            .map(|y| SymmetricTaps::new(weights, len, |i| rows.get(resolve(y + i))))
            .collect::<Vec<_>>();
        for x in (0..len).step_by(STRIP) {
            for (taps, sums) in taps.iter().zip(sums.chunks_exact_mut(len)) {
                taps.apply(x, &mut sums[x..(x + STRIP).min(len)]);
            }
        }
        for (y, sums) in batch.zip(sums.chunks_exact_mut(len)) {
            f(y as u32, sums);
        }
    }
}

/// A filter that performs a convolution between a [`Kernel`] and the image.
///
/// This is a gateway to effects such as blurring, sharpening, and edge detection, where each output
/// pixel is a function of the input pixel and its neighbors.
///
/// The kernel is a matrix of weights that defines how much each neighboring pixel contributes to the
/// output pixel. The center of the kernel corresponds to the pixel being processed, and the
/// surrounding weights to its neighbors. The center is rounded down to the right and bottom if there
/// is an even amount of weights. Pixels outside of the image are treated as if they are the same as
/// the closest pixel in the image.
///
/// This can be applied to images with [`Luma`], [`Rgb`], and [`Rgba`] pixels. Convert images with
/// other types of pixels first, for example using [`Image::flatten_palette`] for paletted images.
///
/// # Orientation
/// The top-left weight applies to the neighbor on the top left. This is what image processing
/// software usually does, but strictly speaking a convolution would rotate the kernel by 180 degrees
/// first. There is no difference if the kernel is symmetric.
///
/// # Transparency
/// The alpha channel of [`Rgba`] images is convolved as well by default, and the color of each pixel
/// is weighted by its alpha. This is what you want for blurs. For kernels where the sum of the
/// weights is not `1`, for example ones that detect edges, use [`Self::with_preserved_alpha`]
/// instead or the resulting image could end up being transparent.
///
/// # Example
/// ```no_run
/// # use ril::prelude::*;
/// # fn main() -> ril::Result<()> {
/// // Since this is a constant, there is no cost to creating the kernel
/// const RIGHT_EDGES: Convolution<StaticKernel<3, 1>> =
///     Convolution::new(StaticKernel::new([[0.0, 1.0, -1.0]]));
///
/// Image::<Rgb>::open("sample.png")?
///     .filtered(&RIGHT_EDGES)
///     .save_inferred("edges.png")?;
/// # Ok(())
/// # }
/// ```
///
/// [`Luma`]: crate::Luma
/// [`Rgb`]: crate::Rgb
/// [`Rgba`]: crate::Rgba
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Convolution<K> {
    kernel: K,
    bias: f32,
    alpha: AlphaMode,
}

impl<K: Kernel> Convolution<K> {
    /// Creates a new convolution with the given kernel.
    #[must_use]
    pub const fn new(kernel: K) -> Self {
        Self {
            kernel,
            bias: 0.0,
            alpha: AlphaMode::Weighted,
        }
    }

    /// Adds the given value to every channel of the result, except for alpha. Channels range from `0`
    /// to `255`.
    ///
    /// This is useful for kernels which can result in negative values, as those would be cut off
    /// otherwise.
    #[must_use]
    pub const fn with_bias(mut self, bias: f32) -> Self {
        self.bias = bias;
        self
    }

    /// Only convolves the colors of the image, and keeps its alpha channel as it is.
    #[must_use]
    pub const fn with_preserved_alpha(mut self) -> Self {
        self.alpha = AlphaMode::Preserved;
        self
    }

    /// Returns the kernel of this convolution.
    #[must_use]
    pub const fn kernel(&self) -> &K {
        &self.kernel
    }
}

impl Convolution<StaticKernel<3, 3>> {
    /// Creates a filter which sharpens an image. An amount of `0` does not change the image, and `1`
    /// is the usual amount.
    ///
    /// # See Also
    /// * [`UnsharpMask`][super::UnsharpMask] for sharpening larger details
    #[must_use]
    pub const fn sharpen(amount: f32) -> Self {
        Self::new(StaticKernel::sharpen(amount)).with_preserved_alpha()
    }

    /// Creates a filter which only keeps the edges of an image. Everything else becomes black.
    ///
    /// # See Also
    /// * [`Sobel`][super::Sobel] for a filter that is less sensitive to noise
    #[must_use]
    pub const fn edges() -> Self {
        Self::new(StaticKernel::EDGES).with_preserved_alpha()
    }

    /// Creates a filter which makes an image look like it is raised from its surface.
    #[must_use]
    pub const fn emboss() -> Self {
        Self::new(StaticKernel::EMBOSS).with_preserved_alpha()
    }
}

impl<P: Channels, K: Kernel> Filter<P> for Convolution<K> {
    type Output = P;

    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output {
        let (width, height) = (self.kernel.width() as u32, self.kernel.height() as u32);
        let (left, up) = (width / 2, height / 2);
        let reach = (left, up, width - 1 - left, height - 1 - up);
        apply_to_neighborhood(self, image, (x, y), reach)
    }

    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        let mut data = Vec::with_capacity(image.width() as usize * image.height() as usize);
        convolve_rows(image, [&self.kernel], self.alpha, |y, [sums]| {
            store_row(sums, image.row(y), self.alpha, self.bias, &mut data);
        });
        image.with_data(data)
    }
}

/// Finds the edges of an image using the Sobel operator. The larger the difference between
/// neighboring pixels is, the brighter the resulting pixel is.
///
/// Edges are detected separately for each channel, except for alpha which is not changed. Convert
/// the image to [`Luma`] first if you want a grayscale result.
///
/// # Example
/// ```no_run
/// # use ril::prelude::*;
/// # fn main() -> ril::Result<()> {
/// Image::<Rgb>::open("sample.png")?
///     .convert::<Luma>()
///     .filtered(&Sobel)
///     .save_inferred("edges.png")?;
/// # Ok(())
/// # }
/// ```
///
/// # See Also
/// * [`StaticKernel::SOBEL_X`] and [`StaticKernel::SOBEL_Y`] for only finding edges in a single
///   direction
///
/// [`Luma`]: crate::Luma
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Sobel;

impl<P: Channels> Filter<P> for Sobel {
    type Output = P;

    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output {
        apply_to_neighborhood(self, image, (x, y), (1, 1, 1, 1))
    }

    #[allow(clippy::suboptimal_flops, clippy::imprecise_flops)] // `hypot` is far slower than this
    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        let kernels = [&StaticKernel::SOBEL_X, &StaticKernel::SOBEL_Y];
        let alpha = AlphaMode::Preserved;

        let mut data = Vec::with_capacity(image.width() as usize * image.height() as usize);
        convolve_rows(image, kernels, alpha, |y, [horizontal, vertical]| {
            for (x, y) in horizontal.iter_mut().zip(vertical) {
                *x = (*x * *x + *y * *y).sqrt();
            }
            store_row(horizontal, image.row(y), alpha, 0.0, &mut data);
        });
        image.with_data(data)
    }
}
