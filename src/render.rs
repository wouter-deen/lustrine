//! Native rtex display-list rendering. GPUI lays out the canvas, not the glyphs.
mod assets;
mod graphics;

use std::{
    collections::HashMap,
    hash::{Hash as _, Hasher as _},
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui_kit::{
    App, Bounds, ContentMask, Corners, DispatchPhase, Hitbox, HitboxBehavior, Hsla, IntoElement,
    MouseButton, MouseDownEvent, Pixels, Point, RenderImage, Rgba, SharedString, Styled as _,
    TransformationMatrix, Window, canvas, fill, point, px, rgb, size,
};
use serde::Deserialize;
use serde_json::Value;

pub(crate) use assets::FontCache;
use assets::{Assets, Font, ImageInfo, MAX_FONTS, MAX_IMAGES, Segment, glyph_path};
use graphics::Graphics;
pub(crate) use graphics::Ink;

// 65,536 sp per TeX pt, 72.27 TeX pt per inch, 96 logical pixels per inch.
const PX_PER_SP: f64 = 96.0 / (72.27 * 65_536.0);
const MAX_RECORDS: usize = 12_000;
const MAX_PAGE_SEGMENTS: usize = 1_000_000;

fn sp(value: impl Into<f64>) -> f32 {
    (value.into() * PX_PER_SP) as f32
}

#[derive(Deserialize)]
struct DisplayList {
    kind: String,
    unit: String,
    page_width: Option<i32>,
    page_height: Option<i32>,
    fonts: HashMap<u32, Font>,
    #[serde(default)]
    images_info: HashMap<i32, ImageInfo>,
    flags: HashMap<String, Value>,
    #[serde(default)]
    inserts: i32,
    other: Vec<Value>,
    lines: Vec<Row>,
}

#[derive(Clone, Copy, Deserialize)]
struct RowGeometry {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    d: i32,
}

impl RowGeometry {
    fn extent(self) -> (i32, i32, i32) {
        (self.w, self.h, self.d)
    }

    fn bounds_at(self, x: i32, baseline: i32) -> Rect {
        Rect {
            x: sp(x),
            y: sp(f64::from(baseline) - f64::from(self.h)),
            w: sp(self.w),
            h: sp(f64::from(self.h) + f64::from(self.d)),
        }
    }
}

#[derive(Deserialize)]
struct Row {
    #[serde(default)]
    unit: i64,
    #[serde(default)]
    row: i32,
    #[serde(flatten)]
    geometry: RowGeometry,
    items: Vec<Value>,
}

#[derive(Clone, Copy)]
pub(crate) struct RowPlacement {
    pub(crate) row: i32,
    pub(crate) x: i32,
    pub(crate) baseline: i32,
}

pub(crate) struct Page {
    width: f32,
    height: f32,
    other: Marks,
    rows: Vec<PageRow>,
    images: Arc<[Arc<RenderImage>]>,
    provisional: Vec<Arc<Provisional>>,
    glyph_svgs: Mutex<GlyphSvgCache>,
    links: Vec<LinkAnnotation>,
    destinations: Vec<Destination>,
}

struct Provisional {
    unit: i64,
    area: Rect,
    rows: Vec<Marks>,
}

#[derive(Clone)]
struct PageRow {
    unit: i64,
    row: i32,
    geometry: RowGeometry,
    ink: Ink,
    patchable: bool,
    marks: Marks,
}

#[derive(Clone)]
struct Marks {
    list: Arc<[Mark]>,
    records: usize,
    segments: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct Rect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

impl Rect {
    fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            w: (self.x + self.w).max(other.x + other.w) - x,
            h: (self.y + self.h).max(other.y + other.h) - y,
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }

    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

struct GlyphSpace {
    x: f32,
    baseline: f32,
    em_x: f32,
    em_y: f32,
    stretch: f32,
    slant: f32,
}

impl GlyphSpace {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        // Font outlines have y up, whereas rtex and GPUI have y down. A positive
        // slant moves the top of the glyph to the right, but not its baseline.
        (
            self.x + (x * self.stretch + y * self.slant) * self.em_x,
            self.baseline - y * self.em_y,
        )
    }
}

enum Mark {
    Glyph {
        space: GlyphSpace,
        outline: Arc<[Segment]>,
        ink: Ink,
        /// The character code rtex recorded for the glyph, for reverse search.
        code: u32,
        /// Advance width in page pixels, for word-gap detection.
        advance: f32,
    },
    Rule {
        rect: Rect,
        ink: Ink,
    },
    Image {
        rect: Rect,
        image: Arc<RenderImage>,
    },
}

/// A parsed link target from a PDF annotation attribute string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LinkTarget {
    /// External URI to open in the system browser.
    Uri(String),
    /// Named destination to scroll to within the document.
    Dest(String),
}

/// A clickable link annotation on a page: one or more rectangles (one per
/// line segment for multi-line links) and the parsed target.
#[derive(Clone)]
pub(crate) struct LinkAnnotation {
    pub(crate) rects: Vec<Rect>,
    pub(crate) target: LinkTarget,
}

/// A named destination position on a page, from a `pdf_dest` whatsit.
#[derive(Clone)]
pub(crate) struct Destination {
    pub(crate) name: String,
    /// Page-pixel position; kept for future within-page precision scrolling.
    #[allow(dead_code)]
    pub(crate) x: f32,
    #[allow(dead_code)]
    pub(crate) y: f32,
}

/// Parses a PDF annotation attribute string from a `pdf_start_link` whatsit
/// into a link target. Hyperref writes either `/A<</S/URI/URI(...)>>` for
/// external links or `/Dest(...)` / `/A<</S/GoTo/D(...)>>` for internal ones.
/// Keys are matched with their value delimiter to avoid confusing action type
/// names (`/S/URI`) with value keys (`/URI(...)`).
fn parse_link_attr(attr: &str) -> Option<LinkTarget> {
    // URI value: /URI( - the open paren distinguishes it from the /S/URI name.
    // `pos` points at `/`; skip the key but keep the `(` for the parser.
    if let Some(pos) = attr.find("/URI(") {
        return extract_pdf_paren_string(&attr[pos + 4..]).map(LinkTarget::Uri);
    }
    // Direct destination: /Dest( or /Dest/name
    if let Some(pos) = attr.find("/Dest(") {
        return extract_pdf_paren_string(&attr[pos + 5..]).map(LinkTarget::Dest);
    }
    if let Some(pos) = attr.find("/Dest/") {
        return extract_pdf_name(&attr[pos + 6..]).map(LinkTarget::Dest);
    }
    // GoTo action: /D( or /D/name inside /A<<...>>
    if let Some(pos) = attr.find("/D(") {
        return extract_pdf_paren_string(&attr[pos + 2..]).map(LinkTarget::Dest);
    }
    if let Some(pos) = attr.find("/D/") {
        return extract_pdf_name(&attr[pos + 3..]).map(LinkTarget::Dest);
    }
    None
}

/// Extracts a PDF literal string from the start of `input`, which must begin
/// with `(`. Handles balanced parens and backslash escapes.
fn extract_pdf_paren_string(input: &str) -> Option<String> {
    let body = input.strip_prefix('(')?;
    let mut depth = 1usize;
    let mut end = None;
    let mut escaped = false;
    for (i, c) in body.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let raw = &body[..end?];
    // Unescape PDF string escapes.
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// Extracts a PDF name from the start of `input` (no leading slash). The name
/// ends at the next delimiter.
fn extract_pdf_name(input: &str) -> Option<String> {
    let end = input
        .find(|c: char| c.is_whitespace() || matches!(c, '/' | '[' | ']' | '<' | '>' | '(' | ')'))
        .unwrap_or(input.len());
    (end > 0).then(|| input[..end].to_string())
}

/// Assembles raw link boundary events into clickable link annotations.
/// Starts and ends are matched stack-style (hyperref links do not nest).
/// Same-line links produce one rectangle using the row's vertical extent.
/// Multi-line links produce a single bounding rectangle spanning both
/// endpoints. Events that cannot be matched or whose attr holds no
/// recognised target are dropped.
fn compute_link_annotations(events: &[LinkEvent], rows: &[PageRow]) -> Vec<LinkAnnotation> {
    // Vertical extent for a baseline y: the row's bounds when found, else a
    // fixed padding around the baseline.
    let vertical_extent = |y: f32| -> (f32, f32) {
        rows.iter()
            .find(|row| {
                let bounds = row.geometry.bounds_at(row.geometry.x, row.geometry.y);
                y >= bounds.y && y < bounds.y + bounds.h
            })
            .map_or((y - 10., y + 3.), |row| {
                let bounds = row.geometry.bounds_at(row.geometry.x, row.geometry.y);
                (bounds.y, bounds.y + bounds.h)
            })
    };

    let mut links = Vec::new();
    let mut open: Vec<(f32, f32, String)> = Vec::new();
    for event in events {
        match event {
            LinkEvent::Start(x, y, attr) => open.push((*x, *y, attr.clone())),
            LinkEvent::End(x, y) => {
                let Some((start_x, start_y, attr)) = open.pop() else {
                    continue;
                };
                let Some(target) = parse_link_attr(&attr) else {
                    continue;
                };
                let (top, bottom) = if (start_y - y).abs() < 2.0 {
                    vertical_extent(*y)
                } else {
                    // Multi-line link: bounding box across both endpoints.
                    let (start_top, _) = vertical_extent(start_y);
                    let (_, end_bottom) = vertical_extent(*y);
                    (start_top, end_bottom)
                };
                let left = start_x.min(*x);
                let right = start_x.max(*x);
                links.push(LinkAnnotation {
                    rects: vec![Rect {
                        x: left,
                        y: top,
                        w: (right - left).max(1.),
                        h: (bottom - top).max(1.),
                    }],
                    target,
                });
            }
        }
    }
    links
}

/// Glyph outlines painted through GPUI's SVG sprite atlas. GPUI rasterizes each
/// distinct SVG once (resvg, at twice the device resolution) and reuses the
/// tile on every later frame, so repainting a page costs an atlas lookup per
/// glyph instead of rebuilding and re-binning thousands of vector paths.
/// Anything the SVG route cannot express falls back to the exact vector path.
#[derive(Default)]
struct GlyphSvgCache {
    shapes: HashMap<GlyphShape, Arc<GlyphShapeInfo>>,
    variants: HashMap<(GlyphShape, u32, u32), Arc<GlyphSvgVariant>>,
    /// Marks that could not take the SVG route and fell back to vector paths.
    #[cfg(test)]
    fallbacks: usize,
}

/// One outline at one glyph space. The outline address is stable for the
/// page's lifetime because the page's marks keep the `Arc` alive, and each
/// page owns a fresh cache, so a recycled address cannot hit a stale entry.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphShape {
    outline: usize,
    em_x: u32,
    em_y: u32,
    stretch: u32,
    slant: u32,
}

struct GlyphShapeInfo {
    /// Ink bounds in glyph-local logical pixels at zoom 1, y down, relative to
    /// the glyph origin. Control points are included, so the curves stay inside.
    bbox: (f32, f32, f32, f32),
    /// Content hash of the outline and glyph space, used in the atlas key so
    /// identical glyphs share one rasterized tile across pages and documents.
    hash: u64,
}

struct GlyphSvgVariant {
    key: SharedString,
    svg: String,
}

impl GlyphShape {
    fn of(space: &GlyphSpace, outline: &[Segment]) -> Self {
        Self {
            outline: outline.as_ptr() as usize,
            em_x: space.em_x.to_bits(),
            em_y: space.em_y.to_bits(),
            stretch: space.stretch.to_bits(),
            slant: space.slant.to_bits(),
        }
    }
}

fn glyph_shape_info(space: &GlyphSpace, outline: &[Segment]) -> GlyphShapeInfo {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    space.em_x.to_bits().hash(&mut hasher);
    space.em_y.to_bits().hash(&mut hasher);
    space.stretch.to_bits().hash(&mut hasher);
    space.slant.to_bits().hash(&mut hasher);
    let mut bounds = (
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    );
    for &segment in outline {
        std::mem::discriminant(&segment).hash(&mut hasher);
        let mut point = |x: f32, y: f32, hasher: &mut std::collections::hash_map::DefaultHasher| {
            x.to_bits().hash(hasher);
            y.to_bits().hash(hasher);
            let qx = (x * space.stretch + y * space.slant) * space.em_x;
            let qy = -y * space.em_y;
            bounds.0 = bounds.0.min(qx);
            bounds.1 = bounds.1.min(qy);
            bounds.2 = bounds.2.max(qx);
            bounds.3 = bounds.3.max(qy);
        };
        match segment {
            Segment::Move(x, y) | Segment::Line(x, y) => point(x, y, &mut hasher),
            Segment::Quad(cx, cy, x, y) => {
                point(cx, cy, &mut hasher);
                point(x, y, &mut hasher);
            }
            Segment::Cubic(ax, ay, bx, by, x, y) => {
                point(ax, ay, &mut hasher);
                point(bx, by, &mut hasher);
                point(x, y, &mut hasher);
            }
            Segment::Close => {}
        }
    }
    GlyphShapeInfo {
        bbox: (bounds.0, bounds.1, bounds.2 - bounds.0, bounds.3 - bounds.1),
        hash: hasher.finish(),
    }
}

/// The SVG for one outline at one raster size. The viewBox is exactly the
/// device-pixel size GPUI will request, so the rasterized tile fits the painted
/// bounds without rescaling; the outline is mapped onto that box.
fn build_glyph_svg(
    space: &GlyphSpace,
    outline: &[Segment],
    bbox: (f32, f32, f32, f32),
    w_dev: u32,
    h_dev: u32,
) -> String {
    let (bx, by, bw, bh) = bbox;
    let sx = w_dev as f32 / bw;
    let sy = h_dev as f32 / bh;
    let at = |x: f32, y: f32| {
        (
            ((x * space.stretch + y * space.slant) * space.em_x - bx) * sx,
            (-y * space.em_y - by) * sy,
        )
    };
    let mut d = String::new();
    for &segment in outline {
        match segment {
            Segment::Move(x, y) => {
                let (x, y) = at(x, y);
                d.push_str(&format!("M {x:.2} {y:.2} "));
            }
            Segment::Line(x, y) => {
                let (x, y) = at(x, y);
                d.push_str(&format!("L {x:.2} {y:.2} "));
            }
            Segment::Quad(cx, cy, x, y) => {
                let (cx, cy) = at(cx, cy);
                let (x, y) = at(x, y);
                d.push_str(&format!("Q {cx:.2} {cy:.2} {x:.2} {y:.2} "));
            }
            Segment::Cubic(ax, ay, bx, by, x, y) => {
                let (ax, ay) = at(ax, ay);
                let (bx, by) = at(bx, by);
                let (x, y) = at(x, y);
                d.push_str(&format!("C {ax:.2} {ay:.2} {bx:.2} {by:.2} {x:.2} {y:.2} "));
            }
            Segment::Close => d.push_str("Z "),
        }
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w_dev}\" height=\"{h_dev}\" viewBox=\"0 0 {w_dev} {h_dev}\"><path fill=\"#000\" fill-rule=\"nonzero\" d=\"{d}\"/></svg>"
    )
}

/// Paint-time inputs for the SVG glyph route, bundled to keep the helper's
/// signature readable.
struct GlyphPaint<'a> {
    paper: Bounds<Pixels>,
    zoom: f32,
    cache: &'a mut GlyphSvgCache,
}

/// Paint one glyph through the SVG sprite atlas. Returns false when the SVG
/// route cannot express this mark, so the caller falls back to the vector path.
fn paint_glyph_svg(
    window: &mut Window,
    cx: &App,
    paint: &mut GlyphPaint,
    space: &GlyphSpace,
    outline: &[Segment],
    ink: Ink,
) -> bool {
    // Larger marks fall back to vector paths, which handle them fine. The cap
    // bounds one atlas tile at 2048x2048 bytes (GPUI rasterizes at twice the
    // requested size); max zoom 2.0 on a 2x display puts ordinary glyphs far
    // below it.
    const MAX_RASTER_SIDE: f32 = 1024.;
    if outline.is_empty() {
        return false;
    }
    let scale_factor = window.scale_factor();
    let shape = GlyphShape::of(space, outline);
    let info = paint
        .cache
        .shapes
        .entry(shape)
        .or_insert_with(|| Arc::new(glyph_shape_info(space, outline)));
    let (bx, by, bw, bh) = info.bbox;
    let w_dev = (bw * paint.zoom * scale_factor).round();
    let h_dev = (bh * paint.zoom * scale_factor).round();
    if !(bw > 0.
        && bh > 0.
        && (1. ..=MAX_RASTER_SIDE).contains(&w_dev)
        && (1. ..=MAX_RASTER_SIDE).contains(&h_dev))
    {
        return false;
    }
    let (w_dev, h_dev) = (w_dev as u32, h_dev as u32);
    let variant = paint
        .cache
        .variants
        .entry((shape, w_dev, h_dev))
        .or_insert_with(|| {
            Arc::new(GlyphSvgVariant {
                key: format!("lustrine-glyph-{:016x}-{w_dev}x{h_dev}", info.hash).into(),
                svg: build_glyph_svg(space, outline, info.bbox, w_dev, h_dev),
            })
        });
    // Snap the origin to the device pixel grid, as GPUI does for all sprites.
    let origin_x = (f32::from(paint.paper.origin.x) + (space.x + bx) * paint.zoom) * scale_factor;
    let origin_y =
        (f32::from(paint.paper.origin.y) + (space.baseline + by) * paint.zoom) * scale_factor;
    let bounds = Bounds::new(
        point(
            px(origin_x.round() / scale_factor),
            px(origin_y.round() / scale_factor),
        ),
        size(
            px(w_dev as f32 / scale_factor),
            px(h_dev as f32 / scale_factor),
        ),
    );
    window
        .paint_svg(
            bounds,
            variant.key.clone(),
            Some(variant.svg.as_bytes()),
            TransformationMatrix::unit(),
            Hsla::from(Rgba {
                r: ink.0,
                g: ink.1,
                b: ink.2,
                a: 1.,
            }),
            cx,
        )
        .is_ok()
}

impl DisplayList {
    fn parse<'de>(
        value: impl serde::Deserializer<'de, Error = serde_json::Error>,
        kind: &str,
    ) -> Result<Self, String> {
        let dl = Self::deserialize(value).map_err(|e| format!("Invalid rtex display list: {e}"))?;
        if dl.kind != kind || dl.unit != "sp" || !dl.flags.is_empty() || dl.inserts != 0 {
            return Err(format!(
                "The native preview requires an exact rtex {kind} list in TeX scaled points, without inserts."
            ));
        }
        if dl.fonts.len() > MAX_FONTS || dl.images_info.len() > MAX_IMAGES {
            return Err("The display list has too many font or image resources.".into());
        }
        check_complexity(
            dl.other.len()
                + dl.lines.len()
                + dl.lines.iter().map(|row| row.items.len()).sum::<usize>(),
            0,
        )?;
        for font in dl.fonts.values() {
            font.validate()?;
        }
        Ok(dl)
    }
}

fn check_complexity(records: usize, segments: usize) -> Result<(), String> {
    if records > MAX_RECORDS || segments > MAX_PAGE_SEGMENTS {
        return Err("The display list is too complex for the native preview.".into());
    }
    Ok(())
}

/// A preview hit-test result: the painted row's capture unit and row index,
/// and the word under the point when its glyphs carry character codes.
pub(crate) struct RowHit {
    pub(crate) unit: i64,
    pub(crate) row: i32,
    pub(crate) word: Option<String>,
}

/// A double-click report: the hit row and the click point in unscaled page
/// coordinates.
type LocateCallback = dyn Fn(RowHit, Point<Pixels>, &mut Window, &mut App);

/// The source text a typeset character code stands for. Ligatures, dashes, and
/// quotes typeset from their LaTeX source forms; other codes are the character
/// itself. `None` when the code is not a printable character.
fn source_form(code: u32) -> Option<String> {
    let text = match code {
        0xFB00 => "ff",
        0xFB01 => "fi",
        0xFB02 => "fl",
        0xFB03 => "ffi",
        0xFB04 => "ffl",
        0xFB05 | 0xFB06 => "st",
        0x2010 | 0x2011 => "-",
        0x2013 => "--",
        0x2014 => "---",
        0x2018 => "`",
        0x2019 => "'",
        0x201C => "``",
        0x201D => "''",
        _ => {
            return char::from_u32(code)
                .filter(|c| !c.is_control())
                .map(|c| c.to_string());
        }
    };
    Some(text.into())
}

/// The word under `x` among a row's glyphs as (origin x, advance, character
/// code, em size) in page pixels. A gap beyond a fraction of the em size
/// starts a new word; the run containing `x`, else the nearest, supplies the
/// word's source text. `None` when no run exists or a glyph in it has no
/// printable code.
fn word_at(glyphs: &[(f32, f32, u32, f32)], x: f32) -> Option<String> {
    const GAP: f32 = 0.15;
    if glyphs.is_empty() {
        return None;
    }
    let mut runs: Vec<(f32, f32, usize, usize)> = Vec::new();
    let mut first = 0;
    for i in 1..glyphs.len() {
        let (prev_x, prev_advance, _, prev_em) = glyphs[i - 1];
        let (x, _, _, em) = glyphs[i];
        if x - (prev_x + prev_advance) > GAP * prev_em.max(em) {
            runs.push((glyphs[first].0, glyphs[i - 1].0 + glyphs[i - 1].1, first, i));
            first = i;
        }
    }
    let last = glyphs.len();
    runs.push((
        glyphs[first].0,
        glyphs[last - 1].0 + glyphs[last - 1].1,
        first,
        last,
    ));
    let distance = |run: &(f32, f32, usize, usize), x: f32| {
        if x < run.0 {
            run.0 - x
        } else if x > run.1 {
            x - run.1
        } else {
            0.
        }
    };
    let &(.., first, last) = runs
        .iter()
        .find(|run| x >= run.0 && x <= run.1)
        .or_else(|| {
            runs.iter()
                .min_by(|a, b| distance(a, x).total_cmp(&distance(b, x)))
        })?;
    let mut word = String::new();
    for (_, _, code, _) in &glyphs[first..last] {
        word.push_str(&source_form(*code)?);
    }
    (!word.is_empty()).then_some(word)
}

/// The word under `x` among a marks list's glyphs.
fn word_at_marks(marks: &Marks, x: f32) -> Option<String> {
    let mut glyphs: Vec<(f32, f32, u32, f32)> = marks
        .list
        .iter()
        .filter_map(|mark| match mark {
            Mark::Glyph {
                space,
                code,
                advance,
                ..
            } => Some((space.x, *advance, *code, space.em_x)),
            _ => None,
        })
        .collect();
    glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
    word_at(&glyphs, x)
}

/// Whether any glyph's ink contains `y` (page pixels, y down).
fn marks_contain_y(marks: &Marks, y: f32) -> bool {
    marks.list.iter().any(|mark| match mark {
        Mark::Glyph { space, outline, .. } => {
            let bbox = glyph_shape_info(space, outline).bbox;
            let top = space.baseline + bbox.1;
            y >= top && y < top + bbox.3
        }
        _ => false,
    })
}

/// The ink of the glyph nearest to (`x`, `y`) among a marks list's glyphs,
/// considering only glyphs whose vertical extent contains `y`. Horizontal
/// distance is measured to the glyph's advance box. `None` when no glyph
/// shares the row's vertical band.
fn ink_at_marks(marks: &Marks, x: f32, y: f32) -> Option<Ink> {
    let mut best: Option<(f32, Ink)> = None;
    for mark in marks.list.iter() {
        let Mark::Glyph {
            space,
            outline,
            ink,
            advance,
            ..
        } = mark
        else {
            continue;
        };
        let bbox = glyph_shape_info(space, outline).bbox;
        let top = space.baseline + bbox.1;
        if y < top || y >= top + bbox.3 {
            continue;
        }
        let left = space.x;
        let right = space.x + advance.max(bbox.2);
        let distance = if x < left {
            left - x
        } else if x > right {
            x - right
        } else {
            0.
        };
        if best.is_none_or(|(best_distance, _)| distance < best_distance) {
            best = Some((distance, *ink));
        }
    }
    best.map(|(_, ink)| ink)
}

impl Page {
    #[cfg(test)]
    pub(crate) fn decode(value: Value) -> Result<Self, String> {
        Self::decode_cached(value, &mut FontCache::default())
    }

    pub(crate) fn decode_cached(value: Value, fonts: &mut FontCache) -> Result<Self, String> {
        let dl = DisplayList::parse(value, "page")?;
        let (Some(w @ 1..), Some(h @ 1..)) = (dl.page_width, dl.page_height) else {
            return Err("The preview requires valid rtex page dimensions.".into());
        };
        let mut decoder = Decoder::new(&dl, fonts);
        let other = decoder.marks(&dl.other, (0., 0.))?;
        let mut rows = Vec::with_capacity(dl.lines.len());
        for row in &dl.lines {
            let ink = decoder.graphics.ink;
            let starts_in_scope = decoder.graphics.scoped();
            let marks = decoder.marks(&row.items, (0., 0.))?;
            rows.push(PageRow {
                unit: row.unit,
                row: row.row,
                geometry: row.geometry,
                ink,
                // Replacing a color stack operation or part of an open graphics
                // scope could change the appearance of later, retained marks.
                patchable: !starts_in_scope
                    && !decoder.graphics.scoped()
                    && !row
                        .items
                        .iter()
                        .any(|item| matches!(item.get(0).and_then(Value::as_str), Some("c" | "i"))),
                marks,
            });
        }
        decoder.graphics.finish()?;
        let mut ids = std::collections::HashSet::new();
        let images = std::iter::once(&other)
            .chain(rows.iter().map(|row| &row.marks))
            .flat_map(|marks| marks.list.iter())
            .filter_map(|mark| match mark {
                Mark::Image { image, .. } if ids.insert(image.id) => Some(image.clone()),
                _ => None,
            })
            .collect();
        let links = compute_link_annotations(&decoder.link_events, &rows);
        let destinations = decoder
            .destinations
            .iter()
            .map(|(x, y, name)| Destination {
                name: name.clone(),
                x: *x,
                y: *y,
            })
            .collect();
        Ok(Self {
            width: sp(w),
            height: sp(h),
            other,
            rows,
            images,
            provisional: Vec::new(),
            glyph_svgs: Mutex::new(GlyphSvgCache::default()),
            links,
            destinations,
        })
    }

    #[cfg(test)]
    pub(crate) fn has_blue_glyphs(&self) -> bool {
        std::iter::once(&self.other)
            .chain(self.rows.iter().map(|row| &row.marks))
            .flat_map(|marks| marks.list.iter())
            .any(|mark| {
                matches!(
                    mark,
                    Mark::Glyph {
                        ink: Ink(0., 0., 1.),
                        ..
                    }
                )
            })
    }

    pub(crate) fn images(&self) -> &[Arc<RenderImage>] {
        &self.images
    }

    pub(crate) fn logical_size(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    /// `unit` is the capture ID on the page lines, not the session's source `par_id`.
    pub(crate) fn contains_unit(&self, unit: i64) -> bool {
        unit > 0 && self.rows.iter().any(|row| row.unit == unit)
    }

    /// Hit-test a page-local point (unscaled pixels, y down from the page's top
    /// left), topmost first, mirroring `paint`: the painted row's capture unit
    /// and row index, plus the word under the point when its glyphs carry
    /// character codes. Provisional rows report row index 0.
    pub(crate) fn hit(&self, point: Point<Pixels>) -> Option<RowHit> {
        let (x, y) = (f32::from(point.x), f32::from(point.y));
        for paragraph in self.provisional.iter().rev() {
            if paragraph.area.contains(x, y) {
                let word = paragraph
                    .rows
                    .iter()
                    .find(|marks| marks_contain_y(marks, y))
                    .and_then(|marks| word_at_marks(marks, x));
                return Some(RowHit {
                    unit: paragraph.unit,
                    row: 0,
                    word,
                });
            }
        }
        let row = self.rows.iter().rev().find(|row| {
            row.unit > 0
                && !self.provisional.iter().any(|p| p.unit == row.unit)
                && row
                    .geometry
                    .bounds_at(row.geometry.x, row.geometry.y)
                    .contains(x, y)
        })?;
        Some(RowHit {
            unit: row.unit,
            row: row.row,
            word: word_at_marks(&row.marks, x),
        })
    }

    /// Hit-test for a clickable link at a page-local point. Returns the row
    /// hit only when the glyph under the point carries a non-black ink color,
    /// which is how hyperref's `colorlinks` paints link text in the display
    /// list. Black body text and non-glyph marks return `None`.
    pub(crate) fn link_at(&self, point: Point<Pixels>) -> Option<RowHit> {
        let (x, y) = (f32::from(point.x), f32::from(point.y));
        for paragraph in self.provisional.iter().rev() {
            if paragraph.area.contains(x, y) {
                let marks = paragraph
                    .rows
                    .iter()
                    .find(|marks| marks_contain_y(marks, y))?;
                let ink = ink_at_marks(marks, x, y)?;
                if ink.is_black() {
                    return None;
                }
                return Some(RowHit {
                    unit: paragraph.unit,
                    row: 0,
                    word: word_at_marks(marks, x),
                });
            }
        }
        let row = self.rows.iter().rev().find(|row| {
            row.unit > 0
                && !self.provisional.iter().any(|p| p.unit == row.unit)
                && row
                    .geometry
                    .bounds_at(row.geometry.x, row.geometry.y)
                    .contains(x, y)
        })?;
        let ink = ink_at_marks(&row.marks, x, y)?;
        if ink.is_black() {
            return None;
        }
        Some(RowHit {
            unit: row.unit,
            row: row.row,
            word: word_at_marks(&row.marks, x),
        })
    }

    /// The capture unit painted at a page-local point.
    #[cfg(test)]
    pub(crate) fn unit_at(&self, point: Point<Pixels>) -> Option<i64> {
        self.hit(point).map(|hit| hit.unit)
    }

    /// Hit-test for a captured link annotation at a page-local point. Returns
    /// the link whose rectangle contains the point, when the compat-patched
    /// capture supplied `pdf_start_link`/`pdf_end_link` data.
    pub(crate) fn link_annot_at(&self, point: Point<Pixels>) -> Option<&LinkAnnotation> {
        let (x, y) = (f32::from(point.x), f32::from(point.y));
        self.links
            .iter()
            .find(|link| link.rects.iter().any(|rect| rect.contains(x, y)))
    }

    /// The named destinations captured on this page.
    pub(crate) fn destinations(&self) -> &[Destination] {
        &self.destinations
    }

    /// Every glyph's (character code, origin x, baseline) in page pixels.
    #[cfg(test)]
    pub(crate) fn debug_glyphs(&self) -> Vec<(u32, f32, f32)> {
        self.rows
            .iter()
            .flat_map(|row| row.marks.list.iter())
            .filter_map(|mark| match mark {
                Mark::Glyph { space, code, .. } => Some((*code, space.x, space.baseline)),
                _ => None,
            })
            .collect()
    }

    /// The base rows of a capture unit as (row index, x, width) in page pixels,
    /// in reading order, for estimating click progress through the unit.
    pub(crate) fn unit_row_geometries(&self, unit: i64) -> Vec<(i32, f32, f32)> {
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|row| row.unit == unit)
            .map(|row| (row.row, sp(row.geometry.x), sp(row.geometry.w)))
            .collect();
        rows.sort_by_key(|(row, _, _)| *row);
        rows
    }

    pub(crate) fn anchored_unit(&self, placements: &[RowPlacement]) -> Option<i64> {
        let first = placements.first()?;
        let matches = |row: &PageRow, placement: &RowPlacement| {
            row.unit > 0
                && row.row == placement.row
                && (row.geometry.x, row.geometry.y) == (placement.x, placement.baseline)
        };
        let mut candidates = self.rows.iter().filter(|row| matches(row, first));
        let unit = candidates.next()?.unit;
        if candidates.next().is_some() {
            return None;
        }
        placements
            .iter()
            .all(|placement| {
                self.rows
                    .iter()
                    .any(|row| row.unit == unit && matches(row, placement))
            })
            .then_some(unit)
    }

    #[cfg(test)]
    pub(crate) fn replace_unit(
        &self,
        unit: i64,
        dl: &Value,
        rows: &[RowPlacement],
    ) -> Result<Self, String> {
        self.replace_unit_cached(unit, dl, rows, &mut FontCache::default())
    }

    /// Stage a replacement on one page. The caller validates all fragments and
    /// commits the staged pages together. `self` is unchanged even on error.
    pub(crate) fn replace_unit_cached(
        &self,
        unit: i64,
        dl: &Value,
        rows: &[RowPlacement],
        fonts: &mut FontCache,
    ) -> Result<Self, String> {
        const GEOMETRY: &str =
            "Live update changed the unit's anchored row geometry; waiting for a full layout.";
        if unit <= 0
            || rows.is_empty()
            || rows.len() > self.rows.len()
            || self.provisional.iter().any(|p| p.unit == unit)
        {
            return Err(GEOMETRY.into());
        }
        let mut placements = HashMap::with_capacity(rows.len());
        for placement in rows {
            if placement.row <= 0 || placements.insert(placement.row, *placement).is_some() {
                return Err(GEOMETRY.into());
            }
        }
        let dl = DisplayList::parse(dl, "paragraph")?;
        let mut decoder = Decoder::paragraph(&dl, fonts)?;
        let mut replacements = HashMap::with_capacity(rows.len());
        for old in self.rows.iter().filter(|row| row.unit == unit) {
            let placement = placements.remove(&old.row).ok_or(GEOMETRY)?;
            let line = dl.lines.get(placement.row as usize - 1).ok_or(GEOMETRY)?;
            if (placement.x, placement.baseline) != (old.geometry.x, old.geometry.y)
                || line.geometry.extent() != old.geometry.extent()
                || self.provisional.iter().any(|p| {
                    p.area
                        .overlaps(old.geometry.bounds_at(placement.x, placement.baseline))
                })
            {
                return Err(GEOMETRY.into());
            }
            if !old.patchable || old.ink != decoder.graphics.ink {
                return Err("Live update does not match the page's graphics state; waiting for a full layout.".into());
            }
            replacements.insert(placement.row, placement);
        }
        if !placements.is_empty() {
            return Err(GEOMETRY.into());
        }
        let mut selected = HashMap::with_capacity(rows.len());
        let mut previous = None;
        let offset = |p: RowPlacement, g: RowGeometry| {
            (
                i64::from(p.x) - i64::from(g.x),
                i64::from(p.baseline) - i64::from(g.y),
            )
        };
        for (index, line) in dl.lines.iter().enumerate() {
            if line.unit != 0
                || line.row != 0
                || line
                    .items
                    .iter()
                    .any(|item| matches!(item.get(0).and_then(Value::as_str), Some("c" | "i")))
            {
                return Err("Live update uses color-stack operations, images, or page rows; waiting for a full layout.".into());
            }
            // Fragment indices are 1-based positions in dl.lines, not Line.i.
            let row = index as i32 + 1;
            let placement = replacements.get(&row);
            let delta = if let Some(p) = placement {
                let delta = offset(*p, line.geometry);
                // As in rtex, consecutive rows on this page with increasing
                // baselines share an anchor. A page/column break can reset it.
                if let Some((prev_row, prev_baseline, prev_delta)) = previous
                    && prev_row + 1 == row
                    && p.baseline > prev_baseline
                    && delta != prev_delta
                {
                    return Err(GEOMETRY.into());
                }
                previous = Some((row, p.baseline, delta));
                (delta.0 as f64, delta.1 as f64)
            } else {
                (0., 0.)
            };
            let marks = decoder.marks(&line.items, delta)?;
            if decoder.graphics.scoped() {
                return Err(
                    "Live update uses a graphics scope across rows; waiting for a full layout."
                        .into(),
                );
            }
            if placement.is_some() {
                selected.insert(row, marks);
            }
        }
        decoder.graphics.finish()?;
        let page_rows: Vec<_> = self
            .rows
            .iter()
            .map(|old| {
                let mut row = old.clone();
                if old.unit == unit {
                    row.marks = selected.remove(&old.row).ok_or(GEOMETRY)?;
                }
                Ok(row)
            })
            .collect::<Result<_, String>>()?;
        self.with_patches(page_rows, self.provisional.clone())
    }

    /// Display a complete, single-page paragraph at its verified first-row anchor.
    /// Keep the captured rows for future anchoring; only the painted snapshot is provisional.
    pub(crate) fn replace_provisional_unit(
        &self,
        unit: i64,
        dl: &Value,
        placements: &[RowPlacement],
        fonts: &mut FontCache,
    ) -> Result<Self, String> {
        const UNSAFE: &str = "Cannot place the provisional paragraph on the current page.";
        let first = placements.first().filter(|p| p.row == 1).ok_or(UNSAFE)?;
        if self.anchored_unit(std::slice::from_ref(first)) != Some(unit) {
            return Err(UNSAFE.into());
        }
        let dl = DisplayList::parse(dl, "paragraph")?;
        if dl.lines.len() != placements.len() {
            return Err(UNSAFE.into());
        }
        let mut decoder = Decoder::paragraph(&dl, fonts)?;
        let mut old = self.rows.iter().skip_while(|r| r.unit != unit);
        let mut last_baseline = None;
        for (index, row) in old.by_ref().take_while(|r| r.unit == unit).enumerate() {
            if i32::try_from(index + 1).ok() != Some(row.row)
                || last_baseline.is_some_and(|y| y >= row.geometry.y)
                || !row.patchable
                || row.ink != decoder.graphics.ink
            {
                return Err(UNSAFE.into());
            }
            last_baseline = Some(row.geometry.y);
        }
        if old.any(|r| r.unit == unit) {
            return Err(UNSAFE.into());
        }

        let offset = |p: &RowPlacement, g: RowGeometry| {
            (
                f64::from(p.x) - f64::from(g.x),
                f64::from(p.baseline) - f64::from(g.y),
            )
        };
        let delta = offset(first, dl.lines[0].geometry);
        let mut last_baseline = None;
        let mut area: Option<Rect> = None;
        let mut rows = Vec::with_capacity(dl.lines.len());
        for (index, (line, placement)) in dl.lines.iter().zip(placements).enumerate() {
            let geometry = line.geometry;
            if i32::try_from(index + 1).ok() != Some(placement.row)
                || last_baseline.is_some_and(|y| y >= placement.baseline)
                || offset(placement, geometry) != delta
                || line.unit != 0
                || line.row != 0
                || line.items.iter().any(|item| {
                    !matches!(item.get(0).and_then(Value::as_str), Some("g" | "r" | "m"))
                })
                || geometry.w <= 0
                || geometry.h < 0
                || geometry.d < 0
            {
                return Err(UNSAFE.into());
            }
            let bounds = geometry.bounds_at(placement.x, placement.baseline);
            if bounds.x < 0.
                || bounds.y < 0.
                || bounds.x + bounds.w > self.width
                || bounds.y + bounds.h > self.height
            {
                return Err(UNSAFE.into());
            }
            area = Some(area.map_or(bounds, |area| area.union(bounds)));
            last_baseline = Some(placement.baseline);
            rows.push(decoder.marks(&line.items, delta)?);
        }
        decoder.graphics.finish()?;
        let area = area.ok_or(UNSAFE)?;
        if self
            .provisional
            .iter()
            .any(|p| p.unit == unit || p.area.overlaps(area))
        {
            return Err(UNSAFE.into());
        }
        let mut provisional = self.provisional.clone();
        provisional.push(Arc::new(Provisional { unit, area, rows }));
        self.with_patches(self.rows.clone(), provisional)
    }

    fn with_patches(
        &self,
        rows: Vec<PageRow>,
        provisional: Vec<Arc<Provisional>>,
    ) -> Result<Self, String> {
        let (records, segments) = rows
            .iter()
            .map(|r| &r.marks)
            .chain(provisional.iter().flat_map(|p| &p.rows))
            .fold(
                (self.other.records, self.other.segments),
                |(records, segments), marks| {
                    (records + 1 + marks.records, segments + marks.segments)
                },
            );
        check_complexity(records, segments)?;
        Ok(Self {
            width: self.width,
            height: self.height,
            other: self.other.clone(),
            rows,
            images: self.images.clone(),
            provisional,
            glyph_svgs: Mutex::new(GlyphSvgCache::default()),
            links: self.links.clone(),
            destinations: self.destinations.clone(),
        })
    }

    #[cfg_attr(not(test), allow(dead_code))] // Kept for render benchmarks.
    pub(crate) fn at_scale(self: &Arc<Self>, scale: f32) -> impl IntoElement {
        self.scaled(scale, None, None)
    }

    /// Like `at_scale`, but a left-button double-click on a painted row reports
    /// the hit row and the click point in unscaled page coordinates, and a
    /// single click on a non-black (hyperref-colored) glyph reports a link hit.
    pub(crate) fn at_scale_locatable(
        self: &Arc<Self>,
        scale: f32,
        on_locate: impl Fn(RowHit, Point<Pixels>, &mut Window, &mut App) + 'static,
        on_link: impl Fn(RowHit, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        self.scaled(scale, Some(Rc::new(on_locate)), Some(Rc::new(on_link)))
    }

    fn scaled(
        self: &Arc<Self>,
        scale: f32,
        on_locate: Option<Rc<LocateCallback>>,
        on_link: Option<Rc<LocateCallback>>,
    ) -> impl IntoElement {
        let page = self.clone();
        let (w, h) = self.logical_size();
        let (w, h) = (w * scale, h * scale);
        let (w, h) = if w.is_finite() && h.is_finite() && scale > 0. {
            (w, h)
        } else {
            (0., 0.)
        };
        let prepaint_locate = on_locate.clone();
        let prepaint_link = on_link.clone();
        canvas(
            move |bounds, window, _| {
                let hitbox = (prepaint_locate.is_some() || prepaint_link.is_some())
                    .then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal));
                (bounds, hitbox)
            },
            move |_, (bounds, hitbox): (Bounds<Pixels>, Option<Hitbox>), window, cx| {
                if w > 0. && h > 0. {
                    page.paint(
                        Bounds::new(bounds.origin, size(px(w), px(h))),
                        scale,
                        window,
                        cx,
                    );
                }
                if let Some(hitbox) = hitbox {
                    let on_locate = on_locate.clone();
                    let on_link = on_link.clone();
                    let page = page.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && event.button == MouseButton::Left
                            && scale > 0.
                            && hitbox.id.is_hovered(window)
                        {
                            let x = (f32::from(event.position.x)
                                - f32::from(hitbox.bounds.origin.x))
                                / scale;
                            let y = (f32::from(event.position.y)
                                - f32::from(hitbox.bounds.origin.y))
                                / scale;
                            let point = point(px(x), px(y));
                            if event.click_count >= 2 {
                                if let (Some(on_locate), Some(hit)) = (&on_locate, page.hit(point))
                                {
                                    on_locate(hit, point, window, cx);
                                }
                            } else if event.click_count == 1
                                && let Some(on_link) = &on_link
                            {
                                // Fire on captured link annotations (actual link
                                // data) or on non-black glyphs (color heuristic
                                // fallback). The host re-hit-tests for annotations.
                                let color_hit = page.link_at(point);
                                if page.link_annot_at(point).is_some() || color_hit.is_some() {
                                    on_link(
                                        color_hit.unwrap_or(RowHit {
                                            unit: 0,
                                            row: 0,
                                            word: None,
                                        }),
                                        point,
                                        window,
                                        cx,
                                    );
                                }
                            }
                        }
                    });
                }
            },
        )
        .w(px(w))
        .h(px(h))
        .flex_shrink_0()
    }

    fn paint(&self, paper: Bounds<Pixels>, scale: f32, window: &mut Window, cx: &App) {
        window.with_content_mask(Some(ContentMask { bounds: paper }), |window| {
            window.paint_quad(fill(paper, rgb(0xffffff)));
            let at = |x: f32, y: f32| paper.origin + point(px(x * scale), px(y * scale));
            let rectangle =
                |r: &Rect| Bounds::new(at(r.x, r.y), size(px(r.w * scale), px(r.h * scale)));
            let color = |Ink(r, g, b)| Rgba { r, g, b, a: 1. };
            let mut cache = self.glyph_svgs.lock().expect("glyph SVG cache poisoned");
            let mut glyph_paint = GlyphPaint {
                paper,
                zoom: scale,
                cache: &mut cache,
            };
            let paint_marks = |marks: &Marks, paint: &mut GlyphPaint, window: &mut Window| {
                for mark in marks.list.iter() {
                    match mark {
                        Mark::Rule { rect, ink } => {
                            window.paint_quad(fill(rectangle(rect), color(*ink)))
                        }
                        Mark::Glyph {
                            space,
                            outline,
                            ink,
                            ..
                        } => {
                            let painted = paint_glyph_svg(window, cx, paint, space, outline, *ink);
                            #[cfg(test)]
                            if !painted {
                                paint.cache.fallbacks += 1;
                            }
                            if !painted
                                && let Some(path) = glyph_path(outline, |x, y| {
                                    let (x, y) = space.at(x, y);
                                    at(x, y)
                                })
                            {
                                window.paint_path(path, color(*ink));
                            }
                        }
                        Mark::Image { rect, image } => {
                            let bounds = rectangle(rect);
                            if let Err(error) = window.paint_image(
                                paper,
                                bounds,
                                Corners::default(),
                                image.clone(),
                                0,
                                false,
                            ) {
                                eprintln!("Could not paint rtex image: {error}");
                            }
                        }
                    }
                }
            };
            paint_marks(&self.other, &mut glyph_paint, window);
            for row in &self.rows {
                if !self.provisional.iter().any(|p| p.unit == row.unit) {
                    paint_marks(&row.marks, &mut glyph_paint, window);
                }
            }
            for paragraph in &self.provisional {
                // Until pagination catches up, obscure stale ink where new rows would overlap it.
                window.paint_quad(fill(rectangle(&paragraph.area), rgb(0xffffff)));
                for row in &paragraph.rows {
                    paint_marks(row, &mut glyph_paint, window);
                }
            }
        });
    }
}

/// A raw link boundary event from the compat-patched capture, in page pixels.
enum LinkEvent {
    /// `pdf_start_link`: (x, y, attr) where the link's clickable area begins.
    Start(f32, f32, String),
    /// `pdf_end_link`: (x, y) where it ends.
    End(f32, f32),
}

struct Decoder<'list, 'cache> {
    dl: &'list DisplayList,
    assets: Assets<'list, 'cache>,
    graphics: Graphics,
    segments: usize,
    /// Raw link boundary events in encounter order, for rectangle assembly.
    link_events: Vec<LinkEvent>,
    /// Raw `pdf_dest` events: (x, y, name) in page pixels.
    destinations: Vec<(f32, f32, String)>,
}

impl<'list, 'cache> Decoder<'list, 'cache> {
    fn new(dl: &'list DisplayList, fonts: &'cache mut FontCache) -> Self {
        Self {
            dl,
            assets: Assets::new(fonts),
            graphics: Graphics::default(),
            segments: 0,
            link_events: Vec::new(),
            destinations: Vec::new(),
        }
    }

    fn paragraph(dl: &'list DisplayList, fonts: &'cache mut FontCache) -> Result<Self, String> {
        // Binary paragraph lists may initialize stack-0 color but must not supply unanchored ink.
        if dl.other.len() > 1
            || dl.other.iter().any(|item| {
                let record = ColorRecord::deserialize(item);
                !matches!(record, Ok(("c", 0, Some(0), _)))
            })
        {
            return Err(
                "Live update has unanchored drawing or color state; waiting for a full layout."
                    .into(),
            );
        }
        let mut decoder = Self::new(dl, fonts);
        decoder.marks(&dl.other, (0., 0.))?;
        Ok(decoder)
    }

    fn marks(&mut self, items: &[Value], (dx, dy): (f64, f64)) -> Result<Marks, String> {
        let mut marks = Vec::new();
        let initial_segments = self.segments;
        for item in items {
            let tag = item.get(0).and_then(Value::as_str);
            let invalid = |e| format!("Invalid rtex {tag:?} item: {e}");
            let transform = self.graphics.transform;
            let at = |x, y| {
                let (x, y) = transform.at(x, y);
                (sp(x + dx), sp(y + dy))
            };
            let rectangle = |x, y, w, h| {
                let (x, y) = at(x, y);
                Rect {
                    x,
                    y,
                    w: sp(f64::from(w) * transform.sx),
                    h: sp(f64::from(h) * transform.sy),
                }
            };
            let ink = self.graphics.ink;
            match tag {
                Some("g") => {
                    let (_, font, slot, index, x, y, advance, expansion) =
                        GlyphRecord::deserialize(item).map_err(invalid)?;
                    let font = self
                        .dl
                        .fonts
                        .get(&font)
                        .ok_or("A glyph references a missing font.")?;
                    let index = font.glyph_key(slot, index)?;
                    let (stretch, slant) = font.horizontal(expansion)?;
                    let outline = self.assets.glyph(font, index)?;
                    if !outline.is_empty() {
                        self.segments += outline.len();
                        check_complexity(0, self.segments)?;
                        let (x, baseline) = at(x, y);
                        marks.push(Mark::Glyph {
                            space: GlyphSpace {
                                x,
                                baseline,
                                em_x: sp(font.size * transform.sx),
                                em_y: sp(font.size * transform.sy),
                                stretch: stretch as f32,
                                slant: slant as f32,
                            },
                            outline,
                            ink,
                            code: slot,
                            advance: sp(f64::from(advance) * transform.sx),
                        });
                    }
                }
                Some("r") => {
                    let (_, x, y, w, h) = RuleRecord::deserialize(item).map_err(invalid)?;
                    if w > 0 && h > 0 {
                        marks.push(Mark::Rule {
                            rect: rectangle(x, y, w, h),
                            ink,
                        });
                    }
                }
                Some("i") => {
                    let (_, id, x, y, w, h) = ImageRecord::deserialize(item).map_err(invalid)?;
                    if w <= 0 || h <= 0 {
                        return Err(
                            "Invalid rtex image rectangle; the page needs PDF rendering.".into(),
                        );
                    }
                    let info = self
                        .dl
                        .images_info
                        .get(&id)
                        .ok_or("Image resource is missing from the rtex display list.")?;
                    let image = self.assets.image(info)?;
                    marks.push(Mark::Image {
                        rect: rectangle(x, y, w, h),
                        image,
                    });
                }
                Some("c") => {
                    let (_, id, cmd, data) = ColorRecord::deserialize(item).map_err(invalid)?;
                    self.graphics.color(id, cmd, data)?;
                }
                Some("M") => {
                    let (_, op, x, y, data) = MatrixRecord::deserialize(item).map_err(invalid)?;
                    self.graphics.matrix(op, x, y, data)?;
                }
                Some("m") => {} // Math boundaries are metadata, not visible marks.
                Some("L") => {
                    // Link boundary from the compat-patched capture: ["L", kind, x, y, attr].
                    let (_, kind, x, y, attr) = LinkRecord::deserialize(item).map_err(invalid)?;
                    let (px, py) = at(x, y);
                    match kind {
                        "start" => {
                            self.link_events
                                .push(LinkEvent::Start(px, py, attr.to_string()))
                        }
                        "end" => self.link_events.push(LinkEvent::End(px, py)),
                        _ => {
                            return Err(format!("Invalid rtex link kind {kind:?}."));
                        }
                    }
                }
                Some("D") => {
                    // Named destination from the compat-patched capture: ["D", x, y, name].
                    let (_, x, y, name) = DestRecord::deserialize(item).map_err(invalid)?;
                    let (px, py) = at(x, y);
                    self.destinations.push((px, py, name.to_string()));
                }
                _ => {
                    return Err(format!(
                        "Unsupported rtex operation ({tag:?}); the page needs PDF rendering."
                    ));
                }
            }
        }
        Ok(Marks {
            list: marks.into(),
            records: items.len(),
            segments: self.segments - initial_segments,
        })
    }
}

type GlyphRecord<'a> = (&'a str, u32, u32, Option<u16>, i32, i32, i32, i32);
type RuleRecord<'a> = (&'a str, i32, i32, i32, i32);
type ImageRecord<'a> = (&'a str, i32, i32, i32, i32, i32);
type ColorRecord<'a> = (&'a str, u16, Option<u8>, &'a str);
type MatrixRecord<'a> = (&'a str, &'a str, i32, i32, &'a str);
type LinkRecord<'a> = (&'a str, &'a str, i32, i32, &'a str);
type DestRecord<'a> = (&'a str, i32, i32, &'a str);

#[cfg(test)]
mod tests;
