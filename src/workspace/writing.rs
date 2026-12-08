use std::ops::Range;

use crate::document::{Block, BlockKind, Document, MAX_BLOCKS, Mark, TextStyle};

const STYLES: [TextStyle; 3] = [TextStyle::Bold, TextStyle::Italic, TextStyle::Code];

/// Coordinates for editing a single snapshot of the document's blocks.
pub(super) struct Projection {
    pub text: String,
    pub ranges: Vec<Range<usize>>,
}

impl Projection {
    pub fn new(document: &Document) -> Self {
        let mut text = String::new();
        let mut ranges = Vec::with_capacity(document.blocks.len());
        for (index, block) in document.blocks.iter().enumerate() {
            if index != 0 {
                text.push('\n');
            }
            let start = text.len();
            text.push_str(&block.text);
            ranges.push(start..text.len());
        }
        Self { text, ranges }
    }

    pub fn point(&self, offset: usize) -> Option<(usize, usize)> {
        if !self.text.is_char_boundary(offset) {
            return None;
        }
        let index = self
            .ranges
            .partition_point(|span| span.start <= offset)
            .checked_sub(1)?;
        Some((index, offset - self.ranges[index].start))
    }

    pub fn selected(&self, range: Range<usize>) -> Range<usize> {
        match (self.point(range.start), self.point(range.end)) {
            (Some((first, _)), Some((last, end))) if range.start <= range.end => {
                first..last + usize::from(range.is_empty() || end != 0)
            }
            _ => 0..0,
        }
    }

    pub fn replace(
        &self,
        document: &mut Document,
        range: Range<usize>,
        insert: &str,
        typing: Option<&[TextStyle]>,
    ) -> Result<(), &'static str> {
        if self.text.get(range.clone()).is_none() {
            return Err("The edit range is invalid.");
        }
        if range.is_empty() && insert.is_empty() {
            return Ok(());
        }

        let empty = document.blocks.is_empty();
        let ((first, start), (last, end)) = match (self.point(range.start), self.point(range.end)) {
            (Some(left), Some(right)) => (left, right),
            _ if empty => ((0, 0), (0, 0)),
            _ => return Err("The edit range is invalid."),
        };
        let replaced = first..if empty { 0 } else { last + 1 };
        let available = MAX_BLOCKS.saturating_sub(document.blocks.len() - replaced.len());
        let embedded = first == last && !empty && trusted(document.blocks[first].kind);
        let line_count = if embedded {
            1
        } else {
            insert.split('\n').take(available + 1).count()
        };
        if line_count > available {
            return Err("The edit would exceed the document's block limit.");
        }
        if embedded {
            document.blocks[first]
                .text
                .replace_range(start..end, insert);
            return Ok(());
        }

        let blank;
        let (left, right) = if empty {
            blank = Block::new(BlockKind::Paragraph);
            (&blank, &blank)
        } else {
            (&document.blocks[first], &document.blocks[last])
        };
        let prefix = &left.text[..start];
        let suffix = &right.text[end..];
        let splits = line_count > 1;
        let right_survives = !suffix.is_empty() || right.text.is_empty();
        // A join keeps the nonempty survivor; a split can keep both boundary
        // blocks, including an empty one, on separate output lines.
        let keep_left = first == last
            || !prefix.is_empty()
            || !right_survives
            || (left.text.is_empty() && (splits || suffix.is_empty()));

        let joins_unlike = !splits
            && !prefix.is_empty()
            && !suffix.is_empty()
            && left.kind != right.kind
            && (trusted(left.kind) || trusted(right.kind));
        // In a mixed selection, inserted text is prose. A newline can keep it
        // on a separate line from either surviving TeX fragment.
        let uniform_tex = first != last
            && trusted(left.kind)
            && document.blocks[replaced.clone()]
                .iter()
                .all(|block| block.kind == left.kind);
        let joins_insert = !uniform_tex
            && !insert.is_empty()
            && ((!prefix.is_empty() && trusted(left.kind) && !insert.starts_with('\n'))
                || (!suffix.is_empty() && trusted(right.kind) && !insert.ends_with('\n')));
        if joins_unlike || joins_insert {
            return Err("The edit would join TeX with prose or a different TeX block kind.");
        }
        let deletes_both = first != last
            && prefix.is_empty()
            && suffix.is_empty()
            && !left.text.is_empty()
            && !right.text.is_empty();
        let inherited: Vec<_> = if typing.is_none() && !insert.is_empty() {
            STYLES
                .into_iter()
                .filter(|&style| self.has_style(document, range.clone(), style))
                .collect()
        } else {
            Vec::new()
        };
        let typing = typing.unwrap_or(&inherited);

        let continuation = continuation(if keep_left { left.kind } else { right.kind });
        let mut result = Vec::with_capacity(line_count);
        for (index, line) in insert.split('\n').enumerate() {
            let is_first = index == 0;
            let is_last = index + 1 == line_count;
            let anchor = if is_first && keep_left {
                Some(left)
            } else if is_last && right_survives && first != last {
                Some(right)
            } else {
                None
            };
            let head = if is_first { prefix } else { "" };
            let tail = if is_last { suffix } else { "" };
            let mut kind = anchor.map_or(continuation, |block| block.kind);
            // An empty or deleted TeX block must not make new prose trusted.
            if trusted(kind)
                && (deletes_both || (head.is_empty() && tail.is_empty() && !line.is_empty()))
            {
                kind = BlockKind::Paragraph;
            }

            let mut block = match anchor {
                Some(anchor) => Block {
                    id: anchor.id,
                    kind,
                    text: String::new(),
                    marks: Vec::new(),
                },
                None => Block::new(kind),
            };
            block.text.reserve(head.len() + line.len() + tail.len());
            block.text.push_str(head);
            block.text.push_str(line);
            block.text.push_str(tail);
            if !trusted(kind) {
                if is_first {
                    append_marks(&mut block.marks, left, 0..start, 0);
                }
                if !line.is_empty() {
                    block.marks.extend(typing.iter().map(|&style| Mark {
                        range: head.len()..head.len() + line.len(),
                        style,
                    }));
                }
                if is_last {
                    append_marks(
                        &mut block.marks,
                        right,
                        end..right.text.len(),
                        head.len() + line.len(),
                    );
                }
                normalize(&mut block.marks);
            }
            result.push(block);
        }
        document.blocks.splice(replaced, result);
        Ok(())
    }

    pub fn toggle(&self, document: &mut Document, range: Range<usize>, style: TextStyle) {
        let selected = self.selected(range.clone());
        let remove = selected.clone().all(|index| {
            let block = &document.blocks[index];
            trusted(block.kind)
                || self
                    .fragment(index, &range)
                    .is_none_or(|span| covered(block, span, style))
        });
        for index in selected {
            let block = &mut document.blocks[index];
            if trusted(block.kind) {
                continue;
            }
            let Some(span) = self.fragment(index, &range) else {
                continue;
            };
            if remove {
                block.marks = block
                    .marks
                    .drain(..)
                    .flat_map(|mut mark| {
                        if mark.style != style || intersection(&mark.range, &span).is_none() {
                            return [Some(mark), None];
                        }
                        let tail = (span.end < mark.range.end).then_some(Mark {
                            range: span.end..mark.range.end,
                            style,
                        });
                        mark.range.end = span.start;
                        [(mark.range.start < mark.range.end).then_some(mark), tail]
                    })
                    .flatten()
                    .collect();
            } else {
                block.marks.push(Mark { range: span, style });
            }
            normalize(&mut block.marks);
        }
    }

    pub fn has_style(&self, document: &Document, range: Range<usize>, style: TextStyle) -> bool {
        if range.is_empty() {
            return self.point(range.start).is_some_and(|(index, offset)| {
                let block = &document.blocks[index];
                // Prefer the character before the caret, or the first one at
                // a block start. Never inherit across a structural separator.
                let probe = offset.saturating_sub(1);
                !trusted(block.kind)
                    && block
                        .marks
                        .iter()
                        .any(|mark| mark.style == style && mark.range.contains(&probe))
            });
        }
        let mut spans = self
            .selected(range.clone())
            .filter_map(|index| self.fragment(index, &range).map(|span| (index, span)))
            .peekable();
        spans.peek().is_some()
            && spans.all(|(index, span)| covered(&document.blocks[index], span, style))
    }

    fn fragment(&self, index: usize, range: &Range<usize>) -> Option<Range<usize>> {
        let block = &self.ranges[index];
        intersection(block, range).map(|span| span.start - block.start..span.end - block.start)
    }
}

fn continuation(kind: BlockKind) -> BlockKind {
    match kind {
        BlockKind::BulletItem | BlockKind::NumberedItem => kind,
        _ => BlockKind::Paragraph,
    }
}

fn trusted(kind: BlockKind) -> bool {
    matches!(kind, BlockKind::Equation | BlockKind::RawLatex)
}

fn intersection(left: &Range<usize>, right: &Range<usize>) -> Option<Range<usize>> {
    let span = left.start.max(right.start)..left.end.min(right.end);
    (span.start < span.end).then_some(span)
}

fn covered(block: &Block, span: Range<usize>, style: TextStyle) -> bool {
    if trusted(block.kind) {
        return false;
    }
    // Valid model marks of one style never overlap, but may be adjacent and
    // do not have to be in order.
    block
        .marks
        .iter()
        .filter(|mark| mark.style == style)
        .filter_map(|mark| intersection(&mark.range, &span))
        .map(|part| part.len())
        .sum::<usize>()
        == span.len()
}

fn append_marks(marks: &mut Vec<Mark>, block: &Block, span: Range<usize>, offset: usize) {
    marks.extend(block.marks.iter().filter_map(|mark| {
        let part = intersection(&mark.range, &span)?;
        Some(Mark {
            range: offset + (part.start - span.start)..offset + (part.end - span.start),
            style: mark.style,
        })
    }));
}

fn normalize(marks: &mut Vec<Mark>) {
    marks.sort_unstable_by_key(|mark| {
        let style = match mark.style {
            TextStyle::Bold => 0,
            TextStyle::Italic => 1,
            TextStyle::Code => 2,
        };
        (style, mark.range.start)
    });
    marks.dedup_by(|next, previous| {
        if next.style == previous.style && next.range.start <= previous.range.end {
            previous.range.end = previous.range.end.max(next.range.end);
            true
        } else {
            false
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use BlockKind::*;
    use TextStyle::*;

    fn document(blocks: impl IntoIterator<Item = (BlockKind, &'static str)>) -> Document {
        let mut document = Document::new();
        document.blocks = blocks
            .into_iter()
            .map(|(kind, text)| Block {
                text: text.into(),
                ..Block::new(kind)
            })
            .collect();
        document
    }

    fn mark(style: TextStyle, range: Range<usize>) -> Mark {
        Mark { range, style }
    }

    #[test]
    fn projection_distinguishes_legacy_newlines_and_separators() {
        let document = document([(Paragraph, "é\nx"), (BulletItem, ""), (Heading, "é")]);
        let p = Projection::new(&document);
        assert_eq!(p.text, "é\nx\n\né");
        assert_eq!(p.ranges, [0..4, 5..5, 6..8]);
        assert_eq!(p.point(1), None);
        assert_eq!(p.point(3), Some((0, 3)));
        assert_eq!(p.point(4), Some((0, 4)));
        assert_eq!(p.point(5), Some((1, 0)));
        assert_eq!(p.point(6), Some((2, 0)));
        assert_eq!(p.point(8), Some((2, 2)));
        assert_eq!(p.point(9), None);
        assert_eq!(p.selected(2..6), 0..2);
        assert_eq!(p.selected(5..5), 1..2);
        assert_eq!(p.selected(6..8), 2..3);
    }

    #[test]
    fn edits_the_given_occurrence_and_rejects_invalid_byte_ranges() {
        let mut document = document([(Paragraph, "ééé"), (Paragraph, "ééé")]);
        document.blocks[0].marks = vec![mark(Italic, 4..6)];
        let untouched = document.blocks[1].clone();
        let p = Projection::new(&document);
        let original = document.clone();
        assert!(p.replace(&mut document, 1..2, "!", None).is_err());
        assert_eq!(document, original);
        p.replace(&mut document, 2..4, "🙂", None).unwrap();
        assert_eq!(Projection::new(&document).text, "é🙂é\nééé");
        assert_eq!(document.blocks[0].marks, [mark(Italic, 6..8)]);
        assert_eq!(document.blocks[1], untouched);
    }

    #[test]
    fn splits_headings_into_paragraphs_and_continues_lists() {
        for (kind, next) in [
            (Heading, Paragraph),
            (Subheading, Paragraph),
            (Subsubheading, Paragraph),
            (BulletItem, BulletItem),
            (NumberedItem, NumberedItem),
        ] {
            let mut document = document([(kind, "é\nlegacy"), (Paragraph, "untouched")]);
            let first_id = document.blocks[0].id;
            let untouched = document.blocks[1].clone();
            document.blocks[0].marks = vec![mark(Bold, 0..9)];
            Projection::new(&document)
                .replace(&mut document, 2..2, "\n雪\n", None)
                .unwrap();
            assert_eq!(
                Projection::new(&document).text,
                "é\n雪\n\nlegacy\nuntouched"
            );
            assert_eq!(document.blocks[0].id, first_id);
            assert_eq!(document.blocks[0].kind, kind);
            assert_eq!(document.blocks[0].marks, [mark(Bold, 0..2)]);
            assert_eq!(document.blocks[1].kind, next);
            assert_eq!(document.blocks[1].marks, [mark(Bold, 0..3)]);
            assert_eq!(document.blocks[2].kind, next);
            assert_eq!(document.blocks[2].marks, [mark(Bold, 0..7)]);
            assert_eq!(document.blocks[3], untouched);
            document.validate().unwrap();
        }
    }

    #[test]
    fn joining_blocks_keeps_the_surviving_identity_and_rebases_marks() {
        let original = document([(Heading, "abc"), (Paragraph, "éx")]);
        let mut joined = original.clone();
        joined.blocks[0].marks = vec![mark(Italic, 0..3)];
        joined.blocks[1].marks = vec![mark(Italic, 0..2), mark(Bold, 0..3)];
        Projection::new(&joined)
            .replace(&mut joined, 1..4, "", None)
            .unwrap();
        assert_eq!(joined.blocks.len(), 1);
        assert_eq!(joined.blocks[0].id, original.blocks[0].id);
        assert_eq!(joined.blocks[0].text, "aéx");
        assert_eq!(
            joined.blocks[0].marks,
            [mark(Bold, 1..4), mark(Italic, 0..3)]
        );

        let mut right_only = original.clone();
        Projection::new(&right_only)
            .replace(&mut right_only, 0..4, "", None)
            .unwrap();
        assert_eq!(right_only.blocks, original.blocks[1..]);

        let mut both = original.clone();
        Projection::new(&both)
            .replace(&mut both, 2..4, "!\n", None)
            .unwrap();
        assert_eq!(both.blocks[0].id, original.blocks[0].id);
        assert_eq!(both.blocks[0].text, "ab!");
        assert_eq!(both.blocks[1], original.blocks[1]);
    }

    #[test]
    fn caret_inheritance_and_explicit_typing_agree_with_marks() {
        let mut document = document([(Paragraph, "éx"), (Paragraph, "y")]);
        document.blocks[0].marks = vec![mark(Bold, 0..2), mark(Italic, 2..3)];
        let p = Projection::new(&document);
        assert!(p.has_style(&document, 0..0, Bold));
        assert!(p.has_style(&document, 2..2, Bold));
        assert!(!p.has_style(&document, 2..2, Italic));
        assert!(p.has_style(&document, 3..3, Italic));
        assert!(!p.has_style(&document, 4..4, Italic));
        p.replace(&mut document, 2..2, "語", None).unwrap();
        assert_eq!(
            document.blocks[0].marks,
            [mark(Bold, 0..5), mark(Italic, 5..6)]
        );
        Projection::new(&document)
            .replace(&mut document, 5..5, "z", Some(&[]))
            .unwrap();
        assert_eq!(
            document.blocks[0].marks,
            [mark(Bold, 0..5), mark(Italic, 6..7)]
        );
        Projection::new(&document)
            .replace(&mut document, 0..2, "ø", Some(&[Code, Code]))
            .unwrap();
        assert_eq!(
            document.blocks[0].marks,
            [mark(Bold, 2..5), mark(Italic, 6..7), mark(Code, 0..2)]
        );
    }

    #[test]
    fn style_queries_and_toggles_cover_bytes_not_separators() {
        let mut document = document([(Paragraph, "aéx"), (Paragraph, ""), (BulletItem, "雪yz")]);
        document.blocks[0].marks = vec![mark(Bold, 3..4), mark(Bold, 0..3), mark(Code, 0..4)];
        document.blocks[2].marks = vec![mark(Bold, 0..5)];
        let p = Projection::new(&document);
        assert!(p.has_style(&document, 1..10, Bold));
        assert!(!p.has_style(&document, 4..6, Bold));
        p.toggle(&mut document, 1..10, Bold);
        assert_eq!(
            document.blocks[0].marks,
            [mark(Bold, 0..1), mark(Code, 0..4)]
        );
        assert_eq!(document.blocks[2].marks, [mark(Bold, 4..5)]);
        p.toggle(&mut document, 1..10, Bold);
        assert_eq!(
            document.blocks[0].marks,
            [mark(Bold, 0..4), mark(Code, 0..4)]
        );
        assert_eq!(document.blocks[2].marks, [mark(Bold, 0..5)]);
        p.toggle(&mut document, 1..3, Code);
        assert_eq!(
            document.blocks[0].marks,
            [mark(Bold, 0..4), mark(Code, 0..1), mark(Code, 3..4)]
        );
        document.validate().unwrap();
    }

    #[test]
    fn mixed_selection_toggles_only_markable_text() {
        let mut document = document([(Paragraph, "a"), (Equation, "x"), (Paragraph, "b")]);
        let p = Projection::new(&document);
        p.toggle(&mut document, 0..5, Bold);
        assert_eq!(document.blocks[0].marks, [mark(Bold, 0..1)]);
        assert_eq!(document.blocks[2].marks, [mark(Bold, 0..1)]);
        assert!(!p.has_style(&document, 0..5, Bold));
        p.toggle(&mut document, 0..5, Bold);
        assert!(document.blocks.iter().all(|block| block.marks.is_empty()));
    }

    #[test]
    fn tex_edits_keep_embedded_newlines_without_marks() {
        let mut document = document([(Equation, "a+b"), (RawLatex, "one\ntwo")]);
        Projection::new(&document)
            .replace(&mut document, 1..2, "\n=\n", Some(&[Bold]))
            .unwrap();
        assert_eq!(document.blocks[0].text, "a\n=\nb");
        let p = Projection::new(&document);
        p.replace(&mut document, 9..10, "\n\n", None).unwrap();
        assert_eq!(document.blocks[1].text, "one\n\ntwo");
        let p = Projection::new(&document);
        p.toggle(&mut document, 0..p.text.len(), Bold);
        assert!(document.blocks.iter().all(|block| block.marks.is_empty()));
        assert!(!p.has_style(&document, 1..1, Bold));
    }

    #[test]
    fn joining_prose_and_tex_or_different_tex_kinds_is_rejected() {
        for (left, right) in [
            (RawLatex, Paragraph),
            (Paragraph, Equation),
            (Equation, RawLatex),
        ] {
            let original = document([(left, "left"), (right, "right")]);
            let mut edited = original.clone();
            let p = Projection::new(&original);
            assert!(
                p.replace(&mut edited, p.ranges[0].end..p.ranges[1].start, "", None)
                    .is_err()
            );
            assert_eq!(edited, original);
        }
    }

    #[test]
    fn mixed_replacements_must_keep_inserted_prose_separate_from_tex() {
        for (blocks, range, rejected, separated, survivor) in [
            (
                [(RawLatex, "keep"), (Paragraph, "drop")],
                4..9,
                "\\command\n",
                "\n\\command",
                0,
            ),
            (
                [(Paragraph, "drop"), (Equation, "keep")],
                0..5,
                "\n\\command",
                "\\command\n",
                1,
            ),
        ] {
            let original = document(blocks);
            let mut edited = original.clone();
            let p = Projection::new(&original);
            for insert in [r"\command", rejected] {
                assert!(p.replace(&mut edited, range.clone(), insert, None).is_err());
                assert_eq!(edited, original);
            }
            p.replace(&mut edited, range, separated, None).unwrap();
            assert_eq!(edited.blocks[survivor], original.blocks[survivor]);
            assert_eq!(edited.blocks[1 - survivor].kind, Paragraph);
            assert!(
                edited
                    .generate()
                    .source
                    .contains(r"\textbackslash{}command")
            );
        }
    }

    #[test]
    fn mixed_replacements_can_keep_both_tex_fragments_separate() {
        let original = document([(RawLatex, "x"), (Paragraph, "removed"), (RawLatex, "y")]);
        let mut edited = original.clone();
        let p = Projection::new(&original);
        let range = p.ranges[0].end..p.ranges[2].start;
        assert!(
            p.replace(&mut edited, range.clone(), r"\command", None)
                .is_err()
        );
        assert_eq!(edited, original);
        p.replace(&mut edited, range, "\n\\command\n", None)
            .unwrap();
        assert_eq!(edited.blocks[0], original.blocks[0]);
        assert_eq!(edited.blocks[1].kind, Paragraph);
        assert_eq!(edited.blocks[2], original.blocks[2]);
        assert_eq!(Projection::new(&edited).text, "x\n\\command\ny");
    }

    #[test]
    fn selecting_whole_tex_blocks_allows_deletion_or_prose_replacement() {
        let original = document([
            (Paragraph, "left"),
            (RawLatex, "raw"),
            (Equation, "x"),
            (Paragraph, "right"),
        ]);
        let p = Projection::new(&original);
        let range = p.ranges[1].start..p.ranges[3].start;
        let mut deleted = original.clone();
        p.replace(&mut deleted, range.clone(), "", None).unwrap();
        assert_eq!(
            deleted.blocks,
            [original.blocks[0].clone(), original.blocks[3].clone()]
        );

        let mut edited = original.clone();
        p.replace(&mut edited, range, "\\command\n", None).unwrap();
        assert_eq!(edited.blocks[0], original.blocks[0]);
        assert_eq!(edited.blocks[1].kind, Paragraph);
        assert_eq!(edited.blocks[2], original.blocks[3]);
        assert!(
            edited
                .generate()
                .source
                .contains(r"\textbackslash{}command")
        );
    }

    #[test]
    fn uniform_tex_replacements_do_not_make_insert_only_pieces_trusted() {
        let original = document([(RawLatex, "x"), (RawLatex, "")]);
        let mut edited = original.clone();
        let p = Projection::new(&original);
        p.replace(&mut edited, 1..2, "+1\n\\middle\n\\last", None)
            .unwrap();
        assert_eq!(edited.blocks[0].id, original.blocks[0].id);
        assert_eq!(edited.blocks[0].kind, RawLatex);
        assert_eq!(edited.blocks[0].text, "x+1");
        assert_eq!(edited.blocks[1].kind, Paragraph);
        assert_eq!(edited.blocks[2].kind, Paragraph);
        assert_eq!(Projection::new(&edited).text, "x+1\n\\middle\n\\last");
    }

    #[test]
    fn deleting_a_separator_drops_the_empty_neighbor() {
        for blocks in [
            [(RawLatex, "x\ny"), (Paragraph, "")],
            [(Paragraph, ""), (RawLatex, "x\ny")],
            [(Equation, ""), (RawLatex, "x\ny")],
            [(Paragraph, "prose"), (Equation, "")],
        ] {
            let mut document = document(blocks);
            let survivor = document
                .blocks
                .iter()
                .find(|block| !block.text.is_empty())
                .unwrap()
                .clone();
            let p = Projection::new(&document);
            p.replace(&mut document, p.ranges[0].end..p.ranges[1].start, "", None)
                .unwrap();
            assert_eq!(document.blocks, [survivor]);
        }
    }

    #[test]
    fn empty_document_accepts_first_typing() {
        let mut document = document([]);
        let p = Projection::new(&document);
        assert_eq!(p.point(0), None);
        assert_eq!(p.selected(0..0), 0..0);
        assert!(!p.has_style(&document, 0..0, Bold));
        p.toggle(&mut document, 0..0, Bold);
        p.replace(&mut document, 0..0, "", None).unwrap();
        assert!(document.blocks.is_empty());
        p.replace(&mut document, 0..0, "é\n雪", Some(&[Bold]))
            .unwrap();
        assert_eq!(Projection::new(&document).text, "é\n雪");
        assert!(document.blocks.iter().all(|block| block.kind == Paragraph));
        assert_eq!(document.blocks[0].marks, [mark(Bold, 0..2)]);
        assert_eq!(document.blocks[1].marks, [mark(Bold, 0..3)]);
    }

    #[test]
    fn replacements_preflight_the_net_block_count() {
        let mut empty = document([]);
        let original = empty.clone();
        let too_many = "\n".repeat(MAX_BLOCKS);
        assert!(
            Projection::new(&empty)
                .replace(&mut empty, 0..0, &too_many, None)
                .is_err()
        );
        assert_eq!(empty, original);

        let mut capped = document([(Paragraph, "x"), (Equation, "y")]);
        capped
            .blocks
            .resize_with(MAX_BLOCKS, || Block::new(Paragraph));
        let original = capped.clone();
        let p = Projection::new(&capped);
        assert!(p.replace(&mut capped, 1..1, "\n", None).is_err());
        assert_eq!(capped, original);

        let equation_end = p.ranges[1].end;
        p.replace(&mut capped, equation_end..equation_end, &too_many, None)
            .unwrap();
        assert_eq!(capped.blocks.len(), MAX_BLOCKS);
        assert_eq!(capped.blocks[1].text, format!("y{too_many}"));

        let p = Projection::new(&capped);
        let at_limit = "\n".repeat(MAX_BLOCKS - 1);
        p.replace(&mut capped, 0..p.text.len(), &at_limit, None)
            .unwrap();
        assert_eq!(capped.blocks.len(), MAX_BLOCKS);
        assert_eq!(Projection::new(&capped).text, at_limit);
    }

    #[test]
    fn projected_replacements_match_string_edits_at_every_byte_boundary() {
        let mut original = document([
            (Subheading, "é\na"),
            (Paragraph, ""),
            (NumberedItem, "a"),
            (RawLatex, "λ\nz"),
        ]);
        original.blocks[0].marks = vec![mark(Bold, 0..4)];
        let p = Projection::new(&original);
        let points: Vec<_> = (0..=p.text.len())
            .filter(|&i| p.text.is_char_boundary(i))
            .collect();
        for (i, &start) in points.iter().enumerate() {
            for &end in &points[i..] {
                for insert in ["", "é", "\n", "\n雪\n", "x\r\ny"] {
                    let mut expected = p.text.clone();
                    expected.replace_range(start..end, insert);
                    let mut edited = original.clone();
                    if p.replace(&mut edited, start..end, insert, None).is_ok() {
                        assert_eq!(Projection::new(&edited).text, expected);
                        edited.validate().unwrap();
                    } else {
                        assert_eq!(edited, original);
                    }
                }
            }
        }
    }
}
