//! Parses a clicked preview link's source span into an actionable target.
//! The rtex display list carries glyph colors but no link annotations, so a
//! click on hyperref-colored text is mapped back to its source span through
//! the locate round-trip, then the enclosing LaTeX command is parsed here.

use std::ops::Range;

use crate::document::{skip_tex_argument_space, take_tex_argument, take_tex_command};

/// An actionable link target parsed from the generated LaTeX source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkTarget {
    /// A citation command's key, to reveal in the References panel.
    Citation(String),
    /// A URL to open in the system browser.
    Url(String),
    /// A cross-reference label, to scroll the preview to its `\label`.
    Ref(String),
}

/// Citation commands whose mandatory argument is a comma-separated key list.
const CITATION_COMMANDS: &[&str] = &[
    "cite",
    "parencite",
    "autocite",
    "textcite",
    "footcite",
    "smartcite",
    "citep",
    "citet",
    "citealp",
    "citealt",
    "citeauthor",
    "citeyear",
    "citetitle",
    "citeurl",
    "supercite",
    "footfullcite",
    "fullcite",
];

/// Cross-reference commands whose mandatory argument is a single label name.
const REF_COMMANDS: &[&str] = &[
    "ref",
    "eqref",
    "pageref",
    "autoref",
    "cref",
    "Cref",
    "vref",
    "Vref",
    "fref",
    "Fref",
    "nameref",
    "labelcref",
    "labelcpageref",
];

/// Finds the supported link command nearest the click within `range` of
/// `source` and returns its actionable target. `progress` is the click's
/// fractional position through the unit's typeset rows, mapped onto the
/// source range; unlike reverse search, the typeset word is not matched
/// literally because citation labels (`[1]`) do not appear in the source.
/// `None` when the range holds no citation, `url`, `href`, or `doi` command.
pub(crate) fn parse_link_at(
    source: &str,
    range: Range<usize>,
    progress: f32,
) -> Option<LinkTarget> {
    if range.start > range.end || range.end > source.len() {
        return None;
    }
    let caret = ((range.end - range.start) as f32 * progress) as usize;
    let text = &source[range.clone()];

    let mut best: Option<(usize, LinkTarget)> = None;
    let mut pos = 0usize;
    while pos < text.len() {
        let Some(rel) = text[pos..].find('\\') else {
            break;
        };
        let cmd_start = pos + rel;
        pos = cmd_start + 1;
        let mut rest = &text[cmd_start + 1..];
        let command = take_tex_command(&mut rest);
        let mut args = rest;
        skip_tex_argument_space(&mut args);
        if let Some(starred) = args.strip_prefix('*') {
            args = starred;
            skip_tex_argument_space(&mut args);
        }
        // Citation commands can take two optional arguments: \cite[see][p. 5]{key}.
        let mut malformed = false;
        while args.starts_with('[') {
            if take_tex_argument(&mut args, '[', ']').is_none() {
                malformed = true;
                break;
            }
            skip_tex_argument_space(&mut args);
        }
        if malformed {
            continue;
        }
        // `args` is a suffix of `text`; its start offset is `text.len() - args.len()`.
        let args_start = text.len() - args.len();

        let target = if CITATION_COMMANDS.contains(&command) {
            let mut arg = args;
            take_tex_argument(&mut arg, '{', '}').and_then(|keys| {
                pick_citation_key(keys, caret.saturating_sub(args_start))
                    .map(|key| LinkTarget::Citation(key.to_string()))
            })
        } else if REF_COMMANDS.contains(&command) {
            let mut arg = args;
            take_tex_argument(&mut arg, '{', '}').and_then(|label| {
                let label = label.trim();
                (!label.is_empty()).then(|| LinkTarget::Ref(label.to_string()))
            })
        } else {
            match command {
                "url" | "href" => {
                    let mut arg = args;
                    take_tex_argument(&mut arg, '{', '}')
                        .map(|url| LinkTarget::Url(url.trim().to_string()))
                }
                "doi" => {
                    let mut arg = args;
                    take_tex_argument(&mut arg, '{', '}')
                        .map(|doi| LinkTarget::Url(format!("https://doi.org/{}", doi.trim())))
                }
                _ => None,
            }
        };

        if let Some(target) = target {
            let distance = caret.abs_diff(cmd_start);
            if best
                .as_ref()
                .is_none_or(|(best_distance, _)| distance < *best_distance)
            {
                best = Some((distance, target));
            }
        }
    }
    best.map(|(_, target)| target)
}

/// Picks one key from a comma-separated citation argument. When `caret` falls
/// inside the argument, the key nearest that offset wins; otherwise the first
/// key. Returns the key trimmed of whitespace and braces.
fn pick_citation_key(keys: &str, caret: usize) -> Option<&str> {
    let mut best: Option<(usize, &str)> = None;
    let mut start = 0usize;
    for part in keys.split(',') {
        let key = part.trim();
        let key_start = start + part.len() - part.trim_start().len();
        if !key.is_empty() {
            let distance = caret.abs_diff(key_start);
            if best
                .as_ref()
                .is_none_or(|(best_distance, _)| distance < *best_distance)
            {
                best = Some((distance, key));
            }
        }
        start += part.len() + 1;
    }
    best.map(|(_, key)| key)
}

/// Finds the byte offset of `\label{name}` in `source`. Returns the offset of
/// the backslash starting the `\label` command. `None` when no matching label
/// exists. Scans the whole source since the label may be in a different
/// section than the `\ref` that references it.
pub(crate) fn find_label(source: &str, name: &str) -> Option<usize> {
    let mut pos = 0usize;
    while pos < source.len() {
        let Some(rel) = source[pos..].find('\\') else {
            break;
        };
        let cmd_start = pos + rel;
        pos = cmd_start + 1;
        let mut rest = &source[cmd_start + 1..];
        let command = take_tex_command(&mut rest);
        if command != "label" {
            continue;
        }
        let mut args = rest;
        skip_tex_argument_space(&mut args);
        let mut arg = args;
        let Some(label) = take_tex_argument(&mut arg, '{', '}') else {
            continue;
        };
        if label.trim() == name {
            return Some(cmd_start);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_citation() {
        let source = "See \\cite{smith2024} for details.";
        let target = parse_link_at(source, 0..source.len(), 0.3);
        assert_eq!(target, Some(LinkTarget::Citation("smith2024".into())));
    }

    #[test]
    fn parses_parencite_and_autocite() {
        for command in ["parencite", "autocite", "textcite", "footcite"] {
            let source = format!("See \\{command}{{doe2023}} here.");
            let target = parse_link_at(&source, 0..source.len(), 0.3);
            assert_eq!(
                target,
                Some(LinkTarget::Citation("doe2023".into())),
                "command: {command}"
            );
        }
    }

    #[test]
    fn picks_nearest_key_in_multi_citation() {
        let source = "See \\cite{alpha,beta,gamma} here.";
        // Caret near the start picks the first key.
        let target = parse_link_at(source, 0..source.len(), 0.1);
        assert_eq!(target, Some(LinkTarget::Citation("alpha".into())));
        // Caret near the end picks a later key.
        let target = parse_link_at(source, 0..source.len(), 0.9);
        assert_eq!(target, Some(LinkTarget::Citation("gamma".into())));
    }

    #[test]
    fn parses_url_command() {
        let source = "Visit \\url{https://example.org/page} today.";
        let target = parse_link_at(source, 0..source.len(), 0.4);
        assert_eq!(
            target,
            Some(LinkTarget::Url("https://example.org/page".into()))
        );
    }

    #[test]
    fn parses_href_command() {
        let source = "Visit \\href{https://example.org}{Example} today.";
        let target = parse_link_at(source, 0..source.len(), 0.4);
        assert_eq!(target, Some(LinkTarget::Url("https://example.org".into())));
    }

    #[test]
    fn parses_doi_command() {
        let source = "See \\doi{10.1234/fixture} for details.";
        let target = parse_link_at(source, 0..source.len(), 0.3);
        assert_eq!(
            target,
            Some(LinkTarget::Url("https://doi.org/10.1234/fixture".into()))
        );
    }

    #[test]
    fn skips_optional_star_and_options() {
        let source = "See \\cite*[see][p. 5]{smith2024} here.";
        let target = parse_link_at(source, 0..source.len(), 0.3);
        assert_eq!(target, Some(LinkTarget::Citation("smith2024".into())));
    }

    #[test]
    fn picks_nearest_command_when_several_exist() {
        let source = "See \\cite{first} and \\cite{second} here.";
        // Caret near the first citation.
        let target = parse_link_at(source, 0..source.len(), 0.15);
        assert_eq!(target, Some(LinkTarget::Citation("first".into())));
        // Caret near the second citation.
        let target = parse_link_at(source, 0..source.len(), 0.85);
        assert_eq!(target, Some(LinkTarget::Citation("second".into())));
    }

    #[test]
    fn returns_none_without_link_commands() {
        let source = "Just plain text with no links.";
        let target = parse_link_at(source, 0..source.len(), 0.5);
        assert_eq!(target, None);
    }

    #[test]
    fn returns_none_for_out_of_range() {
        let source = "See \\cite{key} here.";
        assert_eq!(parse_link_at(source, 100..200, 0.5), None);
        let reversed = source.len()..0;
        assert_eq!(parse_link_at(source, reversed, 0.5), None);
    }

    #[test]
    fn respects_subrange() {
        let source = "\\cite{outside} text \\cite{inside} more";
        let range = 18..source.len();
        let target = parse_link_at(source, range, 0.3);
        assert_eq!(target, Some(LinkTarget::Citation("inside".into())));
    }

    #[test]
    fn parses_ref_commands() {
        for command in [
            "ref", "eqref", "pageref", "autoref", "cref", "Cref", "nameref",
        ] {
            let source = format!("See \\{command}{{sec:intro}} here.");
            let target = parse_link_at(&source, 0..source.len(), 0.3);
            assert_eq!(
                target,
                Some(LinkTarget::Ref("sec:intro".into())),
                "command: {command}"
            );
        }
    }

    #[test]
    fn find_label_locates_definition() {
        let source = "\\section{Intro}\\label{sec:intro} Text \\ref{sec:intro}";
        let offset = find_label(source, "sec:intro");
        assert_eq!(offset, Some(15));
        assert_eq!(&source[offset.unwrap()..offset.unwrap() + 6], "\\label");
    }

    #[test]
    fn find_label_returns_none_when_missing() {
        let source = "\\section{Intro} No labels here.";
        assert_eq!(find_label(source, "sec:missing"), None);
    }

    #[test]
    fn find_label_skips_other_commands() {
        let source = "\\cite{key} \\ref{other} \\label{target} text";
        let offset = find_label(source, "target");
        assert!(offset.is_some());
        assert_eq!(&source[offset.unwrap()..offset.unwrap() + 6], "\\label");
    }
}
