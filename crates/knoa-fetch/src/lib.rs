//! Fetching a bookmarked page and turning it into evidence: metadata, exact fields from
//! structured data and site APIs, readable text and a cached preview image.
//!
//! Plain async code on tokio, with no GPUI dependency (ADR 0006). It also builds for
//! WebAssembly, for the cloud organizer's Worker, which keeps preview images itself.

mod access;
#[cfg(not(target_arch = "wasm32"))]
mod cache;
mod evidence;
#[cfg(test)]
mod heap;
mod html;
mod http;
mod image;
mod jsonld;
mod sites;

#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
pub use cache::CachedPage;

use evidence::{Evidence, Quality, bare, evidence_json};
pub use image::Preview;
use knoa_core::{AnalysisImage, Fields, Kind, Page};
use serde_json::Value;
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("not a valid web address")]
    BadUrl,
    #[error("a private network address, not fetched")]
    PrivateAddress,
}

impl Error {
    /// Network trouble that may go away; worth a retry later.
    pub fn is_transient(&self) -> bool {
        matches!(self, Error::Http(err) if err.is_timeout() || http::is_connect(err) || err.is_request())
    }
}

/// Characters of page text the AI sees. Longer text didn't change kind, fields, tags or
/// folders in the enrichment research; it only cost more.
const PROMPT_TEXT_CHARS: usize = 4_000;
/// Characters of page text kept locally for search.
const SEARCH_TEXT_CHARS: usize = 100_000;

pub struct Fetcher {
    http: http::Http,
    #[cfg(not(target_arch = "wasm32"))]
    image_cache: PathBuf,
}

/// A fetched page and its preview image, before the image is stored anywhere.
pub struct Fetched {
    /// Its `image` is unset: that is where the stored preview goes.
    pub page: Page,
    /// The bookmark's image. For a link straight to an image file it is a display copy,
    /// at most 1600 pixels on its longest side, not the original.
    pub preview: Option<Preview>,
    /// For a link straight to an image file: a smaller copy for the AI to look at.
    pub analysis: Option<AnalysisImage>,
}

impl From<Page> for Fetched {
    fn from(page: Page) -> Fetched {
        Fetched {
            page,
            preview: None,
            analysis: None,
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl Fetcher {
    pub fn new() -> Result<Fetcher, Error> {
        Ok(Fetcher {
            http: http::Http::new()?,
        })
    }
}

impl Fetcher {
    /// Fetches `url` and extracts everything Knoa can learn without the AI.
    ///
    /// Unreadable pages are not errors: they come back as title-only evidence with a note
    /// saying why, which is what the AI needs to infer the bookmark from its URL and title.
    pub async fn fetch_with_preview(&self, url: &str) -> Result<Fetched, Error> {
        let url = Url::parse(url).map_err(|_| Error::BadUrl)?;
        if access::is_private(&url) {
            return Ok(title_only(&url, "private network address, not fetched").into());
        }
        let site = sites::extract(&self.http, &url).await.unwrap_or_default();
        let response = self.http.page(&url).await?;
        if !response.status.is_success() {
            let note = format!("the site answered HTTP {}", response.status.as_u16());
            let mut fetched = self.page_from_site(&url, site).await;
            fetched.page.evidence = evidence_json(&Evidence {
                note: Some(&note),
                ..bare(&url, Quality::TitleOnly, &fetched.page.fields)
            });
            return Ok(fetched);
        }
        if response.content_type.starts_with("image/") {
            let image_url = url.clone();
            let image = off_thread(move || {
                let http::Response {
                    body,
                    content_type,
                    truncated,
                    ..
                } = response;
                image::read_raw(&image_url, body, &content_type, truncated)
            })
            .await;
            return Ok(match image {
                Some(image) => image_page(&url, image),
                None => title_only(&url, "the image file couldn't be read").into(),
            });
        }
        if !response.content_type.contains("html") {
            let note = format!("a {} file, no text extracted", response.content_type);
            let fields = Fields::new();
            let page = Page {
                evidence: evidence_json(&Evidence {
                    note: Some(&note),
                    ..bare(&url, Quality::TitleOnly, &fields)
                }),
                ..Page::default()
            };
            return Ok(page.into());
        }

        let body = String::from_utf8_lossy(&response.body).into_owned();
        let meta = off_thread(move || html::parse(&body))
            .await
            .unwrap_or_default();
        Ok(self.page_from_html(&url, &response.url, meta, site).await)
    }

    /// Builds what [`Fetcher::fetch_with_preview`] would from `html`, the page as the user
    /// saw it in the browser, instead of fetching it: pages behind a login or rendered in
    /// the browser read as they looked. Site extractors and the preview image still use
    /// the network, and a sign-in wall is still recognized as one.
    pub async fn fetch_snapshot(&self, url: &str, html: String) -> Result<Fetched, Error> {
        let url = Url::parse(url).map_err(|_| Error::BadUrl)?;
        let site = sites::extract(&self.http, &url).await.unwrap_or_default();
        let meta = off_thread(move || html::parse(&html))
            .await
            .unwrap_or_default();
        Ok(self.page_from_html(&url, &url, meta, site).await)
    }

    async fn page_from_html(
        &self,
        url: &Url,
        landed: &Url,
        meta: html::HtmlMeta,
        site: sites::SiteFacts,
    ) -> Fetched {
        let json_ld = jsonld::compact(&meta.json_ld);
        let (mut kind, mut fields) = jsonld::structured(&json_ld).unzip();
        // A shop's embedded demo video may be its only typed JSON-LD item.
        if matches!(kind, None | Some(Kind::Video))
            && matches!(
                meta.og_type.as_deref(),
                Some("product" | "product.item" | "og:product")
            )
        {
            kind = Some(Kind::Product);
            fields = None;
        }
        if site.kind.is_some() {
            kind = site.kind;
            fields = Some(site.fields);
        }
        let mut fields = fields.unwrap_or_default();
        let page_duration = meta.duration.as_ref().and_then(|d| {
            Kind::Video
                .field("duration")?
                .coerce(&Value::from(d.as_str()))
        });
        if kind == Some(Kind::Video)
            && !fields.contains_key("duration")
            && let Some(minutes) = page_duration
        {
            fields.insert("duration".into(), minutes);
        }

        let wall = access::wall(url, landed, meta.title.as_deref(), &meta.text);
        let quality = match (wall, meta.text.len()) {
            (Some(_), _) | (None, 0) => Quality::TitleOnly,
            (None, n) if n < 500 => Quality::Partial,
            _ => Quality::Good,
        };
        let readable = wall.is_none();
        let description = site.description.or(meta.description).filter(|_| readable);
        let image_url = site
            .image
            .or(meta.image)
            .filter(|_| readable)
            .and_then(|src| landed.join(&src).ok());
        let preview = match image_url {
            Some(src) => image::download_preview(&self.http, &src).await,
            None => None,
        };
        let prompt_text: String = if readable {
            meta.text.chars().take(PROMPT_TEXT_CHARS).collect()
        } else {
            String::new()
        };
        let evidence = evidence_json(&Evidence {
            landed_on: (landed != url).then_some(landed.as_str()),
            note: wall,
            page_title: meta.title.as_deref().or(site.title.as_deref()),
            description: description.as_deref(),
            site_name: meta.site_name.as_deref(),
            og_type: meta.og_type.as_deref(),
            language: meta.language.as_deref(),
            structured_data: if readable { json_ld } else { Vec::new() },
            media: Some(&meta.media).filter(|m| readable && !m.is_empty()),
            text: &prompt_text,
            ..bare(url, quality, &fields)
        });
        let page = Page {
            title: meta.title.clone().or_else(|| site.title.clone()),
            image: None,
            text: if readable {
                meta.text.chars().take(SEARCH_TEXT_CHARS).collect()
            } else {
                String::new()
            },
            description,
            kind,
            fields,
            evidence,
        };
        Fetched {
            page,
            preview,
            analysis: None,
        }
    }

    /// The page itself was refused, but a site API may still know the bookmark.
    async fn page_from_site(&self, url: &Url, site: sites::SiteFacts) -> Fetched {
        let preview = match site.image.and_then(|src| url.join(&src).ok()) {
            Some(src) => image::download_preview(&self.http, &src).await,
            None => None,
        };
        let page = Page {
            title: site.title,
            description: site.description,
            kind: site.kind,
            fields: site.fields,
            ..Page::default()
        };
        Fetched {
            page,
            preview,
            analysis: None,
        }
    }
}

/// Parsing a big page or decoding an image takes a while, so the desktop keeps it off the
/// network threads. `None` when the work panicked.
#[cfg(not(target_arch = "wasm32"))]
async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

/// A Worker has only the one thread.
#[cfg(target_arch = "wasm32")]
#[expect(clippy::unused_async, reason = "awaited like the desktop's version")]
async fn off_thread<T>(work: impl FnOnce() -> T) -> Option<T> {
    Some(work())
}

/// The bookmark is the image: its pixels go to the AI, its details to the evidence and the
/// image kind's fields.
fn image_page(url: &Url, image: image::RawImage) -> Fetched {
    let mut fields = Fields::new();
    if let Some(resolution) = image.facts.resolution() {
        fields.insert("resolution".into(), resolution.into());
    }
    if !image.facts.format.is_empty() {
        fields.insert("format".into(), image.facts.format.clone().into());
    }
    let note = match &image.problem {
        None => "the link is an image file".to_owned(),
        Some(problem) => {
            format!("the link is an image file, but {problem}: only its details are known")
        }
    };
    let quality = if image.analysis.is_some() {
        Quality::Good
    } else {
        Quality::Partial
    };
    let evidence = evidence_json(&Evidence {
        note: Some(&note),
        image: Some(&image.facts),
        ..bare(url, quality, &fields)
    });
    let page = Page {
        kind: Some(Kind::Image),
        fields,
        evidence,
        ..Page::default()
    };
    Fetched {
        page,
        preview: image.preview,
        analysis: image.analysis,
    }
}

fn title_only(url: &Url, note: &str) -> Page {
    let fields = Fields::new();
    Page {
        evidence: evidence_json(&Evidence {
            note: Some(note),
            ..bare(url, Quality::TitleOnly, &fields)
        }),
        ..Page::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn product_pages_take_precedence_over_their_demo_videos() {
        let cache = tempfile::tempdir().unwrap();
        let fetcher = Fetcher::new(cache.path().to_owned()).unwrap();
        for product in [
            r#"<meta property="og:type" content="product">"#,
            r#"<script type="application/ld+json">{"@type":"ProductGroup"}</script>"#,
        ] {
            let html = format!(
                r#"{product}<script type="application/ld+json">{{"@type":"VideoObject","duration":"PT2M"}}</script>"#
            );
            let page = fetcher
                .fetch_snapshot("https://store.invalid/item", html)
                .await
                .unwrap()
                .page;
            assert_eq!(page.kind, Some(Kind::Product));
            assert!(!page.fields.contains_key("duration"));
        }
    }

    #[tokio::test]
    async fn a_snapshot_is_read_instead_of_the_page() {
        let cache = tempfile::tempdir().expect("a temporary directory");
        let fetcher = Fetcher::new(cache.path().to_owned()).expect("a fetcher");
        let html = r#"<html><head><title>The Third Man</title>
            <script type="application/ld+json">{"@type": "Movie", "name": "The Third Man",
            "datePublished": "1949-09-02", "duration": "PT1H44M"}</script></head>
            <body><p>Only signed-in members see this review.</p></body></html>"#;

        // `.invalid` never resolves, so a page fetch would fail.
        let fetched = fetcher
            .fetch_snapshot("https://members.invalid/review/1", html.to_owned())
            .await
            .expect("read without fetching");

        let page = fetched.page;
        assert_eq!(page.title.as_deref(), Some("The Third Man"));
        assert!(
            page.text.contains("Only signed-in members"),
            "{}",
            page.text
        );
        assert_eq!(page.kind, Some(Kind::Movie));
        assert_eq!(page.fields.get("runtime"), Some(&Value::from(104)));
    }
}
