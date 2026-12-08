use std::{
    collections::{HashMap, hash_map::Entry},
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::{FillOptions, FillRule, PathBuilder, PathStyle, Pixels, Point, RenderImage};
use image::{DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits};
use serde::Deserialize;
use ttf_parser::{Face, GlyphId, OutlineBuilder};

pub(super) const MAX_FONTS: usize = 32;
pub(super) const MAX_IMAGES: usize = 32;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_FONT_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGE_SIDE: u32 = 4096;
const MAX_TOTAL_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_OUTLINE_SEGMENTS: usize = 16_384;

#[derive(Deserialize)]
pub(super) struct Font {
    filename: PathBuf,
    format: String,
    pub(super) size: f64,
    subfont: u16,
    slant: f64,
    extend: f64,
    squeeze: f64,
}

impl Font {
    pub(super) fn validate(&self) -> Result<(), String> {
        if !matches!(self.format.as_str(), "opentype" | "truetype")
            || self.subfont > 1
            || !(-8000. ..=8000.).contains(&self.slant)
            || !(0. ..=16_000.).contains(&self.extend)
            || !matches!(self.squeeze, 0.0 | 1000.0)
            || !(0.0 < self.size && self.size <= i32::MAX as f64)
        {
            return Err("The page uses a font format, face or transformation this preview does not support.".into());
        }
        if !self.filename.is_absolute()
            || !self.filename.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("otf") || ext.eq_ignore_ascii_case("ttf")
            })
        {
            return Err(
                "rtex did not provide an absolute path to the exact .otf or .ttf font.".into(),
            );
        }
        Ok(())
    }

    pub(super) fn horizontal(&self, expansion: i32) -> Result<(f64, f64), String> {
        let extend = if self.extend == 0. {
            1.
        } else {
            self.extend / 1000.
        };
        let stretch = extend * (1. + f64::from(expansion) / 1_000_000.);
        if !(1. / 4096. ..=16.).contains(&stretch) {
            return Err("The page uses unsupported horizontal glyph expansion.".into());
        }
        Ok((stretch, self.slant / 1000.))
    }
}

#[derive(Deserialize)]
pub(super) struct ImageInfo {
    file: PathBuf,
    page: u32,
    pages: u32,
}

fn read_asset(path: &Path) -> Result<Vec<u8>, String> {
    // These are exact paths from a trusted TeX session, not a document sandbox.
    // In particular, do not resolve a relative path against the app's cwd or search TeX trees.
    if !path.is_absolute() {
        return Err(format!(
            "rtex did not report an absolute asset path: {}",
            path.display()
        ));
    }
    let error = |e| format!("Could not read the asset {}: {e}", path.display());
    let metadata = fs::metadata(path).map_err(error)?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(format!(
            "Not a regular asset file of at most 16 MiB: {}",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(error)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("Asset file over 16 MiB: {}", path.display()));
    }
    Ok(bytes)
}

#[derive(Default)]
pub(super) struct Assets<'a> {
    fonts: HashMap<&'a Path, Vec<u8>>,
    font_bytes: usize,
    glyphs: HashMap<(&'a Path, u16), Arc<[Segment]>>,
    images: HashMap<&'a Path, Arc<RenderImage>>,
    image_pixels: u64,
}

impl<'a> Assets<'a> {
    pub(super) fn glyph(&mut self, font: &'a Font, index: u16) -> Result<Arc<[Segment]>, String> {
        let path = font.filename.as_path();
        let outline = match self.glyphs.entry((path, index)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let bytes = match self.fonts.entry(path) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        let bytes = read_asset(path)?;
                        self.font_bytes += bytes.len();
                        if self.font_bytes > MAX_TOTAL_FONT_BYTES
                            || ttf_parser::fonts_in_collection(&bytes).is_some()
                        {
                            return Err(
                                "Font collections and oversized font sets are not supported."
                                    .into(),
                            );
                        }
                        entry.insert(bytes)
                    }
                };
                // Standalone OpenType fonts have one SFNT face, at parser index 0.
                let face = Face::parse(bytes, 0)
                    .map_err(|e| format!("Invalid font {}: {e:?}", path.display()))?;
                if index >= face.number_of_glyphs() {
                    return Err(
                        "A glyph index is out of bounds for the exact font resource.".into(),
                    );
                }
                let glyph = GlyphId(index);
                if face.is_variable()
                    || face.is_color_glyph(glyph)
                    || face.glyph_svg_image(glyph).is_some()
                    || face.glyph_raster_image(glyph, u16::MAX).is_some()
                {
                    return Err("Variable fonts and glyphs with color, SVG, or bitmap drawings are not supported yet.".into());
                }
                let mut outline = Outline::default();
                if (face.outline_glyph(glyph, &mut outline).is_none() && !outline.0.is_empty())
                    || outline.0.len() > MAX_OUTLINE_SEGMENTS
                {
                    return Err(
                        "The exact font contains an invalid or oversized glyph outline.".into(),
                    );
                }
                let scale = 1.0 / f32::from(face.units_per_em());
                for segment in &mut outline.0 {
                    segment.normalize(scale);
                }
                entry.insert(outline.0.into())
            }
        };
        Ok(outline.clone())
    }

    pub(super) fn image(&mut self, info: &'a ImageInfo) -> Result<Arc<RenderImage>, String> {
        if (info.page, info.pages) != (1, 1) {
            return Err("Only single-page raster image resources are supported natively.".into());
        }
        let path = info.file.as_path();
        let image = match self.images.entry(path) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let bytes = read_asset(path)?;
                let error =
                    |e| format!("Could not decode the raster image {}: {e}", path.display());
                let format = image::guess_format(&bytes).map_err(error)?;
                if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
                    return Err("Only PNG and JPEG image resources are supported natively.".into());
                }
                let mut limits = Limits::default();
                limits.max_image_width = Some(MAX_IMAGE_SIDE);
                limits.max_image_height = Some(MAX_IMAGE_SIDE);
                limits.max_alloc = Some(MAX_TOTAL_IMAGE_PIXELS * 8);
                let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
                reader.limits(limits);
                let decoder = reader.into_decoder().map_err(error)?;
                let (w, h) = decoder.dimensions();
                if !(1..=MAX_IMAGE_SIDE).contains(&w) || !(1..=MAX_IMAGE_SIDE).contains(&h) {
                    return Err("The raster image exceeds the native image dimension limit.".into());
                }
                self.image_pixels += u64::from(w) * u64::from(h);
                if self.image_pixels > MAX_TOTAL_IMAGE_PIXELS {
                    return Err("The page exceeds the native image pixel budget.".into());
                }
                // Use the encoded raster orientation, not a photo viewer's EXIF rotation.
                let mut image = DynamicImage::from_decoder(decoder)
                    .map_err(error)?
                    .into_rgba8();
                for pixel in image.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2); // GPUI's image atlas takes BGRA.
                }
                entry.insert(Arc::new(RenderImage::new(vec![Frame::new(image)])))
            }
        };
        Ok(image.clone())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

#[derive(Default)]
struct Outline(Vec<Segment>);

impl Outline {
    fn push(&mut self, segment: Segment) {
        if self.0.len() <= MAX_OUTLINE_SEGMENTS {
            self.0.push(segment);
        }
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.push(Segment::Move(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.push(Segment::Line(x, y));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.push(Segment::Quad(cx, cy, x, y));
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.push(Segment::Cubic(ax, ay, bx, by, x, y));
    }
    fn close(&mut self) {
        self.push(Segment::Close);
    }
}

impl Segment {
    fn normalize(&mut self, scale: f32) {
        let point = |x: &mut f32, y: &mut f32| {
            *x *= scale;
            *y *= scale;
        };
        match self {
            Self::Move(x, y) | Self::Line(x, y) => point(x, y),
            Self::Quad(cx, cy, x, y) => {
                point(cx, cy);
                point(x, y);
            }
            Self::Cubic(ax, ay, bx, by, x, y) => {
                point(ax, ay);
                point(bx, by);
                point(x, y);
            }
            Self::Close => {}
        }
    }
}

pub(super) fn glyph_path(
    outline: &[Segment],
    at: impl Fn(f32, f32) -> Point<Pixels>,
) -> Option<gpui_kit::Path> {
    // Match the PDF outline fill rule, including where two strokes overlap.
    let mut path = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
        fill_rule: FillRule::NonZero,
    }));
    for &segment in outline {
        match segment {
            Segment::Move(x, y) => path.move_to(at(x, y)),
            Segment::Line(x, y) => path.line_to(at(x, y)),
            Segment::Quad(cx, cy, x, y) => path.curve_to(at(x, y), at(cx, cy)),
            Segment::Cubic(ax, ay, bx, by, x, y) => {
                path.cubic_bezier_to(at(x, y), at(ax, ay), at(bx, by))
            }
            Segment::Close => path.close(),
        }
    }
    path.build().ok()
}
