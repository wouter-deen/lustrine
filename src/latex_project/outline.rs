//! A conservative, literal projection of LaTeX sectioning into native blocks.
//! This is not a TeX interpreter: unresolved or non-literal inputs stay in the source.

use std::{collections::BTreeMap, ops::Range};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Contents, MAX_DEPTH, check_path, is_tex_path};
use crate::document::{
    Block, BlockKind, MAX_BLOCKS, MAX_SOURCE_BYTES, after_tex_comment, skip_tex_argument_space,
    strip_tex_comments, take_tex_argument, take_tex_command,
};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Outline {
    pub(super) headings: BTreeMap<Uuid, Heading>,
    pub(super) footer: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Heading {
    // Everything between the control word and the opening title brace, including
    // the star, optional short title, spacing and comments.
    pub(crate) options: String,
    pub(crate) title: String,
}

impl Heading {
    pub(crate) fn label(&self) -> String {
        heading_label(&self.title)
    }
}

pub(super) fn project(
    source: &str,
    files: &BTreeMap<String, Contents>,
) -> Option<(Vec<Block>, Outline)> {
    let mut budget = MAX_SOURCE_BYTES;
    let (_, expanded) = expand(source, files, true, &mut Vec::new(), &mut budget)?;
    let events = scan(&expanded, true);
    let end = events
        .iter()
        .find(|event| matches!(event.kind, Kind::EndDocument))?
        .range
        .start;
    let headings: Vec<_> = events
        .iter()
        .filter(|event| matches!(event.kind, Kind::Heading(..)))
        .collect();
    let last = headings.last()?.range.end;
    if headings.len() * 2 + 1 > MAX_BLOCKS {
        return None;
    }
    let footer = events
        .iter()
        .find(|e| e.range.start >= last && matches!(e.kind, Kind::Bibliography))
        .map_or(end, |event| event.range.start);
    let mut blocks = Vec::new();
    let mut syntax = BTreeMap::new();
    let mut cursor = 0;
    for event in headings {
        blocks.push(raw(&expanded[cursor..event.range.start]));
        let Kind::Heading(kind, ref heading) = event.kind else {
            unreachable!()
        };
        let block = Block {
            text: heading.label(),
            ..Block::new(kind)
        };
        syntax.insert(
            block.id,
            Heading {
                options: heading.options.clone(),
                title: heading.title.clone(),
            },
        );
        blocks.push(block);
        cursor = event.range.end;
    }
    blocks.push(raw(&expanded[cursor..footer]));
    Some((
        blocks,
        Outline {
            headings: syntax,
            footer: expanded[footer..].to_owned(),
        },
    ))
}

fn raw(text: &str) -> Block {
    Block {
        text: text.into(),
        ..Block::new(BlockKind::RawLatex)
    }
}

fn expand<'a>(
    source: &str,
    files: &'a BTreeMap<String, Contents>,
    main: bool,
    active: &mut Vec<&'a str>,
    budget: &mut usize,
) -> Option<(bool, String)> {
    *budget = budget.checked_sub(source.len())?;
    let mut output = String::new();
    let mut cursor = 0;
    let mut found = false;
    let events = scan(source, main);
    // A standalone child document is not a fragment and should not be spliced in.
    if !main
        && events
            .iter()
            .any(|event| matches!(event.kind, Kind::EndDocument))
    {
        return Some((false, String::new()));
    }
    for event in events {
        match event.kind {
            Kind::Heading(..) => found = true,
            Kind::Input(name) if active.len() < MAX_DEPTH => {
                let Some((path, child)) =
                    input_file(files, name).filter(|(path, _)| !active.contains(path))
                else {
                    continue;
                };
                active.push(path);
                let (has_heading, child) = expand(child, files, false, active, budget)?;
                active.pop();
                if has_heading {
                    found = true;
                    output.push_str(&source[cursor..event.range.start]);
                    output.push_str(&child);
                    // TeX terminates the last input line even if the file lacks a newline.
                    if !child.ends_with(['\r', '\n']) {
                        output.push('\n');
                    }
                    cursor = event.range.end;
                }
            }
            _ => (),
        }
    }
    output.push_str(&source[cursor..]);
    (output.len() <= MAX_SOURCE_BYTES).then_some((found, output))
}

fn input_file<'a>(files: &'a BTreeMap<String, Contents>, name: &str) -> Option<(&'a str, &'a str)> {
    let name = name.trim().trim_start_matches("./");
    check_path(name).ok()?;
    let (path, file) = files
        .get_key_value(name)
        .filter(|(path, _)| is_tex_path(path))
        .or_else(|| files.get_key_value(&format!("{name}.tex")))?;
    Some((path, std::str::from_utf8(&file.0).ok()?))
}

struct Event<'a> {
    range: Range<usize>,
    kind: Kind<'a>,
}

enum Kind<'a> {
    Input(&'a str),
    Heading(BlockKind, Heading),
    Bibliography,
    EndDocument,
}

fn scan(mut source: &str, main: bool) -> Vec<Event<'_>> {
    let original = source;
    let mut body = !main;
    let mut depth = 0usize;
    let mut environments = Vec::new();
    let mut events = Vec::new();
    while let Some(index) = source.find(['%', '\\', '{', '}']) {
        let start = original.len() - source.len() + index;
        let token = source.as_bytes()[index];
        source = &source[index + 1..];
        match token {
            b'%' => source = after_tex_comment(source),
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b'\\' => {
                let command = take_tex_command(&mut source);
                if command == "verb" {
                    let rest = source.strip_prefix('*').unwrap_or(source);
                    if let Some(delimiter) = rest.chars().next().filter(|c| !c.is_whitespace()) {
                        let content = &rest[delimiter.len_utf8()..];
                        source = content
                            .find([delimiter, '\r', '\n'])
                            .map_or("", |end| &content[end..]);
                        source = source.strip_prefix(delimiter).unwrap_or(source);
                    }
                    continue;
                }
                if matches!(command, "begin" | "end") && depth == 0 {
                    let mut rest = source;
                    skip_tex_argument_space(&mut rest);
                    if let Some(env) = take_tex_argument(&mut rest, '{', '}') {
                        source = rest;
                        let env = env.trim();
                        if env == "document" && environments.is_empty() {
                            if command == "end" {
                                events.push(Event {
                                    range: start..original.len() - source.len(),
                                    kind: Kind::EndDocument,
                                });
                                break;
                            }
                            body = true;
                        } else if command == "begin" {
                            if matches!(
                                env,
                                "verbatim"
                                    | "verbatim*"
                                    | "Verbatim"
                                    | "lstlisting"
                                    | "minted"
                                    | "comment"
                            ) {
                                let end = format!("\\end{{{env}}}");
                                source =
                                    source.find(&end).map_or("", |at| &source[at + end.len()..]);
                            } else {
                                environments.push(env);
                            }
                        } else if environments.last() == Some(&env) {
                            environments.pop();
                        }
                    }
                    continue;
                }
                if !body || depth != 0 || !environments.is_empty() {
                    continue;
                }
                match command {
                    "input" => {
                        let mut rest = source.trim_start_matches([' ', '\t']);
                        if let Some(name) = take_tex_argument(&mut rest, '{', '}')
                            && let Some(range) = line_range(original, start, rest)
                        {
                            events.push(Event {
                                range,
                                kind: Kind::Input(name),
                            });
                            source = rest;
                        }
                    }
                    "section" | "subsection" | "subsubsection" => {
                        if let Some(heading) = heading(&mut source) {
                            let kind = match command {
                                "section" => BlockKind::Heading,
                                "subsection" => BlockKind::Subheading,
                                _ => BlockKind::Subsubheading,
                            };
                            events.push(Event {
                                range: start..original.len() - source.len(),
                                kind: Kind::Heading(kind, heading),
                            });
                        }
                    }
                    "printbibliography" | "bibliography" => events.push(Event {
                        range: start..start,
                        kind: Kind::Bibliography,
                    }),
                    _ => (),
                }
            }
            _ => unreachable!(),
        }
    }
    events
}

fn line_range(original: &str, start: usize, rest: &str) -> Option<Range<usize>> {
    let line_start = original[..start].rfind(['\r', '\n']).map_or(0, |i| i + 1);
    if !original[line_start..start]
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t'))
    {
        return None;
    }
    let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
    // Keep trailing comments in the host file rather than inlining those lines.
    if !rest[..end].bytes().all(|b| matches!(b, b' ' | b'\t')) {
        return None;
    }
    let newline = rest[end..]
        .strip_prefix("\r\n")
        .or_else(|| rest[end..].strip_prefix(['\r', '\n']))
        .unwrap_or(&rest[end..]);
    Some(line_start..original.len() - newline.len())
}

fn heading(source: &mut &str) -> Option<Heading> {
    let mut rest = *source;
    skip_tex_argument_space(&mut rest);
    if let Some(next) = rest.strip_prefix('*') {
        rest = next;
        skip_tex_argument_space(&mut rest);
    }
    if rest.starts_with('[') {
        take_tex_argument(&mut rest, '[', ']')?;
        skip_tex_argument_space(&mut rest);
    }
    let options = &source[..source.len() - rest.len()];
    let title = take_tex_argument(&mut rest, '{', '}')?;
    *source = rest;
    Some(Heading {
        options: options.into(),
        title: title.into(),
    })
}

fn heading_label(title: &str) -> String {
    let clean = strip_tex_comments(title);
    let mut label = String::new();
    let mut chars = clean.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && chars
                .peek()
                .is_some_and(|c| matches!(c, '&' | '%' | '$' | '#' | '_' | '{' | '}'))
        {
            label.push(chars.next().expect("peeked escape"));
        } else {
            label.push(ch);
        }
    }
    label.split_whitespace().collect::<Vec<_>>().join(" ")
}
