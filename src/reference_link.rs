//! Resolves a pasted source without doing a fuzzy, potentially wrong title match.
use url::Url;

use crate::{
    bibtex::{self, Entry},
    doi,
    web_fetch::{self, Page},
    web_metadata,
};

pub(crate) enum Link {
    Doi(String),
    Page(Url),
}

pub(crate) struct Resolved {
    pub(crate) key: String,
    /// `None` when the work already exists in the library.
    pub(crate) entry: Option<String>,
    pub(crate) message: &'static str,
}

impl Link {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if let Ok(doi) = doi::normalize(text) {
            return Ok(Self::Doi(doi));
        }
        web_fetch::public_url(text).map(Self::Page)
    }

    pub(crate) fn resolve(self, library: &str) -> Result<Resolved, String> {
        self.resolve_with(library, &doi::lookup, web_fetch::get_page)
    }

    fn resolve_with(
        self,
        library: &str,
        lookup: &impl Fn(&str) -> Result<String, String>,
        fetch: impl FnOnce(Url) -> Result<Page, String>,
    ) -> Result<Resolved, String> {
        let saved = bibtex::parse(library)?;
        let url = match self {
            Self::Doi(doi) => {
                return existing(&saved, Some(&doi), None).map_or_else(
                    || {
                        new_reference(
                            lookup(&doi)?,
                            "Saved DOI metadata. Drag the reference into your text to cite it.",
                        )
                    },
                    Ok,
                );
            }
            Self::Page(url) => url,
        };
        let identity = clean_url(&url);
        let hinted = doi_from_path(&url);
        if let Some(result) = existing(&saved, hinted.as_deref(), Some(&identity)) {
            return Ok(result);
        }
        if let Some(doi) = &hinted
            && let Ok(record) = lookup(doi)
        {
            return registry_result(record, &identity);
        }
        let page = fetch(url)?;
        let final_url = clean_url(&page.url);
        if let Some(result) = existing(&saved, None, Some(&final_url)) {
            return Ok(result);
        }
        let metadata = web_metadata::extract(&page.html, &final_url)?;
        if let Some(doi) = metadata.doi() {
            if let Some(result) = existing(&saved, Some(doi), None) {
                return Ok(result);
            }
            if hinted.as_deref() != Some(doi)
                && let Ok(record) = lookup(doi)
            {
                return registry_result(record, &final_url);
            }
        }
        new_reference(
            metadata.to_bibtex(),
            "Saved page metadata. Drag to cite, or click the reference to review its details.",
        )
    }
}

fn existing(saved: &[Entry], doi: Option<&str>, url: Option<&Url>) -> Option<Resolved> {
    saved
        .iter()
        .find(|entry| {
            doi.is_some_and(|doi| crate::doi::normalize(&entry.doi).is_ok_and(|value| value == doi))
                || url.is_some_and(|url| url_identity(&entry.url).as_ref() == Some(url))
        })
        .map(|entry| Resolved {
            key: entry.key.clone(),
            entry: None,
            message: "Already in your library. Drag the reference into your text to cite it.",
        })
}

fn new_reference(source: String, message: &'static str) -> Result<Resolved, String> {
    let mut entries = bibtex::parse(&source)?.into_iter();
    let entry = entries
        .next()
        .filter(|_| entries.next().is_none())
        .ok_or("The lookup did not produce one valid BibTeX entry.")?;
    Ok(Resolved {
        key: entry.key,
        entry: Some(source),
        message,
    })
}

fn registry_result(record: String, source_url: &Url) -> Result<Resolved, String> {
    // DOI records produced by our registry importer are a single braced entry.
    // Keep the pasted source link too so it can be found again offline.
    let record = if let Some(body) = record.strip_suffix("}\n") {
        let link = source_url.as_str().replace('{', "%7B").replace('}', "%7D");
        format!("{body}  url = {{{link}}},\n}}\n")
    } else {
        record
    };
    new_reference(
        record,
        "Saved DOI metadata. Drag the reference into your text to cite it.",
    )
}

fn doi_from_path(url: &Url) -> Option<String> {
    // Only conventional publisher paths. Do not treat arbitrary page text or
    // a DOI mentioned by the article as the identity of the page itself.
    let path = url.path();
    let doi = ["/doi/", "/article/"]
        .into_iter()
        .find_map(|prefix| path.strip_prefix(prefix))?;
    let doi = ["abs/", "full/", "pdf/", "epdf/"]
        .into_iter()
        .find_map(|prefix| doi.strip_prefix(prefix))
        .unwrap_or(doi);
    crate::doi::normalize(&format!("https://doi.org/{doi}")).ok()
}

pub(crate) fn url_identity(value: &str) -> Option<Url> {
    web_fetch::public_url(value).ok().map(|url| clean_url(&url))
}

fn clean_url(url: &Url) -> Url {
    let mut url = url.clone();
    let is_tracking = |key: &str| {
        let key = key.to_ascii_lowercase();
        key.starts_with("utm_") || matches!(key.as_str(), "fbclid" | "gclid" | "mc_cid" | "mc_eid")
    };
    if url.query_pairs().any(|(key, _)| is_tracking(&key)) {
        // Preserve the byte spelling of any unknown query values, including signed links.
        let keys = url.query_pairs().map(|(key, _)| is_tracking(&key));
        let query = url
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|part| !part.is_empty())
            .zip(keys)
            .filter_map(|(part, tracking)| (!tracking).then_some(part))
            .collect::<Vec<_>>()
            .join("&");
        url.set_query((!query.is_empty()).then_some(&query));
    }
    url.set_fragment(None);
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOI: &str = "10.1234/fixture";
    const RECORD: &str =
        "@article{fixture,\n  title = {Registry title},\n  doi = {10.1234/fixture},\n}\n";

    #[test]
    fn direct_and_publisher_dois_prefer_the_registry() {
        for input in [
            "https://doi.org/10.1234/fixture",
            "https://example.com/doi/pdf/10.1234%2Ffixture",
        ] {
            let result = Link::parse(input)
                .unwrap()
                .resolve_with(
                    "",
                    &|doi| {
                        assert_eq!(doi, DOI);
                        Ok(RECORD.into())
                    },
                    |_| panic!("a verified DOI should not require page fetching"),
                )
                .unwrap();
            assert_eq!(result.key, "fixture");
            assert!(result.entry.unwrap().contains("Registry title"));
        }
    }

    #[test]
    fn page_doi_checked_against_registry_then_page_metadata_used_when_unavailable() {
        let fetch = |url| {
            Ok(Page { url, html: r#"<meta name="citation_doi" content="10.1234/fixture"><title>Publisher title</title>"#.into() })
        };
        for succeeds in [true, false] {
            let result = Link::parse("https://example.com/story")
                .unwrap()
                .resolve_with(
                    "",
                    &|doi| {
                        assert_eq!(doi, DOI);
                        if succeeds {
                            Ok(RECORD.into())
                        } else {
                            Err("not found".into())
                        }
                    },
                    fetch,
                )
                .unwrap();
            let entry = result.entry.unwrap();
            assert!(entry.contains(if succeeds {
                "Registry title"
            } else {
                "Publisher title"
            }));
            assert!(entry.contains("url = {https://example.com/story}"));
            assert!(entry.contains(DOI));
        }
    }

    #[test]
    fn reuses_saved_dois_and_links_before_touching_the_network() {
        let saved =
            "@online{story, url={https://example.com/story?id=3%2B4}, doi={10.1234/FIXTURE}}";
        for input in [
            "https://example.com/story?&utm_source=feed&id=3%2B4&&#heading",
            DOI,
        ] {
            let result = Link::parse(input)
                .unwrap()
                .resolve_with(saved, &|_| panic!("offline DOI reuse"), |_| {
                    panic!("offline URL reuse")
                })
                .unwrap();
            assert_eq!(result.key, "story");
            assert!(result.entry.is_none());
        }
    }

    #[test]
    #[ignore = "fetches public HTML pages for a live metadata check"]
    fn real_public_reference_link() {
        let resolved = Link::parse("https://www.w3.org/Provider/Style/URI")
            .unwrap()
            .resolve("")
            .unwrap();
        let bibtex = resolved.entry.unwrap();
        let entries = bibtex::parse(&bibtex).unwrap();
        assert_eq!(entries[0].kind, "online");
        assert!(entries[0].title.to_lowercase().contains("cool uris"));
        assert!(entries[0].url.starts_with("https://www.w3.org/"));

        let news = Link::parse("https://www.bbc.com/news/world-us-canada-39324587")
            .unwrap()
            .resolve("")
            .unwrap()
            .entry
            .unwrap();
        let entries = bibtex::parse(&news).unwrap();
        assert_eq!(entries[0].kind, "online");
        assert!(entries[0].title.to_lowercase().contains("comey"));
        assert!(entries[0].publication.contains("BBC"));
        assert_eq!(entries[0].year, "2017");
    }
}
