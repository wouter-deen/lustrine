use std::collections::{HashSet, VecDeque};
use std::fmt::{self, Write as _};
use std::mem;
use std::ops::Range;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) const MAX_SOURCE_BYTES: usize = 2 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 4096;
const MAX_BLOCKS: usize = 4096;
const MAX_HISTORY_ENTRIES: usize = 64;
const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Document {
    pub id: Uuid,
    pub title: String,
    pub author: String,
    pub settings: Settings,
    /// Trusted LaTeX inserted after the managed preamble.
    pub preamble: String,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Block {
    pub id: Uuid,
    pub kind: BlockKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BlockKind {
    Paragraph,
    Heading,
    /// Trusted LaTeX math body, without outer display delimiters.
    Equation,
    /// Trusted LaTeX passed through as written.
    RawLatex,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub template: Template,
    pub font_size: FontSize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Template {
    /// US Letter, with 1-inch margins.
    #[default]
    Article,
    /// 4.5 × 5 inches, with the live fixture's 0.48-inch margins.
    Compact,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum FontSize {
    #[serde(rename = "10pt")]
    Pt10,
    #[default]
    #[serde(rename = "11pt")]
    Pt11,
    #[serde(rename = "12pt")]
    Pt12,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Generated {
    pub source: String,
    /// One mapping per block, in document order (including empty blocks).
    pub blocks: Vec<BlockMapping>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BlockMapping {
    pub block_id: Uuid,
    /// Half-open UTF-8 byte range in `Generated::source`, including any block
    /// wrapper but not the following separator. Empty ranges own no bytes.
    pub range: Range<usize>,
}

impl Block {
    pub(crate) fn new(kind: BlockKind) -> Self {
        Self {
            id: Uuid::new_v4(),
            kind,
            text: String::new(),
        }
    }
}

impl Document {
    pub(crate) fn new() -> Self {
        Self {
            id: Uuid::new_v4(),
            title: String::new(),
            author: String::new(),
            settings: Settings::default(),
            preamble: String::new(),
            blocks: vec![Block::new(BlockKind::Paragraph)],
        }
    }

    pub(crate) fn example() -> Self {
        use BlockKind::{Equation, Heading, Paragraph, RawLatex};

        Self {
            id: Uuid::new_v4(),
            title: "Editing in place".into(),
            author: String::new(),
            settings: Settings {
                template: Template::Compact,
                font_size: FontSize::Pt10,
            },
            preamble: String::new(),
            blocks: [
                (
                    Paragraph,
                    "A small page can still show careful typography. Notice the fi and fl \
                     ligatures, the tight spacing in AVATAR, and the shape of the letters in \
                     office, affine, efficient. This paragraph is deliberately compact, with \
                     enough prose to exercise line breaking and ordinary word spacing.",
                ),
                (Equation, r"\frac{1}{1+x^2} = \sqrt{\frac{1}{(1+x^2)^2}}"),
                (
                    Paragraph,
                    "Try changing one word in the first paragraph. Short edits that keep the \
                     same row geometry can appear before the full document is laid out again.",
                ),
                (RawLatex, r"\newpage"),
                (Heading, "A second page"),
                (
                    Paragraph,
                    "Scroll here and edit this paragraph or the previous page. A larger \
                     change can move a paragraph to another page, so the preview waits \
                     for a new layout instead of painting over the old one.",
                ),
            ]
            .into_iter()
            .map(|(kind, text)| Block {
                text: text.into(),
                ..Block::new(kind)
            })
            .collect(),
        }
    }

    /// Checks model and size invariants, not TeX syntax or safety. Validate
    /// newly loaded documents before using them as the starting state.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.id.is_nil() {
            return Err("The document ID must not be nil.".into());
        }
        if self.blocks.len() > MAX_BLOCKS {
            return Err(format!("A document may have at most {MAX_BLOCKS} blocks."));
        }
        if self.title.len() > MAX_METADATA_BYTES || self.author.len() > MAX_METADATA_BYTES {
            return Err(format!(
                "The title and author may each have at most {MAX_METADATA_BYTES} UTF-8 bytes."
            ));
        }

        let mut bytes = 0usize;
        let mut check_text = |text: &str| {
            bytes = bytes.saturating_add(text.len());
            if bytes > MAX_SOURCE_BYTES {
                return Err("Document text exceeds the 2 MiB limit.");
            }
            if text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            {
                return Err("Document text contains an unsupported control character.");
            }
            Ok(())
        };
        for text in [&self.title, &self.author, &self.preamble] {
            check_text(text)?;
        }
        let mut ids = HashSet::with_capacity(self.blocks.len() + 1);
        ids.insert(self.id);
        for (index, block) in self.blocks.iter().enumerate() {
            if block.id.is_nil() || !ids.insert(block.id) {
                return Err(format!("Block {} has a nil or duplicate ID.", index + 1));
            }
            check_text(&block.text)?;
        }

        self.write_source(&mut Output::default(), |_, _| {})
            .map_err(|_| "Generated LaTeX exceeds the 2 MiB limit.".into())
    }

    /// Generates a single LuaLaTeX source file (the engine's `main.tex`). No
    /// paths or generated text are derived from document or block IDs.
    pub(crate) fn generate(&self) -> Generated {
        let mut source = String::new();
        let mut blocks = Vec::with_capacity(self.blocks.len());
        let mut out = Output {
            source: Some(&mut source),
            len: 0,
        };
        self.write_source(&mut out, |block_id, range| {
            blocks.push(BlockMapping { block_id, range });
        })
        .expect("writing to a String cannot fail");
        Generated { source, blocks }
    }

    fn write_source(
        &self,
        out: &mut Output<'_>,
        mut map: impl FnMut(Uuid, Range<usize>),
    ) -> fmt::Result {
        let size = match self.settings.font_size {
            FontSize::Pt10 => "10pt",
            FontSize::Pt11 => "11pt",
            FontSize::Pt12 => "12pt",
        };
        let geometry = match self.settings.template {
            Template::Article => "letterpaper,margin=1in",
            Template::Compact => "paperwidth=4.5in,paperheight=5in,margin=0.48in",
        };
        writeln!(out, r"\documentclass[{size}]{{article}}")?;
        writeln!(out, r"\usepackage[{geometry}]{{geometry}}")?;
        out.write_str("\\usepackage{fontspec}\n")?;
        if self
            .blocks
            .iter()
            .any(|block| block.kind == BlockKind::Equation)
        {
            out.write_str("\\usepackage{amsmath}\n")?;
        }
        out.write_str(concat!(
            "\\usepackage{unicode-math}\n",
            "\\setmainfont{Latin Modern Roman}[Renderer=Basic]\n",
            "\\setmathfont{Latin Modern Math}\n",
            "\\setlength{\\parindent}{0pt}\n",
            "\\setlength{\\parskip}{0.55em}\n",
            "\\setlength{\\emergencystretch}{1em}\n",
        ))?;
        let has_title = !plain_empty(&self.title) || !plain_empty(&self.author);
        if has_title {
            out.write_str("\\title{")?;
            write_plain(out, &self.title)?;
            out.write_str("}\n\\author{")?;
            write_plain(out, &self.author)?;
            out.write_str("}\n\\date{}\n")?;
        }
        if !self.preamble.is_empty() {
            writeln!(out, "\n{}", self.preamble)?;
        }
        out.write_str("\n\\begin{document}\n")?;
        if has_title {
            out.write_str("\\maketitle\n")?;
        }
        out.write_char('\n')?;

        let mut has_body = has_title;
        for block in &self.blocks {
            let start = out.len;
            match block.kind {
                BlockKind::Paragraph => write_plain(out, &block.text)?,
                BlockKind::Heading if !plain_empty(&block.text) => {
                    out.write_str("\\section*{")?;
                    write_plain(out, &block.text)?;
                    out.write_char('}')?;
                }
                BlockKind::Equation if !plain_empty(&block.text) => {
                    write!(out, "\\[\n{}\n\\]", block.text)?;
                }
                BlockKind::RawLatex => out.write_str(&block.text)?,
                _ => {}
            }
            map(block.id, start..out.len);
            if out.len != start {
                has_body = true;
                // The live engine sees ordinary TeX paragraph boundaries.
                out.write_str("\n\n")?;
            }
        }
        if !has_body {
            // An empty document still exports a blank page, not an empty PDF job.
            out.write_str("\\null\n")?;
        }
        out.write_str("\\end{document}\n")
    }
}

/// The same emitter drives generation and allocation-free size validation.
#[derive(Default)]
struct Output<'a> {
    source: Option<&'a mut String>,
    len: usize,
}

impl fmt::Write for Output<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if let Some(source) = self.source.as_deref_mut() {
            source.push_str(text);
        } else if text.len() > MAX_SOURCE_BYTES - self.len {
            return Err(fmt::Error);
        }
        self.len += text.len();
        Ok(())
    }
}

// A plain textarea maps to one TeX paragraph or argument; preserve non-ASCII
// spaces (such as NBSP), but treat ASCII line breaks and tabs as word spacing.
fn plain_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn plain_empty(text: &str) -> bool {
    text.trim_matches(plain_space).is_empty()
}

fn write_plain(out: &mut impl fmt::Write, text: &str) -> fmt::Result {
    let mut space = false;
    for c in text.trim_matches(plain_space).chars() {
        if plain_space(c) {
            space = true;
            continue;
        }
        if mem::take(&mut space) {
            out.write_char(' ')?;
        }
        out.write_str(match c {
            '\\' => r"\textbackslash{}",
            '{' => r"\{",
            '}' => r"\}",
            '$' => r"\$",
            '&' => r"\&",
            '#' => r"\#",
            '^' => r"\textasciicircum{}",
            '_' => r"\_",
            '%' => r"\%",
            '~' => r"\textasciitilde{}",
            _ => {
                out.write_char(c)?;
                continue;
            }
        })?;
    }
    Ok(())
}

pub(crate) struct History {
    document: Document,
    revision: u64,
    undo: Snapshots,
    redo: Snapshots,
}

impl History {
    /// Starts a new history at revision zero. The caller validates loaded data.
    pub(crate) fn new(document: Document) -> Self {
        Self {
            document,
            revision: 0,
            undo: Snapshots::default(),
            redo: Snapshots::default(),
        }
    }

    pub(crate) fn document(&self) -> &Document {
        &self.document
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// Applies a transaction to a draft. Failed and unchanged edits leave all
    /// history (including any redo branch) and the revision untouched.
    pub(crate) fn edit(&mut self, edit: impl FnOnce(&mut Document)) -> Result<bool, String> {
        let mut draft = self.document.clone();
        edit(&mut draft);
        if draft == self.document {
            return Ok(false);
        }
        if draft.id != self.document.id {
            return Err("An edit cannot change the document ID.".into());
        }
        draft.validate()?;
        self.undo.push(mem::replace(&mut self.document, draft));
        self.redo = Snapshots::default();
        self.advance_revision();
        Ok(true)
    }

    pub(crate) fn undo(&mut self) -> bool {
        self.restore(false)
    }

    pub(crate) fn redo(&mut self) -> bool {
        self.restore(true)
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.entries.is_empty()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.entries.is_empty()
    }

    fn restore(&mut self, redo: bool) -> bool {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(document) = from.pop() else {
            return false;
        };
        to.push(mem::replace(&mut self.document, document));
        self.advance_revision();
        true
    }

    fn advance_revision(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("document revision overflow");
    }
}

#[derive(Default)]
struct Snapshots {
    entries: VecDeque<(Document, usize)>,
    bytes: usize,
}

impl Snapshots {
    fn push(&mut self, document: Document) {
        // Charge retained capacity, not just string lengths. Each direction
        // has its own budget and evicts the farthest states first.
        let bytes = mem::size_of::<(Document, usize)>()
            + document.title.capacity()
            + document.author.capacity()
            + document.preamble.capacity()
            + document.blocks.capacity() * mem::size_of::<Block>()
            + document
                .blocks
                .iter()
                .map(|block| block.text.capacity())
                .sum::<usize>();
        self.entries.push_back((document, bytes));
        self.bytes += bytes;
        while self.entries.len() > MAX_HISTORY_ENTRIES || self.bytes > MAX_HISTORY_BYTES {
            let (_, evicted) = self
                .entries
                .pop_front()
                .expect("over-budget stack is nonempty");
            self.bytes -= evicted;
        }
    }

    fn pop(&mut self) -> Option<Document> {
        let (document, bytes) = self.entries.pop_back()?;
        self.bytes -= bytes;
        Some(document)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_documents_have_fresh_ids_and_an_empty_paragraph() {
        let first = Document::new();
        let second = Document::new();
        first.validate().unwrap();
        assert_ne!(first.id, second.id);
        assert!(first.title.is_empty() && first.author.is_empty() && first.preamble.is_empty());
        assert_eq!(first.settings, Settings::default());
        assert_eq!(first.blocks.len(), 1);
        assert_ne!(first.blocks[0].id, second.blocks[0].id);
        assert_eq!(first.blocks[0].kind, BlockKind::Paragraph);
        let generated = first.generate();
        assert!(generated.blocks[0].range.is_empty());
        assert!(generated.source.contains("\n\\null\n\\end{document}\n"));
    }

    #[test]
    fn demo_source_is_independent_of_ids_and_has_a_plain_live_paragraph() {
        let mut document = Document::example();
        document.validate().unwrap();
        let original = document.generate();
        assert_eq!(original.source, Document::example().generate().source);
        assert_eq!(original.source.matches("\\newpage").count(), 1);
        assert_eq!(original.source.matches("careful").count(), 1);
        assert_eq!(document.blocks[0].kind, BlockKind::Paragraph);
        let paragraph = &original.blocks[0];
        assert!(original.source[paragraph.range.clone()].contains("careful"));
        assert!(original.source[..paragraph.range.start].ends_with("\n\n"));
        assert!(original.source[paragraph.range.end..].starts_with("\n\n"));

        document.blocks[0].text = document.blocks[0].text.replace("careful", "precise");
        let edited = document.generate();
        assert_eq!(edited.source, original.source.replace("careful", "precise"));
        assert_eq!(edited.blocks, original.blocks);
    }

    #[test]
    fn round_trip_preserves_unicode_settings_ids_and_generated_byte_ranges() {
        let mut document = Document::example();
        document.title = "Écriture & math".into();
        document.author = "Zoë #1".into();
        document.preamble = r"\newcommand{\sample}{α}".into();
        document.settings.font_size = FontSize::Pt12;
        document.blocks[0].text = "  Café\tα\r\n\n  déja\u{301}  🪶 #$%&_{^}~\\  ".into();
        document.blocks[2].text.clear();
        document.blocks[3].text.push_str(" % raw comment");
        document.blocks[4].text = "Résultats & suite".into();
        document.validate().unwrap();

        let json = serde_json::to_string(&document).unwrap();
        let restored: Document = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, document);
        assert_eq!(serde_json::to_string(&restored).unwrap(), json);
        let generated = document.generate();
        assert_eq!(restored.generate(), generated);
        let source = &generated.source;
        assert!(source.starts_with(concat!(
            "\\documentclass[12pt]{article}\n",
            "\\usepackage[paperwidth=4.5in,paperheight=5in,margin=0.48in]{geometry}\n",
            "\\usepackage{fontspec}\n",
            "\\usepackage{amsmath}\n",
            "\\usepackage{unicode-math}\n",
        )));
        assert!(source.contains(concat!(
            "\\title{Écriture \\& math}\n\\author{Zoë \\#1}\n\\date{}\n\n",
            "\\newcommand{\\sample}{α}\n\n\\begin{document}\n\\maketitle\n\n",
        )));
        let mapped: Vec<_> = generated
            .blocks
            .iter()
            .map(|m| &source[m.range.clone()])
            .collect();
        assert_eq!(
            mapped[0],
            r"Café α déjá 🪶 \#\$\%\&\_\{\textasciicircum{}\}\textasciitilde{}\textbackslash{}"
        );
        assert_eq!(
            mapped[1],
            "\\[\n\\frac{1}{1+x^2} = \\sqrt{\\frac{1}{(1+x^2)^2}}\n\\]"
        );
        assert_eq!(mapped[2], "");
        assert_eq!(mapped[3], r"\newpage % raw comment");
        assert_eq!(mapped[4], r"\section*{Résultats \& suite}");
        assert_eq!(generated.blocks.len(), document.blocks.len());
        for (block, mapping) in document.blocks.iter().zip(&generated.blocks) {
            assert_eq!(block.id, mapping.block_id);
        }
        for pair in generated.blocks.windows(2) {
            assert!(pair[0].range.end <= pair[1].range.start);
        }
        assert_eq!(
            &source[generated.blocks[0].range.end..generated.blocks[1].range.start],
            "\n\n"
        );
    }

    #[test]
    fn validation_reports_invalid_ids_text_and_block_count() {
        let mut document = Document::new();
        document.id = Uuid::nil();
        assert!(document.validate().unwrap_err().contains("document ID"));
        document.id = Uuid::new_v4();
        document.blocks.push(document.blocks[0].clone());
        assert!(document.validate().unwrap_err().contains("Block 2"));
        document.blocks[1].id = document.id;
        assert!(document.validate().unwrap_err().contains("duplicate"));
        document.blocks[1].id = Uuid::nil();
        assert!(document.validate().unwrap_err().contains("nil"));
        document.blocks.pop();
        document.blocks[0].text = "bad\0text".into();
        assert!(
            document
                .validate()
                .unwrap_err()
                .contains("control character")
        );
        document.blocks.clear();
        document.validate().unwrap();
        document.title = "é".repeat(MAX_METADATA_BYTES / 2 + 1);
        assert!(
            document
                .validate()
                .unwrap_err()
                .contains("title and author")
        );
        document.title.clear();
        document
            .blocks
            .resize_with(MAX_BLOCKS + 1, || Block::new(BlockKind::Paragraph));
        assert!(
            document
                .validate()
                .unwrap_err()
                .contains("at most 4096 blocks")
        );
    }

    #[test]
    fn validation_bounds_input_and_exact_generated_size() {
        let mut document = Document::new();
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text = "x".into();
        let overhead = document.generate().source.len() - 1;
        document.blocks[0].text = "x".repeat(MAX_SOURCE_BYTES - overhead);
        document.validate().unwrap();
        assert_eq!(document.generate().source.len(), MAX_SOURCE_BYTES);
        document.blocks[0].text.push('x');
        assert!(document.validate().unwrap_err().contains("Generated LaTeX"));
        document.blocks[0].text = "é".repeat(MAX_SOURCE_BYTES / 2 + 1);
        assert!(document.validate().unwrap_err().contains("Document text"));
        document.blocks[0].kind = BlockKind::Paragraph;
        document.blocks[0].text = "~".repeat(MAX_SOURCE_BYTES / 4);
        assert!(document.validate().unwrap_err().contains("Generated LaTeX"));
    }

    #[test]
    fn transactions_restore_settings_order_and_ids_across_undo_redo() {
        let first = Document::new();
        let mut history = History::new(first.clone());
        assert_eq!(history.revision(), 0);
        assert!(!history.undo() && !history.redo());
        assert!(
            history
                .edit(|doc| {
                    doc.blocks[0].text = "An initial paragraph".into();
                    doc.blocks.push(Block::new(BlockKind::Heading));
                })
                .unwrap()
        );
        let second = history.document().clone();
        assert!(
            history
                .edit(|doc| {
                    doc.blocks.remove(0);
                    doc.blocks[0].text = "A heading".into();
                    doc.settings = Settings {
                        template: Template::Compact,
                        font_size: FontSize::Pt10,
                    };
                })
                .unwrap()
        );
        let third = history.document().clone();
        assert_ne!(first.generate().source, third.generate().source);
        for (revision, expected) in [(3, &second), (4, &first)] {
            assert!(history.can_undo() && history.undo());
            assert_eq!(history.document(), expected);
            assert_eq!(history.revision(), revision);
        }
        assert!(!history.can_undo());
        for (revision, expected) in [(5, &second), (6, &third)] {
            assert!(history.can_redo() && history.redo());
            assert_eq!(history.document(), expected);
            assert_eq!(history.revision(), revision);
        }
        assert!(!history.can_redo());
    }

    #[test]
    fn invalid_and_no_op_edits_leave_redo_intact_but_branching_clears_it() {
        let initial = Document::new();
        let mut history = History::new(initial.clone());
        history
            .edit(|doc| doc.blocks[0].text = "First".into())
            .unwrap();
        assert!(history.undo());
        assert!(!history.edit(|_| {}).unwrap());
        assert!(
            history
                .edit(|doc| doc.blocks.push(doc.blocks[0].clone()))
                .is_err()
        );
        assert!(history.edit(|doc| doc.id = Uuid::new_v4()).is_err());
        assert_eq!(history.document(), &initial);
        assert!(history.can_redo());
        assert!(!history.can_undo());
        assert_eq!(history.revision(), 2);
        assert!(history.edit(|doc| doc.blocks.clear()).unwrap());
        assert!(!history.can_redo() && !history.redo());
        assert_eq!(history.revision(), 3);
        assert!(history.undo());
        assert_eq!(history.document(), &initial);
    }

    #[test]
    fn history_evicts_oldest_states_by_count_and_retained_bytes() {
        let mut history = History::new(Document::new());
        for index in 1..=MAX_HISTORY_ENTRIES + 2 {
            assert!(history.edit(|doc| doc.title = index.to_string()).unwrap());
        }
        for _ in 0..MAX_HISTORY_ENTRIES {
            assert!(history.undo());
        }
        assert!(!history.undo());
        assert_eq!(history.document().title, "2");
        assert_eq!(history.redo.entries.len(), MAX_HISTORY_ENTRIES);

        let mut history = History::new(Document::new());
        for index in 1..=10 {
            assert!(
                history
                    .edit(|doc| {
                        doc.title = index.to_string();
                        // A short string can still retain a large allocation.
                        doc.blocks[0].text = String::with_capacity(2 * 1024 * 1024);
                        doc.blocks[0].text.push('x');
                    })
                    .unwrap()
            );
        }
        assert!(history.undo.bytes <= MAX_HISTORY_BYTES);
        for index in (3..=9).rev() {
            assert!(history.undo());
            assert_eq!(history.document().title, index.to_string());
        }
        assert!(!history.undo());
        assert!(history.redo.bytes <= MAX_HISTORY_BYTES);
        for index in 4..=10 {
            assert!(history.redo());
            assert_eq!(history.document().title, index.to_string());
        }
    }
}
