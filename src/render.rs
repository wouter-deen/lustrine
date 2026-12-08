//! Page-one display-list rendering. GPUI lays out the canvas, not the glyphs.
use std::{collections::HashMap, fs::File, io::Read, path::PathBuf, sync::Arc};

use gpui_kit::{
    Bounds, ContentMask, FillOptions, FillRule, IntoElement, PathBuilder, PathStyle, Pixels, Point,
    Styled as _, Window, canvas, fill, point, px, rgb, size,
};
use serde::Deserialize;
use serde_json::Value;
use ttf_parser::{Face, GlyphId, OutlineBuilder};

// 65,536 sp per TeX pt, 72.27 TeX pt per inch, 96 logical pixels per inch.
const PX_PER_SP: f64 = 96.0 / (72.27 * 65_536.0);
const MAX_FONT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_FONTS: usize = 32;
const MAX_MARKS: usize = 12_000;

fn sp(value: impl Into<f64>) -> f32 {
    (value.into() * PX_PER_SP) as f32
}

#[derive(Deserialize)]
struct DisplayList {
    kind: String,
    unit: String,
    page_width: i32,
    page_height: i32,
    fonts: HashMap<u32, Font>,
    flags: HashMap<String, Value>,
    other: Vec<Value>,
    lines: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    items: Vec<Value>,
}

#[derive(Deserialize)]
struct Font {
    filename: PathBuf,
    format: String,
    size: f64,
    subfont: u16,
    slant: f64,
    extend: f64,
    squeeze: f64,
}

pub(crate) struct Page {
    width: f32,
    height: f32,
    marks: Vec<Mark>,
}

enum Mark {
    Glyph {
        x: f32,
        baseline: f32,
        em: f32,
        outline: Arc<[Segment]>,
    },
    Rule {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
}

#[derive(Clone, Copy)]
enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

#[derive(Default)]
struct Outline(Vec<Segment>);

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(Segment::Move(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(Segment::Line(x, y));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.push(Segment::Quad(cx, cy, x, y));
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.push(Segment::Cubic(ax, ay, bx, by, x, y));
    }
    fn close(&mut self) {
        self.0.push(Segment::Close);
    }
}

impl Font {
    fn validate(&self) -> Result<(), String> {
        if !matches!(self.format.as_str(), "opentype" | "truetype")
            || self.subfont > 1
            || self.slant != 0.0
            || !matches!(self.extend, 0.0 | 1000.0)
            || !matches!(self.squeeze, 0.0 | 1000.0)
            || !(0.0 < self.size && self.size <= i32::MAX as f64)
        {
            return Err("The page uses a font format, face or transformation this preview does not support.".into());
        }
        if !self.filename.is_absolute()
            || !self.filename.is_file()
            || !self.filename.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("otf") || ext.eq_ignore_ascii_case("ttf")
            })
        {
            return Err(
                "rtex did not provide an absolute path to a readable .otf or .ttf font.".into(),
            );
        }
        Ok(())
    }

    fn read(&self) -> Result<Vec<u8>, String> {
        let error = |err| format!("Could not read font {}: {err}", self.filename.display());
        let mut bytes = Vec::new();
        File::open(&self.filename)
            .map_err(error)?
            .take(MAX_FONT_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        if bytes.len() as u64 > MAX_FONT_BYTES || ttf_parser::fonts_in_collection(&bytes).is_some()
        {
            return Err("Font collections and fonts over 16 MiB are not supported yet.".into());
        }
        Ok(bytes)
    }
}

impl Page {
    pub(crate) fn decode(value: Value) -> Result<Self, String> {
        let dl: DisplayList =
            serde_json::from_value(value).map_err(|e| format!("Invalid rtex display list: {e}"))?;
        if dl.kind != "page"
            || dl.unit != "sp"
            || !dl.flags.is_empty()
            || dl.page_width <= 0
            || dl.page_height <= 0
        {
            return Err("The preview requires an exact rtex page with valid dimensions in TeX scaled points.".into());
        }
        if dl.fonts.len() > MAX_FONTS {
            return Err("The page uses too many fonts for this preview.".into());
        }
        for font in dl.fonts.values() {
            font.validate()?;
        }
        let mut page = Self {
            width: sp(dl.page_width),
            height: sp(dl.page_height),
            marks: Vec::new(),
        };
        let mut font_bytes = HashMap::new();
        let mut glyphs = HashMap::<_, Arc<[Segment]>>::new();
        for (index, item) in dl
            .other
            .iter()
            .chain(dl.lines.iter().flat_map(|line| &line.items))
            .enumerate()
        {
            if index >= MAX_MARKS {
                return Err("The page is too complex for this preview.".into());
            }
            let tag = item.get(0).and_then(Value::as_str);
            let invalid = |e| format!("Invalid rtex {tag:?} item: {e}");
            match tag {
                Some("g") => {
                    let (_, font_id, _char_code, index, x, baseline, _advance, expansion) =
                        GlyphRecord::deserialize(item).map_err(invalid)?;
                    if expansion != 0 {
                        return Err("Font expansion is not supported in this preview.".into());
                    }
                    let index = index.ok_or("A glyph has no OpenType/TrueType glyph index.")?;
                    let font = dl
                        .fonts
                        .get(&font_id)
                        .ok_or("A glyph references a font missing from the display list.")?;
                    let bytes = match font_bytes.entry(&font.filename) {
                        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(font.read()?)
                        }
                    };
                    let outline = match glyphs.entry((&font.filename, index)) {
                        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            // rtex reports subfont=1 for the standalone OpenType fonts in
                            // this fixture. They have one SFNT face, at parser index 0.

                            let face = Face::parse(bytes, 0).map_err(|e| {
                                format!("Invalid font {}: {e:?}", font.filename.display())
                            })?;
                            if index >= face.number_of_glyphs() {
                                return Err(
                                    "A glyph index is out of bounds for the exact font resource."
                                        .into(),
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
                            if face.outline_glyph(glyph, &mut outline).is_none()
                                && !outline.0.is_empty()
                            {
                                return Err(
                                    "The exact font contains an invalid glyph outline.".into()
                                );
                            }
                            let scale = 1.0 / f32::from(face.units_per_em());
                            for segment in &mut outline.0 {
                                segment.normalize(scale);
                            }
                            entry.insert(outline.0.into())
                        }
                    };
                    if !outline.is_empty() {
                        page.marks.push(Mark::Glyph {
                            x: sp(x),
                            baseline: sp(baseline),
                            em: sp(font.size),
                            outline: outline.clone(),
                        });
                    }
                }
                Some("r") => {
                    let (_, x, y, width, height) =
                        RuleRecord::deserialize(item).map_err(invalid)?;
                    if width > 0 && height > 0 {
                        page.marks.push(Mark::Rule {
                            x: sp(x),
                            y: sp(y),
                            width: sp(width),
                            height: sp(height),
                        });
                    }
                }
                Some("m") => {} // Math boundaries are metadata, not visible marks.
                _ => {
                    return Err(format!(
                        "This page uses an unsupported display-list operation ({tag:?}). Only glyphs and rules are supported."
                    ));
                }
            }
        }
        Ok(page)
    }

    pub(crate) fn canvas(self: &Arc<Self>) -> impl IntoElement {
        let page = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| page.paint(bounds, window),
        )
        .size_full()
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let padding = px(16.);
        let available = (
            bounds.size.width - padding * 2.,
            bounds.size.height - padding * 2.,
        );
        let scale = (available.0 / px(self.width))
            .min(available.1 / px(self.height))
            .min(1.0);
        if scale <= 0.0 {
            return;
        }
        let paper_size = size(px(self.width * scale), px(self.height * scale));
        let origin = bounds.origin
            + point(
                (bounds.size.width - paper_size.width) / 2.,
                (bounds.size.height - paper_size.height) / 2.,
            );
        let paper = Bounds::new(origin, paper_size);
        window.with_content_mask(Some(ContentMask { bounds: paper }), |window| {
            window.paint_quad(fill(paper, rgb(0xffffff)));
            let ink = rgb(0x000000);
            let at = |x: f32, y: f32| origin + point(px(x * scale), px(y * scale));
            for mark in &self.marks {
                match mark {
                    Mark::Rule {
                        x,
                        y,
                        width,
                        height,
                    } => {
                        window.paint_quad(fill(
                            Bounds::new(at(*x, *y), size(px(width * scale), px(height * scale))),
                            ink,
                        ));
                    }
                    Mark::Glyph {
                        x,
                        baseline,
                        em,
                        outline,
                    } => {
                        let place = |dx, dy| at(x + dx * em, baseline - dy * em);
                        window.paint_path(glyph_path(outline, place), ink);
                    }
                }
            }
        });
    }
}

type GlyphRecord<'a> = (&'a str, u32, u32, Option<u16>, i32, i32, i32, i32);
type RuleRecord<'a> = (&'a str, i32, i32, i32, i32);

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

fn glyph_path(outline: &[Segment], at: impl Fn(f32, f32) -> Point<Pixels>) -> gpui_kit::Path {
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
    path.build().expect("validated glyph outline")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_page(items: Value) -> Value {
        json!({"kind":"page", "unit":"sp", "page_width": 21313290, "page_height": 23681433,
            "fonts": {}, "flags": {}, "other": [["m", "on", 0]], "lines": [{"items": items}]})
    }

    #[test]
    fn scaled_points_map_to_logical_pixels() {
        assert!((sp(65_536 * 7227) - 9600.0).abs() < 0.001);
        let page = Page::decode(test_page(json!([["r", 1, 2, 10, 4]]))).unwrap();
        assert!((page.width - 432.0).abs() < 0.001);
        assert!((page.height - 480.0).abs() < 0.001);
        assert_eq!(page.marks.len(), 1);
    }

    #[test]
    fn rejects_unknown_marks_missing_glyph_ids_and_invalid_rules() {
        for item in [
            json!(["i", 0, 0, 0, 5, 5]),
            json!(["g", 1, 65, null, 0, 0, 0, 0]),
            json!(["r", 1, 2, "bad", 4]),
        ] {
            assert!(Page::decode(test_page(json!([item]))).is_err());
        }
    }
}
