//! Implements the font/text rasterizing and layout interface.

#![allow(clippy::cast_precision_loss, clippy::too_many_arguments)]

use crate::{Draw, Error::FontError, ImageViewMut, OverlayMode, Pixel};

use fontdue::{
    layout::{
        CoordinateSystem, GlyphPosition, GlyphRasterConfig, Layout, LayoutSettings, TextStyle,
    },
    FontSettings, Metrics,
};
use std::{collections::HashMap, fs::File, io::Read, path::Path};

/// Represents a single font along with its alternatives used to render text.
/// Currently, this supports TrueType and OpenType fonts.
#[allow(clippy::doc_markdown)]
#[derive(Clone)]
pub struct Font {
    inner: fontdue::Font,
    settings: FontSettings,
}

impl Font {
    /// Opens the font from the given path.
    ///
    /// The optimal size is not the fixed size of the font - rather it is the size to optimize
    /// rasterizing the font for.
    ///
    /// Lower sizes will look worse but perform faster, while higher sizes will
    /// look better but perform slower. It is best to set this to the size that will likely be
    /// the most used.
    ///
    /// # Errors
    /// * Failed to load the font.
    pub fn open<P: AsRef<Path>>(path: P, optimal_size: f32) -> crate::Result<Self> {
        Self::from_read(File::open(path)?, optimal_size)
    }

    /// Loads the font from the given byte slice. Useful for the `include_bytes!` macro.
    ///
    /// The optimal size is not the fixed size of the font - rather it is the size to optimize
    /// rasterizing the font for.
    ///
    /// Lower sizes will look worse but perform faster, while higher sizes will
    /// look better but perform slower. It is best to set this to the size that will likely be
    /// the most used.
    ///
    /// # Errors
    /// * Failed to load the font.
    pub fn from_bytes(bytes: &[u8], optimal_size: f32) -> crate::Result<Self> {
        let settings = FontSettings {
            scale: optimal_size,
            collection_index: 0,
        };
        let inner = fontdue::Font::from_bytes(bytes, settings).map_err(FontError)?;

        Ok(Self { inner, settings })
    }

    /// Loads the font from the given byte reader. See [`from_bytes`][Self::from_bytes] if you
    /// already have a byte slice - that is much more performant.
    ///
    /// The optimal size is not the fixed size of the font - rather it is the size to optimize
    /// rasterizing the font for.
    ///
    /// Lower sizes will look worse but perform faster, while higher sizes will
    /// look better but perform slower. It is best to set this to the size that will likely be
    /// the most used.
    ///
    /// # Errors
    /// * Failed to load the font.
    pub fn from_read<R: Read>(mut buffer: R, optimal_size: f32) -> crate::Result<Self> {
        let settings = FontSettings {
            scale: optimal_size,
            collection_index: 0,
        };
        let mut out = Vec::new();
        buffer.read_to_end(&mut out)?;

        let inner = fontdue::Font::from_bytes(out, settings).map_err(FontError)?;

        Ok(Self { inner, settings })
    }

    /// Returns a reference the [`fontdue::Font`] object associated with the font.
    /// It contains technical information about the font.
    #[must_use]
    pub const fn inner(&self) -> &fontdue::Font {
        &self.inner
    }

    /// Consumes this font and returns the [`fontdue::Font`] object associated with the font.
    /// It contains technical information about the font.
    #[must_use]
    #[allow(clippy::missing_const_for_fn)] // no destructors
    pub fn into_inner(self) -> fontdue::Font {
        self.inner
    }

    /// Returns the optimal size, in pixels, of this font.
    ///
    /// The optimal size is not the fixed size of the font - rather it is the size to optimize
    /// rasterizing the font for.
    ///
    /// Lower sizes will look worse but perform faster, while higher sizes will
    /// look better but perform slower. It is best to set this to the size that will likely be
    /// the most used.
    #[must_use]
    pub const fn optimal_size(&self) -> f32 {
        self.settings.scale
    }
}

/// Determines how text should be wrapped.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum WrapStyle {
    /// Do not wrap the text.
    None,
    /// Keep words together and do not break in the middle of words. This is usually what is
    /// desired. Breaks to a newline at the nearest word boundary.
    ///
    /// This is the default behavior.
    #[default]
    Word,
    /// Keep as many characters per line as possible, and allow breaks in the middle of words.
    /// Breaks to a newline at the nearest character.
    Character,
}

/// Represents a text segment that can be drawn.
///
/// See [`TextLayout`] for a more robust implementation that supports rendering text with multiple
/// styles. This type is for more simple and lightweight usages.
///
/// Additionally, accessing metrics such as the width and height of the text cannot be done here,
/// but can be done in [`TextLayout`] since it keeps a running copy of the layout.
/// Use [`TextLayout`] if you will be needing to calculate the width and height of the text.
/// Additionally, [`TextLayout`] supports text anchoring, which can be used to align text.
///
/// If you need none of these features, text segments should be used in favor of being much more
/// lightweight.
///
/// Note that [`TextLayout`] is not cloneable while text segments are, which is one advantage
/// of using this over [`TextLayout`].
#[derive(Clone)]
pub struct TextSegment<'font, 'text, P: Pixel> {
    /// The position the text will be rendered at. Ignored if this is used in a [`TextLayout`].
    pub position: (u32, u32),
    /// The content of the text segment.
    pub text: &'text str,
    /// The font to use to render the text.
    pub font: &'font Font,
    /// The fill color the text will be in.
    pub fill: P,
    /// The stroke or outline color of the text, if this segment should be rendered with one.
    pub stroke: Option<P>,
    /// The overlay mode of the text. Note that anti-aliasing is still a bit funky with
    /// [`OverlayMode::Replace`], so it is best to use [`OverlayMode::Merge`] for this, which is
    /// the default.
    pub overlay: OverlayMode,
    /// The size of the text in pixels.
    pub size: f32,
    /// The wrapping behavior of the text, specified as `(max_width, wrap_style)`.
    /// If this is used in a [`TextLayout`], this is ignored and [`TextLayout::with_wrap`] is
    /// used instead.
    pub wrap: (Option<u32>, WrapStyle),
    /// The line height of the text as a multiplier of the font size.
    /// By default, this is ``1.0``. If this is used in a [`TextLayout`], this is ignored and
    /// [`TextLayout::with_line_height`] is used instead.
    pub line_height: f32,
}

impl<'font, 'text, P: Pixel> TextSegment<'font, 'text, P> {
    /// Creates a new text segment with the given text, font, and fill color.
    /// The text can be anything that implements [`AsRef<str>`].
    ///
    /// If this is used to be directly drawn (as opposed to in a [`TextLayout`]), the position
    /// is set to ``(0, 0)`` by default. Use [`with_position`][TextSegment::with_position] to set
    /// the position.
    ///
    /// The size defaults to the font's optimal size.
    /// You can override this by using the [`with_size`][Self::with_size] method.
    #[must_use]
    pub const fn new(font: &'font Font, text: &'text str, fill: P) -> Self {
        Self {
            position: (0, 0),
            text,
            font,
            fill,
            stroke: None,
            overlay: OverlayMode::Merge,
            size: font.optimal_size(),
            wrap: (None, WrapStyle::Word),
            line_height: 1.0,
        }
    }

    /// Sets the stroke (outline) color of the text segment.
    #[must_use]
    pub const fn with_stroke(mut self, stroke: P) -> Self {
        self.stroke = Some(stroke);
        self
    }

    /// Sets the position of the text segment. Ignored if this segment is used in a [`TextLayout`].
    #[must_use]
    pub const fn with_position(mut self, x: u32, y: u32) -> Self {
        self.position = (x, y);
        self
    }

    /// Sets the size of the text segment.
    #[must_use]
    pub const fn with_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Sets the overlay mode of the text segment.
    #[must_use]
    pub const fn with_overlay_mode(mut self, mode: OverlayMode) -> Self {
        self.overlay = mode;
        self
    }

    /// Sets the wrapping behavior of the text segment. You must specify the maximum width of the
    /// text segment in pixels, as well as the [`WrapStyle`] to use.
    ///
    /// If this is used in a [`TextLayout`], this is ignored and [`TextLayout::with_wrap`] is used
    /// instead.
    #[must_use]
    pub const fn with_wrap(mut self, max_width: u32, wrap_style: WrapStyle) -> Self {
        self.wrap = (Some(max_width), wrap_style);
        self
    }

    /// Sets the line height of the text segment as a multiplier of the font size.
    /// By default, this is ``1.0``.
    ///
    /// This is ignored if this segment is used in a [`TextLayout`], since the layout has its own
    /// line height setting ([`TextLayout::with_line_height`]).
    #[must_use]
    pub const fn with_line_height(mut self, line_height: f32) -> Self {
        self.line_height = line_height;
        self
    }

    fn layout(&self) -> Layout<(P, OverlayMode)> {
        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.reset(&LayoutSettings {
            x: self.position.0 as f32,
            y: self.position.1 as f32,
            max_width: if self.wrap.1 == WrapStyle::None {
                None
            } else {
                self.wrap.0.map(|w| w as f32)
            },
            wrap_style: match self.wrap.1 {
                WrapStyle::None | WrapStyle::Word => fontdue::layout::WrapStyle::Word,
                WrapStyle::Character => fontdue::layout::WrapStyle::Letter,
            },
            line_height: self.line_height,
            ..LayoutSettings::default()
        });
        layout.append(
            &[self.font.inner()],
            &TextStyle::with_user_data(self.text, self.size, 0, (self.fill, self.overlay)),
        );
        layout
    }
}

/// The glyphs that were already rasterized while drawing a layout, since most of them occur many
/// times. The address of the font is included as fonts are only distinguished by a hash otherwise.
type GlyphCache = HashMap<(*const fontdue::Font, GlyphRasterConfig), (Metrics, Vec<u8>)>;

/// Draws a single glyph of a layout, and rasterizes it if it is not cached yet.
fn render_glyph<P: Pixel>(
    image: &mut ImageViewMut<'_, P>,
    fonts: &[&fontdue::Font],
    cache: &mut GlyphCache,
    glyph: &GlyphPosition<(P, OverlayMode)>,
    (x, y): (i32, i32),
) {
    if glyph.width == 0 || glyph.height == 0 || glyph.char_data.is_whitespace() {
        return;
    }

    let (fill, overlay) = glyph.user_data;
    let font = fonts[glyph.font_index];
    let (metrics, bitmap) = cache
        .entry((std::ptr::from_ref(font), glyph.key))
        .or_insert_with(|| font.rasterize_config(glyph.key));
    if metrics.width == 0 || metrics.height == 0 {
        return;
    }

    // Anything left of or above the image is cut off
    let start = x.max(0) as u32;
    let skipped = x.min(0).unsigned_abs() as usize;

    for (row, y) in bitmap.chunks_exact(metrics.width).zip(y..) {
        let (Ok(y), Some(row)) = (u32::try_from(y), row.get(skipped..)) else {
            continue;
        };

        let pixels = image.row_range_mut(start..start + row.len() as u32, y);
        for (pixel, &value) in pixels.iter_mut().zip(row) {
            if value != 0 {
                *pixel = pixel.overlay_with_alpha(fill, overlay, value);
            }
        }
    }
}

fn render_layout<P: Pixel>(
    image: &mut ImageViewMut<'_, P>,
    fonts: &[&fontdue::Font],
    layout: &Layout<(P, OverlayMode)>,
) {
    let glyphs = layout.glyphs();
    if glyphs.is_empty() {
        return;
    }

    // SAFETY: already checked before calling
    let lines = unsafe { layout.lines().unwrap_unchecked() };
    let mut cache = GlyphCache::with_capacity(glyphs.len().min(64));
    for line in lines {
        for glyph in &glyphs[line.glyph_start..=line.glyph_end] {
            render_glyph(
                image,
                fonts,
                &mut cache,
                glyph,
                (glyph.x as i32, glyph.y as i32),
            );
        }
    }
}

fn render_layout_with_alignment<P: Pixel>(
    image: &mut ImageViewMut<'_, P>,
    fonts: &[&fontdue::Font],
    layout: &Layout<(P, OverlayMode)>,
    widths: Vec<u32>,
    max_width: u32,
    fx: f32,
    ox: f32,
    oy: f32,
) {
    let glyphs = layout.glyphs();
    if glyphs.is_empty() {
        return;
    }

    // SAFETY: this was checked before calling
    let lines = unsafe { layout.lines().unwrap_unchecked() };
    let mut cache = GlyphCache::with_capacity(glyphs.len().min(64));
    for (line, width) in lines.iter().zip(widths) {
        let ox = ((max_width - width) as f32).mul_add(fx, ox);

        for glyph in &glyphs[line.glyph_start..=line.glyph_end] {
            let position = ((glyph.x + ox) as i32, (glyph.y + oy) as i32);
            render_glyph(image, fonts, &mut cache, glyph, position);
        }
    }
}

impl<P: Pixel> Draw<P> for TextSegment<'_, '_, P> {
    fn draw(&self, image: &mut ImageViewMut<'_, P>) {
        render_layout(image, &[self.font.inner()], &self.layout());
    }
}

/// Represents where text is anchored horizontally.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum HorizontalAnchor {
    /// The x position is the left edge of the text. This is the default.
    #[default]
    Left,
    /// The x position is the center of the text. This also center-aligns the text.
    Center,
    /// The x position is the right edge of the text. This also right-aligns the text.
    Right,
}

/// Represents how to align text horizontally within its bounding box.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum TextAlign {
    /// Aligns the text to the left.
    #[default]
    Left,
    /// Aligns the text to the center.
    Center,
    /// Aligns the text to the right.
    Right,
}

/// Represents where text is anchored vertically.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum VerticalAnchor {
    /// The y position is the top edge of the text. This is the default.
    #[default]
    Top,
    /// The y position is the center of the text.
    Center,
    /// The y position is the bottom edge of the text.
    Bottom,
}

/// Represents a high-level text layout that can layout text segments, maybe with different fonts.
///
/// This is a high-level layout that can be used to layout text segments. It can be used to layout
/// text segments with different fonts and styles, and has many features over [`TextSegment`] such
/// as text anchoring, which can be useful for text alignment. This also keeps track of font
/// metrics, meaning that unlike [`TextSegment`], this can be used to determine the width and height
/// of text before rendering it.
///
/// This is less efficient than [`TextSegment`] and you should use [`TextSegment`] if you don't need
/// any of the features [`TextLayout`] provides.
///
/// # Note
/// This does not implement [`Clone`]! Consider using [`TextSegment`] if you require cloning
/// functionality.
///
/// # Example
/// ```no_run
/// # use ril::prelude::*;
/// const WHITE: Rgb = Rgb::white();
/// const BLACK: Rgb = Rgb::black();
///
/// # fn main() -> ril::Result<()> {
/// // Simple input prompt for name
/// print!("What's your name? ");
/// let mut name = String::new();
/// std::io::stdin()
///     .read_line(&mut name)
///     .expect("failed to read line");
///
/// // Load fonts (you must have these fonts in PWD)
/// let regular = Font::open("Arial.ttf", 32.0)?;
/// let bold = Font::open("Arial-Bold.ttf", 32.0)?;
///
/// // Create rendering layout
/// let mut layout = TextLayout::new()
///     .with_position(100, 100)
///     .with_basic_text(&regular, "Hello, ", WHITE)
///     .with_basic_text(&bold, name.trim(), WHITE)
///     .with_basic_text(&regular, "!", WHITE);
///
/// // Render it on a black image and save it
/// Image::new(400, 400, BLACK)
///     .with(&layout)
///     .save_inferred("greetings.png")?;
/// # Ok(())
/// # }
/// ```
///
/// # See Also
/// * [`TextSegment`] - A lightweight text segment that can be drawn directly.
pub struct TextLayout<'a, P: Pixel> {
    inner: Layout<(P, OverlayMode)>,
    fonts: Vec<&'a fontdue::Font>,
    settings: LayoutSettings,
    x_anchor: HorizontalAnchor,
    y_anchor: VerticalAnchor,
    align: TextAlign,
}

impl<'a, P: Pixel> TextLayout<'a, P> {
    /// Creates a new text layout with default settings.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Layout::new(CoordinateSystem::PositiveYDown),
            fonts: Vec::new(),
            settings: LayoutSettings::default(),
            x_anchor: HorizontalAnchor::default(),
            y_anchor: VerticalAnchor::default(),
            align: TextAlign::default(),
        }
    }

    /// Creates a new text layout with default settings and a capacity for the amount of
    /// individual text segments that will be added to the layout.
    ///
    /// This is useful for optimizing performance if you know roughly how many text segments will
    /// be added.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Layout::new(CoordinateSystem::PositiveYDown),
            fonts: Vec::with_capacity(capacity),
            settings: LayoutSettings::default(),
            x_anchor: HorizontalAnchor::default(),
            y_anchor: VerticalAnchor::default(),
            align: TextAlign::default(),
        }
    }

    /// Creates a new text layout with its origin at the given position.
    ///
    /// This is equivalent to ``Self::new().with_position(x, y)``.
    #[must_use]
    pub fn at(x: u32, y: u32) -> Self {
        Self::new().with_position(x, y)
    }

    fn set_settings(&mut self, settings: LayoutSettings) {
        self.inner.reset(&settings);
        self.settings = settings;
    }

    /// Sets the position of the text layout.
    ///
    /// **This must be set before adding any text segments!**
    #[must_use]
    pub fn with_position(mut self, x: u32, y: u32) -> Self {
        self.set_settings(LayoutSettings {
            x: x as f32,
            y: y as f32,
            ..self.settings
        });
        self
    }

    /// Sets the wrapping behavior of the text. This does not directly impact [`Self::width`]
    /// and [`Self::dimensions`].
    ///
    /// You must specify the maximum width of the text layout in pixels, as well as the
    /// [`WrapStyle`] to use.
    ///
    /// **This must be set before adding any text segments!**
    #[must_use]
    pub fn with_wrap(mut self, max_width: u32, wrap_style: WrapStyle) -> Self {
        self.set_settings(LayoutSettings {
            wrap_style: match wrap_style {
                WrapStyle::None | WrapStyle::Word => fontdue::layout::WrapStyle::Word,
                WrapStyle::Character => fontdue::layout::WrapStyle::Letter,
            },
            max_width: Some(max_width as f32),
            ..self.settings
        });
        self
    }

    /// Sets the line height of the text as a multiplier of the font size.
    ///
    /// By default, this is ``1.0``.
    ///
    /// **This must be set before adding any text segments!**
    #[must_use]
    pub fn with_line_height(mut self, line_height: f32) -> Self {
        self.set_settings(LayoutSettings {
            line_height,
            ..self.settings
        });
        self
    }

    /// Adds a text segment to the text layout.
    pub fn push_segment(&mut self, segment: &TextSegment<'a, '_, P>) {
        self.fonts.push(segment.font.inner());
        self.inner.append(
            &self.fonts,
            &TextStyle::with_user_data(
                segment.text,
                segment.size,
                self.fonts.len() - 1,
                (segment.fill, segment.overlay),
            ),
        );
    }

    /// Takes this text layout and returns it with the given text segment added to the text layout.
    /// Useful for method chaining.
    #[must_use]
    pub fn with_segment(mut self, segment: &TextSegment<'a, '_, P>) -> Self {
        self.push_segment(segment);
        self
    }

    /// Adds basic text to the text layout. This is a convenience method that creates a [`TextSegment`]
    /// with the given font, text, and fill and adds it to the text layout.
    ///
    /// The size of the text is determined by the font's optimal size.
    ///
    /// # Note
    /// The overlay mode is set to [`OverlayMode::Merge`] and not the image's overlay mode, since
    /// anti-aliasing is funky with the replace overlay mode.
    pub fn push_basic_text(&mut self, font: &'a Font, text: &str, fill: P) {
        self.push_segment(&TextSegment::new(font, text, fill));
    }

    /// Takes this text layout and returns it with the given basic text added to the text layout.
    /// Useful for method chaining.
    ///
    /// # Note
    /// The overlay mode is set to [`OverlayMode::Merge`] and not the image's overlay mode, since
    /// anti-aliasing is funky with the replace overlay mode.
    ///
    /// # See Also
    /// * [`push_basic_text`][TextLayout::push_basic_text]
    #[must_use]
    pub fn with_basic_text(mut self, font: &'a Font, text: &str, fill: P) -> Self {
        self.push_basic_text(font, text, fill);
        self
    }

    /// Sets the horizontal anchor of the text. The horizontal anchor determines where the x
    /// position of the text is anchored.
    #[must_use]
    pub const fn with_horizontal_anchor(mut self, anchor: HorizontalAnchor) -> Self {
        self.x_anchor = anchor;
        self
    }

    /// Sets the vertical anchor of the text. The vertical anchor determines where the y position of
    /// the text is anchored.
    #[must_use]
    pub const fn with_vertical_anchor(mut self, anchor: VerticalAnchor) -> Self {
        self.y_anchor = anchor;
        self
    }

    /// Sets the horizontal text alignment. This determines how text is aligned within its bounding
    /// box (which is determined by [`Self::width`] and [`Self::height`]).
    #[must_use]
    pub const fn with_align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// Sets the horizontal anchor and vertial anchor of the text to be centered. This makes the
    /// position of the text be the center as opposed to the top-left corner.
    #[must_use]
    pub const fn centered(self) -> Self {
        self.with_horizontal_anchor(HorizontalAnchor::Center)
            .with_vertical_anchor(VerticalAnchor::Center)
    }

    fn line_widths(&self) -> (Vec<u32>, u32, u32) {
        let glyphs = self.inner.glyphs();
        if glyphs.is_empty() {
            return (Vec::new(), 0, 0);
        }

        let mut widths = Vec::new();
        let mut max_width = 0;

        // SAFETY: checking glyphs.is_empty() above means that glyphs is not empty.
        for line in unsafe { self.inner.lines().unwrap_unchecked() } {
            let x = self.settings.x as u32;

            let glyph = &glyphs[line.glyph_end];
            let right = glyph.x + glyph.width as f32;
            let line_width = (right - x as f32).ceil() as u32;
            widths.push(line_width);
            max_width = max_width.max(line_width);
        }

        (widths, max_width, self.inner.height() as u32)
    }

    /// Returns the width of the text. This is a slightly expensive operation and is not a simple
    /// getter.
    ///
    /// If you want both width and height, use [`dimensions`][TextLayout::dimensions].
    #[must_use]
    pub fn width(&self) -> u32 {
        let glyphs = self.inner.glyphs();
        if glyphs.is_empty() {
            return 0;
        }

        let mut width = 0;

        // SAFETY: checking glyphs.is_empty() above means that glyphs is not empty.
        for line in unsafe { self.inner.lines().unwrap_unchecked() } {
            let x = self.settings.x as u32;

            for glyph in glyphs[line.glyph_start..=line.glyph_end].iter().rev() {
                if glyph.char_data.is_whitespace() {
                    continue;
                }

                let right = glyph.x + glyph.width as f32;
                let line_width = (right - x as f32).ceil() as u32;
                width = width.max(line_width);

                break;
            }
        }

        width
    }

    /// Returns the height of the text.
    ///
    /// If you want both width and height, use [`dimensions`][TextLayout::dimensions].
    #[must_use]
    pub fn height(&self) -> u32 {
        self.inner.height() as u32
    }

    /// Returns the width and height of the text. This is a slightly expensive operation and should
    /// be used sparingly - it is not a simple getter.
    #[must_use]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width(), self.height())
    }

    /// Returns the bounding box of the text. Left and top bounds are inclusive; right and bottom
    /// bounds are exclusive.
    #[must_use]
    pub fn bounding_box(&self) -> (u32, u32, u32, u32) {
        let (width, height) = self.dimensions();

        let ox = match self.x_anchor {
            HorizontalAnchor::Left => 0.0,
            HorizontalAnchor::Center => width as f32 / -2.0,
            HorizontalAnchor::Right => -(width as f32),
        };
        let oy = match self.y_anchor {
            VerticalAnchor::Top => 0.0,
            VerticalAnchor::Center => height as f32 / -2.0,
            VerticalAnchor::Bottom => -(height as f32),
        };

        let x = (self.settings.x + ox) as u32;
        let y = (self.settings.y + oy) as u32;

        (x, y, x + width, y + height)
    }

    fn calculate_offsets(&self) -> (Vec<u32>, u32, f32, f32, f32) {
        let (widths, width, height) = self.line_widths();

        let fx = match self.align {
            TextAlign::Left => 0.0,
            TextAlign::Center => 0.5,
            TextAlign::Right => 1.0,
        };
        let ox = match self.x_anchor {
            HorizontalAnchor::Left => 0.0,
            HorizontalAnchor::Center => width as f32 / -2.0,
            HorizontalAnchor::Right => -(width as f32),
        };
        let oy = match self.y_anchor {
            VerticalAnchor::Top => 0.0,
            VerticalAnchor::Center => height as f32 / -2.0,
            VerticalAnchor::Bottom => -(height as f32),
        };

        (widths, width, fx, ox, oy)
    }
}

impl<P: Pixel> Draw<P> for TextLayout<'_, P> {
    fn draw(&self, image: &mut ImageViewMut<'_, P>) {
        // Skips the calculation of offsets
        if self.x_anchor == HorizontalAnchor::Left
            && self.y_anchor == VerticalAnchor::Top
            && self.align == TextAlign::Left
        {
            render_layout(image, &self.fonts, &self.inner);
            return;
        }

        let (widths, max_width, fx, ox, oy) = self.calculate_offsets();
        render_layout_with_alignment(
            image,
            &self.fonts,
            &self.inner,
            widths,
            max_width,
            fx,
            ox,
            oy,
        );
    }
}

impl<P: Pixel> Default for TextLayout<'_, P> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Image, Rgb};

    #[test]
    fn test_repeated_glyphs() -> crate::Result<()> {
        let font = Font::open("tests/test_font_inter.ttf", 20.0)?;
        let (red, blue) = (Rgb::new(255, 0, 0), Rgb::new(0, 0, 255));
        // The same glyphs with different sizes and colors
        let layout = TextLayout::new()
            .with_segment(&TextSegment::new(&font, "abab ", red))
            .with_segment(&TextSegment::new(&font, "abab ", blue).with_size(40.0))
            .with_segment(&TextSegment::new(&font, "abab", blue));

        let mut expected = Image::new(400, 80, Rgb::black());
        for glyph in layout.inner.glyphs() {
            // An empty cache for each glyph means that all of them are rasterized
            render_glyph(
                &mut expected.as_view_mut(),
                &layout.fonts,
                &mut GlyphCache::new(),
                glyph,
                (glyph.x as i32, glyph.y as i32),
            );
        }

        let image = Image::new(400, 80, Rgb::black()).with(&layout);
        assert!(image.pixels().flatten().any(|&pixel| pixel != Rgb::black()));
        assert_eq!(image.data(), expected.data());
        Ok(())
    }
}
