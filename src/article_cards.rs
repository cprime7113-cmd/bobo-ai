//! Read-only projection of already opened and cited article evidence for Chat.
//!
//! The evidence producer must establish article kind, title and optional
//! publisher from the verified page, and attach only an already supported
//! summary. The older WebSource/history schema cannot establish those facts.
//! No model URL, search card, thumbnail fetch, or browser action is accepted
//! here: the UI gets the existing per-turn source token, not a URL.

use std::collections::HashSet;

const MAX_CANDIDATES: usize = 24;
const MAX_CARDS: usize = 6;
const MAX_URL_BYTES: usize = 2_048;
const MAX_TITLE_CHARS: usize = 150;
const MAX_PUBLISHER_CHARS: usize = 60;
const MAX_SUMMARY_CHARS: usize = 240;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct SourceLink {
    /// Index of the displayed assistant turn, not a panel or search index.
    pub turn: usize,
    /// Index within that turn's validated history WebSource rows.
    pub source: usize,
}

/// From the article subtree of an already approved, successfully read page.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ArticleRead {
    pub(crate) title: String,
    pub(crate) body: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PageKind {
    VerifiedArticle,
    #[cfg(any(feature = "qa", test))]
    Landing,
    #[cfg(any(feature = "qa", test))]
    List,
    #[cfg(any(feature = "qa", test))]
    Unknown,
}

/// A one-sentence paraphrase already supported by the matching article.
/// This adapter checks the binding, never drafts or repairs the summary.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SupportedSummary<'a> {
    pub text: &'a str,
    pub source: SourceLink,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ArticleEvidence<'a> {
    pub link: SourceLink,
    /// Exact destination that the current research turn read successfully.
    pub opened_url: &'a str,
    /// Exact destination recorded as supporting a claim in the answer.
    pub cited_url: Option<&'a str>,
    pub kind: PageKind,
    pub title: &'a str,
    /// Optional publisher established by the evidence producer, not guessed.
    pub publisher: Option<&'a str>,
    pub summary: Option<SupportedSummary<'a>>,
    pub from_cache: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ArticleCardData {
    pub link: SourceLink,
    pub title: String,
    pub domain: String,
    pub publisher: String,
    pub summary: Option<String>,
    pub from_cache: bool,
}

fn plain_label(raw: &str, limit: usize) -> Option<String> {
    // Bound input before normalizing. The Slint component renders plain
    // labels and never interprets HTML or link syntax.
    if raw.len() > limit * 4
        || raw.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '<' | '>')
        })
        || raw.contains("://")
    {
        return None;
    }
    let label = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!label.is_empty() && label.chars().count() <= limit).then_some(label)
}

fn article_title(raw: &str, domain: &str) -> Option<String> {
    let title = plain_label(raw, MAX_TITLE_CHARS)?;
    let key = title.to_lowercase();
    if title.eq_ignore_ascii_case(domain)
        || title.eq_ignore_ascii_case(domain.trim_start_matches("www."))
        || matches!(
            key.as_str(),
            "home"
                | "início"
                | "página inicial"
                | "últimas notícias"
                | "breaking news"
                | "notícias"
                | "news"
                | "search results"
                | "resultados da busca"
        )
        || title
            .split_whitespace()
            .filter(|word| word.chars().any(char::is_alphanumeric))
            .count()
            < 2
    {
        return None;
    }
    Some(title)
}

fn opened_article(raw: &str) -> Option<(String, String)> {
    if raw.len() > MAX_URL_BYTES || !crate::windows::public_url(raw) {
        return None;
    }
    // request_url() only parses; it performs no network operation.
    let request = ureq::get(raw).request_url().ok()?;
    let mut url = request.as_url().clone();
    let domain = url.host_str()?.to_ascii_lowercase();
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || url.path().trim_matches('/').is_empty()
    {
        return None;
    }
    url.set_fragment(None);
    Some((url.to_string(), domain))
}

/// Preserves input order; no inferred relevance, rank, or freshness.
/// The exact opened/cited identity and existing token are required. Passing
/// no verified article candidates is the expected outcome for legacy inputs.
pub(crate) fn build_cards(inputs: &[ArticleEvidence<'_>]) -> Vec<ArticleCardData> {
    use PageKind::VerifiedArticle;

    let mut urls = HashSet::new();
    let mut links = HashSet::new();
    let mut cards = Vec::new();
    for article in inputs.iter().take(MAX_CANDIDATES) {
        if cards.len() == MAX_CARDS {
            break;
        }
        if article.kind != VerifiedArticle
            || article.cited_url != Some(article.opened_url)
            || article.link.turn.is_multiple_of(2)
        {
            continue;
        }
        let Some((identity, domain)) = opened_article(article.opened_url) else {
            continue;
        };
        let Some(title) = article_title(article.title, &domain) else {
            continue;
        };
        if urls.contains(&identity) || links.contains(&article.link) {
            continue;
        }
        urls.insert(identity);
        links.insert(article.link);
        let publisher = article
            .publisher
            .and_then(|label| plain_label(label, MAX_PUBLISHER_CHARS))
            .unwrap_or_else(|| domain.clone());
        let summary = article
            .summary
            .filter(|summary| summary.source == article.link)
            .and_then(|summary| plain_label(summary.text, MAX_SUMMARY_CHARS));
        cards.push(ArticleCardData {
            link: article.link,
            title,
            domain,
            publisher,
            summary,
            from_cache: article.from_cache,
        });
    }
    cards
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article(url: &str) -> ArticleEvidence<'_> {
        ArticleEvidence {
            link: SourceLink { turn: 3, source: 1 },
            opened_url: url,
            cited_url: Some(url),
            kind: PageKind::VerifiedArticle,
            title: "Um artigo de demonstração",
            publisher: None,
            summary: None,
            from_cache: false,
        }
    }

    #[test]
    fn exact_opened_and_cited_article_produces_a_token_not_a_url() {
        let mut row = article("https://example.org/articles/test");
        row.from_cache = true;
        row.summary = Some(SupportedSummary {
            text: "O artigo explica uma regra de moderação.",
            source: row.link,
        });
        let [card]: [ArticleCardData; 1] = build_cards(&[row]).try_into().unwrap();
        assert_eq!(card.link, SourceLink { turn: 3, source: 1 });
        assert_eq!(card.domain, "example.org");
        assert_eq!(card.publisher, card.domain);
        assert_eq!(
            card.summary.as_deref(),
            Some("O artigo explica uma regra de moderação.")
        );
        assert!(card.from_cache);
    }

    #[test]
    fn no_cards_for_unread_uncited_homepage_list_unknown_or_inadequate_title() {
        let good = article("https://example.org/a");
        for mut inadmissible in [
            article("https://example.org/"),
            article("http://example.org/a"),
            ArticleEvidence {
                title: "example.org",
                ..good
            },
            ArticleEvidence {
                title: "PÁGINA INICIAL",
                ..good
            },
            ArticleEvidence {
                title: "Título\u{202e} suspeito",
                ..good
            },
            ArticleEvidence {
                link: SourceLink { turn: 2, source: 1 },
                ..good
            },
            ArticleEvidence {
                kind: PageKind::Landing,
                ..good
            },
            ArticleEvidence {
                kind: PageKind::List,
                ..good
            },
            ArticleEvidence {
                kind: PageKind::Unknown,
                ..good
            },
        ] {
            assert!(build_cards(&[inadmissible]).is_empty());
            inadmissible.cited_url = None;
            assert!(build_cards(&[inadmissible]).is_empty());
        }
        assert!(
            build_cards(&[ArticleEvidence {
                cited_url: None,
                ..good
            }])
            .is_empty()
        );
        assert!(
            build_cards(&[ArticleEvidence {
                cited_url: Some("https://example.org/a/unopened"),
                ..good
            }])
            .is_empty()
        );
    }

    #[test]
    fn drops_cross_source_summary_and_same_article_duplicates_without_reordering() {
        let first = article("https://example.org/a");
        let second = ArticleEvidence {
            link: SourceLink { turn: 3, source: 4 },
            summary: Some(SupportedSummary {
                source: first.link,
                text: "Resumo da outra matéria.",
            }),
            publisher: Some("Editora de teste"),
            ..article("https://example.net/b")
        };
        let alias = ArticleEvidence {
            link: SourceLink { turn: 3, source: 2 },
            ..article("https://example.org/a#parte-2")
        };
        let wrong_token = ArticleEvidence {
            link: first.link,
            ..article("https://example.org/c")
        };
        let cards = build_cards(&[first, alias, wrong_token, second]);
        let [head, tail]: [ArticleCardData; 2] = cards.try_into().unwrap();
        assert_eq!(head.link, first.link);
        assert_eq!(tail.link, second.link);
        assert_eq!(tail.publisher, "Editora de teste");
        assert!(tail.summary.is_none());
    }
}
