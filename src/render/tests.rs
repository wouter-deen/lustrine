use super::*;
use serde_json::json;

fn row(unit: i64, row: i32, x: i32, y: i32, items: Value) -> Value {
    json!({"unit":unit, "row":row, "i":99, "x":x, "y":y, "w":2000, "h":600, "d":100, "items":items})
}

fn page(lines: Value, other: Value) -> Value {
    json!({"kind":"page", "unit":"sp", "page_width":21313290, "page_height":23681433,
        "fonts":{}, "flags":{}, "other":other, "lines":lines})
}

fn paragraph(lines: Value) -> Value {
    json!({"kind":"paragraph", "unit":"sp", "fonts":{}, "flags":{}, "other":[], "lines":lines})
}

fn rule(mark: &Mark) -> (&Rect, Ink) {
    let Mark::Rule { rect, ink } = mark else {
        panic!("expected a rule")
    };
    (rect, *ink)
}

#[test]
fn scaled_points_map_to_logical_pixels() {
    assert!((sp(65_536 * 7227) - 9600.0).abs() < 0.001);
    let page = Page::decode(page(json!([]), json!([["r", 1, 2, 10, 4]]))).unwrap();
    let (w, h) = page.logical_size();
    assert!((w - 432.0).abs() < 0.001);
    assert!((h - 480.0).abs() < 0.001);
    let (rect, _) = rule(&page.other.list[0]);
    assert_eq!(
        (rect.x, rect.y, rect.w, rect.h),
        (sp(1), sp(2), sp(10), sp(4))
    );
}

#[test]
fn rejects_unsupported_marks_and_bad_rules() {
    for item in [
        json!(["i", 0, 0, 0, 5, 5]),
        json!(["g", 1, 65, null, 0, 0, 0, 0]),
        json!(["r", 1, 2, "bad", 4]),
        json!(["l", 1, "0 g"]),
        json!(["u", "cached_picture", "1 0 0 5 5"]),
        json!(["new-op"]),
    ] {
        assert!(Page::decode(page(json!([]), json!([item]))).is_err());
    }
}

fn old_page() -> Page {
    Page::decode(page(
        json!([
            row(17, 1, 500, 3000, json!([["r", 505, 2990, 100, 8]])),
            row(17, 2, 510, 4200, json!([["r", 520, 4100, 90, 8]])),
            row(20, 1, 500, 6000, json!([["r", 505, 5900, 200, 8]]))
        ]),
        json!([["r", 42, 42, 50, 50]]),
    ))
    .unwrap()
}

fn edited_paragraph() -> Value {
    paragraph(json!([
        row(0, 0, 0, 600, json!([["r", 25, 581, 30, 8]])),
        row(0, 0, 10, 1800, json!([])),
    ]))
}

const FIRST: RowPlacement = RowPlacement {
    row: 1,
    x: 500,
    baseline: 3000,
};
const SECOND: RowPlacement = RowPlacement {
    row: 2,
    x: 510,
    baseline: 4200,
};

fn glyph(x: f32, advance: f32, code: u32) -> Mark {
    Mark::Glyph {
        space: GlyphSpace { x, ..glyph_space() },
        outline: Arc::from(Vec::new()),
        ink: Ink(0., 0., 0.),
        code,
        advance,
    }
}

fn glyph_marks(glyphs: Vec<Mark>) -> Marks {
    Marks {
        list: Arc::from(glyphs),
        records: 0,
        segments: 0,
    }
}

#[test]
fn word_at_marks_finds_the_clicked_word() {
    // em is 10, so gaps beyond 1.5 pixels start a new word.
    let marks = glyph_marks(vec![
        glyph(10., 7., 'h' as u32),
        glyph(17., 5., 'i' as u32),
        glyph(26.4, 7., 0xFB01), // the fi ligature
    ]);
    assert_eq!(word_at_marks(&marks, 12.), Some("hi".into()));
    assert_eq!(word_at_marks(&marks, 30.), Some("fi".into()));
    // A click in the gap chooses the nearer run.
    assert_eq!(word_at_marks(&marks, 23.), Some("hi".into()));
    assert_eq!(word_at_marks(&marks, 25.), Some("fi".into()));

    // Quotes and dashes map back to their LaTeX source forms.
    let marks = glyph_marks(vec![
        glyph(10., 3., 'd' as u32),
        glyph(13., 7., 'o' as u32),
        glyph(20., 6., 'n' as u32),
        glyph(26., 3., 0x2019),
        glyph(29., 5., 't' as u32),
        glyph(38.4, 6., 0x2013),
    ]);
    assert_eq!(word_at_marks(&marks, 15.), Some("don't".into()));
    assert_eq!(word_at_marks(&marks, 40.), Some("--".into()));

    // A glyph without a printable code invalidates its word.
    let marks = glyph_marks(vec![glyph(10., 7., 'h' as u32), glyph(17., 5., 0)]);
    assert_eq!(word_at_marks(&marks, 12.), None);
    let marks = glyph_marks(vec![glyph(10., 7., 7)]);
    assert_eq!(word_at_marks(&marks, 12.), None);
    assert_eq!(word_at_marks(&glyph_marks(vec![]), 12.), None);
}

#[test]
fn hit_reports_the_row_and_its_word() {
    let page = old_page();
    let hit = page.hit(point(px(sp(600)), px(sp(2500)))).unwrap();
    assert_eq!((hit.unit, hit.row), (17, 1));
    assert_eq!(hit.word, None); // rule-only rows carry no glyphs
    let hit = page.hit(point(px(sp(600)), px(sp(5500)))).unwrap();
    assert_eq!((hit.unit, hit.row), (20, 1));
    assert!(page.hit(point(px(sp(600)), px(sp(100)))).is_none());

    let provisional = page
        .replace_provisional_unit(
            17,
            &edited_paragraph(),
            &[FIRST, SECOND],
            &mut FontCache::default(),
        )
        .unwrap();
    let hit = provisional.hit(point(px(sp(600)), px(sp(2500)))).unwrap();
    assert_eq!((hit.unit, hit.row), (17, 0));
}

#[test]
fn unit_row_geometries_lists_a_units_rows_in_order() {
    let page = old_page();
    assert_eq!(
        page.unit_row_geometries(17),
        vec![(1, sp(500), sp(2000)), (2, sp(510), sp(2000))]
    );
    assert_eq!(page.unit_row_geometries(20), vec![(1, sp(500), sp(2000))]);
    assert!(page.unit_row_geometries(99).is_empty());
}

#[test]
fn unit_at_hit_tests_rows_topmost_first() {
    let old = old_page();
    let at = |x: i32, y: i32| old.unit_at(point(px(sp(x)), px(sp(y))));

    // Row bounds run from baseline - h to baseline + d.
    assert_eq!(at(600, 2500), Some(17));
    assert_eq!(at(600, 3700), Some(17));
    assert_eq!(at(600, 5500), Some(20));
    // Page furniture (`other`), unit-less rows, and gaps between rows own no unit.
    assert_eq!(at(60, 60), None);
    assert_eq!(at(600, 5000), None);
    assert_eq!(at(600, 100), None);

    let furniture = Page::decode(page(
        json!([row(0, 0, 500, 3000, json!([["r", 505, 2990, 100, 8]]))]),
        json!([]),
    ))
    .unwrap();
    assert_eq!(furniture.unit_at(point(px(sp(600)), px(sp(2500)))), None);

    // A provisional overlay paints over its unit's rows and locates as them.
    let provisional = old
        .replace_provisional_unit(
            17,
            &edited_paragraph(),
            &[FIRST, SECOND],
            &mut FontCache::default(),
        )
        .unwrap();
    let at = |x: i32, y: i32| provisional.unit_at(point(px(sp(x)), px(sp(y))));
    assert_eq!(at(600, 2500), Some(17));
    assert_eq!(at(600, 3700), Some(17));
    assert_eq!(at(600, 5500), Some(20));
}

#[test]
fn replacement_translates_rows_and_shares_unaffected_marks() {
    let old = old_page();
    assert!(old.contains_unit(17));
    assert!(!old.contains_unit(99));
    let new = old
        .replace_unit(17, &edited_paragraph(), &[SECOND, FIRST])
        .unwrap();
    assert_eq!(new.logical_size(), old.logical_size());
    assert_eq!(new.rows[0].marks.list.len(), 1);
    let (rect, _) = rule(&new.rows[0].marks.list[0]);
    assert_eq!((rect.x, rect.y, rect.w), (sp(525), sp(2981), sp(30)));
    assert!(new.rows[1].marks.list.is_empty());
    assert_eq!(old.rows[1].marks.list.len(), 1);
    assert!(Arc::ptr_eq(&new.other.list, &old.other.list));
    assert!(Arc::ptr_eq(
        &new.rows[2].marks.list,
        &old.rows[2].marks.list
    ));
}

#[test]
fn rejects_partial_duplicate_shifted_or_changed_geometry() {
    let old = old_page();
    let dl = edited_paragraph();
    for placements in [
        vec![FIRST],
        vec![FIRST, FIRST],
        vec![FIRST, SECOND, RowPlacement { row: 3, ..SECOND }],
        vec![FIRST, RowPlacement { row: 3, ..SECOND }],
        vec![
            FIRST,
            RowPlacement {
                baseline: SECOND.baseline + 1,
                ..SECOND
            },
        ],
        vec![
            RowPlacement {
                x: FIRST.x - 1,
                ..FIRST
            },
            SECOND,
        ],
    ] {
        assert!(old.replace_unit(17, &dl, &placements).is_err());
    }
    let mut wrong_extent = dl.clone();
    wrong_extent["lines"][0]["d"] = json!(101);
    assert!(
        old.replace_unit(17, &wrong_extent, &[FIRST, SECOND])
            .is_err()
    );
    let mut false_anchors = dl.clone();
    false_anchors["lines"][1]["y"] = json!(1400);
    assert!(
        old.replace_unit(17, &false_anchors, &[FIRST, SECOND])
            .is_err()
    );
    let mut unanchored = dl;
    unanchored["other"] = json!([["r", 1, 2, 3, 4]]);
    assert!(old.replace_unit(17, &unanchored, &[FIRST, SECOND]).is_err());
    assert_eq!(old.rows[0].marks.list.len(), 1);
    assert_eq!(old.rows[1].marks.list.len(), 1);
}

#[test]
fn provisional_rows_replace_grown_or_shrunken_text_without_moving_anchors() {
    let old = old_page();
    let third = RowPlacement {
        row: 3,
        x: 500,
        baseline: 6000,
    };
    let mut growing = edited_paragraph();
    growing["lines"][0]["h"] = json!(700);
    growing["lines"].as_array_mut().unwrap().push(row(
        0,
        0,
        0,
        3600,
        json!([["r", 25, 3581, 30, 8]]),
    ));
    let provisional = old
        .replace_provisional_unit(
            17,
            &growing,
            &[FIRST, SECOND, third],
            &mut FontCache::default(),
        )
        .unwrap();
    let [overlay] = provisional.provisional.as_slice() else {
        panic!("expected one overlay")
    };
    assert_eq!(overlay.unit, 17);
    assert_eq!(overlay.rows.len(), 3);
    assert_eq!(overlay.area.y, sp(2300));
    let (rect, _) = rule(&overlay.rows[2].list[0]);
    assert_eq!(rect.y, sp(5981));
    assert!(overlay.area.overlaps(Rect {
        x: sp(505),
        y: sp(5900),
        w: sp(200),
        h: sp(8)
    }));
    assert_eq!(provisional.anchored_unit(&[FIRST, SECOND]), Some(17));
    assert!(Arc::ptr_eq(
        &old.rows[2].marks.list,
        &provisional.rows[2].marks.list
    ));
    assert!(old.provisional.is_empty());

    let mut shrinking = growing;
    shrinking["lines"].as_array_mut().unwrap().truncate(1);
    let shrink = old
        .replace_provisional_unit(17, &shrinking, &[FIRST], &mut FontCache::default())
        .unwrap();
    assert_eq!(shrink.provisional[0].rows.len(), 1);
    assert_eq!(shrink.rows.len(), old.rows.len());
}

#[test]
fn provisional_rows_require_complete_locally_anchored_geometry_and_safe_ink() {
    let old = old_page();
    let dl = edited_paragraph();
    let stage = |dl: &Value, rows: &[RowPlacement]| {
        old.replace_provisional_unit(17, dl, rows, &mut FontCache::default())
    };
    assert!(stage(&dl, &[FIRST, SECOND]).is_ok());
    for invalid in [
        vec![FIRST],
        vec![SECOND, FIRST],
        vec![
            FIRST,
            RowPlacement {
                baseline: 4201,
                ..SECOND
            },
        ],
        vec![RowPlacement { x: 501, ..FIRST }, SECOND],
    ] {
        assert!(stage(&dl, &invalid).is_err());
    }
    let mut off_page = dl.clone();
    off_page["lines"][0]["h"] = json!(3001);
    assert!(stage(&off_page, &[FIRST, SECOND]).is_err());
    let mut colored = dl;
    colored["lines"][0]["items"] = json!([["c", 0, 0, "1 0 0 rg"]]);
    assert!(stage(&colored, &[FIRST, SECOND]).is_err());
}

#[test]
fn replaces_only_this_pages_rows_of_a_split_unit() {
    let old = Page::decode(page(
        json!([
            row(17, 2, 510, 4200, json!([["r", 520, 4100, 90, 8]])),
            row(20, 1, 500, 6000, json!([["r", 505, 5900, 200, 8]]))
        ]),
        json!([]),
    ))
    .unwrap();
    let new = old
        .replace_unit(17, &edited_paragraph(), &[SECOND])
        .unwrap();
    assert!(new.rows[0].marks.list.is_empty());
    assert!(old.replace_unit(17, &edited_paragraph(), &[FIRST]).is_err());
}

#[test]
fn color_commands_follow_fill_and_stack_state_across_rows() {
    let r = json!(["r", 1, 2, 10, 4]);
    let page = Page::decode(page(
        json!([
            row(17, 1, 0, 0, json!([["c", 0, 1, "1 .5 0 rg 0 G"], r])),
            row(
                17,
                2,
                0,
                0,
                json!([["c", 0, 1, ".25 g"], r, ["c", 0, 2, ""], r])
            ),
            row(17, 3, 0, 0, json!([["c", 0, 2, ""], ["c", 0, 3, ""], r])),
        ]),
        json!([["c", 0, 0, "0 .25 .5 .25 k"]]),
    ))
    .unwrap();
    assert!(rule(&page.rows[0].marks.list[0]).1 == Ink(1., 0.5, 0.));
    assert!(rule(&page.rows[1].marks.list[0]).1 == Ink(0.25, 0.25, 0.25));
    assert!(rule(&page.rows[1].marks.list[1]).1 == Ink(1., 0.5, 0.));
    assert!(rule(&page.rows[2].marks.list[0]).1 == Ink(0.75, 0.50, 0.25));
}

#[test]
fn ambiguous_colors_are_only_accepted_for_black_default_stack() {
    let black = json!([
        ["c", 0, null, "0 g 0 G"],
        ["c", 0, null, ""],
        ["r", 0, 0, 1, 1]
    ]);
    let rendered = Page::decode(page(json!([]), black)).unwrap();
    assert!(rule(&rendered.other.list[0]).1 == Ink(0., 0., 0.));
    for item in [
        json!(["c", 0, 0, "1 0 rg"]),
        json!(["c", 0, 0, "1e0 g"]),
        json!(["c", 0, 0, "0 g q"]),
        json!(["c", 0, 2, ""]),
        json!(["c", 4, 3, ""]),
        json!(["c", 0, null, "1 0 0 rg"]),
    ] {
        assert!(Page::decode(page(json!([]), json!([item]))).is_err());
    }
}

#[test]
fn patch_is_rejected_if_colors_are_stateful_or_mismatched() {
    let colored = Page::decode(page(
        json!([
            row(17, 1, 500, 3000, json!([["r", 505, 2990, 100, 8]])),
            row(17, 2, 510, 4200, json!([["r", 520, 4100, 90, 8]]))
        ]),
        json!([["c", 0, 0, "1 0 0 rg"]]),
    ))
    .unwrap();
    let mut dl = edited_paragraph();
    assert!(colored.replace_unit(17, &dl, &[FIRST, SECOND]).is_err());
    dl["other"] = json!([["c", 0, 0, "1 0 0 rg"]]);
    assert!(colored.replace_unit(17, &dl, &[FIRST, SECOND]).is_ok());
    dl["lines"][0]["items"] = json!([["c", 0, 0, "0 g"], ["r", 25, 581, 30, 8]]);
    assert!(colored.replace_unit(17, &dl, &[FIRST, SECOND]).is_err());
}

#[test]
fn matrix_scales_about_the_reported_point_and_restores() {
    let transformed = Page::decode(page(
        json!([]),
        json!([
            ["M", "save", 100, 500, ""],
            ["M", "set", 100, 500, ".25 0 0 .5"],
            ["r", 120, 400, 40, 100],
            ["M", "restore", 100, 500, ""],
            ["r", 120, 400, 40, 100]
        ]),
    ))
    .unwrap();
    let (first, _) = rule(&transformed.other.list[0]);
    let (last, _) = rule(&transformed.other.list[1]);
    assert_eq!(
        (first.x, first.y, first.w, first.h),
        (sp(105), sp(450), sp(10), sp(50))
    );
    assert_eq!(
        (last.x, last.y, last.w, last.h),
        (sp(120), sp(400), sp(40), sp(100))
    );
    for matrix in ["1 .5 0 1", "1 0 .5 1", "-1 0 0 1", "1 0 0 0", "1 0 0 1 4 5"] {
        assert!(
            Page::decode(page(
                json!([]),
                json!([
                    ["M", "save", 0, 0, ""],
                    ["M", "set", 0, 0, matrix],
                    ["M", "restore", 0, 0, ""]
                ])
            ))
            .is_err()
        );
    }
    assert!(Page::decode(page(json!([]), json!([["M", "save", 0, 0, ""]]))).is_err());
}

#[test]
fn stretch_and_slant_use_font_up_coordinates() {
    let space = GlyphSpace {
        x: 5.,
        baseline: 50.,
        em_x: 10.,
        em_y: 10.,
        stretch: 1.2,
        slant: 0.2,
    };
    assert_eq!(space.at(0., 1.), (7., 40.));
    assert_eq!(space.at(1., 0.), (17., 50.));
}

// Minimal SFNT with one triangular glyph, so the cache test needs no system font or TeX.
fn triangle_font(width: i16) -> Vec<u8> {
    let mut head = [0; 54];
    head[18..20].copy_from_slice(&1000u16.to_be_bytes()); // units per em
    let mut glyf: Vec<u8> = [1, 0, 0, width, 500, 2, 0] // contour, bounds, end point, no instructions
        .into_iter()
        .flat_map(i16::to_be_bytes)
        .collect();
    glyf.extend([1, 1, 1]); // all three points on-curve
    glyf.extend(
        [0, width, -width, 0, 0, 500]
            .into_iter()
            .flat_map(i16::to_be_bytes),
    );
    glyf.push(0); // short loca offsets are in two-byte units
    let loca = [0, 0, 0, (glyf.len() / 2) as u8];
    let tables: [(&[u8; 4], &[u8]); 5] = [
        (b"glyf", &glyf),
        (b"head", &head),
        (b"hhea", &[0; 36]),
        (b"loca", &loca),
        (b"maxp", &[0, 1, 0, 0, 0, 1]),
    ];
    let mut font = vec![0, 1, 0, 0, 0, tables.len() as u8, 0, 0, 0, 0, 0, 0];
    let mut offset = (font.len() + 16 * tables.len()) as u32;
    for (tag, data) in tables {
        let len = data.len() as u32;
        font.extend(tag);
        font.extend([0; 4]); // checksums aren't read by the outline parser
        font.extend(offset.to_be_bytes());
        font.extend(len.to_be_bytes());
        offset += len;
    }
    for (_, data) in tables {
        font.extend(data);
    }
    font
}

#[test]
fn reuses_exact_font_outline_across_lists_and_invalidates_replaced_file() {
    use std::fs;

    fn outline(page: &Page) -> &Arc<[Segment]> {
        let Mark::Glyph { outline, .. } = &page.rows[0].marks.list[0] else {
            panic!("expected a glyph outline");
        };
        outline
    }

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("triangle.ttf");
    fs::write(&path, triangle_font(250)).unwrap();
    let resources = json!({"1":{"filename":path, "format":"truetype", "size":655360,
        "subfont":0, "slant":0, "extend":0, "squeeze":0}});
    let glyphs = json!([["g", 1, 65, 0, 500, 3000, 0, 0]]);
    let mut full = page(json!([row(17, 1, 500, 3000, glyphs.clone())]), json!([]));
    full["fonts"] = resources.clone();
    let mut patch = paragraph(json!([row(0, 0, 500, 3000, glyphs)]));
    patch["fonts"] = resources;

    let mut fonts = FontCache::default();
    let original = Page::decode_cached(full.clone(), &mut fonts).unwrap();
    let patched = original
        .replace_unit_cached(17, &patch, &[FIRST], &mut fonts)
        .unwrap();
    assert!(Arc::ptr_eq(outline(&original), outline(&patched)));

    // Replace at the same path and size; the cache must not rely on length alone.
    let replacement = tmp.path().join("replacement.ttf");
    fs::write(&replacement, triangle_font(750)).unwrap();
    fs::rename(replacement, &path).unwrap();
    let newer = Page::decode_cached(full.clone(), &mut fonts).unwrap();
    assert!(!Arc::ptr_eq(outline(&original), outline(&newer)));
    assert!(outline(&newer).iter().any(|segment| {
        matches!(segment, Segment::Line(x, y) if (*x - 0.75).abs() < 1e-6 && *y == 0.)
    }));

    fs::remove_file(path).unwrap();
    assert!(Page::decode_cached(full, &mut fonts).is_err());
}

#[test]
fn decodes_png_and_jpeg_from_exact_absolute_resource_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let png = tmp.path().join("pixel.png");
    image::RgbaImage::from_pixel(1, 1, image::Rgba([32, 64, 128, 200]))
        .save(&png)
        .unwrap();
    let jpeg = tmp.path().join("pixel.jpg");
    image::RgbImage::from_pixel(1, 1, image::Rgb([32, 64, 128]))
        .save(&jpeg)
        .unwrap();
    let mut dl = page(
        json!([]),
        json!([
            ["i", 1, 0, 0, 20, 30],
            ["i", 2, 20, 0, 20, 30],
            ["i", 1, 40, 0, 20, 30]
        ]),
    );
    dl["images_info"] =
        json!({"1":{"file":png,"page":1,"pages":1}, "2":{"file":jpeg,"page":1,"pages":1}});
    let page = Page::decode(dl.clone()).unwrap();
    let [
        Mark::Image { image: png, .. },
        Mark::Image { image: jpeg, .. },
        Mark::Image {
            image: repeated, ..
        },
    ] = page.other.list.as_ref()
    else {
        panic!("expected three image records")
    };
    assert_eq!(png.as_bytes(0).unwrap(), &[128, 64, 32, 200]);
    assert_eq!(jpeg.as_bytes(0).unwrap().len(), 4);
    assert!(Arc::ptr_eq(png, repeated));
    dl["images_info"]["1"]["file"] = json!("pixel.png");
    assert!(Page::decode(dl).is_err());
}

#[tokio::test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
async fn real_rtex_scaled_image_and_live_replacement() {
    use std::{path::Path, process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        process::Command,
    };

    let tmp = tempfile::tempdir().unwrap();
    let png = tmp.path().join("test.png");
    image::RgbImage::from_pixel(32, 24, image::Rgb([64, 120, 200]))
        .save(&png)
        .unwrap();
    let source = format!(
        r"\documentclass{{article}}
\usepackage{{fontspec,graphicx}}
\setmainfont{{Latin Modern Roman}}[FakeSlant=0.17,FakeStretch=1.12]
\pagestyle{{empty}}
\begin{{document}}
Hello world. Here is a paragraph to edit and a second line which goes on for a very long time and will have to wrap more due to the long length of this paragraph.

\includegraphics[width=30pt,height=15pt]{{{}}}
\end{{document}}
",
        png.display()
    );
    std::fs::write(tmp.path().join("main.tex"), &source).unwrap();
    let executable = std::env::var_os("LUSTRINE_RTEX")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/realtime-tex/target/release/rtex")
        });
    let mut child = Command::new(executable)
        .arg("serve")
        .arg("--project")
        .arg(tmp.path())
        .arg("--no-picture-cache")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut stdin = child.stdin.take().unwrap();
    tokio::time::timeout(Duration::from_secs(60), async {
        let layout = loop {
            let event: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().expect("layout event"))
                    .unwrap();
            if event["event"] == "LayoutUpdate" {
                assert_eq!(event["compile"]["state"], "Ok");
                break event;
            }
        };
        let page_list = layout["pages_changed"][0]["dl"].clone();
        let capture_unit = page_list["lines"][0]["unit"].as_i64().unwrap();
        let page = Page::decode(page_list).unwrap();
        let Mark::Glyph { space, .. } = &page.rows[0].marks.list[0] else {
            panic!("expected a native glyph from the exact OpenType resource");
        };
        assert_eq!((space.stretch, space.slant), (1.12, 0.17));
        let image_rect = page
            .rows
            .iter()
            .flat_map(|r| r.marks.list.iter())
            .find_map(|m| match m {
                Mark::Image { rect, .. } => Some(rect),
                _ => None,
            })
            .expect("native image mark");
        // graphicx serializes the matrix with limited precision. Compare to the
        // requested dimensions within 0.01 logical px, not to the unscaled rect.
        assert!((image_rect.w - sp(30 * 65536)).abs() < 0.01);
        assert!((image_rect.h - sp(15 * 65536)).abs() < 0.01);
        assert!(page.contains_unit(capture_unit));
        let start = source.find("world").unwrap();
        let edit =
            json!({"cmd":"edit", "path":"main.tex", "start":start, "end":start+5, "text":"there"});
        stdin
            .write_all(format!("{edit}\n").as_bytes())
            .await
            .unwrap();
        let live = loop {
            let event: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().expect("live event"))
                    .unwrap();
            if event["event"] == "ParagraphUpdate" {
                assert_eq!(event["status"], "ok");
                assert_eq!(event["pagination_stale"], false);
                break event;
            }
            assert_ne!(event["routed"], "background", "{event}");
        };
        let f = &live["fragments"][0];
        assert_eq!(f["approximate"], false);
        let mut placements: Vec<_> = (f["first_line"].as_i64().unwrap()
            ..=f["last_line"].as_i64().unwrap())
            .enumerate()
            .map(|(i, row)| RowPlacement {
                row: row.try_into().unwrap(),
                x: f["xs"][i].as_i64().unwrap().try_into().unwrap(),
                baseline: f["baselines"][i].as_i64().unwrap().try_into().unwrap(),
            })
            .collect();
        let new = page
            .replace_unit(capture_unit, &live["dl"], &placements)
            .unwrap();
        assert!(!Arc::ptr_eq(
            &page.rows[0].marks.list,
            &new.rows[0].marks.list
        ));
        placements[0].baseline += 1;
        assert!(
            page.replace_unit(capture_unit, &live["dl"], &placements)
                .is_err()
        );
        stdin.write_all(b"{\"cmd\":\"quit\"}\n").await.unwrap();
        assert!(child.wait().await.unwrap().success());
    })
    .await
    .expect("timed out waiting for real rtex capture");
}

fn flower_outline(segments: usize, phase: f32) -> Arc<[Segment]> {
    let mut outline = Vec::with_capacity(segments + 2);
    outline.push(Segment::Move(0.5, 0.0));
    for i in 1..segments {
        let angle = i as f32 / segments as f32 * std::f32::consts::TAU + phase;
        let radius = if i % 2 == 0 { 0.5 } else { 0.25 };
        outline.push(Segment::Line(radius * angle.cos(), radius * angle.sin()));
    }
    outline.push(Segment::Close);
    outline.into()
}

fn glyph_space() -> GlyphSpace {
    GlyphSpace {
        x: 0.,
        baseline: 0.,
        em_x: 10.,
        em_y: 10.,
        stretch: 1.,
        slant: 0.,
    }
}

#[test]
fn glyph_svg_maps_outline_onto_device_box() {
    // A unit square in font units at em size 10 logical px.
    let outline: Arc<[Segment]> = vec![
        Segment::Move(0., 0.),
        Segment::Line(1., 0.),
        Segment::Line(1., 1.),
        Segment::Line(0., 1.),
        Segment::Close,
    ]
    .into();
    let space = glyph_space();
    let info = glyph_shape_info(&space, &outline);
    // Font y up becomes local y down: font y=1 maps to local y=-10.
    assert_eq!(info.bbox, (0., -10., 10., 10.));
    let svg = build_glyph_svg(&space, &outline, info.bbox, 20, 20);
    assert!(svg.contains("viewBox=\"0 0 20 20\""), "{svg}");
    // Font (0,0) -> local (0,0) -> bbox-relative (0,10) -> device (0,20).
    assert!(svg.contains("M 0.00 20.00"), "{svg}");
    // Font (1,1) -> local (10,-10) -> bbox-relative (10,0) -> device (20,0).
    assert!(svg.contains("L 20.00 0.00"), "{svg}");
}

#[test]
fn glyph_svg_applies_stretch_slant_and_curves() {
    let outline: Arc<[Segment]> = vec![
        Segment::Move(0., 0.),
        Segment::Quad(0.5, 1., 1., 0.),
        Segment::Close,
    ]
    .into();
    let space = GlyphSpace {
        stretch: 2.,
        slant: 0.5,
        ..glyph_space()
    };
    let info = glyph_shape_info(&space, &outline);
    // qx = (2x + 0.5y) * 10, qy = -10y: points (0,0), (15,-10), (20,0).
    assert_eq!(info.bbox, (0., -10., 20., 10.));
    let svg = build_glyph_svg(&space, &outline, info.bbox, 40, 20);
    assert!(svg.contains("M 0.00 20.00"), "{svg}");
    assert!(svg.contains("Q 30.00 0.00 40.00 20.00"), "{svg}");
}

#[gpui::test]
fn glyph_svg_parses_with_resvg(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let renderer = cx.svg_renderer();
        for segments in [3usize, 40, 100] {
            let outline = flower_outline(segments, 0.3);
            let space = GlyphSpace {
                slant: 0.2,
                ..glyph_space()
            };
            let info = glyph_shape_info(&space, &outline);
            let svg = build_glyph_svg(&space, &outline, info.bbox, 64, 48);
            renderer
                .parse_svg(svg.as_bytes())
                .unwrap_or_else(|error| panic!("segments={segments}: {error}\n{svg}"));
        }
    });
}

#[gpui::test]
fn dense_page_repaints_through_the_svg_atlas(cx: &mut gpui::TestAppContext) {
    use gpui::{AppContext as _, Context, Render, VisualTestContext, Window};
    use std::time::Instant;

    struct PageHost(Arc<Page>);
    impl Render for PageHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.at_scale(1.5)
        }
    }

    // A dense text page: 3000 glyphs over 50 distinct outlines.
    let outlines: Vec<_> = (0..50)
        .map(|i| flower_outline(40, i as f32 * 0.1))
        .collect();
    let mut marks = Vec::with_capacity(3000);
    for i in 0..3000 {
        marks.push(Mark::Glyph {
            space: GlyphSpace {
                x: 50.0 + (i % 80) as f32 * 5.0,
                baseline: 60.0 + (i / 80) as f32 * 12.0,
                ..glyph_space()
            },
            outline: outlines[i % 50].clone(),
            ink: Ink(0., 0., 0.),
            code: 'a' as u32,
            advance: 5.0,
        });
    }
    let page = Arc::new(Page {
        width: 432.0,
        height: 480.0,
        other: Marks {
            list: Vec::new().into(),
            records: 0,
            segments: 0,
        },
        rows: vec![PageRow {
            unit: 1,
            row: 1,
            geometry: RowGeometry {
                x: 0,
                y: 0,
                w: 1000,
                h: 600,
                d: 100,
            },
            ink: Ink(0., 0., 0.),
            patchable: true,
            marks: Marks {
                list: marks.into(),
                records: 3000,
                segments: 120_000,
            },
        }],
        images: Vec::new().into(),
        provisional: Vec::new(),
        glyph_svgs: Mutex::new(GlyphSvgCache::default()),
        links: Vec::new(),
        destinations: Vec::new(),
    });

    let (handle, _) = cx.update(|cx| {
        gpui_kit::open_window(
            gpui::WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(800.), px(900.)),
                ))),
                ..Default::default()
            },
            cx,
            |_, cx| cx.new(|_| PageHost(page.clone())),
        )
        .expect("open page host window")
    });
    let mut window = VisualTestContext::from_window(handle, cx);
    window.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let start = Instant::now();
    for _ in 0..10 {
        window.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }
    let frame = start.elapsed() / 10;
    eprintln!("dense page (3000 glyphs) steady-state repaint: {frame:?}");

    // Every glyph must have taken the SVG atlas route; any fallback means the
    // per-frame vector rebuild is still happening for some marks.
    let cache = page.glyph_svgs.lock().unwrap();
    assert_eq!(cache.fallbacks, 0, "glyphs fell back to vector paths");
    assert_eq!(
        cache.variants.len(),
        50,
        "expected one tile per unique glyph"
    );
    drop(cache);

    window.update(|window, cx| {
        let _ = window.draw(cx);
        let scale = window.scale_factor();
        assert!(
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.bounds.size.width > px(600.).scale(scale)),
            "page background was not painted"
        );
    });
}

#[cfg(test)]
mod link_attr_tests {
    use super::super::{LinkTarget, parse_link_attr};

    #[test]
    fn parses_uri_action() {
        let attr = "/Subtype/Link/A<</S/URI/URI(https://example.org/page)>>/Border[0 0 0]";
        assert_eq!(
            parse_link_attr(attr),
            Some(LinkTarget::Uri("https://example.org/page".into()))
        );
    }

    #[test]
    fn parses_uri_with_escaped_parens() {
        let attr = "/A<</S/URI/URI(https://example.org/a\\(b\\))>>";
        assert_eq!(
            parse_link_attr(attr),
            Some(LinkTarget::Uri("https://example.org/a(b)".into()))
        );
    }

    #[test]
    fn parses_goto_action() {
        let attr = "/Subtype/Link/A<</S/GoTo/D(cite.smith2024)>>/Border[0 0 0]";
        assert_eq!(
            parse_link_attr(attr),
            Some(LinkTarget::Dest("cite.smith2024".into()))
        );
    }

    #[test]
    fn parses_direct_dest() {
        let attr = "/Subtype/Link/Dest(section.1)/Border[0 0 0]";
        assert_eq!(
            parse_link_attr(attr),
            Some(LinkTarget::Dest("section.1".into()))
        );
    }

    #[test]
    fn parses_dest_as_pdf_name() {
        let attr = "/Subtype/Link/A<</S/GoTo/D/chart.2>>";
        assert_eq!(
            parse_link_attr(attr),
            Some(LinkTarget::Dest("chart.2".into()))
        );
    }

    #[test]
    fn returns_none_for_unrecognized_attr() {
        assert_eq!(parse_link_attr("/Subtype/Link/Border[0 0 0]"), None);
        assert_eq!(parse_link_attr(""), None);
    }
}
