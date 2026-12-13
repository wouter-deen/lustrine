use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer,
    states::RawKind::{Rawtext, Rcdata, ScriptData},
};
use serde_json::Value;
use std::{collections::HashMap, fmt::Write as _};
use url::Url;

#[derive(Debug)]
pub(crate) struct Metadata {
    title: String,
    authors: Vec<Author>,
    site: Option<String>,
    published: Option<String>,
    journal: Option<String>,
    volume: Option<String>,
    issue: Option<String>,
    pages: Option<String>,
    doi: Option<String>,
    url: Url,
}

#[derive(Debug)]
enum Author {
    Name(String),
    Person { family: String, given: String },
    Organization(String),
}

pub(crate) fn extract(html: &str, url: &Url) -> Result<Metadata, String> {
    let mut tokenizer = Tokenizer::new(Page::default(), Default::default());
    let mut input = BufferQueue::default();
    input.push_back(html.into());
    let _ = tokenizer.feed(&mut input);
    tokenizer.end();
    let mut page = tokenizer.sink;

    let mut nodes = Vec::new();
    for script in &page.json_ld {
        schema_nodes(script, &mut nodes);
    }
    let schema = select_work(&nodes, url);
    let title = page
        .first(&["citation_title", "dc.title", "dcterms.title"])
        .or_else(|| {
            schema
                .and_then(|work| json_text(&work["headline"]).or_else(|| json_text(&work["name"])))
        })
        .or_else(|| page.first(&["og:title"]))
        .or_else(|| page.title.take())
        .ok_or(
            "No title was found in the page metadata. Try its DOI or add the reference manually.",
        )?;

    let lookup = |id: &str| {
        nodes.iter().copied().find(|node| {
            node["@id"].as_str() == Some(id)
                && node.as_object().is_some_and(|object| object.len() > 1)
        })
    };
    let resolve = |value| resolve_node(value, &lookup);
    let mut authors = page.authors(&["citation_author", "dc.creator", "dcterms.creator"]);
    if authors.is_empty() {
        authors = schema
            .into_iter()
            .flat_map(|work| items(&work["author"]))
            .filter_map(|value| schema_author(resolve(value)))
            .collect();
    }
    if authors.is_empty() {
        authors = page.authors(&["article:author"]);
    }

    let site = page
        .first(&["citation_publisher", "dc.publisher", "dcterms.publisher"])
        .or_else(|| {
            let work = schema?;
            items(&work["publisher"])
                .map(resolve)
                .find_map(entity_name)
                .or_else(|| {
                    items(&work["isPartOf"])
                        .map(resolve)
                        .filter(|value| has_type(value, "WebSite"))
                        .find_map(entity_name)
                })
        })
        .or_else(|| page.first(&["og:site_name"]));
    let published = page
        .values(&[
            "citation_publication_date",
            "citation_date",
            "citation_online_date",
            "dcterms.issued",
            "dc.date.issued",
        ])
        .find_map(publication_date)
        .or_else(|| publication_date(schema?["datePublished"].as_str()?))
        .or_else(|| {
            page.values(&["article:published_time"])
                .find_map(publication_date)
        });
    let doi = page
        .values(&[
            "citation_doi",
            "dc.identifier.doi",
            "dcterms.identifier.doi",
            "dc.identifier",
            "dcterms.identifier",
            "doi",
            "prism.doi",
            "bibo.doi",
        ])
        .find_map(|value| crate::doi::normalize(value).ok())
        .or_else(|| items(&schema?["identifier"]).find_map(identifier_doi));

    let mut serial = schema
        .filter(|work| {
            matches!(
                work_kind(work),
                Some(WorkKind::Article | WorkKind::Scholarly)
            )
        })
        .map(|work| serial_metadata(work, &resolve))
        .unwrap_or_default();
    let highwire_journal = page.first(&["citation_journal_title"]);
    if let Some(journal) = highwire_journal {
        if serial
            .journal
            .as_ref()
            .is_some_and(|other| other != &journal)
        {
            serial = Serial::default();
        }
        serial.journal = Some(journal);
    }
    Ok(Metadata {
        title,
        authors,
        site,
        published,
        journal: serial.journal,
        volume: page.first(&["citation_volume"]).or(serial.volume),
        issue: page.first(&["citation_issue"]).or(serial.issue),
        pages: page_range(
            page.first(&["citation_firstpage"]),
            page.first(&["citation_lastpage"]),
        )
        .or_else(|| page.first(&["citation_pages"]))
        .or(serial.pages),
        doi,
        // Metadata URLs are not a redirect mechanism. Keep the URL the caller verified.
        url: url.clone(),
    })
}

impl Metadata {
    pub(crate) fn doi(&self) -> Option<&str> {
        self.doi.as_deref()
    }

    pub(crate) fn to_bibtex(&self) -> String {
        let kind = if self.journal.is_some() {
            "article"
        } else {
            "online"
        };
        let mut entry = format!(
            "@{kind}{{{},\n",
            citation_key(&self.title, self.url.as_str())
        );
        let mut field = |name, value: &str| writeln!(entry, "  {name} = {{{value}}},").unwrap();
        field("title", &escape_text(&self.title));
        if !self.authors.is_empty() {
            let authors: Vec<_> = self.authors.iter().map(Author::to_bibtex).collect();
            field("author", &authors.join(" and "));
        }
        if let Some(date) = &self.published {
            field("year", &date[..4]);
            if kind == "online" && date.len() > 4 {
                field("date", date);
            }
        }
        if let Some(journal) = &self.journal {
            field("journal", &escape_text(journal));
            for (name, value) in [
                ("volume", &self.volume),
                ("number", &self.issue),
                ("pages", &self.pages),
            ] {
                if let Some(value) = value {
                    field(name, &escape_text(value));
                }
            }
        } else if let Some(site) = &self.site {
            field("organization", &escape_text(site));
        }
        if let Some(doi) = self.doi() {
            field("doi", doi);
        }
        // Protect BibTeX delimiters without LaTeX-escaping a verbatim field.
        let url = self
            .url
            .as_str()
            .replace('{', "%7B")
            .replace('}', "%7D")
            .replace('\\', "%5C");
        field("url", &url);
        entry.push_str("}\n");
        entry
    }
}

#[derive(Default)]
struct Page {
    meta: HashMap<String, Vec<String>>,
    title: Option<String>,
    json_ld: Vec<Value>,
    capture: Option<(Capture, String)>,
    inert: Vec<&'static str>,
}

#[derive(Clone, Copy)]
enum Capture {
    Title,
    JsonLd,
}

impl Page {
    fn values<'a>(&'a self, keys: &'a [&str]) -> impl Iterator<Item = &'a str> {
        keys.iter()
            .filter_map(|&key| self.meta.get(key))
            .flatten()
            .map(String::as_str)
    }

    fn first(&self, keys: &[&str]) -> Option<String> {
        self.values(keys).find_map(clean_text)
    }

    fn authors(&self, keys: &[&str]) -> Vec<Author> {
        keys.iter()
            .map(|&key| {
                self.values(&[key])
                    .filter_map(author_name)
                    .map(Author::Name)
                    .collect::<Vec<_>>()
            })
            .find(|authors| !authors.is_empty())
            .unwrap_or_default()
    }
}

impl TokenSink for Page {
    type Handle = ();

    fn process_token(&mut self, token: Token, _: u64) -> TokenSinkResult<()> {
        use TokenSinkResult::{Continue, Plaintext, RawData};
        match token {
            Token::TagToken(tag) if tag.kind == TagKind::StartTag => {
                let active = self.inert.is_empty();
                // The tokenizer does not switch text modes on its own. Without these,
                // apparent tags in script, style or textarea text become metadata.
                match tag.name.as_ref() {
                    "template" => self.inert.push("template"),
                    "svg" if !tag.self_closing => self.inert.push("svg"),
                    "math" if !tag.self_closing => self.inert.push("math"),
                    "title" if active || !tag.self_closing => {
                        if active && self.title.is_none() {
                            self.capture = Some((Capture::Title, String::new()));
                        }
                        return RawData(Rcdata);
                    }
                    "textarea" if active || !tag.self_closing => return RawData(Rcdata),
                    "script" => {
                        if active
                            && attr(&tag, "src").is_none()
                            && attr(&tag, "type").is_some_and(|value| {
                                value
                                    .split(';')
                                    .next()
                                    .unwrap_or_default()
                                    .trim()
                                    .eq_ignore_ascii_case("application/ld+json")
                            })
                        {
                            self.capture = Some((Capture::JsonLd, String::new()));
                        }
                        if active || !tag.self_closing {
                            return RawData(ScriptData);
                        }
                    }
                    "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" => {
                        if active || !tag.self_closing {
                            return RawData(Rawtext);
                        }
                    }
                    "plaintext" if active => return Plaintext,
                    "meta" if active => {
                        if let Some(content) = attr(&tag, "content") {
                            let mut keys = ["name", "property"]
                                .into_iter()
                                .filter_map(|name| attr(&tag, name).and_then(meta_key));
                            if let Some(key) = keys.next() {
                                if let Some(other) = keys.next().filter(|other| other != &key) {
                                    self.meta.entry(other).or_default().push(content.to_owned());
                                }
                                self.meta.entry(key).or_default().push(content.to_owned());
                            }
                        }
                    }
                    _ => {}
                }
            }
            Token::TagToken(tag) => match tag.name.as_ref() {
                "title" => {
                    if let Some((Capture::Title, title)) = self.capture.take() {
                        self.title = clean_text(&title);
                    }
                }
                "script" => {
                    if let Some((Capture::JsonLd, source)) = self.capture.take()
                        && let Ok(value) = serde_json::from_str(&source)
                    {
                        self.json_ld.push(value);
                    }
                }
                name if self.inert.last() == Some(&name) => {
                    self.inert.pop();
                }
                _ => {}
            },
            Token::CharacterTokens(text) => {
                if let Some((_, source)) = &mut self.capture {
                    source.push_str(&text);
                }
            }
            _ => {}
        }
        Continue
    }
}

fn attr<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|attr| attr.name.local.as_ref() == name)
        .map(|attr| &*attr.value)
}

fn meta_key(value: &str) -> Option<String> {
    let mut key = value.trim().to_ascii_lowercase();
    if let Some((prefix, _)) = key.split_once(':')
        && matches!(prefix, "dc" | "dcterms" | "prism" | "bibo")
    {
        let colon = prefix.len();
        key.replace_range(colon..colon + 1, ".");
    }
    (key == "doi"
        || matches!(key.as_str(), "prism.doi" | "bibo.doi")
        || ["citation_", "dc.", "dcterms.", "og:", "article:"]
            .iter()
            .any(|prefix| key.starts_with(prefix)))
    .then_some(key)
}

fn clean_text(value: &str) -> Option<String> {
    let words = value.split(|ch: char| ch.is_whitespace() || ch.is_control() || ch == '\u{feff}');
    let mut text = String::new();
    for word in words.filter(|word| !word.is_empty()) {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word);
    }
    (!text.is_empty()).then_some(text)
}

fn json_text(value: &Value) -> Option<String> {
    clean_text(value.as_str()?)
}

fn entity_name(value: &Value) -> Option<String> {
    json_text(value).or_else(|| json_text(&value["name"]))
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(value))
        .iter()
}

fn schema_nodes<'a>(value: &'a Value, nodes: &mut Vec<&'a Value>) {
    if let Some(values) = value.as_array() {
        for value in values {
            schema_nodes(value, nodes);
        }
    } else if value.is_object() {
        nodes.push(value);
        schema_nodes(&value["@graph"], nodes);
        if has_type(value, "WebPage") {
            schema_nodes(&value["mainEntity"], nodes);
        }
    }
}

fn schema_type(value: &Value) -> Option<&str> {
    let value = value.as_str()?;
    Some(
        value
            .strip_prefix("https://schema.org/")
            .or_else(|| value.strip_prefix("http://schema.org/"))
            .or_else(|| value.strip_prefix("schema:"))
            .unwrap_or(value),
    )
}

fn has_type(value: &Value, kind: &str) -> bool {
    items(&value["@type"])
        .filter_map(schema_type)
        .any(|value| value == kind)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum WorkKind {
    Page,
    Article,
    News,
    Scholarly,
}

fn work_kind(value: &Value) -> Option<WorkKind> {
    items(&value["@type"])
        .filter_map(schema_type)
        .filter_map(|kind| {
            Some(match kind {
                "WebPage" => WorkKind::Page,
                "Article" | "BlogPosting" | "TechArticle" => WorkKind::Article,
                "NewsArticle"
                | "AnalysisNewsArticle"
                | "AskPublicNewsArticle"
                | "BackgroundNewsArticle"
                | "OpinionNewsArticle"
                | "ReportageNewsArticle"
                | "ReviewNewsArticle" => WorkKind::News,
                "ScholarlyArticle" => WorkKind::Scholarly,
                _ => return None,
            })
        })
        .max()
}

fn select_work<'a>(nodes: &[&'a Value], url: &Url) -> Option<&'a Value> {
    // Compare declared locations only to choose a work, never to change the URL we cite.
    let mut verified = url.clone();
    verified.set_fragment(None);
    let mut best = None;
    for &node in nodes {
        let Some(kind) = work_kind(node) else {
            continue;
        };
        let mut located = false;
        let mut matches_page = false;
        for (field, strong) in [("url", true), ("mainEntityOfPage", true), ("@id", false)] {
            for value in items(&node[field]) {
                let Some(link) = value
                    .as_str()
                    .or_else(|| value["@id"].as_str())
                    .or_else(|| value["url"].as_str())
                else {
                    continue;
                };
                if link.trim().is_empty() {
                    continue;
                }
                let Ok(mut declared) = verified.join(link) else {
                    continue;
                };
                if !matches!(declared.scheme(), "http" | "https") {
                    continue;
                }
                declared.set_fragment(None);
                located |= strong;
                matches_page |= declared == verified
                    || (declared.query().is_none()
                        && declared.origin() == verified.origin()
                        && declared.path() == verified.path());
            }
        }
        if located && !matches_page {
            continue;
        }
        let score = (kind != WorkKind::Page, matches_page, kind);
        if best.is_none_or(|(previous, _)| score > previous) {
            best = Some((score, node));
        }
    }
    best.map(|(_, node)| node)
}

fn resolve_node<'a>(value: &'a Value, lookup: &impl Fn(&str) -> Option<&'a Value>) -> &'a Value {
    if let Some(object) = value.as_object()
        && object.len() == 1
        && let Some(id) = value["@id"].as_str()
        && let Some(node) = lookup(id)
    {
        return node;
    }
    value
}

fn identifier_doi(value: &Value) -> Option<String> {
    let identifier = if let Some(text) = value.as_str() {
        text
    } else {
        if let Some(property) = value.get("propertyID") {
            let property = property.as_str()?.trim();
            if !["doi", "https://doi.org", "https://doi.org/"]
                .iter()
                .any(|id| property.eq_ignore_ascii_case(id))
            {
                return None;
            }
        }
        value["value"].as_str().or_else(|| value["@id"].as_str())?
    };
    crate::doi::normalize(identifier).ok()
}

fn author_name(value: &str) -> Option<String> {
    let name = clean_text(value)?;
    // OpenGraph article:author is usually a profile URL, not a byline.
    (!name.starts_with('#') && !name.contains('/') && Url::parse(&name).is_err()).then_some(name)
}

fn schema_author(value: &Value) -> Option<Author> {
    if has_type(value, "Organization") || has_type(value, "NewsMediaOrganization") {
        return Some(Author::Organization(author_name(value["name"].as_str()?)?));
    }
    if let (Some(family), Some(given)) = (
        json_text(&value["familyName"]),
        json_text(&value["givenName"]),
    ) {
        return Some(Author::Person { family, given });
    }
    let name = value
        .as_str()
        .or_else(|| value["name"].as_str())
        .or_else(|| value["familyName"].as_str())
        .or_else(|| value["givenName"].as_str())?;
    Some(Author::Name(author_name(name)?))
}

impl Author {
    fn to_bibtex(&self) -> String {
        fn part(name: &str, protect_comma: bool) -> String {
            let escaped = escape_text(name);
            if (protect_comma && name.contains(','))
                || name.split(' ').any(|word| word.eq_ignore_ascii_case("and"))
            {
                format!("{{{escaped}}}")
            } else {
                escaped
            }
        }
        match self {
            Self::Name(name) => part(name, false),
            Self::Person { family, given } => {
                format!("{}, {}", part(family, true), part(given, true))
            }
            Self::Organization(name) => format!("{{{}}}", escape_text(name)),
        }
    }
}

#[derive(Default)]
struct Serial {
    journal: Option<String>,
    volume: Option<String>,
    issue: Option<String>,
    pages: Option<String>,
}

fn serial_metadata<'a>(work: &'a Value, resolve: &impl Fn(&'a Value) -> &'a Value) -> Serial {
    let mut serial = Serial {
        pages: page_range(scalar(&work["pageStart"]), scalar(&work["pageEnd"]))
            .or_else(|| json_text(&work["pagination"])),
        ..Serial::default()
    };
    let mut part = work;
    // A work can be part of an issue, a volume, and finally a periodical.
    // Bound the walk because local @id references can form cycles.
    for _ in 0..4 {
        if has_type(part, "Periodical") {
            serial.journal = json_text(&part["name"]);
            break;
        }
        serial.volume = serial.volume.or_else(|| scalar(&part["volumeNumber"]));
        serial.issue = serial.issue.or_else(|| scalar(&part["issueNumber"]));
        let Some(parent) = items(&part["isPartOf"]).map(resolve).find(|parent| {
            ["PublicationIssue", "PublicationVolume", "Periodical"]
                .iter()
                .any(|kind| has_type(parent, kind))
        }) else {
            break;
        };
        part = parent;
    }
    serial
}

fn scalar(value: &Value) -> Option<String> {
    json_text(value).or_else(|| value.as_u64().map(|number| number.to_string()))
}

fn page_range(first: Option<String>, last: Option<String>) -> Option<String> {
    let first = first?;
    Some(match last {
        Some(last) if last != first => format!("{first}--{last}"),
        _ => first,
    })
}

fn publication_date(value: &str) -> Option<String> {
    let value = value.trim();
    let parse = |digits: &str| {
        digits
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| digits.parse::<u16>().ok())
            .flatten()
    };
    let year = parse(value.get(..4)?)?;
    if year == 0 {
        return None;
    }
    if value.len() == 4 {
        return Some(value.to_owned());
    }
    let sep = value.as_bytes()[4];
    if !matches!(sep, b'-' | b'/') {
        return None;
    }
    let month = parse(value.get(5..7)?)?;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        _ => return None,
    };
    if value.len() == 7 {
        return Some(format!("{year:04}-{month:02}"));
    }
    if value.as_bytes()[7] != sep {
        return None;
    }
    let day = parse(value.get(8..10)?)?;
    if !(1..=days).contains(&day) {
        return None;
    }
    if value.len() > 10 {
        // Keep the published calendar day, not the timestamp or a timezone conversion.
        let time = value.get(10..)?.strip_prefix(['T', 't', ' '])?;
        let hour = parse(time.get(..2)?)?;
        let minute = parse(time.get(3..5)?)?;
        if hour > 23 || minute > 59 || time.as_bytes()[2] != b':' {
            return None;
        }
    }
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

fn citation_key(title: &str, url: &str) -> String {
    let label: String = title
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .take(24)
        .map(|byte| char::from(byte.to_ascii_lowercase()))
        .collect();
    // FNV-1a is stable across runs and platforms, unlike an unspecified hasher.
    let hash = url.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    if label.is_empty() {
        format!("web-{hash:016x}")
    } else {
        format!("web-{label}-{hash:016x}")
    }
}

fn escape_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        escaped.push_str(match ch {
            '\\' => r"\textbackslash{}",
            '{' => r"\textbraceleft{}",
            '}' => r"\textbraceright{}",
            '~' => r"\textasciitilde{}",
            '^' => r"\textasciicircum{}",
            '<' => r"\textless{}",
            '>' => r"\textgreater{}",
            '#' => r"\#",
            '$' => r"\$",
            '%' => r"\%",
            '&' => r"\&",
            '_' => r"\_",
            _ => {
                escaped.push(ch);
                continue;
            }
        });
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(html: &str, url: &str) -> Metadata {
        extract(html, &Url::parse(url).unwrap()).unwrap()
    }

    fn assert_field(bib: &str, field: &str, value: &str) {
        assert!(
            bib.contains(&format!("\n  {field} = {{{value}}},\n")),
            "{bib}"
        );
    }

    #[test]
    fn highwire_journal_metadata_overrides_other_sources() {
        let metadata = at(
            r#"
            <title>HTML fallback</title>
            <META CONTENT=' Costs &amp; {Benefits} 50% ' NAME=CITATION_TITLE>
            <meta name=citation_author content="García, Ana">
            <meta name=citation_author content="Li Wei">
            <meta name=citation_publication_date content=2024/02/29>
            <meta name=citation_online_date content=2023/12/15>
            <meta name=citation_journal_title content="Journal of A &amp; B">
            <meta name=citation_volume content=8>
            <meta name=citation_issue content=2>
            <meta name=citation_firstpage content=S12>
            <meta name=citation_lastpage content=S15>
            <meta name=citation_doi content="not a DOI">
            <meta name=citation_doi content="https://doi.org/10.1234/AB_%2B%23%25">
            <meta name=DC.Title content="Dublin Core fallback">
            <meta name=DC.Creator content="Not an additional author">
            <meta property=og:title content="OG fallback">
        "#,
            "https://research.example/item?q=one&raw={text}#section",
        );
        assert_eq!(metadata.doi(), Some("10.1234/ab_+#%"));
        let bib = metadata.to_bibtex();
        let entries = crate::bibtex::parse(&bib).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, "article");
        assert_eq!(
            entries[0].title,
            r"Costs \& \textbraceleft{}Benefits\textbraceright{} 50\%"
        );
        assert_eq!(entries[0].author, "García, Ana and Li Wei");
        assert_eq!(entries[0].year, "2024");
        for (field, value) in [
            ("journal", r"Journal of A \& B"),
            ("volume", "8"),
            ("number", "2"),
            ("pages", "S12--S15"),
            (
                "url",
                "https://research.example/item?q=one&raw=%7Btext%7D#section",
            ),
            ("doi", "10.1234/ab_+#%"),
        ] {
            assert_field(&bib, field, value);
        }
    }

    #[test]
    fn json_ld_news_uses_the_matching_typed_graph_node() {
        let bib = at(r##"
            <script type="application/ld+json">invalid json</script>
            <script type="APPLICATION/LD+JSON; charset=utf-8">
              {"@context":"https://schema.org", "@graph":[
                {"@type":"NewsArticle", "url":"/other", "headline":"Unrelated"},
                {"@type":"WebPage", "@id":"#webpage", "name":"Page name", "mainEntity":{"@id":"#article"}},
                {"@type":["Article", "https://schema.org/NewsArticle"], "@id":"#article",
                 "mainEntityOfPage":{"@id":"/story#webpage"},
                 "headline":"A finding & a follow-up",
                 "author":[{"@type":"Person", "givenName":"Ana", "familyName":"García"},
                            {"@type":"Organization", "name":"Science and Research, Inc."}],
                 "publisher":{"@id":"#publisher"},
                 "datePublished":"2024-12-10T23:15:00-05:00", "dateModified":"2025-01-08",
                 "isPartOf":{"@type":"Periodical", "name":"Not a scholarly journal"}},
                {"@id":"#publisher", "@type":"NewsMediaOrganization", "name":"The Daily"}
              ]}
            </script>
            <meta property=og:title content="OG fallback">
            <meta property=article:published_time content=2023-01-01>
        "##, "https://news.example/story?tracking=1").to_bibtex();
        assert!(bib.starts_with("@online{"));
        for (field, value) in [
            ("title", r"A finding \& a follow-up"),
            ("author", "García, Ana and {Science and Research, Inc.}"),
            ("organization", "The Daily"),
            ("date", "2024-12-10"),
            ("year", "2024"),
        ] {
            assert_field(&bib, field, value);
        }
    }

    #[test]
    fn dublin_core_and_typed_scholarly_serial_fields() {
        let metadata = at(
            r#"
            <meta name=dc.title content="Repository record">
            <meta property=dcterms:issued content="2022-10">
            <meta name=DC.creator content="Tariq Vale">
            <meta name=DC.identifier content="https://repository.example/handle/item">
            <script type=application/ld+json>
              [{"@type":"ScholarlyArticle", "headline":"Schema headline", "datePublished":"2023-02-01",
                "identifier":[{"propertyID":"ISBN","value":"10.1234/wrong"},
                              {"@type":"PropertyValue","propertyID":"DOI","value":"10.1234/RIGHT"}],
                "pageStart":20, "pageEnd":25,
                "isPartOf":{"@type":"PublicationIssue", "issueNumber":3,
                  "isPartOf":{"@type":"PublicationVolume", "volumeNumber":"5",
                    "isPartOf":{"@type":"Periodical", "name":"Research Quarterly"}}}}]
            </script>
        "#,
            "https://repository.example/handle/item",
        );
        assert_eq!(metadata.doi(), Some("10.1234/right"));
        let bib = metadata.to_bibtex();
        assert!(bib.starts_with("@article{"));
        for (field, value) in [
            ("title", "Repository record"),
            ("author", "Tariq Vale"),
            ("year", "2022"),
            ("journal", "Research Quarterly"),
            ("volume", "5"),
            ("number", "3"),
            ("pages", "20--25"),
        ] {
            assert_field(&bib, field, value);
        }
    }

    #[test]
    fn open_graph_and_html_title_fallbacks() {
        let html = "<title>  Plain &lt;Title&gt;\n Second Line </title>";
        let url = "https://example.org/item";
        let bib = at(
            &format!(
                r#"{html}
            <meta name=og:title content=" ">
            <meta property=og:title content="Better &quot;title&quot;">
            <meta name=og:site_name content="Site &amp; Co.">
            <meta property=article:author content="Jamie Lee">
            <meta property=article:published_time content=2021-12-13>
        "#
            ),
            url,
        )
        .to_bibtex();
        assert_field(&bib, "title", "Better \"title\"");
        assert_field(&bib, "organization", r"Site \& Co.");
        assert_field(&bib, "author", "Jamie Lee");
        assert_field(&bib, "date", "2021-12-13");
        assert_field(
            &at(html, url).to_bibtex(),
            "title",
            r"Plain \textless{}Title\textgreater{} Second Line",
        );
    }

    #[test]
    fn misleading_metadata_does_not_make_up_fields_or_replace_the_url() {
        let html = r#"
            <!-- <meta name=citation_title content="Comment"> -->
            <script>const text = '<meta name=citation_title content="JavaScript">';</script>
            <style>p { content: '<meta name=citation_author content="CSS">'; }</style>
            <template><meta name=citation_author content="Template"></template>
            <svg><title>Icon title</title><title/></svg>
            <textarea><meta name=citation_author content="Textarea"></textarea>
            <link rel=canonical href="https://other.example/replace">
            <meta property=og:url content="https://other.example/replace">
            <meta property=article:author content="https://example.org/profiles/alex">
            <meta property=article:author content="profiles/alex">
            <meta property=article:modified_time content=2025-03-01>
            <meta name=DC.date content=2022-01-01>
            <meta name=DC.identifier content="https://example.org/papers/10.1234/not-a-doi-url">
            <meta name=citation_date content=2023-02-29>
            <script type=application/ld+json>
              [{"@type":"Organization", "name":"Wrong title", "datePublished":"2019-01-01"},
               {"@type":"Article", "url":"/unrelated", "headline":"Other story"},
               {"@type":"WebPage", "dateModified":"2026-03-01", "dateCreated":"2018-03-01"}]
            </script>
            <title>Real title</title>
        "#;
        let url = "https://example.org/alex/2020/08/slug";
        let metadata = at(html, url);
        let bib = metadata.to_bibtex();
        assert_eq!(metadata.doi(), None);
        assert_field(&bib, "title", "Real title");
        assert_field(&bib, "url", url);
        for absent in ["author", "organization", "date", "year", "journal", "doi"] {
            assert!(!bib.contains(&format!("\n  {absent} =")), "{bib}");
        }
        assert_eq!(bib, at(html, url).to_bibtex());
        let key = crate::bibtex::parse(&bib).unwrap().remove(0).key;
        let other = at(html, "https://example.org/a-different-page").to_bibtex();
        assert_ne!(key, crate::bibtex::parse(&other).unwrap().remove(0).key);
        assert!(
            key.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        );
    }

    #[test]
    fn schema_webpage_uses_the_named_website_and_explicit_identifier() {
        let metadata = at(
            r#"
            <script type=application/ld+json>
              {"@type":"WebPage", "name":"Page name",
               "isPartOf":{"@type":"WebSite", "name":"Website name"},
               "author":"Robin Doe", "identifier":"https://doi.org/10.1234/EXAMPLE"}
            </script>
            <meta property=og:title content="Other title">
        "#,
            "https://example.org/page",
        );
        assert_eq!(metadata.doi(), Some("10.1234/example"));
        let bib = metadata.to_bibtex();
        assert!(bib.starts_with("@online{"));
        assert_field(&bib, "title", "Page name");
        assert_field(&bib, "organization", "Website name");
        assert_field(&bib, "author", "Robin Doe");
    }

    #[test]
    fn blank_title_is_an_actionable_error() {
        let url = Url::parse("https://example.org/no-title").unwrap();
        let error = extract(
            "<meta name=citation_title content=' &#160; '><title> \n </title>",
            &url,
        )
        .unwrap_err();
        assert!(error.contains("title"));
        assert!(error.contains("manually"));
    }
}
