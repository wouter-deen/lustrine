use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) kind: String,
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) author: String,
    pub(crate) year: String,
    pub(crate) publication: String,
    pub(crate) doi: String,
    pub(crate) url: String,
    pub(crate) range: Range<usize>,
}

/// Indexes entries without rewriting the source. Ranges run from `@` through the
/// closing delimiter. Single literals display without their outer delimiters;
/// macros and concatenations are shown as written.
pub(crate) fn parse(source: &str) -> Result<Vec<Entry>, String> {
    parse_records(source, false)
}

/// Recognition of the literal metadata subset used by the app's reference
/// generators. This is not a sanitizer or a sandbox for running LaTeX.
pub(crate) fn is_literal_reference(source: &str) -> bool {
    let source = source.trim();
    matches!(parse_records(source, true).as_deref(), Ok([entry]) if entry.range == (0..source.len()))
}

fn parse_records(source: &str, literal_only: bool) -> Result<Vec<Entry>, String> {
    let mut parser = Parser {
        source,
        pos: 0,
        literal_only,
    };
    let mut entries = Vec::new();
    while let Some(next) = source[parser.pos..].find(['@', '%']) {
        parser.pos += next;
        let start = parser.pos;
        if parser.take('%') {
            parser.skip_line();
            continue;
        }
        parser.bump(); // @
        parser.skip_trivia();
        let kind_start = parser.pos;
        let kind = parser.token(is_identifier_char);
        let kind_end = parser.pos;
        let comment = kind.eq_ignore_ascii_case("comment");
        parser.skip_trivia();
        let close = match parser.peek() {
            Some('{') => '}',
            Some('(') => ')',
            _ if comment => {
                parser.pos = kind_end;
                parser.skip_line();
                continue;
            }
            // An undelimited @mention in prose isn't necessarily a record.
            _ if is_common_kind(kind) && parser.starts_line(start) => {
                return Err(
                    parser.error_at(kind_end, format!("expected '{{' or '(' after @{kind}"))
                );
            }
            _ => continue,
        };
        if !is_identifier(kind) {
            return Err(parser.error_at(kind_start, "expected a record type after '@'"));
        }
        if comment {
            parser.comment()?;
            continue;
        }
        if literal_only && (start != 0 || !is_literal_kind(kind)) {
            return Err(parser.error("expected one literal reference"));
        }
        parser.bump(); // { or (
        parser.skip_trivia();
        if kind.eq_ignore_ascii_case("string") {
            parser.assignment()?;
            parser.finish_directive(close)?;
        } else if kind.eq_ignore_ascii_case("preamble") {
            parser.value()?;
            parser.finish_directive(close)?;
        } else {
            entries.push(parser.entry(start, kind, close)?);
        }
    }
    Ok(entries)
}

fn is_literal_kind(kind: &str) -> bool {
    [
        "article",
        "book",
        "dataset",
        "incollection",
        "inproceedings",
        "misc",
        "online",
        "proceedings",
        "software",
        "techreport",
        "thesis",
        "unpublished",
    ]
    .iter()
    .any(|name| kind.eq_ignore_ascii_case(name))
}

fn is_literal_field(name: &str, value: &str) -> bool {
    if name.eq_ignore_ascii_case("url") || name.eq_ignore_ascii_case("doi") {
        // Biber treats these fields as verbatim. Allow URL punctuation, but
        // neither TeX delimiters nor alternate executable URL schemes.
        return !value.contains(['{', '}', '\\', '^'])
            && !value
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
            && if name.eq_ignore_ascii_case("url") {
                url::Url::parse(value)
                    .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
            } else {
                crate::doi::normalize(value).is_ok_and(|doi| doi.eq_ignore_ascii_case(value))
            };
    }
    [
        "title",
        "author",
        "editor",
        "journal",
        "journaltitle",
        "booktitle",
        "publisher",
        "organization",
        "institution",
        "year",
        "date",
        "urldate",
        "month",
        "volume",
        "number",
        "issue",
        "pages",
        "eid",
        "series",
        "howpublished",
        "note",
    ]
    .iter()
    .any(|field| name.eq_ignore_ascii_case(field))
        && is_literal_text(value)
}

fn is_literal_text(mut value: &str) -> bool {
    // These are fixed text escapes, not arbitrary commands with arguments.
    const TEXT_ESCAPES: &[&str] = &[
        r"\textbackslash{}",
        r"\textbraceleft{}",
        r"\textbraceright{}",
        r"\textasciitilde{}",
        r"\textasciicircum{}",
        r"\textless{}",
        r"\textgreater{}",
        r"\#",
        r"\$",
        r"\%",
        r"\&",
        r"\_",
    ];
    while let Some(index) = value.find(|ch: char| {
        matches!(ch, '\\' | '#' | '$' | '%' | '&' | '_' | '^' | '~')
            || (ch.is_control() && !matches!(ch, '\r' | '\n' | '\t'))
    }) {
        let Some(rest) = TEXT_ESCAPES
            .iter()
            .find_map(|escape| value[index..].strip_prefix(escape))
        else {
            return false;
        };
        value = rest;
    }
    true
}

struct Parser<'a> {
    source: &'a str,
    pos: usize,
    literal_only: bool,
}

impl<'a> Parser<'a> {
    fn entry(&mut self, start: usize, kind: &str, close: char) -> Result<Entry, String> {
        let key = self.token(is_token_char);
        if key.is_empty() {
            return Err(self.error(format!("expected a citation key in @{kind}")));
        }
        if self.literal_only
            && !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_:./+".contains(&byte))
        {
            return Err(self.error("expected a literal citation key"));
        }
        let (mut title, mut author, mut year, mut doi, mut url) = (None, None, None, None, None);
        let (mut container, mut publisher) = (None, None);
        loop {
            self.skip_trivia();
            if self.take(close) {
                break;
            }
            if !self.take(',') {
                return Err(self.error(format!("expected ',' or '{close}' in @{kind} {key}")));
            }
            self.skip_trivia();
            if self.take(close) {
                break;
            }
            let (field, value) = self.assignment()?;
            let slot = if field.eq_ignore_ascii_case("title") {
                &mut title
            } else if field.eq_ignore_ascii_case("author") {
                &mut author
            } else if field.eq_ignore_ascii_case("year") {
                &mut year
            } else if field.eq_ignore_ascii_case("doi") {
                &mut doi
            } else if field.eq_ignore_ascii_case("url") {
                &mut url
            } else if ["journal", "journaltitle", "booktitle"]
                .iter()
                .any(|name| field.eq_ignore_ascii_case(name))
            {
                &mut container
            } else if ["organization", "publisher", "institution"]
                .iter()
                .any(|name| field.eq_ignore_ascii_case(name))
            {
                &mut publisher
            } else {
                continue;
            };
            slot.get_or_insert(value);
        }
        Ok(Entry {
            kind: kind.to_owned(),
            key: key.to_owned(),
            title: title.unwrap_or_default().to_owned(),
            author: author.unwrap_or_default().to_owned(),
            year: year.unwrap_or_default().to_owned(),
            publication: container.or(publisher).unwrap_or_default().to_owned(),
            doi: doi.unwrap_or_default().to_owned(),
            url: url.unwrap_or_default().to_owned(),
            range: start..self.pos,
        })
    }

    fn assignment(&mut self) -> Result<(&'a str, &'a str), String> {
        let start = self.pos;
        let name = self.token(is_identifier_char);
        if !is_identifier(name) {
            return Err(self.error_at(start, "expected a field or macro name"));
        }
        self.skip_trivia();
        if !self.take('=') {
            return Err(self.error(format!("expected '=' after '{name}'")));
        }
        let value = self.value()?;
        if self.literal_only && !is_literal_field(name, value) {
            return Err(self.error("expected a literal metadata field"));
        }
        Ok((name, value))
    }

    fn value(&mut self) -> Result<&'a str, String> {
        self.skip_trivia();
        let start = self.pos;
        if self.literal_only && !matches!(self.peek(), Some('{' | '"' | '0'..='9')) {
            return Err(self.error("expected a literal value, not a string macro"));
        }
        let first = self.atom()?;
        self.skip_trivia();
        if !self.take('#') {
            return Ok(first);
        }
        if self.literal_only {
            return Err(self.error("expected a literal value without concatenation"));
        }
        loop {
            self.skip_trivia();
            self.atom()?;
            let end = self.pos;
            self.skip_trivia();
            if !self.take('#') {
                return Ok(&self.source[start..end]);
            }
        }
    }

    fn atom(&mut self) -> Result<&'a str, String> {
        match self.peek() {
            Some('{' | '"') => self.literal(),
            Some(ch) if ch.is_ascii_digit() => Ok(self.token(|ch| ch.is_ascii_digit())),
            Some(ch) if is_identifier_char(ch) => Ok(self.token(is_identifier_char)),
            _ => Err(self.error("expected a braced, quoted, numeric, or macro value")),
        }
    }

    fn literal(&mut self) -> Result<&'a str, String> {
        let start = self.pos;
        let (close, description) = if self.take('{') {
            ('}', "braced literal")
        } else {
            self.bump(); // opening quote
            ('"', "quoted literal")
        };
        let content = self.pos;
        let mut braces = 0;
        while let Some(ch) = self.bump() {
            match ch {
                ch if ch == close && braces == 0 => {
                    return Ok(&self.source[content..self.pos - 1]);
                }
                '{' => braces += 1,
                '}' if braces > 0 => braces -= 1,
                '}' => return Err(self.error_at(self.pos - 1, "unmatched '}' in quoted literal")),
                _ => {}
            }
        }
        Err(self.error_at(
            start,
            format!("unterminated {description}; expected '{close}'"),
        ))
    }

    fn finish_directive(&mut self, close: char) -> Result<(), String> {
        if self.take(',') {
            self.skip_trivia();
        }
        if self.take(close) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{close}' to close directive")))
        }
    }

    fn comment(&mut self) -> Result<(), String> {
        if self.peek() == Some('{') {
            return self.literal().map(|_| ());
        }
        let start = self.pos;
        self.bump(); // (
        let mut parens = 1;
        while let Some(ch) = self.peek() {
            if ch == '{' {
                self.literal()?;
                continue;
            }
            self.bump();
            match ch {
                '(' => parens += 1,
                ')' => {
                    parens -= 1;
                    if parens == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        Err(self.error_at(start, "unterminated @comment; expected ')'"))
    }

    fn starts_line(&self, offset: usize) -> bool {
        self.source[..offset]
            .chars()
            .rev()
            .take_while(|ch| !matches!(ch, '\r' | '\n'))
            .all(|ch| ch.is_whitespace() || ch == '\u{feff}')
    }

    fn skip_line(&mut self) {
        self.pos += self.source[self.pos..]
            .find(['\r', '\n'])
            .unwrap_or(self.source.len() - self.pos);
    }

    fn skip_trivia(&mut self) {
        loop {
            self.token(char::is_whitespace);
            if !self.take('%') {
                break;
            }
            self.skip_line();
        }
    }

    fn token(&mut self, accepts: impl Fn(char) -> bool) -> &'a str {
        let start = self.pos;
        while self.peek().is_some_and(&accepts) {
            self.bump();
        }
        &self.source[start..self.pos]
    }

    fn peek(&self) -> Option<char> {
        self.source[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn take(&mut self, ch: char) -> bool {
        if self.peek() == Some(ch) {
            self.pos += ch.len_utf8();
            true
        } else {
            false
        }
    }

    fn error(&self, message: impl std::fmt::Display) -> String {
        self.error_at(self.pos, message)
    }

    fn error_at(&self, offset: usize, message: impl std::fmt::Display) -> String {
        let before = &self.source[..offset];
        let line = before
            .match_indices(['\r', '\n'])
            .filter(|&(index, newline)| newline == "\r" || !before[..index].ends_with('\r'))
            .count()
            + 1;
        let column = before
            .rsplit(['\r', '\n'])
            .next()
            .unwrap_or_default()
            .chars()
            .count()
            + 1;
        format!("line {line}, column {column}: {message}")
    }
}

fn is_token_char(ch: char) -> bool {
    !ch.is_whitespace()
        && !ch.is_control()
        && !matches!(
            ch,
            '"' | '#' | '%' | '\'' | '(' | ')' | ',' | '=' | '{' | '}'
        )
}

fn is_identifier_char(ch: char) -> bool {
    is_token_char(ch) && ch != '@'
}

fn is_identifier(token: &str) -> bool {
    token.chars().next().is_some_and(|ch| !ch.is_ascii_digit())
}

fn is_common_kind(kind: &str) -> bool {
    [
        "article",
        "book",
        "booklet",
        "conference",
        "inbook",
        "incollection",
        "inproceedings",
        "manual",
        "mastersthesis",
        "misc",
        "online",
        "phdthesis",
        "preamble",
        "proceedings",
        "report",
        "string",
        "techreport",
        "thesis",
        "unpublished",
    ]
    .iter()
    .any(|common| kind.eq_ignore_ascii_case(common))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_entries_and_preserves_everything_outside_their_spans() {
        let prefix = concat!(
            "Notes for this file, from editor@example.org\r\n",
            "% @misc{not-an-entry}\r\n",
            "@STRING{pub = \"Press\"}\r\n",
            "@preamble(\"prefix (\" # pub)\r\n",
            "@comment{ignore { @misc{also-not-an-entry} } 100%}\r\n",
            "@Comment(ignore (nested) {a )} @misc{ignored})\r\n",
            "@comment ignore @book{still-ignored}\r\n",
        );
        let first = "@Article{same, TITLE = {A {LaTeX} title}, author = \"Ada {\\\"O}lsen\", year = 2025, note = {100% true}}";
        let gap = "  % keep this\r\nfreeform text with @mentions\r\n";
        let second =
            "@misc (same, title = pub # % keep this, too\r\n { (European) }, year = forthcoming,)";
        let suffix = "\r\nTrailing notes.";
        let source = [prefix, first, gap, second, suffix].concat();
        let entries = parse(&source).unwrap();
        let start = prefix.len();
        let second_start = start + first.len() + gap.len();
        assert_eq!(
            entries,
            [
                Entry {
                    kind: "Article".into(),
                    key: "same".into(),
                    title: "A {LaTeX} title".into(),
                    author: "Ada {\\\"O}lsen".into(),
                    year: "2025".into(),
                    publication: String::new(),
                    doi: String::new(),
                    url: String::new(),
                    range: start..start + first.len(),
                },
                Entry {
                    kind: "misc".into(),
                    key: "same".into(),
                    title: "pub # % keep this, too\r\n { (European) }".into(),
                    author: String::new(),
                    year: "forthcoming".into(),
                    publication: String::new(),
                    doi: String::new(),
                    url: String::new(),
                    range: second_start..second_start + second.len(),
                },
            ]
        );
        assert_eq!(&source[entries[0].range.clone()], first);
        assert_eq!(&source[entries[1].range.clone()], second);
        let mut edited = source.clone();
        edited.replace_range(entries[0].range.clone(), "@book{replacement}");
        assert_eq!(
            edited,
            [prefix, "@book{replacement}", gap, second, suffix].concat()
        );
    }

    #[test]
    fn live_preview_recognizes_literal_reference_metadata() {
        assert!(is_literal_reference(
            r"@online{web:example, title={Café \& {LaTeX}},
            author={{Research and Publishing}}, organization={Publisher}, date={2026-04-04},
            url={https://example.org/news?id=1&name=caf%C3%A9#section}, year=2026}"
        ));
        assert!(is_literal_reference(
            r#"@article{doi:10.1234/42, title="Methods", doi={10.1234/42},
            journal={Research}, pages={15--19}, volume={3}, number={1}}"#
        ));
        for raw in [
            r"@misc{key, title={\input{notes}}}",
            r"@misc{key, title={{\csname input\endcsname}}}",
            r"@misc{key, title={\textbackslash{}\input{notes}}}",
            r"@misc{key, title={^^5cinput}}",
            r"@book{key, title=macroname}",
            r"@book{key, title={One} # {Two}}",
            r"@book{key, crossref={other}}",
            r"@book{key, title={One}} @preamble{{\input{notes}}}",
            r"@online{key, url={run:command}}",
            r"@online{key, url={https://example.org/\input}}",
            r"@book{key, doi={10.1234/^^5cinput}}",
        ] {
            assert!(!is_literal_reference(raw), "{raw}");
        }
    }

    #[test]
    fn uses_utf8_byte_offsets_and_keeps_unicode_spelling() {
        let prefix = "\u{feff}文献 📝\n";
        let record =
            "@custom{王2025, title = \"Études {\"学\"}\", author = {王}, year = {二〇二五}}";
        let source = [prefix, record, "\n@misc{café@lab}"].concat();
        let entries = parse(&source).unwrap();
        assert_eq!(entries[0].range, prefix.len()..prefix.len() + record.len());
        assert_eq!(&source[entries[0].range.clone()], record);
        assert_eq!(entries[0].key, "王2025");
        assert_eq!(entries[0].title, "Études {\"学\"}");
        assert_eq!(entries[0].author, "王");
        assert_eq!(entries[0].year, "二〇二五");
        assert_eq!(entries[1].key, "café@lab");
    }

    #[test]
    fn reports_malformed_records_with_a_location_and_expectation() {
        for (source, expected) in [
            ("@article bad, title={A}", "expected '{' or '('"),
            ("@misc{, title={A}}", "expected a citation key"),
            ("@misc{key, title {A}}", "expected '=' after 'title'"),
            (
                "@misc{key, title = {Outer {inner}",
                "unterminated braced literal",
            ),
            ("@misc{key, title = \"Unclosed}", "unmatched '}'"),
            (
                "@misc{key, title = \"Unclosed",
                "unterminated quoted literal",
            ),
            ("@misc(key, title = 2025}", "expected ',' or ')'"),
            ("@misc{key, title = {A} year = 2025}", "expected ',' or '}'"),
            (
                "@misc{key, title = {A} # }",
                "expected a braced, quoted, numeric, or macro value",
            ),
            ("@misc{key, title = {A},", "expected a field or macro name"),
            ("@string{label = \"A\"", "expected '}' to close directive"),
            ("@comment(unclosed", "unterminated @comment"),
        ] {
            let error = parse(source).unwrap_err();
            assert!(error.starts_with("line 1, column "), "{source}: {error}");
            assert!(error.contains(expected), "{source}: {error}");
        }
        assert_eq!(
            parse("notes\r\n@misc{王, title } ").unwrap_err(),
            "line 2, column 16: expected '=' after 'title'"
        );
    }
}
