//! Native rtex display-list rendering. GPUI lays out the canvas, not the glyphs.
mod assets;
mod graphics;

use std::{collections::HashMap, sync::Arc};

use gpui_kit::{
    Bounds, ContentMask, Corners, IntoElement, Pixels, RenderImage, Rgba, Styled as _, Window,
    canvas, fill, point, px, rgb, size,
};
use serde::Deserialize;
use serde_json::Value;

pub(crate) use assets::FontCache;
use assets::{Assets, Font, ImageInfo, MAX_FONTS, MAX_IMAGES, Segment, glyph_path};
use graphics::{Graphics, Ink};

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
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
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
        Ok(Self {
            width: sp(w),
            height: sp(h),
            other,
            rows,
            images,
            provisional: Vec::new(),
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
        })
    }

    pub(crate) fn at_scale(self: &Arc<Self>, scale: f32) -> impl IntoElement {
        let page = self.clone();
        let (w, h) = self.logical_size();
        let (w, h) = (w * scale, h * scale);
        let (w, h) = if w.is_finite() && h.is_finite() && scale > 0. {
            (w, h)
        } else {
            (0., 0.)
        };
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                if w > 0. && h > 0. {
                    page.paint(
                        Bounds::new(bounds.origin, size(px(w), px(h))),
                        scale,
                        window,
                    );
                }
            },
        )
        .w(px(w))
        .h(px(h))
        .flex_shrink_0()
    }

    fn paint(&self, paper: Bounds<Pixels>, scale: f32, window: &mut Window) {
        window.with_content_mask(Some(ContentMask { bounds: paper }), |window| {
            window.paint_quad(fill(paper, rgb(0xffffff)));
            let at = |x: f32, y: f32| paper.origin + point(px(x * scale), px(y * scale));
            let rectangle =
                |r: &Rect| Bounds::new(at(r.x, r.y), size(px(r.w * scale), px(r.h * scale)));
            let color = |Ink(r, g, b)| Rgba { r, g, b, a: 1. };
            let paint_marks = |marks: &Marks, window: &mut Window| {
                for mark in marks.list.iter() {
                    match mark {
                        Mark::Rule { rect, ink } => {
                            window.paint_quad(fill(rectangle(rect), color(*ink)))
                        }
                        Mark::Glyph {
                            space,
                            outline,
                            ink,
                        } => {
                            if let Some(path) = glyph_path(outline, |x, y| {
                                let (x, y) = space.at(x, y);
                                at(x, y)
                            }) {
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
            paint_marks(&self.other, window);
            for row in &self.rows {
                if !self.provisional.iter().any(|p| p.unit == row.unit) {
                    paint_marks(&row.marks, window);
                }
            }
            for paragraph in &self.provisional {
                // Until pagination catches up, obscure stale ink where new rows would overlap it.
                window.paint_quad(fill(rectangle(&paragraph.area), rgb(0xffffff)));
                for row in &paragraph.rows {
                    paint_marks(row, window);
                }
            }
        });
    }
}

struct Decoder<'list, 'cache> {
    dl: &'list DisplayList,
    assets: Assets<'list, 'cache>,
    graphics: Graphics,
    segments: usize,
}

impl<'list, 'cache> Decoder<'list, 'cache> {
    fn new(dl: &'list DisplayList, fonts: &'cache mut FontCache) -> Self {
        Self {
            dl,
            assets: Assets::new(fonts),
            graphics: Graphics::default(),
            segments: 0,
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
                    let (_, font, slot, index, x, y, _, expansion) =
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

#[cfg(test)]
mod tests;
