use serde_json::Value;
use std::fmt::Write as _;
use std::io::Read;
use std::process::{Command, Stdio};

const MAX_DOI_BYTES: usize = 2_048;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const INVALID_DOI: &str = "Enter a DOI such as 10.1234/example or a doi.org link.";

pub(crate) fn normalize(input: &str) -> Result<String, String> {
    let input = input.trim();
    let decoded;
    let doi = if let Some((scheme, rest)) = input.split_once("://")
        && !scheme.contains('/')
    {
        let (host, path) = rest.split_once('/').ok_or(INVALID_DOI)?;
        if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            || !(host.eq_ignore_ascii_case("doi.org") || host.eq_ignore_ascii_case("dx.doi.org"))
        {
            return Err(INVALID_DOI.into());
        }
        let (path, _) = path.split_once(['?', '#']).unwrap_or((path, ""));
        decoded = decode_path(path)?;
        decoded.as_str()
    } else if let Some((prefix, rest)) = input.split_once(':')
        && prefix.eq_ignore_ascii_case("doi")
    {
        rest.trim_start()
    } else {
        input
    };

    let (prefix, suffix) = doi.split_once('/').ok_or(INVALID_DOI)?;
    let valid_prefix = prefix.strip_prefix("10.").is_some_and(|registrant| {
        registrant
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    });
    // Keep the DOI verbatim in BibTeX; braces and backslashes cannot be safely
    // round-tripped there as ordinary DOI characters.
    if doi.len() > MAX_DOI_BYTES
        || !valid_prefix
        || suffix.is_empty()
        || suffix
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '{' | '}' | '\\'))
    {
        return Err(INVALID_DOI.into());
    }
    Ok(doi.to_ascii_lowercase())
}

fn decode_path(path: &str) -> Result<String, String> {
    if path.len() > MAX_DOI_BYTES * 3 {
        return Err(INVALID_DOI.into());
    }
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hex = |byte: u8| char::from(byte).to_digit(16).map(|digit| digit as u8);
            let high = bytes.next().and_then(hex).ok_or(INVALID_DOI)?;
            let low = bytes.next().and_then(hex).ok_or(INVALID_DOI)?;
            decoded.push(high * 16 + low);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).map_err(|_| INVALID_DOI.into())
}

fn crossref_url(doi: &str) -> String {
    let mut url = String::from("https://api.crossref.org/works/");
    for byte in doi.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            url.push(char::from(byte));
        } else {
            write!(url, "%{byte:02X}").unwrap();
        }
    }
    url
}

pub(crate) fn lookup(input: &str) -> Result<String, String> {
    let doi = normalize(input)?;
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "--disable", // Must precede all other options to ignore .curlrc.
            "--proto",
            "=https",
            "--globoff",
            "--max-redirs",
            "0",
            "--connect-timeout",
            "5",
            "--max-time",
            "12",
            "--silent",
            "--fail",
            "--user-agent",
            "Lustrine",
            "--header",
            "Accept: application/json",
            "--max-filesize",
        ])
        .arg(MAX_RESPONSE_BYTES.to_string())
        .arg("--url")
        .arg(crossref_url(&doi))
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Could not start /usr/bin/curl for DOI lookup: {error}"))?;

    let response = read_response(child.stdout.take().expect("curl stdout was piped"));
    if response.is_err() {
        let _ = child.kill();
    }
    let status = child.wait();
    let response = response?;
    let status = status.map_err(|error| format!("Could not wait for DOI lookup: {error}"))?;
    if !status.success() {
        return Err(match status.code() {
            Some(22) => "Crossref could not provide metadata for this DOI.",
            Some(28) => "The Crossref DOI lookup timed out.",
            Some(63) => "The Crossref DOI response is too large.",
            _ => "Could not reach Crossref over HTTPS.",
        }
        .into());
    }
    to_bibtex(&doi, &response)
}

fn read_response(reader: impl Read) -> Result<Vec<u8>, String> {
    // Older curl versions only enforce --max-filesize when the size is known.
    let mut response = Vec::new();
    reader
        .take((MAX_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut response)
        .map_err(|error| format!("Could not read the Crossref DOI response: {error}"))?;
    if response.len() > MAX_RESPONSE_BYTES {
        return Err("The Crossref DOI response is too large.".into());
    }
    Ok(response)
}

fn to_bibtex(doi: &str, response: &[u8]) -> Result<String, String> {
    let data: Value =
        serde_json::from_slice(response).map_err(|_| "Crossref returned invalid DOI metadata.")?;
    let work = &data["message"];
    if data["status"].as_str() != Some("ok") || data["message-type"].as_str() != Some("work") {
        return Err("Crossref did not return a work record for this DOI.".into());
    }
    if work["DOI"]
        .as_str()
        .and_then(|doi| normalize(doi).ok())
        .as_deref()
        != Some(doi)
    {
        return Err("Crossref returned metadata for a different or missing DOI.".into());
    }

    let (kind, container, publisher) = match work["type"].as_str() {
        Some("journal-article") => ("article", "journal", "publisher"),
        Some("proceedings-article") => ("inproceedings", "booktitle", "publisher"),
        Some("book-chapter" | "book-part" | "book-section" | "book-track" | "reference-entry") => {
            ("incollection", "booktitle", "publisher")
        }
        Some("book" | "monograph" | "edited-book" | "reference-book") => {
            ("book", "series", "publisher")
        }
        Some("proceedings") => ("proceedings", "series", "publisher"),
        Some("report") => ("techreport", "series", "institution"),
        _ => ("misc", "howpublished", "publisher"),
    };

    let mut entry = format!("@{kind}{{doi:");
    // A reversible encoding avoids collisions after punctuation is made key-safe.
    for byte in doi.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-') {
            entry.push(char::from(byte));
        } else {
            write!(entry, "_{byte:02x}").unwrap();
        }
    }
    entry.push_str(",\n");

    let mut field = |name, value: &str| {
        writeln!(entry, "  {name} = {{{value}}},").unwrap();
    };
    if let Some(title) = first_text(&work["title"]) {
        field("title", &escape_text(&title));
    }
    for name in ["author", "editor"] {
        if let Some(people) = work[name].as_array() {
            let people: Vec<_> = people.iter().filter_map(person_name).collect();
            if !people.is_empty() {
                field(name, &people.join(" and "));
            }
        }
    }
    if let Some(year) = ["issued", "published", "published-print", "published-online"]
        .iter()
        .filter_map(|date| work[date]["date-parts"][0][0].as_u64())
        .find(|year| (1..=9999).contains(year))
    {
        field("year", &year.to_string());
    }
    if let Some(name) = first_text(&work["container-title"]) {
        field(container, &escape_text(&name));
    }
    for (source, name) in [
        ("volume", "volume"),
        ("issue", "number"),
        ("page", "pages"),
        ("article-number", "eid"),
        ("publisher", publisher),
    ] {
        if let Some(value) = text(&work[source]) {
            field(name, &escape_text(&value));
        }
    }
    field("doi", doi);
    entry.push_str("}\n");
    Ok(entry)
}

fn text(value: &Value) -> Option<String> {
    let text = value
        .as_str()?
        .split(|ch: char| ch.is_whitespace() || ch.is_control())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!text.is_empty()).then_some(text)
}

fn first_text(value: &Value) -> Option<String> {
    value.as_array()?.iter().find_map(text)
}

fn person_name(person: &Value) -> Option<String> {
    let part = |value: String| {
        let escaped = escape_text(&value);
        if value.contains(',') || value.split(' ').any(|word| word == "and") {
            format!("{{{escaped}}}")
        } else {
            escaped
        }
    };
    match (text(&person["family"]), text(&person["given"])) {
        (Some(family), Some(given)) => Some(format!("{}, {}", part(family), part(given))),
        (Some(name), None) | (None, Some(name)) => Some(part(name)),
        (None, None) => Some(format!("{{{}}}", escape_text(&text(&person["name"])?))),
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
    #[test]
    #[ignore = "contacts the Crossref API with a public example DOI"]
    fn real_crossref_lookup() {
        let source = super::lookup("10.1038/nature14539").unwrap();
        let entries = crate::bibtex::parse(&source).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].doi, "10.1038/nature14539");
        assert!(entries[0].title.to_lowercase().contains("deep learning"));
    }
    use super::*;

    #[test]
    fn normalizes_bare_and_resolver_dois_without_changing_unicode_case() {
        for input in [
            " 10.1234.1/AB/É+CD#7 ",
            "DOI: 10.1234.1/ab/É+cd#7",
            "HTTPS://DOI.ORG/10.1234.1%2FAB/%C3%89+CD%237?tracking=id#section",
            "http://DX.DOI.ORG/10.1234.1/AB/É%2BCD%237",
        ] {
            assert_eq!(normalize(input).unwrap(), "10.1234.1/ab/É+cd#7");
        }
        assert_eq!(normalize("10.1234/A%2FB").unwrap(), "10.1234/a%2fb");
        assert_eq!(
            normalize("https://doi.org/10.1234/A%252FB").unwrap(),
            "10.1234/a%2fb"
        );
    }

    #[test]
    fn rejects_invalid_dois_and_unrecognized_urls() {
        for input in [
            "",
            "10.1234/",
            "10./suffix",
            "10.1234../suffix",
            "11.1234/abc",
            "10.1234/a b",
            "10.1234/a{b",
            "https://doi.org/10.1234/a%0Ab",
            "https://doi.org/10.1234/a%zz",
            "https://doi.org/10.1234/a%ff",
            "https://doi.org.example.com/10.1234/a",
            "https://doi.org@other.org/10.1234/a",
            "file://doi.org/10.1234/a",
        ] {
            assert!(normalize(input).is_err(), "accepted {input:?}");
        }
    }

    #[test]
    fn rejects_invalid_lookup_input_before_running_curl() {
        assert_eq!(lookup("not a DOI").unwrap_err(), INVALID_DOI);
    }

    #[test]
    fn encodes_the_normalized_doi_as_one_crossref_path_segment() {
        let doi = normalize("https://doi.org/10.1234/%2E%2E/A_+%3F%23%25%5B%5D/É").unwrap();
        assert_eq!(
            crossref_url(&doi),
            "https://api.crossref.org/works/10.1234%2F..%2Fa_%2B%3F%23%25%5B%5D%2F%C3%89"
        );
    }

    #[test]
    fn caps_streamed_responses_without_a_length_header() {
        assert_eq!(
            read_response(std::io::repeat(b'x').take(MAX_RESPONSE_BYTES as u64))
                .unwrap()
                .len(),
            MAX_RESPONSE_BYTES
        );
        assert!(read_response(std::io::repeat(b'x')).is_err());
    }

    #[test]
    fn maps_crossref_metadata_to_one_escaped_entry() {
        let entry = to_bibtex(
            "10.1234/a_b",
            br#"{
                "status": "ok", "message-type": "work",
                "message": {
                    "DOI": "10.1234/A_B", "type": "journal-article",
                    "title": ["", "Cost & {Benefits}\n50% of $5_000 #1 \\LaTeX ^~ \"quoted\""],
                    "author": [
                        {"given": "Ana", "family": "Garc\u00eda"},
                        {"name": "Science and Research, Inc."},
                        {}
                    ],
                    "container-title": ["Example & Science"],
                    "published-print": {"date-parts": [[2022, 4]]},
                    "volume": "4", "issue": "8", "page": "1-10", "publisher": "Press"
                }
            }"#,
        )
        .unwrap();
        let entries = crate::bibtex::parse(&entry).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].range, 0..entry.trim_end().len());
        assert_eq!(entries[0].kind, "article");
        assert_eq!(entries[0].key, "doi:10.1234_2fa_5fb");
        assert_eq!(entries[0].year, "2022");
        assert_eq!(
            entries[0].author,
            "García, Ana and {Science and Research, Inc.}"
        );
        assert_eq!(
            entries[0].title,
            r#"Cost \& \textbraceleft{}Benefits\textbraceright{} 50\% of \$5\_000 \#1 \textbackslash{}LaTeX \textasciicircum{}\textasciitilde{} "quoted""#
        );
        assert!(entry.contains(r"journal = {Example \& Science}"));
        for (field, value) in [
            ("volume", "4"),
            ("number", "8"),
            ("pages", "1-10"),
            ("publisher", "Press"),
            ("doi", "10.1234/a_b"),
        ] {
            assert!(entry.contains(&format!("{field} = {{{value}}}")));
        }
    }

    #[test]
    fn maps_other_types_and_rejects_nonmatching_records() {
        let response = br#"{"status":"ok","message-type":"work","message":{
            "DOI":"10.1234/other", "type":"book-chapter", "container-title":["Collected Works"]
        }}"#;
        let entry = to_bibtex("10.1234/other", response).unwrap();
        assert!(entry.starts_with("@incollection{"));
        assert!(entry.contains("booktitle = {Collected Works}"));
        assert!(!entry.contains("year ="));
        assert!(to_bibtex("10.1234/mismatch", response).is_err());
        assert!(to_bibtex("10.1234/other", b"not JSON").is_err());
        assert!(to_bibtex("10.1234/other", br#"{"status":"failed"}"#).is_err());
    }
}
