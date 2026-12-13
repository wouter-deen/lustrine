use std::{
    collections::{HashMap, hash_map::Entry},
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::{FillOptions, FillRule, PathBuilder, PathStyle, Pixels, Point, RenderImage};
use image::{DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits};
use pdfrum_common::{DiagKind, Diagnostics, kurbo::PathEl};
use pdfrum_type1::Type1Font;
use serde::Deserialize;
use ttf_parser::{Face, GlyphId, OutlineBuilder};

pub(super) const MAX_FONTS: usize = 32;
pub(super) const MAX_IMAGES: usize = 32;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_FONT_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGE_SIDE: u32 = 4096;
const MAX_TOTAL_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_OUTLINE_SEGMENTS: usize = 16_384;
const MAX_CACHED_FONTS: usize = 2 * MAX_FONTS;
const MAX_CACHED_OUTLINE_COST: usize = 256 * 1024;
const FONT_LIMIT: &str = "Font collections and oversized font sets are not supported.";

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
        if !matches!(self.format.as_str(), "opentype" | "truetype" | "type1")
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
                if self.type1() {
                    ext.eq_ignore_ascii_case("pfb")
                } else {
                    ext.eq_ignore_ascii_case("otf") || ext.eq_ignore_ascii_case("ttf")
                }
            })
        {
            return Err(
                "rtex did not provide an absolute path to an exact SFNT or Type 1 font.".into(),
            );
        }
        Ok(())
    }

    pub(super) fn glyph_key(&self, slot: u32, index: Option<u16>) -> Result<u16, String> {
        if self.type1() {
            u8::try_from(slot)
                .map(u16::from)
                .map_err(|_| "A Type 1 glyph slot exceeds its 8-bit encoding.".into())
        } else {
            index.ok_or_else(|| "A glyph has no OpenType/TrueType glyph index.".into())
        }
    }

    fn type1(&self) -> bool {
        self.format == "type1"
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

fn asset_metadata(path: &Path) -> Result<fs::Metadata, String> {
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
    Ok(metadata)
}

fn read_asset_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let error = |e| format!("Could not read the asset {}: {e}", path.display());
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

fn same_file(previous: &fs::Metadata, current: &fs::Metadata) -> bool {
    if previous.len() != current.len() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        previous.dev() == current.dev()
            && previous.ino() == current.ino()
            && previous.mtime() == current.mtime()
            && previous.mtime_nsec() == current.mtime_nsec()
            && previous.ctime() == current.ctime()
            && previous.ctime_nsec() == current.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        previous
            .modified()
            .is_ok_and(|time| current.modified().is_ok_and(|current| current == time))
    }
}

/// Session-owned exact font bytes and normalized outlines, keyed by rtex's paths.
#[derive(Default)]
pub(crate) struct FontCache {
    files: HashMap<PathBuf, CachedFont>,
    bytes: usize,
    outline_cost: usize,
    list: u64,
}

struct CachedFont {
    metadata: fs::Metadata,
    bytes: usize,
    program: FontProgram,
    glyphs: HashMap<u16, Arc<[Segment]>>,
    outline_cost: usize,
    last_list: u64,
}

enum FontProgram {
    Sfnt(Box<[u8]>),
    Type1(Box<Type1Font>),
}

impl FontCache {
    fn start_list(&mut self) {
        if self.list == u64::MAX {
            *self = Self::default();
        }
        self.list += 1;
    }

    fn remove(&mut self, path: &Path) {
        if let Some(font) = self.files.remove(path) {
            self.bytes -= font.bytes;
            self.outline_cost -= font.outline_cost;
        }
    }

    fn check_file(&mut self, path: &Path, list_bytes: &mut usize) -> Result<(), String> {
        if self
            .files
            .get(path)
            .is_some_and(|font| font.last_list == self.list)
        {
            return Ok(());
        }
        let metadata = asset_metadata(path).inspect_err(|_| self.remove(path))?;
        if let Some(font) = self.files.get_mut(path)
            && same_file(&font.metadata, &metadata)
        {
            *list_bytes += font.bytes;
            if *list_bytes > MAX_TOTAL_FONT_BYTES {
                return Err(FONT_LIMIT.into());
            }
            font.last_list = self.list;
            return Ok(());
        }

        self.remove(path);
        let bytes = read_asset_bytes(path)?;
        *list_bytes += bytes.len();
        if *list_bytes > MAX_TOTAL_FONT_BYTES || ttf_parser::fonts_in_collection(&bytes).is_some() {
            return Err(FONT_LIMIT.into());
        }
        while self.bytes + bytes.len() > MAX_TOTAL_FONT_BYTES
            || self.files.len() >= MAX_CACHED_FONTS
        {
            // Keep this list's verified files pinned, so each path is checked
            // and charged only once even if earlier lists filled the cache.
            let path = self
                .files
                .iter()
                .filter(|(_, font)| font.last_list != self.list)
                .min_by_key(|(_, font)| font.last_list)
                .map(|(path, _)| path.clone())
                .ok_or(FONT_LIMIT)?;
            self.remove(&path);
        }
        let size = bytes.len();
        let program = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pfb"))
        {
            let mut diagnostics = Diagnostics::with_limit(258);
            let parsed = Type1Font::parse(&bytes, &Default::default(), &mut diagnostics)
                .map_err(|e| format!("Invalid Type 1 font {}: {e}", path.display()))?;
            // The parser expects six bytes even at a valid two-byte PFB terminator.
            // Missing glyph names are also harmless until TeX uses one of those slots.
            let terminal = bytes
                .ends_with(&[0x80, 0x03])
                .then_some(bytes.len().saturating_sub(2) as u64);
            if diagnostics.entries().iter().any(|d| match d.what {
                DiagKind::Type1EncodingGlyphMissing => false,
                DiagKind::Type1PfbTruncated => terminal.is_none() || d.at != terminal,
                _ => true,
            }) || parsed.mm_axes().is_some()
            {
                return Err(format!(
                    "Unsupported or invalid Type 1 font {}: {:?}",
                    path.display(),
                    diagnostics.entries()
                ));
            }
            FontProgram::Type1(Box::new(parsed))
        } else {
            FontProgram::Sfnt(bytes.into_boxed_slice())
        };
        self.bytes += size;
        self.files.insert(
            path.to_owned(),
            CachedFont {
                metadata,
                bytes: size,
                program,
                glyphs: HashMap::new(),
                outline_cost: 0,
                last_list: self.list,
            },
        );
        Ok(())
    }

    fn glyph(
        &mut self,
        path: &Path,
        index: u16,
        list_bytes: &mut usize,
    ) -> Result<Arc<[Segment]>, String> {
        self.check_file(path, list_bytes)?;
        let font = &self.files[path];
        if let Some(outline) = font.glyphs.get(&index) {
            return Ok(outline.clone());
        }

        let outline = match &font.program {
            FontProgram::Sfnt(bytes) => parse_outline(bytes, path, index)?,
            FontProgram::Type1(font) => type1_outline(font, index as u8)?,
        };
        // Charge even empty glyphs for their allocation and map entry.
        let cost = outline.len().max(16);
        while self.outline_cost + cost > MAX_CACHED_OUTLINE_COST {
            let oldest = self
                .files
                .values_mut()
                .filter(|font| font.outline_cost > 0)
                .min_by_key(|font| font.last_list)
                .expect("a single outline fits the cache budget");
            self.outline_cost -= std::mem::take(&mut oldest.outline_cost);
            oldest.glyphs = HashMap::new();
        }
        let font = self
            .files
            .get_mut(path)
            .expect("the verified font is pinned");
        font.glyphs.insert(index, outline.clone());
        font.outline_cost += cost;
        self.outline_cost += cost;
        Ok(outline)
    }
}

fn parse_outline(bytes: &[u8], path: &Path, index: u16) -> Result<Arc<[Segment]>, String> {
    // Standalone OpenType fonts have one SFNT face, at parser index 0.
    let face =
        Face::parse(bytes, 0).map_err(|e| format!("Invalid font {}: {e:?}", path.display()))?;
    if index >= face.number_of_glyphs() {
        return Err("A glyph index is out of bounds for the exact font resource.".into());
    }
    let glyph = GlyphId(index);
    if face.is_variable()
        || face.is_color_glyph(glyph)
        || face.glyph_svg_image(glyph).is_some()
        || face.glyph_raster_image(glyph, u16::MAX).is_some()
    {
        return Err(
            "Variable fonts and glyphs with color, SVG, or bitmap drawings are not supported yet."
                .into(),
        );
    }
    let mut outline = Outline::default();
    if (face.outline_glyph(glyph, &mut outline).is_none() && !outline.0.is_empty())
        || outline.0.len() > MAX_OUTLINE_SEGMENTS
    {
        return Err("The exact font contains an invalid or oversized glyph outline.".into());
    }
    let scale = 1.0 / f32::from(face.units_per_em());
    for segment in &mut outline.0 {
        segment.normalize(scale);
    }
    Ok(outline.0.into())
}

fn type1_outline(font: &Type1Font, slot: u8) -> Result<Arc<[Segment]>, String> {
    let error = || format!("Invalid or oversized Type 1 outline for TeX slot {slot}.");
    let id = font.code_to_gid(slot).ok_or_else(error)?;
    let mut diagnostics = Diagnostics::with_limit(1);
    let (path, _) = font
        .outline_with_diagnostics(id, &mut diagnostics)
        .ok_or_else(error)?;
    if !diagnostics.is_empty() || path.elements().len() > MAX_OUTLINE_SEGMENTS {
        return Err(error());
    }
    let at = |point: pdfrum_common::kurbo::Point| {
        let p = font.font_matrix() * point;
        if !(-32. ..=32.).contains(&p.x) || !(-32. ..=32.).contains(&p.y) {
            return Err(error());
        }
        Ok((p.x as f32, p.y as f32))
    };
    let mut segments = Vec::with_capacity(path.elements().len());
    for &el in path.elements() {
        segments.push(match el {
            PathEl::MoveTo(p) => {
                let (x, y) = at(p)?;
                Segment::Move(x, y)
            }
            PathEl::LineTo(p) => {
                let (x, y) = at(p)?;
                Segment::Line(x, y)
            }
            PathEl::QuadTo(a, p) => {
                let (ax, ay) = at(a)?;
                let (x, y) = at(p)?;
                Segment::Quad(ax, ay, x, y)
            }
            PathEl::CurveTo(a, b, p) => {
                let (ax, ay) = at(a)?;
                let (bx, by) = at(b)?;
                let (x, y) = at(p)?;
                Segment::Cubic(ax, ay, bx, by, x, y)
            }
            PathEl::ClosePath => Segment::Close,
        });
    }
    Ok(segments.into())
}

pub(super) struct Assets<'list, 'cache> {
    fonts: &'cache mut FontCache,
    font_bytes: usize,
    glyphs: HashMap<(&'list Path, u16), Arc<[Segment]>>,
    images: HashMap<&'list Path, Arc<RenderImage>>,
    image_pixels: u64,
}

impl<'list, 'cache> Assets<'list, 'cache> {
    pub(super) fn new(fonts: &'cache mut FontCache) -> Self {
        fonts.start_list();
        Self {
            fonts,
            font_bytes: 0,
            glyphs: HashMap::new(),
            images: HashMap::new(),
            image_pixels: 0,
        }
    }

    pub(super) fn glyph(
        &mut self,
        font: &'list Font,
        index: u16,
    ) -> Result<Arc<[Segment]>, String> {
        let path = font.filename.as_path();
        let outline = match self.glyphs.entry((path, index)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                entry.insert(self.fonts.glyph(path, index, &mut self.font_bytes)?)
            }
        };
        Ok(outline.clone())
    }

    pub(super) fn image(&mut self, info: &'list ImageInfo) -> Result<Arc<RenderImage>, String> {
        if (info.page, info.pages) != (1, 1) {
            return Err("Only single-page raster image resources are supported natively.".into());
        }
        let path = info.file.as_path();
        let image = match self.images.entry(path) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                asset_metadata(path)?;
                let bytes = read_asset_bytes(path)?;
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
