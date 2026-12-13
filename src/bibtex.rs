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
    let mut parser = Parser { source, pos: 0 };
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

struct Parser<'a> {
    source: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn entry(&mut self, start: usize, kind: &str, close: char) -> Result<Entry, String> {
        let key = self.token(is_token_char);
        if key.is_empty() {
            return Err(self.error(format!("expected a citation key in @{kind}")));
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
        Ok((name, self.value()?))
    }

    fn value(&mut self) -> Result<&'a str, String> {
        self.skip_trivia();
        let start = self.pos;
        let first = self.atom()?;
        self.skip_trivia();
        if !self.take('#') {
            return Ok(first);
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
