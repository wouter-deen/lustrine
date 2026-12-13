use serde_json::Value;
use std::fmt::Write as _;
use std::io::Read;
use std::process::{Command, Stdio};

const MAX_DOI_BYTES: usize = 2_048;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const HTTP_STATUS_BYTES: usize = 3;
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
    doi_url("https://api.crossref.org/works/", doi)
}

fn datacite_url(doi: &str) -> String {
    doi_url("https://api.datacite.org/dois/", doi)
}

fn doi_url(endpoint: &str, doi: &str) -> String {
    let mut url = String::from(endpoint);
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
    lookup_metadata(&normalize(input)?, fetch)
}

#[derive(Debug, PartialEq, Eq)]
enum RequestError {
    NotFound,
    Failed(String),
}

fn lookup_metadata(
    doi: &str,
    mut fetch: impl FnMut(&str, String) -> Result<Vec<u8>, RequestError>,
) -> Result<String, String> {
    match fetch("Crossref", crossref_url(doi)) {
        Ok(response) => to_bibtex(doi, &response),
        Err(RequestError::Failed(message)) => Err(message),
        Err(RequestError::NotFound) => match fetch("DataCite", datacite_url(doi)) {
            Ok(response) => datacite_to_bibtex(doi, &response),
            Err(RequestError::Failed(message)) => Err(message),
            Err(RequestError::NotFound) => {
                Err("Neither Crossref nor DataCite has metadata for this DOI.".into())
            }
        },
    }
}

fn fetch(provider: &str, url: String) -> Result<Vec<u8>, RequestError> {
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
            "--write-out",
            "%{http_code}",
            "--user-agent",
            "Lustrine",
            "--header",
            "Accept: application/json",
            "--max-filesize",
        ])
        .arg(MAX_RESPONSE_BYTES.to_string())
        .arg("--url")
        .arg(url)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            RequestError::Failed(format!(
                "Could not start /usr/bin/curl for {provider} DOI lookup: {error}"
            ))
        })?;

    let response = read_response(
        child.stdout.take().expect("curl stdout was piped"),
        MAX_RESPONSE_BYTES + HTTP_STATUS_BYTES,
    );
    if response.is_err() {
        let _ = child.kill();
    }
    let status = child.wait();
    let response = response
        .map_err(|message| RequestError::Failed(format!("{provider} DOI response {message}")))?;
    let status = status.map_err(|error| {
        RequestError::Failed(format!("Could not wait for {provider} DOI lookup: {error}"))
    })?;
    finish_response(provider, status.code(), response)
}

fn finish_response(
    provider: &str,
    exit_code: Option<i32>,
    mut response: Vec<u8>,
) -> Result<Vec<u8>, RequestError> {
    // Use curl's HTTP status rather than --fail, whose 404 exit code varies by build.
    let body_len = response.len().saturating_sub(HTTP_STATUS_BYTES);
    let http_status = &response[body_len..];
    let message = match exit_code {
        Some(0 | 22 | 56) if http_status == b"404" => return Err(RequestError::NotFound),
        Some(0) if matches!(http_status, [b'2', b'0'..=b'9', b'0'..=b'9']) => {
            response.truncate(body_len);
            return Ok(response);
        }
        Some(0 | 22) => format!("{provider} could not provide metadata for this DOI."),
        Some(28) => format!("The {provider} DOI lookup timed out."),
        Some(63) => format!("The {provider} DOI response is too large."),
        _ => format!("Could not reach {provider} over HTTPS."),
    };
    Err(RequestError::Failed(message))
}

fn read_response(reader: impl Read, limit: usize) -> Result<Vec<u8>, &'static str> {
    // Older curl versions only enforce --max-filesize when the size is known.
    let mut response = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut response)
        .map_err(|_| "could not be read.")?;
    if response.len() > limit {
        return Err("is too large.");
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
    if !matches_doi(&work["DOI"], doi) {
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

    let mut entry = entry_header(kind, doi);
    let mut field = |name, value: &str| {
        writeln!(entry, "  {name} = {{{value}}},").unwrap();
    };
    if let Some(title) = first_text(&work["title"]) {
        field("title", &escape_text(&title));
    }
    for name in ["author", "editor"] {
        if let Some(people) = work[name].as_array() {
            let people: Vec<_> = people
                .iter()
                .filter_map(|person| {
                    person_name(&person["family"], &person["given"], &person["name"])
                })
                .collect();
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

fn datacite_to_bibtex(doi: &str, response: &[u8]) -> Result<String, String> {
    let data: Value =
        serde_json::from_slice(response).map_err(|_| "DataCite returned invalid DOI metadata.")?;
    let work = &data["data"]["attributes"];
    if !matches_doi(&work["doi"], doi) {
        return Err("DataCite returned metadata for a different or missing DOI.".into());
    }

    let (kind, publisher_field) = match work["types"]["resourceTypeGeneral"].as_str() {
        Some("Dataset") => ("dataset", "publisher"),
        Some("Software") => ("software", "organization"),
        Some("JournalArticle") => ("article", "publisher"),
        Some("Book") => ("book", "publisher"),
        Some("BookChapter") => ("incollection", "publisher"),
        Some("ConferencePaper") => ("inproceedings", "publisher"),
        Some("ConferenceProceeding") => ("proceedings", "publisher"),
        Some("Dissertation") => ("thesis", "institution"),
        Some("Report") => ("techreport", "institution"),
        Some("Preprint") => ("unpublished", "howpublished"),
        _ => ("misc", "howpublished"),
    };

    let mut entry = entry_header(kind, doi);
    let mut field = |name, value: &str| {
        writeln!(entry, "  {name} = {{{value}}},").unwrap();
    };
    if let Some(titles) = work["titles"].as_array() {
        let title = titles
            .iter()
            .filter(|title| title["titleType"].is_null())
            .find_map(|title| text(&title["title"]))
            .or_else(|| titles.iter().find_map(|title| text(&title["title"])));
        if let Some(title) = title {
            field("title", &escape_text(&title));
        }
    }
    if let Some(creators) = work["creators"].as_array() {
        let creators: Vec<_> = creators
            .iter()
            .filter_map(|creator| {
                let name = &creator["name"];
                if creator["nameType"].as_str() == Some("Organizational") {
                    literal_name(name)
                } else {
                    person_name(&creator["familyName"], &creator["givenName"], name)
                }
            })
            .collect();
        if !creators.is_empty() {
            field("author", &creators.join(" and "));
        }
    }
    if let Some(year) = work["publicationYear"]
        .as_u64()
        .filter(|year| (1..=9999).contains(year))
    {
        field("year", &year.to_string());
    }
    // DataCite's publisher may be the repository, and may be a name or an object.
    let publisher = &work["publisher"];
    if let Some(name) = text(publisher).or_else(|| text(&publisher["name"])) {
        field(publisher_field, &escape_text(&name));
    }
    field("doi", doi);
    entry.push_str("}\n");
    Ok(entry)
}

fn matches_doi(value: &Value, doi: &str) -> bool {
    value
        .as_str()
        .and_then(|value| normalize(value).ok())
        .as_deref()
        == Some(doi)
}

fn entry_header(kind: &str, doi: &str) -> String {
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
    entry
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

fn person_name(family: &Value, given: &Value, name: &Value) -> Option<String> {
    let part = |value: String| {
        let escaped = escape_text(&value);
        if value.contains(',') || value.split(' ').any(|word| word == "and") {
            format!("{{{escaped}}}")
        } else {
            escaped
        }
    };
    match (text(family), text(given)) {
        (Some(family), Some(given)) => Some(format!("{}, {}", part(family), part(given))),
        (Some(name), None) | (None, Some(name)) => Some(part(name)),
        (None, None) => literal_name(name),
    }
}

fn literal_name(name: &Value) -> Option<String> {
    Some(format!("{{{}}}", escape_text(&text(name)?)))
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
    #[test]
    #[ignore = "contacts DOI registries with a public DataCite example DOI"]
    fn real_datacite_lookup() {
        let source = super::lookup("10.14454/qdd3-ps68").unwrap();
        let entries = crate::bibtex::parse(&source).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].doi, "10.14454/qdd3-ps68");
        assert!(entries[0].title.contains("DataCite Metadata Schema"));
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
    fn encodes_the_normalized_doi_as_one_datacite_path_segment() {
        let doi = normalize("https://doi.org/10.1234/%2E%2E/A_+%3F%23%25%5B%5D/É").unwrap();
        assert_eq!(
            datacite_url(&doi),
            "https://api.datacite.org/dois/10.1234%2F..%2Fa_%2B%3F%23%25%5B%5D%2F%C3%89"
        );
    }

    #[test]
    fn caps_streamed_responses_without_a_length_header() {
        let limit = MAX_RESPONSE_BYTES + HTTP_STATUS_BYTES;
        let stream = std::io::repeat(b'x')
            .take(MAX_RESPONSE_BYTES as u64)
            .chain(&b"200"[..]);
        let response = read_response(stream, limit).unwrap();
        assert_eq!(
            finish_response("Crossref", Some(0), response)
                .unwrap()
                .len(),
            MAX_RESPONSE_BYTES
        );
        assert!(read_response(std::io::repeat(b'x'), limit).is_err());
    }

    #[test]
    fn only_a_confirmed_http_404_is_not_found() {
        assert_eq!(
            finish_response("Crossref", Some(22), b"404".to_vec()),
            Err(RequestError::NotFound)
        );
        for (code, response) in [
            (22, "429"),
            (22, "503"),
            (28, "404"),
            (63, "200"),
            (0, "302"),
            (6, "000"),
        ] {
            assert!(matches!(
                finish_response("Crossref", Some(code), response.as_bytes().to_vec()),
                Err(RequestError::Failed(_))
            ));
        }
        assert_eq!(
            finish_response("Crossref", Some(0), b"{}\n200".to_vec()).unwrap(),
            b"{}\n"
        );
    }

    #[test]
    fn prefers_crossref_and_only_tries_datacite_on_a_miss() {
        let doi = "10.1234/example";
        let crossref = br#"{"status":"ok","message-type":"work","message":{
            "DOI":"10.1234/example","type":"journal-article"
        }}"#;
        let datacite = br#"{"data":{"attributes":{
            "doi":"10.1234/example","types":{"resourceTypeGeneral":"Software"}
        }}}"#;
        let entry = lookup_metadata(doi, |provider, _| {
            assert_eq!(provider, "Crossref");
            Ok(crossref.to_vec())
        })
        .unwrap();
        assert!(entry.starts_with("@article{"));

        let mut providers = Vec::new();
        let entry = lookup_metadata(doi, |provider, url| {
            providers.push(provider.to_owned());
            if provider == "Crossref" {
                assert_eq!(url, crossref_url(doi));
                Err(RequestError::NotFound)
            } else {
                assert_eq!(url, datacite_url(doi));
                Ok(datacite.to_vec())
            }
        })
        .unwrap();
        assert_eq!(providers, ["Crossref", "DataCite"]);
        assert!(entry.starts_with("@software{"));

        for failed in [
            Ok(b"invalid JSON".to_vec()),
            Err(RequestError::Failed("Network error".into())),
        ] {
            let mut failed = Some(failed);
            assert!(
                lookup_metadata(doi, |provider, _| {
                    assert_eq!(provider, "Crossref");
                    failed.take().unwrap()
                })
                .is_err()
            );
        }
        assert_eq!(
            lookup_metadata(doi, |_, _| Err(RequestError::NotFound)).unwrap_err(),
            "Neither Crossref nor DataCite has metadata for this DOI."
        );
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
    fn maps_datacite_dataset_metadata_to_one_escaped_entry() {
        let entry = datacite_to_bibtex(
            "10.1234/a_b",
            br#"{"data":{"id":"10.1234/a_b","type":"dois","attributes":{
                "doi":"10.1234/A_B",
                "titles":[
                    {"title":"Subtitle","titleType":"Subtitle"},
                    {"title":"  "},
                    {"title":"Data & {Results}\n50% of $5_000 #1 \\LaTeX"}
                ],
                "creators":[
                    {"givenName":"Ana","familyName":"Garc\u00eda"},
                    {"name":"Science and Research, Inc.","nameType":"Organizational"},
                    {"name":"Single Name"},
                    {},
                    null
                ],
                "publisher":{"name":"Example & Archive","publisherIdentifier":"https://ror.org/example"},
                "publicationYear":2024,
                "types":{"resourceTypeGeneral":"Dataset","bibtex":"misc"}
            }}}"#,
        ).unwrap();
        let entries = crate::bibtex::parse(&entry).unwrap();
        assert_eq!(entries.len(), 1);
        let parsed = &entries[0];
        assert_eq!(parsed.range, 0..entry.trim_end().len());
        assert_eq!(parsed.kind, "dataset");
        assert_eq!(parsed.key, "doi:10.1234_2fa_5fb");
        assert_eq!(parsed.doi, "10.1234/a_b");
        assert_eq!(parsed.year, "2024");
        assert_eq!(
            parsed.author,
            "García, Ana and {Science and Research, Inc.} and {Single Name}"
        );
        assert_eq!(
            parsed.title,
            r"Data \& \textbraceleft{}Results\textbraceright{} 50\% of \$5\_000 \#1 \textbackslash{}LaTeX"
        );
        assert!(entry.contains(r"publisher = {Example \& Archive}"));
    }

    #[test]
    fn maps_datacite_software_and_other_types_without_inventing_fields() {
        let response = br#"{"data":{"attributes":{
            "doi":"10.1234/example","types":{"resourceTypeGeneral":"Software"},
            "publisher":"Code_Archive","created":"2022-01-01",
            "titles":[{"title":"\t"}],"creators":[{}],"publicationYear":0
        }}}"#;
        let entry = datacite_to_bibtex("10.1234/example", response).unwrap();
        assert_eq!(
            entry,
            "@software{doi:10.1234_2fexample,\n  organization = {Code\\_Archive},\n  doi = {10.1234/example},\n}\n"
        );
        for (resource_type, kind, field) in [
            ("JournalArticle", "article", "publisher"),
            ("BookChapter", "incollection", "publisher"),
            ("Report", "techreport", "institution"),
            ("Dissertation", "thesis", "institution"),
            ("Other", "misc", "howpublished"),
        ] {
            let response = serde_json::json!({"data": {"attributes": {
                "doi": "10.1234/example", "types": {"resourceTypeGeneral": resource_type},
                "publisher": "Archive"
            }}});
            let entry =
                datacite_to_bibtex("10.1234/example", &serde_json::to_vec(&response).unwrap())
                    .unwrap();
            assert!(entry.starts_with(&format!("@{kind}{{")));
            assert!(entry.contains(&format!("{field} = {{Archive}}")));
        }
    }

    #[test]
    fn rejects_invalid_datacite_responses_and_missing_or_nonmatching_dois() {
        for response in [
            &b"not JSON"[..],
            br#"{"data":{"id":"10.1234/example","attributes":{}}}"#,
            br#"{"data":{"attributes":{"doi":"10.1234/other"}}}"#,
        ] {
            assert!(datacite_to_bibtex("10.1234/example", response).is_err());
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
