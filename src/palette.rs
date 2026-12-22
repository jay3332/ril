//! Palette resolution policies and reverse color lookup.
//!
//! A paletted image stores a buffer of one-byte indices alongside a palette of true colors. The
//! index buffer alone is meaningless, so anything that needs an actual color has to consult both
//! halves. This module holds the pieces that do that:
//!
//! * [`Resolved`] is a short-lived pairing of an index with the palette it indexes into. It is
//!   produced on demand and never stored, so a paletted pixel still costs exactly one byte.
//! * [`PaletteMap`] is the reverse direction: a color-to-index lookup built once per operation
//!   rather than rescanning the palette for every pixel.
//! * [`PaletteResolver`] decides what happens when a color simply is not in the palette.

use crate::{Error, Result, TrueColor};
use std::{
    collections::HashMap,
    fmt::{self, Debug, Formatter},
    ops::Deref,
};

/// The largest palette an 8-bit paletted image can address.
pub const MAX_PALETTE_LEN: usize = 256;

/// Number of cells in the RGB555 lookup cube.
const CUBE_LEN: usize = 1 << 15;

/// Sentinel marking a cube cell that has not been computed yet.
const UNRESOLVED: u16 = u16::MAX;

/// Describes what should happen when an operation needs a color that is not already in an image's
/// palette.
///
/// Operations that can only ever reuse existing colors — inverting, brightening, hue rotation —
/// never consult a resolver, because they rewrite the palette itself and leave the index buffer
/// alone. Operations that can introduce new colors — drawing, compositing, resizing, blurring —
/// do, since a new color has to be mapped back down to a single byte somehow.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PaletteResolver {
    /// Fail with [`Error::ColorNotInPalette`] if the color is not already in the palette.
    ///
    /// Use this when the palette is fixed and a color outside it indicates a bug.
    Strict,
    /// Substitute the closest color already in the palette.
    ///
    /// This never mutates the palette. It fails only against an empty palette, which has nothing
    /// to snap to. This is the default.
    #[default]
    Nearest,
    /// Append the color to the palette, falling back to [`Self::Nearest`] once the palette is full
    /// at [`MAX_PALETTE_LEN`] colors.
    ///
    /// This preserves fidelity for longer than [`Self::Nearest`], at the cost of mutating the
    /// palette — which means an image that shared its palette with others no longer will.
    Grow,
}

/// A borrowed view of a paletted pixel, pairing its index with the palette that index refers to.
///
/// This is produced on demand by iterators such as [`Image::resolved_pixels`], and gives the same
/// convenience as a pixel that carried its own palette reference without the per-pixel cost of
/// actually storing one.
///
/// [`Image::resolved_pixels`]: crate::Image::resolved_pixels
///
/// # Example
/// ```
/// # use ril::prelude::*;
/// # fn main() -> ril::Result<()> {
/// let image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
///     2,
///     vec![Rgb::white(), Rgb::black()],
///     &[0, 1, 1, 0],
/// );
///
/// let first = image.resolved_pixels().next().unwrap();
/// assert_eq!(first.index(), 0);
/// assert_eq!(first.color(), Rgb::white());
/// // `Resolved` derefs to the color it resolves to:
/// assert_eq!(first.r, 255);
/// # Ok(())
/// # }
/// ```
#[derive(Copy, Clone)]
pub struct Resolved<'p, C: TrueColor> {
    index: u8,
    palette: &'p [C],
}

impl<'p, C: TrueColor> Resolved<'p, C> {
    /// Creates a new resolved view of the given index into the given palette.
    #[must_use]
    pub const fn new(index: u8, palette: &'p [C]) -> Self {
        Self { index, palette }
    }

    /// Returns the raw palette index this view was created from.
    #[must_use]
    pub const fn index(&self) -> u8 {
        self.index
    }

    /// Returns the palette this view resolves against.
    #[must_use]
    pub const fn palette(&self) -> &'p [C] {
        self.palette
    }

    /// Resolves and returns the color this view points at.
    ///
    /// # Panics
    /// * The index is out of bounds of the palette.
    #[must_use]
    pub fn color(&self) -> C {
        self.get().expect("invalid palette index")
    }

    /// Resolves the color this view points at, returning `None` if the index is out of bounds of
    /// the palette.
    #[must_use]
    pub fn get(&self) -> Option<C> {
        self.palette.get(self.index as usize).copied()
    }
}

impl<C: TrueColor> Deref for Resolved<'_, C> {
    type Target = C;

    /// # Panics
    /// * The index is out of bounds of the palette.
    fn deref(&self) -> &Self::Target {
        self.palette
            .get(self.index as usize)
            .expect("invalid palette index")
    }
}

impl<C: TrueColor> Debug for Resolved<'_, C> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resolved")
            .field("index", &self.index)
            .field("color", &self.get())
            .finish()
    }
}

/// Compares the resolved colors, not the indices: two views of equal colors in different palettes
/// are equal.
impl<C: TrueColor> PartialEq for Resolved<'_, C> {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl<C: TrueColor> Eq for Resolved<'_, C> {}

/// A reverse lookup from colors back to palette indices.
///
/// Resolving a color against a palette naively means scanning the palette for every pixel — an
/// average of 128 comparisons per pixel for a full palette. Building this map once per operation
/// instead turns that into a hash hit for colors already in the palette and an amortized `O(1)`
/// cube lookup for colors that are not.
///
/// The map owns its palette, since [`PaletteResolver::Grow`] may extend it. Call
/// [`Self::into_palette`] to recover it.
///
/// # Example
/// ```
/// # use ril::prelude::*;
/// # use ril::palette::{PaletteMap, PaletteResolver};
/// # fn main() -> ril::Result<()> {
/// let mut map = PaletteMap::new(&[Rgb::white(), Rgb::black()]);
///
/// assert_eq!(map.resolve(Rgb::black(), PaletteResolver::Nearest)?, 1);
/// // Not in the palette, so it snaps to the closest entry that is:
/// assert_eq!(map.resolve(Rgb::new(250, 250, 250), PaletteResolver::Nearest)?, 0);
/// # Ok(())
/// # }
/// ```
pub struct PaletteMap<C: TrueColor> {
    palette: Vec<C>,
    original_len: usize,
    exact: HashMap<(u8, u8, u8, u8), u8>,
    /// Lazily filled RGB555 cube. Only consulted when every palette entry shares one alpha value,
    /// since the cube key discards alpha.
    cube: Vec<u16>,
    /// Fallback cache used in place of the cube when the palette mixes alpha values.
    cache: HashMap<(u8, u8, u8, u8), u8>,
    alpha_uniform: bool,
}

impl<C: TrueColor> PaletteMap<C> {
    /// Builds a lookup map over the given palette.
    ///
    /// Entries past [`MAX_PALETTE_LEN`] are ignored, as an 8-bit index cannot address them. If the
    /// palette contains duplicate colors, the lowest index wins.
    #[must_use]
    pub fn new(palette: &[C]) -> Self {
        let palette = palette[..palette.len().min(MAX_PALETTE_LEN)].to_vec();

        let mut exact = HashMap::with_capacity(palette.len());
        for (index, color) in palette.iter().enumerate() {
            exact.entry(color.as_rgba_tuple()).or_insert(index as u8);
        }

        let first_alpha = palette.first().map(|c| c.as_rgba_tuple().3);
        let alpha_uniform = palette
            .iter()
            .all(|c| Some(c.as_rgba_tuple().3) == first_alpha);

        Self {
            original_len: palette.len(),
            palette,
            exact,
            cube: Vec::new(),
            cache: HashMap::new(),
            alpha_uniform,
        }
    }

    /// Returns the palette this map resolves against.
    #[must_use]
    pub fn palette(&self) -> &[C] {
        &self.palette
    }

    /// Consumes the map and returns its palette, including any colors added by
    /// [`PaletteResolver::Grow`].
    #[must_use]
    pub fn into_palette(self) -> Vec<C> {
        self.palette
    }

    /// Returns the number of colors currently in the palette.
    #[must_use]
    pub fn len(&self) -> usize {
        self.palette.len()
    }

    /// Returns whether the palette is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.palette.is_empty()
    }

    /// Returns whether [`PaletteResolver::Grow`] has added any color to the palette.
    ///
    /// Callers use this to avoid replacing an untouched palette, which would break sharing with
    /// other images for no reason.
    #[must_use]
    pub fn has_grown(&self) -> bool {
        self.palette.len() > self.original_len
    }

    /// Resolves a color to a palette index, applying `resolver` if the color is not already in the
    /// palette.
    ///
    /// # Errors
    /// * [`Error::ColorNotInPalette`]: the color is not in the palette and `resolver` cannot supply
    ///   one. That is [`PaletteResolver::Strict`], or any resolver against an empty palette, which
    ///   has nothing to snap to.
    pub fn resolve(&mut self, color: C, resolver: PaletteResolver) -> Result<u8> {
        let key = color.as_rgba_tuple();
        if let Some(&index) = self.exact.get(&key) {
            return Ok(index);
        }

        if resolver == PaletteResolver::Grow && self.palette.len() < MAX_PALETTE_LEN {
            let index = self.palette.len() as u8;
            self.palette.push(color);
            self.exact.insert(key, index);
            self.alpha_uniform =
                index == 0 || (self.alpha_uniform && key.3 == self.palette[0].as_rgba_tuple().3);
            // Adding a color can make previously computed nearest matches wrong.
            self.cube.clear();
            self.cache.clear();
            return Ok(index);
        }

        if resolver == PaletteResolver::Strict || self.palette.is_empty() {
            return Err(Error::ColorNotInPalette);
        }
        Ok(self.nearest(key))
    }

    fn nearest(&mut self, key: (u8, u8, u8, u8)) -> u8 {
        if !self.alpha_uniform {
            if let Some(&index) = self.cache.get(&key) {
                return index;
            }
            let index = self.scan(key);
            self.cache.insert(key, index);
            return index;
        }

        if self.cube.is_empty() {
            self.cube = vec![UNRESOLVED; CUBE_LEN];
        }

        let cell = rgb555(key);
        if self.cube[cell] != UNRESOLVED {
            return self.cube[cell] as u8;
        }

        let index = self.scan(key);
        self.cube[cell] = u16::from(index);
        index
    }

    fn scan(&self, key: (u8, u8, u8, u8)) -> u8 {
        self.palette
            .iter()
            .enumerate()
            .min_by_key(|(_, color)| distance(color.as_rgba_tuple(), key))
            .map_or(0, |(index, _)| index as u8)
    }
}

impl<C: TrueColor> Debug for PaletteMap<C> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaletteMap")
            .field("palette", &self.palette)
            .finish_non_exhaustive()
    }
}

/// Packs a color into an RGB555 cube cell, discarding the low 3 bits of each channel.
const fn rgb555((r, g, b, _): (u8, u8, u8, u8)) -> usize {
    ((r as usize >> 3) << 10) | ((g as usize >> 3) << 5) | (b as usize >> 3)
}

/// Weighted squared distance between two colors.
///
/// The RGB weights approximate the eye's relative sensitivity to each channel. Alpha is weighted
/// well above all of them so that a transparent color never snaps to an opaque one while the
/// palette still holds a transparent entry.
fn distance(a: (u8, u8, u8, u8), b: (u8, u8, u8, u8)) -> u32 {
    let squared = |x: u8, y: u8| {
        let delta = i32::from(x) - i32::from(y);
        (delta * delta) as u32
    };

    2 * squared(a.0, b.0) + 4 * squared(a.1, b.1) + 3 * squared(a.2, b.2) + 16 * squared(a.3, b.3)
}

#[cfg(test)]
mod tests {
    use super::{PaletteMap, PaletteResolver, Resolved, MAX_PALETTE_LEN};
    use crate::{Error, Rgb, Rgba};

    #[test]
    fn test_exact_match_wins() {
        let mut map = PaletteMap::new(&[Rgb::white(), Rgb::black(), Rgb::new(1, 1, 1)]);

        assert_eq!(
            map.resolve(Rgb::black(), PaletteResolver::Nearest).unwrap(),
            1
        );
        assert_eq!(
            map.resolve(Rgb::new(1, 1, 1), PaletteResolver::Nearest)
                .unwrap(),
            2
        );
    }

    #[test]
    fn test_nearest_snaps_to_closest() {
        let mut map = PaletteMap::new(&[Rgb::white(), Rgb::black()]);

        assert_eq!(
            map.resolve(Rgb::new(250, 250, 250), PaletteResolver::Nearest)
                .unwrap(),
            0
        );
        assert_eq!(
            map.resolve(Rgb::new(4, 4, 4), PaletteResolver::Nearest)
                .unwrap(),
            1
        );
        // Second lookup of the same color takes the cached path.
        assert_eq!(
            map.resolve(Rgb::new(4, 4, 4), PaletteResolver::Nearest)
                .unwrap(),
            1
        );
        assert_eq!(map.len(), 2, "nearest must not mutate the palette");
    }

    #[test]
    fn test_strict_rejects_unknown_color() {
        let mut map = PaletteMap::new(&[Rgb::white()]);

        assert!(matches!(
            map.resolve(Rgb::black(), PaletteResolver::Strict),
            Err(Error::ColorNotInPalette)
        ));
    }

    #[test]
    fn test_grow_appends_then_falls_back() {
        let mut map = PaletteMap::new(&[Rgb::white()]);

        assert_eq!(map.resolve(Rgb::black(), PaletteResolver::Grow).unwrap(), 1);
        assert_eq!(map.len(), 2);
        // Already present now, so it does not grow again.
        assert_eq!(map.resolve(Rgb::black(), PaletteResolver::Grow).unwrap(), 1);
        assert_eq!(map.len(), 2);

        let full = (0..MAX_PALETTE_LEN)
            .map(|i| Rgb::new(i as u8, 0, 0))
            .collect::<Vec<_>>();
        let mut map = PaletteMap::new(&full);
        assert_eq!(map.len(), MAX_PALETTE_LEN);
        assert_eq!(
            map.resolve(Rgb::new(0, 255, 0), PaletteResolver::Grow)
                .unwrap(),
            0
        );
        assert_eq!(map.len(), MAX_PALETTE_LEN, "palette must not exceed 256");
    }

    #[test]
    fn test_alpha_dominates_nearest() {
        // A transparent color must not snap to an opaque near-match in RGB space.
        let mut map = PaletteMap::new(&[Rgba::new(0, 0, 0, 0), Rgba::new(1, 1, 1, 255)]);

        assert_eq!(
            map.resolve(Rgba::new(2, 2, 2, 0), PaletteResolver::Nearest)
                .unwrap(),
            0
        );
    }

    #[test]
    fn test_resolved_view() {
        let palette = [Rgb::white(), Rgb::black()];
        let resolved = Resolved::new(1, &palette);

        assert_eq!(resolved.index(), 1);
        assert_eq!(resolved.color(), Rgb::black());
        assert_eq!(resolved.g, 0);
        assert_eq!(Resolved::new(9, &palette).get(), None);
    }
}
