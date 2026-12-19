use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet, VecDeque, btree_map::Entry};
use std::fmt::{self, Write as _};
use std::mem;
use std::ops::Range;
use std::sync::Arc;

use serde::{
    Deserialize, Serialize,
    de::{self, DeserializeSeed, MapAccess, Visitor},
};
use uuid::Uuid;

use crate::latex_project::{Bundle, MANAGED_BIBTEX};

mod layout;
pub(crate) use layout::{
    FontSize, Length, Orientation, PageMargins, PaperSize, Settings, Template,
};

pub(crate) const MAX_SOURCE_BYTES: usize = 2 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 4096;
pub(crate) const MAX_BLOCKS: usize = 4096;
const MAX_HISTORY_ENTRIES: usize = 64;
const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Document {
    pub id: Uuid,
    pub title: String,
    pub author: String,
    pub settings: Settings,
    /// Present packages are enabled; an empty option map uses package defaults.
    #[serde(
        default,
        deserialize_with = "deserialize_packages",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub packages: BTreeMap<String, BTreeMap<String, String>>,
    /// Trusted LaTeX inserted after the managed preamble.
    pub preamble: String,
    pub blocks: Vec<Block>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latex_project: Option<Arc<Bundle>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PackageSource {
    BuiltIn,
    Manual,
}

pub(crate) struct PackageSources {
    amsmath: bool,
    manual: HashSet<String>,
}

impl PackageSources {
    pub(crate) fn get(&self, name: &str) -> Option<PackageSource> {
        if is_built_in_package(name, self.amsmath) {
            Some(PackageSource::BuiltIn)
        } else if self.manual.contains(name) {
            Some(PackageSource::Manual)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Block {
    pub id: Uuid,
    pub kind: BlockKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BlockKind {
    Paragraph,
    Heading,
    Subheading,
    Subsubheading,
    BulletItem,
    NumberedItem,
    /// Trusted LaTeX math body, without outer display delimiters.
    Equation,
    /// Trusted LaTeX passed through as written.
    RawLatex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TextStyle {
    Bold,
    Italic,
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Mark {
    pub range: Range<usize>,
    pub style: TextStyle,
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
    /// wrapper but not the following separator. Grouped-list environment wrappers
    /// belong to the first and last item mappings. Empty ranges own no bytes.
    pub range: Range<usize>,
}

impl Block {
    pub(crate) fn new(kind: BlockKind) -> Self {
        Self {
            id: Uuid::new_v4(),
            kind,
            text: String::new(),
            marks: Vec::new(),
        }
    }
}

impl TextStyle {
    fn index(self) -> usize {
        match self {
            Self::Bold => 0,
            Self::Italic => 1,
            Self::Code => 2,
        }
    }
}

fn check_text(text: &str, bytes: &mut usize) -> Result<(), &'static str> {
    *bytes = (*bytes).saturating_add(text.len());
    if *bytes > MAX_SOURCE_BYTES {
        return Err("Document text exceeds the 2 MiB limit.");
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
    {
        return Err("Document text contains an unsupported control character.");
    }
    Ok(())
}

type PackageOptions = BTreeMap<String, String>;
type ManagedPackages = BTreeMap<String, PackageOptions>;

fn charge_package_key<V>(key: &str, bytes: &mut usize) -> Result<(), &'static str> {
    *bytes = bytes.saturating_add(mem::size_of::<(String, V)>());
    check_text(key, bytes)
}

// Unlike the default BTreeMap decoder, reject duplicate keys and bound the
// aggregate package data as it is decoded.
fn deserialize_packages<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ManagedPackages, D::Error> {
    struct PackagesVisitor;

    impl<'de> Visitor<'de> for PackagesVisitor {
        type Value = ManagedPackages;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map of package names to option maps")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            let mut bytes = 0;
            read_package_map(map, &mut bytes, |map, bytes| {
                map.next_value_seed(OptionsSeed(bytes))
            })
        }
    }

    deserializer.deserialize_map(PackagesVisitor)
}

struct OptionsSeed<'a>(&'a mut usize);

impl<'de> DeserializeSeed<'de> for OptionsSeed<'_> {
    type Value = PackageOptions;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for OptionsSeed<'_> {
    type Value = PackageOptions;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a map of option names to string values")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        read_package_map(map, self.0, |map, bytes| {
            let value: String = map.next_value()?;
            check_text(&value, bytes).map_err(de::Error::custom)?;
            Ok(value)
        })
    }
}

fn read_package_map<'de, A: MapAccess<'de>, V>(
    mut map: A,
    bytes: &mut usize,
    mut read_value: impl FnMut(&mut A, &mut usize) -> Result<V, A::Error>,
) -> Result<BTreeMap<String, V>, A::Error> {
    let mut entries = BTreeMap::new();
    while let Some(key) = map.next_key::<String>()? {
        charge_package_key::<V>(&key, bytes).map_err(de::Error::custom)?;
        match entries.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(read_value(&mut map, bytes)?);
            }
            Entry::Occupied(_) => {
                return Err(de::Error::custom("duplicate package or option key"));
            }
        }
    }
    Ok(entries)
}

fn validate_marks(block: &Block, index: usize, bytes: &mut usize) -> Result<(), String> {
    if block.marks.is_empty() {
        return Ok(());
    }
    if matches!(block.kind, BlockKind::Equation | BlockKind::RawLatex) {
        return Err(format!(
            "Block {} cannot contain text formatting marks.",
            index + 1
        ));
    }

    *bytes = (*bytes).saturating_add(block.marks.len().saturating_mul(mem::size_of::<Mark>()));
    if *bytes > MAX_SOURCE_BYTES {
        return Err("Document text and formatting marks exceed the 2 MiB limit.".into());
    }

    let mut ranges: [Vec<Range<usize>>; 3] = std::array::from_fn(|_| Vec::new());
    for mark in &block.marks {
        if mark.range.start >= mark.range.end {
            return Err(format!(
                "Block {} contains an empty or reversed formatting range.",
                index + 1
            ));
        }
        if mark.range.end > block.text.len()
            || !block.text.is_char_boundary(mark.range.start)
            || !block.text.is_char_boundary(mark.range.end)
        {
            return Err(format!(
                "Block {} contains a formatting range outside UTF-8 character boundaries.",
                index + 1
            ));
        }
        ranges[mark.style.index()].push(mark.range.clone());
    }

    for spans in &mut ranges {
        spans.sort_unstable_by_key(|range| (range.start, range.end));
        if spans.windows(2).any(|pair| pair[1].start < pair[0].end) {
            return Err(format!(
                "Block {} contains overlapping marks with the same style.",
                index + 1
            ));
        }
    }
    Ok(())
}

impl Document {
    pub(crate) const DEFAULT_PACKAGES: [&str; 6] = [
        "amsmath", "babel", "biblatex", "csquotes", "graphicx", "hyperref",
    ];

    pub(crate) fn new() -> Self {
        Self {
            id: Uuid::new_v4(),
            title: String::new(),
            author: String::new(),
            settings: Settings::default(),
            packages: Self::DEFAULT_PACKAGES
                .into_iter()
                .map(|name| {
                    let options: &[(&str, &str)] = match name {
                        "babel" => &[("language", "english")],
                        "biblatex" => &[("sorting", "none")],
                        "hyperref" => &[("colorlinks", "true"), ("allcolors", "blue")],
                        _ => &[],
                    };
                    (
                        name.into(),
                        options
                            .iter()
                            .map(|&(key, value)| (key.into(), value.into()))
                            .collect(),
                    )
                })
                .collect(),
            preamble: String::new(),
            blocks: vec![Block::new(BlockKind::Paragraph)],
            latex_project: None,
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
                font_size: FontSize::PT10,
                layout: None,
            },
            packages: BTreeMap::new(),
            preamble: String::new(),
            latex_project: None,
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
        self.settings.page_layout().validate()?;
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

        if let Some(bundle) = self.imported_latex() {
            if bundle.footer().is_none() {
                if !matches!(
                    self.blocks.as_slice(),
                    [Block {
                        kind: BlockKind::RawLatex,
                        ..
                    }]
                ) {
                    return Err(
                        "An unstructured LaTeX import must have one editable entry file.".into(),
                    );
                }
            } else if self
                .blocks
                .iter()
                .any(|block| block.kind != BlockKind::RawLatex && !is_section_heading(block.kind))
            {
                return Err("Imported LaTeX sections must use source and heading blocks.".into());
            }
        }

        let mut bytes = 0usize;
        for text in [&self.title, &self.author, &self.preamble] {
            check_text(text, &mut bytes)?;
        }
        for (name, options) in &self.packages {
            charge_package_key::<PackageOptions>(name, &mut bytes)?;
            for (key, value) in options {
                charge_package_key::<String>(key, &mut bytes)?;
                check_text(value, &mut bytes)?;
            }
        }
        let mut ids = HashSet::with_capacity(self.blocks.len() + 1);
        ids.insert(self.id);
        for (index, block) in self.blocks.iter().enumerate() {
            if block.id.is_nil() || !ids.insert(block.id) {
                return Err(format!("Block {} has a nil or duplicate ID.", index + 1));
            }
            check_text(&block.text, &mut bytes)?;
            validate_marks(block, index, &mut bytes)?;
        }

        self.write_source(&mut Output::default(), |_, _| {})
            .map_err(|_| "Generated LaTeX exceeds the 2 MiB limit.".into())
    }

    /// Returns the immediate body of a heading, or the front matter before the
    /// first heading when `section` is `None`. Returns `None` for a non-heading
    /// or missing ID, and an empty string for a section without body source.
    /// Leading blank lines are dropped so the source starts at its first
    /// content line; the stored blocks and generated source are unchanged.
    pub(crate) fn section_source(&self, section: Option<Uuid>) -> Option<String> {
        let range = self.section_body_range(section)?;
        Some(project_section_body(&self.blocks[range]).into_owned())
    }

    /// The editor text of a section body with each block's byte range in the
    /// untrimmed projection and the count of leading bytes trimmed, so an
    /// offset in the generated entry can be mapped back into the editor.
    pub(crate) fn section_source_mapped(
        &self,
        section: Option<Uuid>,
    ) -> Option<(String, Vec<BlockMapping>, usize)> {
        let range = self.section_body_range(section)?;
        let mut mappings = Vec::new();
        let (text, trim) = project_section_body_mapped(&self.blocks[range], |block_id, range| {
            mappings.push(BlockMapping { block_id, range });
        });
        Some((text.into_owned(), mappings, trim))
    }

    /// Maps a byte offset in the generated entry source back to the section
    /// whose editor shows it and the cursor offset in that section's text.
    /// Heading units open their own section at offset 0; offsets outside every
    /// block (the preamble, generated furniture, separators) have no editor
    /// location and return `None`. An offset exactly at a block's end maps to
    /// that block's end, so a caret after its last word still resolves.
    pub(crate) fn locate_generated_offset(
        &self,
        generated: &Generated,
        offset: usize,
    ) -> Option<(Option<Uuid>, usize)> {
        let mapping = generated
            .blocks
            .iter()
            .find(|mapping| mapping.range.contains(&offset))
            .or_else(|| {
                generated
                    .blocks
                    .iter()
                    .find(|mapping| !mapping.range.is_empty() && mapping.range.end == offset)
            })?;
        let index = self
            .blocks
            .iter()
            .position(|block| block.id == mapping.block_id)?;
        let block = &self.blocks[index];
        if is_section_heading(block.kind) {
            return Some((Some(block.id), 0));
        }
        let section = self.blocks[..index]
            .iter()
            .rposition(|block| is_section_heading(block.kind))
            .map(|heading| self.blocks[heading].id);
        let (text, mappings, trim) = self.section_source_mapped(section)?;
        let projected = mappings
            .iter()
            .find(|projected| projected.block_id == block.id)?;
        let within = offset - mapping.range.start;
        let start = projected.range.start.saturating_sub(trim);
        let end = projected.range.end.saturating_sub(trim);
        let mut cursor = (projected.range.start + within)
            .saturating_sub(trim)
            .clamp(start, end)
            .min(text.len());
        while !text.is_char_boundary(cursor) {
            cursor -= 1;
        }
        Some((section, cursor))
    }

    /// Changes only the selected body, keeping its first block ID when possible.
    /// An unchanged projection leaves legacy semantic blocks and marks intact.
    pub(crate) fn replace_section_source(&mut self, section: Option<Uuid>, source: String) -> bool {
        let Some(range) = self.section_body_range(section) else {
            return false;
        };
        let body = &self.blocks[range.clone()];
        if project_section_body(body) == source {
            return false;
        }
        let block = Block {
            id: body.first().map_or_else(Uuid::new_v4, |block| block.id),
            kind: BlockKind::RawLatex,
            text: source,
            marks: Vec::new(),
        };
        self.blocks.splice(range, [block]);
        true
    }

    fn section_body_range(&self, section: Option<Uuid>) -> Option<Range<usize>> {
        let start = match section {
            None => 0,
            Some(id) => {
                self.blocks
                    .iter()
                    .position(|block| block.id == id && is_section_heading(block.kind))?
                    + 1
            }
        };
        let end = self.blocks[start..]
            .iter()
            .position(|block| is_section_heading(block.kind))
            .map_or(self.blocks.len(), |offset| start + offset);
        Some(start..end)
    }

    /// Reports packages supplied outside the managed map. Built-in loads take
    /// precedence, since the custom preamble never displaces them.
    pub(crate) fn package_sources(&self) -> PackageSources {
        let mut manual = HashSet::new();
        for list in manual_package_lists(&self.preamble) {
            manual.extend(literal_package_names(&list).map(str::to_owned));
        }
        let managed_amsmath = self.packages.contains_key("amsmath") && !manual.contains("amsmath");
        PackageSources {
            amsmath: !managed_amsmath && self.loads_amsmath(),
            manual,
        }
    }

    pub(crate) fn package_source(&self, name: &str) -> Option<PackageSource> {
        self.package_sources().get(name)
    }

    fn loads_amsmath(&self) -> bool {
        self.blocks
            .iter()
            .any(|block| matches!(block.kind, BlockKind::Equation | BlockKind::RawLatex))
    }

    pub(crate) fn imported_latex(&self) -> Option<&Bundle> {
        self.latex_project
            .as_deref()
            .filter(|bundle| !bundle.generated_entry())
    }

    /// Generates the entry file; imported LaTeX keeps its own class and preamble.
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
        if let Some(bundle) = self.imported_latex() {
            for block in &self.blocks {
                let start = out.len;
                if let Some(command) = heading_command(block.kind) {
                    if let Some(original) = bundle.heading(block.id) {
                        write!(out, "\\{command}{}{{", original.options)?;
                        if block.text == original.label() {
                            out.write_str(&original.title)?;
                        } else {
                            write_marked_plain(out, &block.text, &block.marks)?;
                        }
                        out.write_char('}')?;
                    } else if !plain_empty(&block.text) {
                        write!(out, "\n\\{command}*{{")?;
                        write_marked_plain(out, &block.text, &block.marks)?;
                        out.write_str("}\n")?;
                    }
                } else {
                    out.write_str(&block.text)?;
                }
                map(block.id, start..out.len);
            }
            return out.write_str(bundle.footer().unwrap_or(""));
        }
        let size = self.settings.font_size.class_option();
        writeln!(out, r"\documentclass[{size}]{{article}}")?;
        self.settings.write_geometry(out)?;
        out.write_str("\\usepackage{fontspec}\n")?;
        let bibliography_style = self
            .latex_project
            .as_deref()
            .filter(|bundle| {
                bundle.bibtex_file(MANAGED_BIBTEX).is_some_and(|bytes| {
                    !std::str::from_utf8(bytes).is_ok_and(|text| text.trim().is_empty())
                })
            })
            .map(Bundle::bibliography_style);
        let sources = (bibliography_style.is_some() || !self.packages.is_empty())
            .then(|| self.package_sources());
        let managed_amsmath = self.packages.contains_key("amsmath")
            && sources
                .as_ref()
                .is_some_and(|sources| sources.get("amsmath").is_none());
        // Both explicit and automatic amsmath loads must precede unicode-math.
        if managed_amsmath || self.loads_amsmath() {
            out.write_str("\\usepackage{amsmath}\n")?;
        }
        out.write_str(concat!(
            "\\usepackage{unicode-math}\n",
            "\\setmainfont{Latin Modern Roman}[Renderer=Basic]\n",
            "\\setmathfont{Latin Modern Math}\n",
        ))?;
        self.settings.font_size.write_override(out)?;
        out.write_str(concat!(
            "\\setlength{\\parindent}{0pt}\n",
            "\\setlength{\\parskip}{0.55em}\n",
            "\\setlength{\\emergencystretch}{1em}\n",
        ))?;
        if let Some(sources) = sources {
            // Keep the existing order except for placing csquotes before BibLaTeX
            // when both are managed, and hyperref after the other packages.
            let early_csquotes = self
                .packages
                .get_key_value("csquotes")
                .filter(|_| self.packages.contains_key("biblatex"));
            let default_biblatex_options = BTreeMap::new();
            let fallback_biblatex = (bibliography_style.is_some()
                && !self.packages.contains_key("biblatex"))
            .then_some(("biblatex", &default_biblatex_options));
            for (name, options) in self
                .packages
                .iter()
                .filter(|(name, _)| match name.as_str() {
                    "amsmath" | "hyperref" => false,
                    "csquotes" => early_csquotes.is_none(),
                    _ => true,
                })
                .flat_map(|entry| {
                    early_csquotes
                        .filter(|_| entry.0 == "biblatex")
                        .into_iter()
                        .chain([entry])
                })
                .map(|(name, options)| (name.as_str(), options))
                .chain(fallback_biblatex)
                .chain(
                    self.packages
                        .get("hyperref")
                        .map(|options| ("hyperref", options)),
                )
            {
                if sources.get(name).is_some() {
                    continue;
                }
                if let Some(style) = bibliography_style.filter(|_| name == "biblatex") {
                    // A manual load controls its own style and backend. Keep the
                    // managed loader's validated options (such as sorting) separate.
                    writeln!(
                        out,
                        r"\PassOptionsToPackage{{backend=biber,style={}}}{{biblatex}}",
                        style.latex_name()
                    )?;
                }
                for line in crate::package_options::package_lines(name, options) {
                    writeln!(out, "{line}")?;
                }
            }
        }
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
        if bibliography_style.is_some() && !declares_managed_resource(&self.preamble) {
            writeln!(out, r"\addbibresource{{{MANAGED_BIBTEX}}}")?;
        }
        out.write_str("\n\\begin{document}\n")?;
        if has_title {
            out.write_str("\\maketitle\n")?;
        }
        out.write_char('\n')?;

        if !write_blocks(&self.blocks, out, map)? && !has_title {
            // An empty document still exports a blank page, not an empty PDF job.
            out.write_str("\\null\n")?;
        }
        if bibliography_style.is_some()
            && !self
                .blocks
                .iter()
                .any(|block| block.kind == BlockKind::RawLatex && prints_bibliography(&block.text))
        {
            out.write_str("\\printbibliography\n")?;
        }
        out.write_str("\\end{document}\n")
    }
}

fn is_built_in_package(name: &str, amsmath: bool) -> bool {
    matches!(name, "geometry" | "fontspec" | "unicode-math") || (amsmath && name == "amsmath")
}

/// The caret at the end of `word` within `range` of `source`: the
/// word-boundary occurrence nearest `expected`, or `range.start` when the word
/// does not occur as a standalone word. Matches inside longer words or command
/// names (a preceding `\`) are skipped.
pub(crate) fn find_word_caret(
    source: &str,
    range: Range<usize>,
    word: &str,
    expected: usize,
) -> usize {
    if word.is_empty() || range.start > range.end || range.end > source.len() {
        return range.start;
    }
    let text = &source[range.clone()];
    let relative = expected.saturating_sub(range.start);
    let word_char = |c: char| c.is_alphanumeric() || matches!(c, '\'' | '\u{2019}' | '-' | '_');
    let mut best: Option<(usize, usize)> = None;
    for (at, _) in text.match_indices(word) {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        if before.is_some_and(|c| word_char(c) || c == '\\') {
            continue;
        }
        if after.is_some_and(word_char) {
            continue;
        }
        let distance = at.abs_diff(relative);
        if best.is_none_or(|(best_distance, _)| distance < best_distance) {
            best = Some((distance, at + word.len()));
        }
    }
    best.map_or(range.start, |(_, end)| range.start + end)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LatexEntry {
    DocumentBody,
    ClassOnly,
}

// A document can input its class and preamble, or declare the class here and
// input its body. Prefer a literal body when both split files are candidates.
pub(crate) fn latex_entry(mut source: &str) -> Option<LatexEntry> {
    let mut entry = None;
    while let Some(index) = source.find(['\\', '%']) {
        let (token, rest) = source[index..].split_at(1);
        source = rest;
        if token == "%" {
            source = after_tex_comment(source);
            continue;
        }
        match take_tex_command(&mut source) {
            "begin" => {
                skip_tex_argument_space(&mut source);
                if take_tex_argument(&mut source, '{', '}')
                    .is_some_and(|name| strip_tex_comments(name).trim() == "document")
                {
                    return Some(LatexEntry::DocumentBody);
                }
            }
            "documentclass" => {
                skip_tex_argument_space(&mut source);
                if source.starts_with('[') {
                    take_tex_argument(&mut source, '[', ']')?;
                    skip_tex_argument_space(&mut source);
                }
                if take_tex_argument(&mut source, '{', '}')
                    .is_some_and(|class| !strip_tex_comments(class).trim().is_empty())
                {
                    entry = Some(LatexEntry::ClassOnly);
                }
            }
            _ => (),
        }
    }
    entry
}

fn manual_package_lists(mut source: &str) -> impl Iterator<Item = Cow<'_, str>> {
    std::iter::from_fn(move || {
        while let Some(command) = next_source_command(&mut source) {
            if matches!(command, "usepackage" | "RequirePackage")
                && let Some(list) = take_optional_then_required(&mut source)
            {
                return Some(strip_tex_comments(list));
            }
        }
        None
    })
}

fn declares_managed_resource(mut source: &str) -> bool {
    while let Some(command) = next_source_command(&mut source) {
        if command == "addbibresource"
            && let Some(path) = take_optional_then_required(&mut source)
        {
            let path = strip_tex_comments(path);
            let path = path.trim();
            if path.strip_prefix("./").unwrap_or(path) == MANAGED_BIBTEX {
                return true;
            }
        }
    }
    false
}

fn prints_bibliography(mut source: &str) -> bool {
    std::iter::from_fn(|| next_source_command(&mut source)).any(|cmd| cmd == "printbibliography")
}

fn take_optional_then_required<'a>(source: &mut &'a str) -> Option<&'a str> {
    skip_tex_argument_space(source);
    if source.starts_with('[') {
        take_tex_argument(source, '[', ']')?;
        skip_tex_argument_space(source);
    }
    take_tex_argument(source, '{', '}')
}

// A lexical scan under ordinary LaTeX catcodes, not macro expansion.
fn next_source_command<'a>(source: &mut &'a str) -> Option<&'a str> {
    while let Some(index) = source.find(['\\', '%']) {
        let (token, rest) = source[index..].split_at(1);
        *source = rest;
        if token == "%" {
            *source = after_tex_comment(source);
            continue;
        }
        match take_tex_command(source) {
            "string" | "meaning" => {
                skip_tex_argument_space(source);
                if let Some(rest) = source.strip_prefix('\\') {
                    *source = rest;
                    take_tex_command(source);
                } else if let Some(token) = source.chars().next() {
                    *source = &source[token.len_utf8()..];
                }
            }
            "verb" => {
                let text = source.strip_prefix('*').unwrap_or(source);
                if let Some(delimiter) = text.chars().next().filter(|c| !c.is_whitespace()) {
                    let body = &text[delimiter.len_utf8()..];
                    *source = body
                        .find([delimiter, '\r', '\n'])
                        .map_or("", |end| &body[end..]);
                    if source.starts_with(delimiter) {
                        *source = &source[delimiter.len_utf8()..];
                    }
                }
            }
            command => return Some(command),
        }
    }
    None
}

fn literal_package_names(mut list: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if list.is_empty() {
            return None;
        }
        let mut rest = list;
        let mut depth = 0usize;
        while let Some(index) = rest.find([',', '{', '}', '\\']) {
            let (token, tail) = rest[index..].split_at(1);
            rest = tail;
            match token {
                "," if depth == 0 => {
                    let name = &list[..list.len() - tail.len() - 1];
                    list = tail;
                    return Some(name);
                }
                "{" => depth += 1,
                "}" => depth = depth.saturating_sub(1),
                "\\" => {
                    take_tex_command(&mut rest);
                }
                _ => {}
            }
        }
        Some(mem::take(&mut list))
    })
    .map(str::trim)
    .filter(|name| {
        !name.is_empty()
            && name.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+' | b'/')
            })
    })
}

// `source` starts just after the backslash. Consume a control word or one
// control symbol so an escaped percent, bracket or brace doesn't act on its own.
pub(crate) fn take_tex_command<'a>(source: &mut &'a str) -> &'a str {
    let end = source
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(source.len());
    let end = if end == 0 {
        source.chars().next().map_or(0, char::len_utf8)
    } else {
        end
    };
    let (command, rest) = source.split_at(end);
    *source = rest;
    command
}

pub(crate) fn after_tex_comment(source: &str) -> &str {
    source.find(['\r', '\n']).map_or("", |end| {
        let newline = &source[end..];
        newline.strip_prefix("\r\n").unwrap_or(&newline[1..])
    })
}

pub(crate) fn skip_tex_argument_space(source: &mut &str) {
    loop {
        *source = source.trim_start_matches([' ', '\t', '\r', '\n']);
        match source.strip_prefix('%') {
            Some(comment) => *source = after_tex_comment(comment),
            None => break,
        }
    }
}

pub(crate) fn take_tex_argument<'a>(
    source: &mut &'a str,
    open: char,
    close: char,
) -> Option<&'a str> {
    let start = source.strip_prefix(open)?;
    *source = start;
    let mut group_depth = 0usize;
    while let Some(index) = source.find(['\\', '%', '{', '}', close]) {
        let (token, rest) = source[index..].split_at(1);
        *source = rest;
        match token {
            "\\" => {
                take_tex_command(source);
            }
            "%" => *source = after_tex_comment(source),
            "{" => group_depth += 1,
            _ if token.starts_with(close) && group_depth == 0 => {
                return Some(&start[..start.len() - rest.len() - 1]);
            }
            "}" => group_depth = group_depth.checked_sub(1)?,
            _ => {}
        }
    }
    *source = "";
    None
}

pub(crate) fn strip_tex_comments(mut source: &str) -> Cow<'_, str> {
    if !source.contains('%') {
        return Cow::Borrowed(source);
    }
    let mut clean = String::new();
    let mut scan = source;
    while let Some(index) = scan.find(['\\', '%']) {
        let (token, rest) = scan[index..].split_at(1);
        if token == "\\" {
            scan = rest;
            take_tex_command(&mut scan);
        } else {
            clean.push_str(&source[..source.len() - rest.len() - 1]);
            source = after_tex_comment(rest).trim_start_matches([' ', '\t']);
            scan = source;
        }
    }
    clean.push_str(source);
    Cow::Owned(clean)
}

fn is_section_heading(kind: BlockKind) -> bool {
    heading_command(kind).is_some()
}

fn heading_command(kind: BlockKind) -> Option<&'static str> {
    match kind {
        BlockKind::Heading => Some("section"),
        BlockKind::Subheading => Some("subsection"),
        BlockKind::Subsubheading => Some("subsubsection"),
        _ => None,
    }
}

/// Projects a section body for the source editor, reporting each block's byte
/// range in the untrimmed projection and the leading bytes the projection
/// trims. Within one block the projected bytes are identical to the generated
/// entry's, so a generated-source offset maps through the block's ranges.
fn project_section_body_mapped(
    blocks: &[Block],
    mut map: impl FnMut(Uuid, Range<usize>),
) -> (Cow<'_, str>, usize) {
    match blocks {
        [] => return (Cow::Borrowed(""), 0),
        [block] if block.kind == BlockKind::RawLatex => {
            map(block.id, 0..block.text.len());
            let trimmed = trim_leading_blank_lines(&block.text);
            return (Cow::Borrowed(trimmed), block.text.len() - trimmed.len());
        }
        _ => {}
    }
    let mut source = String::new();
    let mut out = Output {
        source: Some(&mut source),
        len: 0,
    };
    if write_blocks(blocks, &mut out, &mut map).expect("writing to a String cannot fail") {
        // Drop only the emitter's final separator, not any user-authored whitespace.
        source.truncate(source.len() - BLOCK_SEPARATOR.len());
    }
    let trimmed = trim_leading_blank_lines(&source);
    let trim = source.len() - trimmed.len();
    (
        if trimmed.len() == source.len() {
            Cow::Owned(source)
        } else {
            Cow::Owned(trimmed.to_owned())
        },
        trim,
    )
}

fn project_section_body(blocks: &[Block]) -> Cow<'_, str> {
    project_section_body_mapped(blocks, |_, _| {}).0
}

/// Drops leading lines that are empty or whitespace-only, so a section's
/// source starts at its first content line. The first content line is kept
/// verbatim, including its indentation; a wholly blank body trims to empty.
fn trim_leading_blank_lines(text: &str) -> &str {
    let mut rest = text;
    loop {
        match rest.find('\n') {
            Some(newline) => {
                let line = rest[..newline]
                    .strip_suffix('\r')
                    .unwrap_or(&rest[..newline]);
                if line.chars().all(char::is_whitespace) {
                    rest = &rest[newline + 1..];
                } else {
                    return rest;
                }
            }
            None => {
                return if rest.chars().all(char::is_whitespace) {
                    ""
                } else {
                    rest
                };
            }
        }
    }
}

const BLOCK_SEPARATOR: &str = "\n\n";

fn write_blocks(
    blocks: &[Block],
    out: &mut Output<'_>,
    mut map: impl FnMut(Uuid, Range<usize>),
) -> Result<bool, fmt::Error> {
    let mut has_body = false;
    let mut index = 0;
    while index < blocks.len() {
        let block = &blocks[index];
        if matches!(block.kind, BlockKind::BulletItem | BlockKind::NumberedItem) {
            let kind = block.kind;
            let end = (index + 1..blocks.len())
                .find(|&next| blocks[next].kind != kind)
                .unwrap_or(blocks.len());
            let environment = match kind {
                BlockKind::BulletItem => "itemize",
                BlockKind::NumberedItem => "enumerate",
                _ => unreachable!(),
            };
            let group_start = out.len;
            writeln!(out, "\\begin{{{environment}}}")?;
            let group = &blocks[index..end];
            for (offset, item) in group.iter().enumerate() {
                let start = if offset == 0 { group_start } else { out.len };
                out.write_str("\\item ")?;
                write_marked_plain(out, &item.text, &item.marks)?;
                let is_last = offset + 1 == group.len();
                if is_last {
                    write!(out, "\n\\end{{{environment}}}")?;
                }
                map(item.id, start..out.len);
                if !is_last {
                    out.write_char('\n')?;
                }
            }
            has_body = true;
            out.write_str(BLOCK_SEPARATOR)?;
            index = end;
            continue;
        }

        let start = out.len;
        match block.kind {
            BlockKind::Paragraph => write_marked_plain(out, &block.text, &block.marks)?,
            BlockKind::Heading | BlockKind::Subheading | BlockKind::Subsubheading
                if !plain_empty(&block.text) =>
            {
                let command = heading_command(block.kind).expect("section heading");
                write!(out, "\\{command}*{{")?;
                write_marked_plain(out, &block.text, &block.marks)?;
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
            out.write_str(BLOCK_SEPARATOR)?;
        }
        index += 1;
    }
    Ok(has_body)
}

/// The same emitter drives generation and bounded size validation.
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
        write_plain_char(out, c)?;
    }
    Ok(())
}

fn write_plain_char(out: &mut impl fmt::Write, c: char) -> fmt::Result {
    match c {
        '\\' => out.write_str(r"\textbackslash{}"),
        '{' => out.write_str(r"\{"),
        '}' => out.write_str(r"\}"),
        '$' => out.write_str(r"\$"),
        '&' => out.write_str(r"\&"),
        '#' => out.write_str(r"\#"),
        '^' => out.write_str(r"\textasciicircum{}"),
        '_' => out.write_str(r"\_"),
        '%' => out.write_str(r"\%"),
        '~' => out.write_str(r"\textasciitilde{}"),
        _ => out.write_char(c),
    }
}

#[derive(Clone, Copy)]
struct StyleEvent {
    offset: usize,
    style: TextStyle,
    starts: bool,
}

fn write_marked_plain(out: &mut impl fmt::Write, text: &str, marks: &[Mark]) -> fmt::Result {
    if marks.is_empty() {
        return write_plain(out, text);
    }

    let mut events = Vec::with_capacity(marks.len().saturating_mul(2));
    for mark in marks {
        if mark.range.start < mark.range.end
            && mark.range.end <= text.len()
            && text.is_char_boundary(mark.range.start)
            && text.is_char_boundary(mark.range.end)
        {
            events.push(StyleEvent {
                offset: mark.range.start,
                style: mark.style,
                starts: true,
            });
            events.push(StyleEvent {
                offset: mark.range.end,
                style: mark.style,
                starts: false,
            });
        }
    }
    events.sort_unstable_by_key(|event| (event.offset, event.style.index()));

    let mut counts = [0usize; 3];
    let mut event_index = 0;
    let mut active = [false; 3];
    let mut pending_space: Option<[bool; 3]> = None;
    let mut emitted = false;

    for (offset, character) in text.char_indices() {
        while event_index < events.len() && events[event_index].offset <= offset {
            let event = events[event_index];
            let count = &mut counts[event.style.index()];
            if event.starts {
                *count += 1;
            } else {
                *count = count.saturating_sub(1);
            }
            event_index += 1;
        }
        let styles = counts.map(|count| count > 0);
        if plain_space(character) {
            if emitted {
                if let Some(pending) = &mut pending_space {
                    for (pending_style, style) in pending.iter_mut().zip(styles) {
                        *pending_style |= style;
                    }
                } else {
                    pending_space = Some(styles);
                }
            }
            continue;
        }
        if let Some(space_styles) = pending_space.take() {
            write_styled_char(out, &mut active, space_styles, ' ')?;
        }
        write_styled_char(out, &mut active, styles, character)?;
        emitted = true;
    }
    transition_styles(out, &mut active, [false; 3])
}

fn write_styled_char(
    out: &mut impl fmt::Write,
    active: &mut [bool; 3],
    styles: [bool; 3],
    character: char,
) -> fmt::Result {
    transition_styles(out, active, styles)?;
    write_plain_char(out, character)
}

fn transition_styles(
    out: &mut impl fmt::Write,
    active: &mut [bool; 3],
    desired: [bool; 3],
) -> fmt::Result {
    let common = active
        .iter()
        .zip(desired.iter())
        .take_while(|(current, next)| current == next)
        .count();
    for style in (common..3).rev() {
        if active[style] {
            out.write_char('}')?;
        }
    }
    for (style, enabled) in desired.into_iter().enumerate().skip(common) {
        if enabled {
            out.write_str(match style {
                0 => r"\textbf{",
                1 => r"\textit{",
                2 => r"\texttt{",
                _ => unreachable!(),
            })?;
        }
    }
    *active = desired;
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
        self.edit_grouped(edit, false)
    }

    pub(crate) fn edit_grouped(
        &mut self,
        edit: impl FnOnce(&mut Document),
        merge: bool,
    ) -> Result<bool, String> {
        let mut draft = self.document.clone();
        edit(&mut draft);
        if draft == self.document {
            return Ok(false);
        }
        if draft.id != self.document.id {
            return Err("An edit cannot change the document ID.".into());
        }
        draft.validate()?;
        let previous = mem::replace(&mut self.document, draft);
        if !merge || !self.can_undo() || self.can_redo() {
            self.undo.push(previous);
        }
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
            + document
                .packages
                .iter()
                .map(|(name, options)| {
                    mem::size_of::<(String, PackageOptions)>()
                        + name.capacity()
                        + options
                            .iter()
                            .map(|(key, value)| {
                                mem::size_of::<(String, String)>()
                                    + key.capacity()
                                    + value.capacity()
                            })
                            .sum::<usize>()
                })
                .sum::<usize>()
            + document.blocks.capacity() * mem::size_of::<Block>()
            + document
                .blocks
                .iter()
                .map(|block| {
                    block.text.capacity().saturating_add(
                        block
                            .marks
                            .capacity()
                            .saturating_mul(mem::size_of::<Mark>()),
                    )
                })
                .fold(0usize, usize::saturating_add);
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
        assert_eq!(first.packages.len(), 6);
        assert_eq!(first.packages, second.packages);
        assert_eq!(first.blocks.len(), 1);
        assert_ne!(first.blocks[0].id, second.blocks[0].id);
        assert_eq!(first.blocks[0].kind, BlockKind::Paragraph);
        let generated = first.generate();
        assert!(generated.blocks[0].range.is_empty());
        let loads: Vec<_> = generated
            .source
            .lines()
            .filter(|line| line.starts_with(r"\usepackage"))
            .collect();
        assert_eq!(
            loads,
            [
                r"\usepackage[a4paper,top=2cm,bottom=2cm,left=3cm,right=3cm,marginparwidth=1.75cm]{geometry}",
                r"\usepackage{fontspec}",
                r"\usepackage{amsmath}",
                r"\usepackage{unicode-math}",
                r"\usepackage[english]{babel}",
                r"\usepackage{csquotes}",
                r"\usepackage[sorting=none]{biblatex}",
                r"\usepackage{graphicx}",
                r"\usepackage[colorlinks=true,allcolors=blue]{hyperref}",
            ]
        );
        assert!(generated.source.contains("\n\\null\n\\end{document}\n"));
    }

    #[test]
    fn custom_csquotes_and_biblatex_loads_override_new_project_defaults() {
        let mut document = Document::new();
        document.preamble = concat!(
            "\\usepackage[autostyle]{csquotes}\n",
            "\\usepackage[sorting=nyt]{biblatex}",
        )
        .into();
        let source = document.generate().source;
        assert!(source.contains(&document.preamble));
        assert_eq!(source.matches("{csquotes}").count(), 1);
        assert_eq!(source.matches("{biblatex}").count(), 1);
    }

    const MANAGED_REFERENCE: &str =
        "@book{fixture,author={Ada Author},title={Local Reference},year={2026}}";

    #[test]
    fn native_bibliography_uses_the_bundle_style_and_preserves_managed_sorting() {
        use crate::latex_project::BibliographyStyle;

        let mut document = Document::new();
        document
            .packages
            .get_mut("biblatex")
            .unwrap()
            .insert("sorting".into(), "nyt".into());
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text = r"A citation \cite{fixture}.".into();
        let bundle =
            Bundle::with_bibtex(None, MANAGED_BIBTEX.into(), MANAGED_REFERENCE.into()).unwrap();
        for (style, name) in [
            (BibliographyStyle::Numeric, "numeric"),
            (BibliographyStyle::AuthorYear, "authoryear"),
            (BibliographyStyle::Alphabetic, "alphabetic"),
        ] {
            document.latex_project = Some(bundle.with_bibliography_style(style).unwrap());
            assert!(document.imported_latex().is_none());
            document.validate().unwrap();
            let generated = document.generate();
            let source = &generated.source;
            assert!(source.contains(&format!(
                "\\PassOptionsToPackage{{backend=biber,style={name}}}{{biblatex}}\n\\usepackage[sorting=nyt]{{biblatex}}"
            )));
            let resource = source.find(r"\addbibresource{references.bib}").unwrap();
            assert!(resource < source.find(r"\begin{document}").unwrap());
            assert!(source.ends_with("\\printbibliography\n\\end{document}\n"));
            assert_eq!(
                source[generated.blocks[0].range.clone()],
                document.blocks[0].text
            );
            assert_eq!(document.generate().source, *source);
        }
    }

    #[test]
    fn only_a_nonempty_managed_bibtex_file_wires_a_native_bibliography() {
        let mut document = Document::new();
        document.packages.remove("biblatex");
        let before = document.generate().source;
        for (path, text) in [
            ("other.bib", MANAGED_REFERENCE),
            (MANAGED_BIBTEX, ""),
            (MANAGED_BIBTEX, " \r\n\t"),
        ] {
            document.latex_project =
                Some(Bundle::with_bibtex(None, path.into(), text.into()).unwrap());
            assert_eq!(document.generate().source, before);
        }

        document.latex_project = Some(
            Bundle::with_bibtex(None, MANAGED_BIBTEX.into(), MANAGED_REFERENCE.into()).unwrap(),
        );
        document.preamble = r"% \addbibresource{references.bib}".into();
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text = "% \\printbibliography\n\\verb|\\printbibliography|".into();
        let source = document.generate().source;
        let load = source.find(r"\usepackage{biblatex}").unwrap();
        assert!(source.find(r"\usepackage{csquotes}").unwrap() < load);
        assert!(load < source.find("{hyperref}").unwrap());
        assert!(source.contains("\n\\addbibresource{references.bib}\n"));
        assert!(source.ends_with("\\printbibliography\n\\end{document}\n"));
    }

    #[test]
    fn native_bibliography_leaves_custom_load_resource_and_print_commands_in_place() {
        use crate::latex_project::BibliographyStyle;

        let mut document = Document::new();
        let bundle =
            Bundle::with_bibtex(None, MANAGED_BIBTEX.into(), MANAGED_REFERENCE.into()).unwrap();
        document.latex_project = Some(
            bundle
                .with_bibliography_style(BibliographyStyle::AuthorYear)
                .unwrap(),
        );
        document.preamble = concat!(
            "\\RequirePackage[style=alphabetic,sorting=nyt]{biblatex}\n",
            "\\addbibresource % custom options\n",
            " [location=local]{./references.bib}",
        )
        .into();
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text = r"\cite{fixture}\printbibliography[title={Works cited}]".into();
        let source = document.generate().source;
        assert!(source.contains(&document.preamble));
        assert!(source.contains(&document.blocks[0].text));
        assert!(!source.contains("style=authoryear"));
        assert_eq!(source.matches("{biblatex}").count(), 1);
        assert_eq!(source.matches(r"\addbibresource").count(), 1);
        assert_eq!(source.matches(r"\printbibliography").count(), 1);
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
        document.settings.font_size = FontSize::from_points("12").unwrap();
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
    fn managed_packages_are_sorted_after_built_ins_and_before_the_custom_preamble() {
        let mut document = Document::example();
        for name in [
            "xcolor",
            "geometry",
            "z-user-package",
            "amsmath",
            "booktabs",
        ] {
            document.packages.insert(name.into(), BTreeMap::new());
        }
        document.preamble = "% custom preamble é\r\n\\newcommand{\\demo}{α}  ".into();
        let generated = document.generate();
        let source = &generated.source;
        let packages: Vec<_> = source
            .lines()
            .filter(|line| line.starts_with(r"\usepackage"))
            .collect();
        assert_eq!(
            packages,
            [
                r"\usepackage[paperwidth=4.5in,paperheight=5in,margin=0.48in]{geometry}",
                r"\usepackage{fontspec}",
                r"\usepackage{amsmath}",
                r"\usepackage{unicode-math}",
                r"\usepackage{booktabs}",
                r"\usepackage{xcolor}",
                r"\usepackage{z-user-package}",
            ]
        );
        assert!(
            source.find(r"\usepackage{z-user-package}").unwrap()
                < source.find(&document.preamble).unwrap()
        );
        assert_eq!(
            document.package_source("geometry"),
            Some(PackageSource::BuiltIn)
        );
        assert_eq!(document.package_source("xcolor"), None);
        assert!(source[generated.blocks[0].range.clone()].contains("careful"));
    }

    #[test]
    fn manual_package_declarations_suppress_only_their_managed_loads() {
        let mut document = Document::new();
        document.preamble = concat!(
            "% \\usepackage{commented}\r\n",
            "\\% \\RequirePackage % comment before options\r\n",
            " [opt={ bracket ] in braces },% ] ignored\n",
            " other] % comment before names\n",
            " {book% split a name\r\n  tabs, % } ignored\n  xcolor}[2020/01/01]\n",
            "\\usepackage {amsmath, fontspec}\r",
            "\\\\usepackage{escaped}\n",
            "\\verb|\\usepackage{verbatim}|\n",
            "\\string\\usepackage{stringified}\n",
            "\\usepackageOther{prefix}\n",
            "\\usepackage{\\dynamic{a,nested,b},siunitx}\r\n  ",
        )
        .into();
        let manual = ["amsmath", "booktabs", "xcolor", "siunitx"];
        let not_manual = [
            "commented",
            "escaped",
            "verbatim",
            "stringified",
            "prefix",
            "nested",
        ];
        for name in manual.into_iter().chain(not_manual).chain(["fontspec"]) {
            document.packages.insert(name.into(), BTreeMap::new());
        }
        let generated = document.generate();
        let prefix = &generated.source[..generated.source.find(&document.preamble).unwrap()];
        for name in manual {
            assert_eq!(document.package_source(name), Some(PackageSource::Manual));
            assert!(!prefix.contains(&format!(r"\usepackage{{{name}}}")));
        }
        for name in not_manual {
            assert_eq!(document.package_source(name), None);
            assert!(prefix.contains(&format!(r"\usepackage{{{name}}}")));
        }
        assert_eq!(
            document.package_source("fontspec"),
            Some(PackageSource::BuiltIn)
        );
        assert_eq!(prefix.matches(r"\usepackage{fontspec}").count(), 1);
        assert!(
            generated
                .source
                .contains(&format!("{}\n\n\\begin{{document}}", document.preamble))
        );
    }

    #[test]
    fn amsmath_has_one_early_load_whether_managed_or_required_by_content() {
        let mut document = Document::new();
        for kind in [
            BlockKind::Paragraph,
            BlockKind::Equation,
            BlockKind::RawLatex,
        ] {
            document.blocks[0].kind = kind;
            assert_eq!(document.package_source("amsmath"), None);
            let managed = document.generate().source;
            assert_eq!(managed.matches(r"\usepackage{amsmath}").count(), 1);
            assert!(managed.contains("\\usepackage{amsmath}\n\\usepackage{unicode-math}"));
            let options = document.packages.remove("amsmath").unwrap();
            let unmanaged = document.generate().source;
            if kind == BlockKind::Paragraph {
                assert_eq!(document.package_source("amsmath"), None);
                assert!(!unmanaged.contains(r"\usepackage{amsmath}"));
            } else {
                assert_eq!(
                    document.package_source("amsmath"),
                    Some(PackageSource::BuiltIn)
                );
                assert_eq!(unmanaged, managed);
            }
            document.packages.insert("amsmath".into(), options);
        }
    }

    #[test]
    fn managed_loads_delegate_options_and_do_not_interpolate_raw_project_data() {
        let mut document = Document::new();
        let options: BTreeMap<_, _> = [("dvipsnames".into(), "true".into())].into();
        let lines = crate::package_options::package_lines("xcolor", &options);
        assert!(!lines.is_empty());
        document.packages.insert("xcolor".into(), options);
        document
            .packages
            .insert("booktabs}\\badpackagename{\\relax".into(), BTreeMap::new());
        document.packages.insert(
            "hyperref".into(),
            [("draft".into(), "]{hyperref}\\badpackagevalue{".into())].into(),
        );
        document.packages.insert(
            "z-user-package".into(),
            [("x]\\badpackagekey".into(), "true".into())].into(),
        );
        document.validate().unwrap();
        let source = document.generate().source;
        assert!(source.contains(&lines.join("\n")));
        for command in [r"\badpackagename", r"\badpackagevalue", r"\badpackagekey"] {
            assert!(!source.contains(command));
        }
    }

    #[test]
    fn legacy_blocks_default_to_no_marks_and_empty_marks_stay_omitted() {
        let document = Document::new();
        let mut value = serde_json::to_value(&document).unwrap();
        let block = value["blocks"][0].as_object_mut().unwrap();
        assert!(!block.contains_key("marks"));

        let restored: Document = serde_json::from_value(value.clone()).unwrap();
        assert!(restored.blocks[0].marks.is_empty());
        assert_eq!(serde_json::to_value(restored).unwrap(), value);

        value["blocks"][0]["marks"] = serde_json::json!([{
            "range": { "start": 0, "end": 1 },
            "style": "bold"
        }]);
        let restored: Document = serde_json::from_value(value).unwrap();
        assert_eq!(restored.blocks[0].marks[0].style, TextStyle::Bold);
    }

    #[test]
    fn marks_validate_utf8_boundaries_overlaps_and_listed_styles() {
        let mut document = Document::new();
        document.blocks[0].text = "éabc".into();
        document.blocks[0].marks = vec![
            Mark {
                range: 3..5,
                style: TextStyle::Italic,
            },
            Mark {
                range: 2..4,
                style: TextStyle::Bold,
            },
            Mark {
                range: 4..5,
                style: TextStyle::Bold,
            },
            Mark {
                range: 0..2,
                style: TextStyle::Code,
            },
        ];
        document.validate().unwrap();

        document.blocks[0].marks.push(Mark {
            range: 3..5,
            style: TextStyle::Bold,
        });
        assert!(
            document
                .validate()
                .unwrap_err()
                .contains("overlapping marks")
        );
        document.blocks[0].marks.pop();

        for range in [2..2, 1..2, 0..6] {
            document.blocks[0].marks = vec![Mark {
                range,
                style: TextStyle::Bold,
            }];
            assert!(document.validate().is_err());
        }

        document.blocks[0].marks = vec![Mark {
            range: 0..1,
            style: TextStyle::Bold,
        }];
        document.blocks[0].kind = BlockKind::Equation;
        assert!(document.validate().unwrap_err().contains("cannot contain"));
        document.blocks[0].kind = BlockKind::RawLatex;
        assert!(document.validate().unwrap_err().contains("cannot contain"));
    }

    #[test]
    fn marks_are_bounded_by_validation_and_counted_in_history_memory() {
        let mut document = Document::new();
        let count = MAX_SOURCE_BYTES / mem::size_of::<Mark>() + 1;
        document.blocks[0].text = "x".repeat(count);
        document.blocks[0].marks = (0..count)
            .map(|index| Mark {
                range: index..index + 1,
                style: TextStyle::Bold,
            })
            .collect();
        assert!(
            document
                .validate()
                .unwrap_err()
                .contains("formatting marks")
        );

        let mut unmarked = Document::new();
        unmarked.packages.clear();
        let mut history = History::new(unmarked);
        history
            .edit(|document| {
                document.blocks[0].text = "x".into();
                document.blocks[0].marks.reserve(8);
                document.blocks[0].marks.push(Mark {
                    range: 0..1,
                    style: TextStyle::Bold,
                });
            })
            .unwrap();
        history
            .edit(|document| document.blocks[0].text.push('y'))
            .unwrap();
        let (snapshot, retained_bytes) = history.undo.entries.back().unwrap();
        let expected = mem::size_of::<(Document, usize)>()
            + snapshot.title.capacity()
            + snapshot.author.capacity()
            + snapshot.preamble.capacity()
            + snapshot.blocks.capacity() * mem::size_of::<Block>()
            + snapshot
                .blocks
                .iter()
                .map(|block| {
                    block.text.capacity() + block.marks.capacity() * mem::size_of::<Mark>()
                })
                .sum::<usize>();
        assert_eq!(*retained_bytes, expected);
    }

    #[test]
    fn inline_marks_and_semantic_blocks_emit_deterministic_wrappers_and_mappings() {
        let mut document = Document::new();
        let mut heading = Block::new(BlockKind::Heading);
        heading.text = "One".into();
        let mut subheading = Block::new(BlockKind::Subheading);
        subheading.text = "Two".into();
        subheading.marks.push(Mark {
            range: 0..3,
            style: TextStyle::Code,
        });
        let mut subsubheading = Block::new(BlockKind::Subsubheading);
        subsubheading.text = "Three".into();
        let mut bullet = Block::new(BlockKind::BulletItem);
        bullet.text = "Alpha".into();
        bullet.marks.push(Mark {
            range: 0..5,
            style: TextStyle::Bold,
        });
        let mut second_bullet = Block::new(BlockKind::BulletItem);
        second_bullet.text = "Beta".into();
        let mut paragraph = Block::new(BlockKind::Paragraph);
        paragraph.text = "a&bcde".into();
        paragraph.marks = vec![
            Mark {
                range: 0..4,
                style: TextStyle::Bold,
            },
            Mark {
                range: 2..6,
                style: TextStyle::Italic,
            },
        ];
        let mut number = Block::new(BlockKind::NumberedItem);
        number.text = "First".into();
        let mut second_number = Block::new(BlockKind::NumberedItem);
        second_number.text = "Second".into();
        document.blocks = vec![
            heading,
            subheading,
            subsubheading,
            bullet,
            second_bullet,
            paragraph,
            number,
            second_number,
        ];
        document.validate().unwrap();

        let generated = document.generate();
        let mapped: Vec<_> = generated
            .blocks
            .iter()
            .map(|mapping| &generated.source[mapping.range.clone()])
            .collect();
        assert_eq!(mapped[0], r"\section*{One}");
        assert_eq!(mapped[1], r"\subsection*{\texttt{Two}}");
        assert_eq!(mapped[2], r"\subsubsection*{Three}");
        assert_eq!(mapped[3], "\\begin{itemize}\n\\item \\textbf{Alpha}");
        assert_eq!(mapped[4], "\\item Beta\n\\end{itemize}");
        assert_eq!(mapped[5], r"\textbf{a\&\textit{bc}}\textit{de}");
        assert_eq!(mapped[6], "\\begin{enumerate}\n\\item First");
        assert_eq!(mapped[7], "\\item Second\n\\end{enumerate}");
        assert_eq!(generated.blocks.len(), document.blocks.len());
        for mapping in &generated.blocks {
            assert!(mapping.range.end <= generated.source.len());
            assert!(generated.source.is_char_boundary(mapping.range.start));
            assert!(generated.source.is_char_boundary(mapping.range.end));
        }
    }

    #[test]
    fn section_source_projects_legacy_blocks_without_converting_them() {
        use BlockKind::*;

        let mut document = Document::new();
        document.title = "Not front matter source".into();
        document.blocks = [
            (Paragraph, "  \t"),
            (Paragraph, "  Café & tea\n"),
            (BulletItem, "#1"),
            (BulletItem, "#2"),
            (NumberedItem, "A_B"),
            (NumberedItem, "C"),
            (Equation, r"x_1 = \frac{1}{2}"),
            (RawLatex, "\\smallskip\n% keep the trailing newline\n"),
            (Paragraph, "  "),
            (Heading, "Next"),
        ]
        .map(|(kind, text)| Block {
            text: text.into(),
            ..Block::new(kind)
        })
        .to_vec();
        document.blocks[1].marks.push(Mark {
            range: 2..7,
            style: TextStyle::Bold,
        });
        document.validate().unwrap();
        let before = document.clone();
        let source = document.section_source(None).unwrap();
        assert_eq!(
            source,
            concat!(
                "\\textbf{Café} \\& tea\n\n",
                "\\begin{itemize}\n\\item \\#1\n\\item \\#2\n\\end{itemize}\n\n",
                "\\begin{enumerate}\n\\item A\\_B\n\\item C\n\\end{enumerate}\n\n",
                "\\[\nx_1 = \\frac{1}{2}\n\\]\n\n",
                "\\smallskip\n% keep the trailing newline\n",
            ),
        );
        let generated = document.generate();
        assert_eq!(
            source,
            generated.source[generated.blocks[1].range.start..generated.blocks[7].range.end],
        );
        assert!(!document.replace_section_source(None, source));
        assert_eq!(document, before);
        assert_eq!(document.generate(), generated);
    }

    #[test]
    fn leading_blank_lines_trim_to_the_first_content_line() {
        assert_eq!(trim_leading_blank_lines(""), "");
        assert_eq!(trim_leading_blank_lines("Text."), "Text.");
        assert_eq!(trim_leading_blank_lines("\nText."), "Text.");
        assert_eq!(trim_leading_blank_lines("\n\n\nText."), "Text.");
        assert_eq!(trim_leading_blank_lines("\r\n\r\nText."), "Text.");
        assert_eq!(trim_leading_blank_lines("\n  \t\nText."), "Text.");
        // The first content line keeps its indentation and comment lines count
        // as content.
        assert_eq!(trim_leading_blank_lines("\n  indented\n"), "  indented\n");
        assert_eq!(
            trim_leading_blank_lines("\n\n% note\n\nText."),
            "% note\n\nText."
        );
        assert_eq!(
            trim_leading_blank_lines("\n\\label{x}\nText."),
            "\\label{x}\nText."
        );
        // Trailing blank lines are untouched, and a wholly blank body is empty.
        assert_eq!(trim_leading_blank_lines("Text.\n\n"), "Text.\n\n");
        assert_eq!(trim_leading_blank_lines("\n\n"), "");
        assert_eq!(trim_leading_blank_lines("  "), "");
    }

    #[test]
    fn section_source_starts_at_the_first_content_line() {
        use BlockKind::*;

        let mut document = Document::new();
        let heading = Block {
            text: "Named".into(),
            ..Block::new(Heading)
        };
        let section = heading.id;
        document.blocks = vec![
            Block {
                text: "\n\n% note\n\nText.\n\n".into(),
                ..Block::new(RawLatex)
            },
            heading,
            Block {
                text: "\n\nBody.\n".into(),
                ..Block::new(RawLatex)
            },
        ];
        assert_eq!(
            document.section_source(None).as_deref(),
            Some("% note\n\nText.\n\n")
        );
        assert_eq!(
            document.section_source(Some(section)).as_deref(),
            Some("Body.\n")
        );
        // Re-submitting the displayed source changes nothing, and generation
        // still writes the stored blocks verbatim, leading blank lines included.
        let shown = document.section_source(Some(section)).unwrap();
        assert!(!document.replace_section_source(Some(section), shown));
        let generated = document.generate().source;
        assert!(generated.contains("\n\n% note\n\nText.\n\n"));
        assert!(generated.contains("\n\nBody.\n"));
    }

    #[test]
    fn section_body_edits_leave_heading_names_children_and_siblings_intact() {
        use BlockKind::*;

        let mut document = Document::new();
        document.blocks = [
            (Paragraph, "Front & matter"),
            (Heading, "Same & name"),
            (Paragraph, "First"),
            (Equation, "x^2"),
            (Subheading, ""),
            (Paragraph, "Child"),
            (Subsubheading, "Grandchild"),
            (Paragraph, "Grandchild body"),
            (Heading, "Same & name"),
            (Paragraph, "Sibling"),
        ]
        .map(|(kind, text)| Block {
            text: text.into(),
            ..Block::new(kind)
        })
        .to_vec();
        document.blocks[1].marks.push(Mark {
            range: 0..4,
            style: TextStyle::Italic,
        });
        let before = document.blocks.clone();
        let (heading, child, grandchild, sibling) =
            (before[1].id, before[4].id, before[6].id, before[8].id);
        for (section, expected) in [
            (None, r"Front \& matter"),
            (Some(heading), "First\n\n\\[\nx^2\n\\]"),
            (Some(child), "Child"),
            (Some(grandchild), "Grandchild body"),
            (Some(sibling), "Sibling"),
        ] {
            assert_eq!(document.section_source(section).as_deref(), Some(expected));
        }
        for invalid in [document.id, before[2].id] {
            assert_eq!(document.section_source(Some(invalid)), None);
            assert!(!document.replace_section_source(Some(invalid), "Ignored".into()));
        }

        let edited = r"\emph{Edited body}";
        assert!(document.replace_section_source(Some(heading), edited.into()));
        assert_eq!(&document.blocks[..2], &before[..2]);
        assert_eq!(&document.blocks[3..], &before[4..]);
        let body = &document.blocks[2];
        assert_eq!(body.id, before[2].id);
        assert_eq!(body.kind, RawLatex);
        assert!(body.marks.is_empty());

        document.blocks[1].text = "Renamed #1".into();
        assert_eq!(
            document.section_source(Some(heading)).as_deref(),
            Some(edited)
        );
        let generated = document.generate();
        assert_eq!(
            &generated.source[generated.blocks[1].range.clone()],
            r"\section*{\textit{Rena}med \#1}",
        );
        assert_eq!(&generated.source[generated.blocks[2].range.clone()], edited);
    }

    #[test]
    fn raw_section_source_round_trips_exactly_with_stable_body_ids() {
        let mut document = Document::new();
        let root_body = document.blocks[0].id;
        let heading = Block::new(BlockKind::Heading);
        let section = Some(heading.id);
        document.blocks.push(heading);
        for section in [None, section] {
            assert_eq!(document.section_source(section).as_deref(), Some(""));
            assert!(!document.replace_section_source(section, String::new()));
        }

        let raw_math = "\t\\begin{align}\r\nα &= 1\r\n\\end{align}\n\n";
        assert!(document.replace_section_source(None, raw_math.into()));
        assert_eq!(document.blocks[0].id, root_body);
        assert_eq!(document.blocks[0].kind, BlockKind::RawLatex);
        assert!(document.replace_section_source(section, raw_math.into()));
        let section_body = document.blocks[2].id;
        assert_ne!(section_body, root_body);
        assert_ne!(Some(section_body), section);
        document.validate().unwrap();
        let json = serde_json::to_string(&document).unwrap();
        let mut reopened: Document = serde_json::from_str(&json).unwrap();
        assert_eq!(reopened, document);
        assert_eq!(reopened.section_source(None).as_deref(), Some(raw_math));
        let generated = reopened.generate();
        assert!(
            generated
                .source
                .contains("\\usepackage{amsmath}\n\\usepackage{unicode-math}")
        );
        assert_eq!(
            &generated.source[generated.blocks[2].range.clone()],
            raw_math
        );
        assert_eq!(reopened.section_source(section).as_deref(), Some(raw_math));
        assert!(!reopened.replace_section_source(section, raw_math.into()));
        assert!(reopened.replace_section_source(section, String::new()));
        assert_eq!(reopened.section_source(section).as_deref(), Some(""));
        assert!(!reopened.replace_section_source(section, String::new()));
        assert_eq!(reopened.blocks[2].id, section_body);
        assert_eq!(reopened.blocks[2].kind, BlockKind::RawLatex);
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
        // Test the generated size independently of the managed-package memory budget.
        document.packages.clear();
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
                        font_size: FontSize::PT10,
                        layout: None,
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

    fn located(document: &Document, needle: &str) -> Option<(Option<Uuid>, usize)> {
        let generated = document.generate();
        let offset = generated.source.find(needle)?;
        document.locate_generated_offset(&generated, offset)
    }

    #[test]
    fn word_caret_chooses_the_boundary_occurrence_nearest_the_hint() {
        let source = "alpha body beta body word";
        let range = 0..source.len();
        // The second "body" ends at 20, the first at 10.
        assert_eq!(find_word_caret(source, range.clone(), "body", 17), 20);
        assert_eq!(find_word_caret(source, range.clone(), "body", 0), 10);
        // Matches inside longer words are skipped; the caret lands at the end.
        let source = "bodywork body";
        assert_eq!(
            find_word_caret(source, 0..source.len(), "body", 0),
            "bodywork body".len()
        );
        // Matches inside command names are skipped; braced arguments are not.
        let source = "\\emph{body}";
        assert_eq!(find_word_caret(source, 0..source.len(), "emph", 0), 0);
        assert_eq!(
            find_word_caret(source, 0..source.len(), "body", 0),
            "\\emph{".len() + "body".len()
        );
        // Missing and empty words fall back to the range start.
        assert_eq!(find_word_caret(source, 0..source.len(), "missing", 3), 0);
        assert_eq!(find_word_caret(source, 0..source.len(), "", 3), 0);
        // Searches only within the range.
        let source = "xx body yy";
        assert_eq!(find_word_caret(source, 3..8, "body", 3), 3 + 4);
    }

    #[test]
    fn generated_offsets_locate_the_owning_section_and_cursor() {
        let mut document = Document::new();
        document.blocks = [
            (BlockKind::RawLatex, "front matter word"),
            (BlockKind::Heading, "Methods"),
            (BlockKind::RawLatex, "first body line\nsecond body line"),
            (BlockKind::Subheading, "Results"),
            (BlockKind::RawLatex, "deep body word"),
        ]
        .map(|(kind, text)| Block {
            text: text.into(),
            ..Block::new(kind)
        })
        .into();
        let methods = document.blocks[1].id;
        let results = document.blocks[3].id;

        // Root front matter maps to the root editor at the word's offset.
        let (section, cursor) = located(&document, "front matter").unwrap();
        assert_eq!(section, None);
        assert_eq!(
            &document.section_source(None).unwrap()[cursor..],
            "front matter word"
        );

        // A body word maps into its own section at the matching offset.
        let (section, cursor) = located(&document, "second body").unwrap();
        assert_eq!(section, Some(methods));
        let source = document.section_source(Some(methods)).unwrap();
        assert_eq!(&source[cursor..], "second body line");

        // A nested section owns its body, not its parent's.
        let (section, cursor) = located(&document, "deep body").unwrap();
        assert_eq!(section, Some(results));
        assert_eq!(
            &document.section_source(Some(results)).unwrap()[cursor..],
            "deep body word"
        );

        // A heading unit opens its own section at the start of its body.
        let generated = document.generate();
        let heading = generated.source.find(r"\section*{Methods}").unwrap();
        assert_eq!(
            document.locate_generated_offset(&generated, heading),
            Some((Some(methods), 0))
        );

        // Generated furniture outside every block has no editor location.
        assert_eq!(located(&document, r"\documentclass"), None);
        assert_eq!(located(&document, r"\end{document}"), None);

        // An offset exactly at a block's end maps to that block's end, so a
        // caret after its last word still resolves.
        let generated = document.generate();
        let end = generated.blocks[0].range.end;
        assert_eq!(
            document.locate_generated_offset(&generated, end),
            Some((None, "front matter word".len()))
        );
    }

    #[test]
    fn generated_offsets_map_through_multi_block_bodies_and_trimming() {
        let mut document = Document::new();
        document.blocks = [
            (BlockKind::Heading, "Methods"),
            (BlockKind::RawLatex, "\n\nleading blank lines"),
            (BlockKind::RawLatex, "second block word"),
        ]
        .map(|(kind, text)| Block {
            text: text.into(),
            ..Block::new(kind)
        })
        .into();
        let methods = document.blocks[0].id;
        let generated = document.generate();

        // The projection trims the leading blank lines; the cursor accounts for it.
        let offset = generated.source.find("leading blank").unwrap();
        let (section, cursor) = document
            .locate_generated_offset(&generated, offset)
            .unwrap();
        assert_eq!(section, Some(methods));
        let source = document.section_source(Some(methods)).unwrap();
        assert_eq!(source, "leading blank lines\n\nsecond block word");
        assert_eq!(
            &source[cursor..],
            "leading blank lines\n\nsecond block word"
        );

        // The second block maps past the projected separator.
        let offset = generated.source.find("second block").unwrap();
        let (_, cursor) = document
            .locate_generated_offset(&generated, offset)
            .unwrap();
        assert_eq!(&source[cursor..], "second block word");
    }

    #[test]
    fn generated_offsets_locate_imported_project_bodies() {
        let input = tempfile::tempdir().unwrap();
        std::fs::write(
            input.path().join("Fieldwork.tex"),
            r"\documentclass{article}\begin{document}Front text\section{Methods}Imported body word\end{document}",
        )
        .unwrap();
        let document = crate::latex_project::import(input.path()).unwrap();
        let methods = document.blocks[1].id;
        let generated = document.generate();
        let offset = generated.source.find("Imported body").unwrap();
        let (section, cursor) = document
            .locate_generated_offset(&generated, offset)
            .unwrap();
        assert_eq!(section, Some(methods));
        assert_eq!(
            &document.section_source(Some(methods)).unwrap()[cursor..],
            "Imported body word"
        );
        let offset = generated.source.find("Front text").unwrap();
        let (section, cursor) = document
            .locate_generated_offset(&generated, offset)
            .unwrap();
        assert_eq!(section, None);
        assert_eq!(
            &document.section_source(None).unwrap()[cursor..],
            "Front text"
        );
    }
}
