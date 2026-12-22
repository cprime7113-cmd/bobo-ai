//! Conservative fixture classification layered on the existing reader tokens.
//! It never reads a URL or runs an HTML parser with scripting/asset loading.

use super::{attr, entities, extract, markup_tokens};
use crate::article_cards::ArticleRead;
use regex::Regex;
use std::sync::LazyLock;

const MAX_INPUT: usize = 128 * 1024;
const MAX_TOKENS: usize = 4096;

struct Opened<'a> {
    html: &'a str,
    mime: &'a str,
    // Trusted final URL and path from the already-authorized WebContent.
    final_url: &'a str,
    path: &'a str,
}

#[derive(Debug, Eq, PartialEq)]
enum NotArticle {
    WrongType,
    Landing,
    Limit,
    Structure,
    Metadata,
    Title,
    Thin,
}

fn clean_title(raw: &str) -> Option<String> {
    static ENCODED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"&(?:[[:alpha:]][[:alnum:]]+|#[[:alnum:]]+);").unwrap());
    if raw.chars().any(|c| {
        c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '<' | '>')
    }) || ENCODED.is_match(raw)
    {
        return None;
    }
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty() && text.chars().count() <= 150).then_some(text)
}

fn set_unambiguous(field: &mut Option<String>, value: String) -> Result<(), NotArticle> {
    if field.as_ref().is_some_and(|prev| *prev != value) {
        return Err(NotArticle::Metadata);
    }
    *field = Some(value);
    Ok(())
}

fn classify(page: Opened<'_>) -> Result<ArticleRead, NotArticle> {
    if !page
        .mime
        .split(';')
        .next()
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("text/html"))
    {
        return Err(NotArticle::WrongType);
    }
    if page.path.trim_matches('/').is_empty() {
        return Err(NotArticle::Landing);
    }
    if page.html.len() > MAX_INPUT {
        return Err(NotArticle::Limit);
    }

    let (mut head, mut main, mut saw_main) = (false, false, false);
    let mut skip: Option<(&str, usize)> = None;
    let mut article_start = None;
    let mut article = None;
    let (mut kind, mut title, mut stated_url, mut canonical) = (None, None, None, None);
    for (i, m) in markup_tokens().find_iter(page.html).enumerate() {
        if i >= MAX_TOKENS {
            return Err(NotArticle::Limit);
        }
        let tag = m.as_str();
        if !tag.starts_with('<') || tag.starts_with("<!") || tag == "<" {
            continue;
        }
        let closing = tag.starts_with("</");
        let name = tag
            .trim_start_matches(['<', '/'])
            .split([' ', '\t', '\r', '\n', '/', '>'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if let Some((active, depth)) = &mut skip {
            if name == *active {
                if closing {
                    *depth -= 1;
                    if *depth == 0 {
                        skip = None;
                    }
                } else if *active == "template" && !tag.ends_with("/>") {
                    *depth += 1;
                }
            }
            continue;
        }
        let raw_text = ["script", "style", "template", "noscript", "iframe", "svg"]
            .into_iter()
            .find(|n| *n == name);
        if !closing && let Some(active) = raw_text {
            skip = Some((active, 1));
            continue;
        }
        // Deliberately refuse visibly ambiguous structures in the candidate
        // subtree. This is not a CSS or browser-visibility test.
        if !closing
            && (main || name == "main")
            && (attr(tag, "aria-hidden").is_some_and(|v| v.eq_ignore_ascii_case("true"))
                || tag.split_whitespace().any(|part| {
                    part.trim_end_matches(['/', '>'])
                        .eq_ignore_ascii_case("hidden")
                }))
        {
            return Err(NotArticle::Structure);
        }
        match (name.as_str(), closing) {
            ("head", false) if !main && !head => head = true,
            ("head", true) if head => head = false,
            ("main", false) if !head && !saw_main && !tag.ends_with("/>") => {
                saw_main = true;
                main = true;
            }
            ("main", true) if main && article_start.is_none() => main = false,
            ("main" | "head", _) => return Err(NotArticle::Structure),
            ("article", false)
                if main && article_start.is_none() && article.is_none() && !tag.ends_with("/>") =>
            {
                article_start = Some(m.end());
            }
            ("article", true) if main && article_start.is_some() => {
                article = Some(&page.html[article_start.take().unwrap()..m.start()]);
            }
            ("article", _) => return Err(NotArticle::Structure),
            ("meta", false) if head => {
                let property = attr(tag, "property").or_else(|| attr(tag, "name"));
                if let Some(name) = property.map(str::to_ascii_lowercase) {
                    let slot = match name.as_str() {
                        "og:type" => Some(&mut kind),
                        "og:title" => Some(&mut title),
                        "og:url" => Some(&mut stated_url),
                        _ => None,
                    };
                    if let Some(slot) = slot {
                        let val = attr(tag, "content").ok_or(NotArticle::Metadata)?;
                        set_unambiguous(slot, entities(val))?;
                    }
                }
            }
            ("link", false)
                if head
                    && attr(tag, "rel").is_some_and(|v| v.eq_ignore_ascii_case("canonical")) =>
            {
                let val = attr(tag, "href").ok_or(NotArticle::Metadata)?;
                set_unambiguous(&mut canonical, entities(val))?;
            }
            _ => {}
        }
    }
    if skip.is_some() || main || head || article_start.is_some() {
        return Err(NotArticle::Structure);
    }
    let article = article.ok_or(NotArticle::Structure)?;
    if !kind
        .as_ref()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("article"))
        || [stated_url, canonical]
            .into_iter()
            .flatten()
            .any(|url| url != page.final_url)
    {
        return Err(NotArticle::Metadata);
    }

    let final_target = super::super::target(page.final_url).map_err(|_| NotArticle::Metadata)?;
    if final_target.url != page.final_url
        || final_target.path != page.path
        || !final_target.secure
        || final_target.port != 443
    {
        return Err(NotArticle::Metadata);
    }
    let read = extract(article, &final_target);
    let mut headings = read.lines().filter_map(|line| line.strip_prefix("# "));
    let heading = headings
        .next()
        .and_then(clean_title)
        .ok_or(NotArticle::Title)?;
    let declared = title
        .as_deref()
        .and_then(clean_title)
        .ok_or(NotArticle::Title)?;
    if headings.next().is_some() || heading != declared {
        return Err(NotArticle::Title);
    }
    if read
        .lines()
        .filter(|line| !line.starts_with('#'))
        .flat_map(str::split_whitespace)
        .take(12)
        .count()
        < 12
    {
        return Err(NotArticle::Thin);
    }
    // Keep only whole non-heading lines from the article itself. No page payload
    // or metadata outside the article survives as possible card support.
    let mut body = String::new();
    for line in read.lines().filter(|line| !line.starts_with('#')) {
        if body.len() + line.len() + 1 > 16_384 {
            break;
        }
        body.push_str(line);
        body.push('\n');
    }
    if body.is_empty() {
        return Err(NotArticle::Thin);
    }
    Ok(ArticleRead {
        title: heading,
        body,
    })
}

pub(super) fn inspect(html: &str, mime: &str, final_url: &str, path: &str) -> Option<ArticleRead> {
    classify(Opened {
        html,
        mime,
        final_url,
        path,
    })
    .ok()
}

#[cfg(test)]
fn demo<'a>(html: &'a str, path: &'a str, url: &'a str) -> Opened<'a> {
    Opened {
        html,
        mime: "text/html; charset=utf-8",
        final_url: url,
        path,
    }
}

#[cfg(test)]
const URL: &str = "https://example.org/notas/horario";
#[cfg(test)]
const PATH: &str = "/notas/horario";

#[test]
fn one_article_read_with_frozen_tokenizer() {
    let doc = demo(
        include_str!("../tests/article_cards/01-individual.html"),
        PATH,
        URL,
    );
    assert_eq!(
        classify(doc).map(|row| row.title),
        Ok("Biblioteca amplia horário no sábado".into())
    );
}

#[test]
fn misleading_schema_cannot_turn_homepage_into_a_story() {
    let doc = demo(
        include_str!("../tests/article_cards/02-homepage-schema.html"),
        "/",
        "https://example.org/",
    );
    assert_eq!(classify(doc), Err(NotArticle::Landing));
}

#[test]
fn mixed_case_dom_inline_heading_and_entities_survive() {
    let doc = demo(
        include_str!("../tests/article_cards/03-entities-dom.html"),
        PATH,
        URL,
    );
    assert_eq!(
        classify(doc).map(|row| row.title),
        Ok("Biblioteca & arquivo ampliam horário".into())
    );
}

#[test]
fn invalid_typo_and_template_article_do_not_count() {
    let typo = demo(
        include_str!("../tests/article_cards/04-typo-template.html"),
        PATH,
        URL,
    );
    assert_eq!(classify(typo), Err(NotArticle::Structure));
}

#[test]
fn metadata_title_and_destination_conflicts_do_not_make_cards() {
    let conflict = demo(
        include_str!("../tests/article_cards/05-conflict.html"),
        PATH,
        URL,
    );
    assert_eq!(classify(conflict), Err(NotArticle::Metadata));
    let title = demo(
        include_str!("../tests/article_cards/06-title-mismatch.html"),
        PATH,
        URL,
    );
    assert_eq!(classify(title), Err(NotArticle::Title));
    let canonical = demo(
        include_str!("../tests/article_cards/07-canonical-mismatch.html"),
        PATH,
        URL,
    );
    assert_eq!(classify(canonical), Err(NotArticle::Metadata));
}

#[test]
fn a_list_or_missing_mime_is_not_an_article() {
    let doc = demo(
        include_str!("../tests/article_cards/08-list.html"),
        PATH,
        URL,
    );
    assert_eq!(classify(doc), Err(NotArticle::Structure));
    let html = include_str!("../tests/article_cards/01-individual.html");
    assert_eq!(
        classify(Opened {
            mime: "application/json",
            ..demo(html, PATH, URL)
        }),
        Err(NotArticle::WrongType)
    );
}

#[test]
fn bounded_body_and_unknown_entities_fail_closed() {
    let doc = demo(
        include_str!("../tests/article_cards/09-unknown-entity.html"),
        PATH,
        URL,
    );
    assert_eq!(classify(doc), Err(NotArticle::Title));
    let oversize = "x".repeat(MAX_INPUT + 1);
    assert_eq!(classify(demo(&oversize, PATH, URL)), Err(NotArticle::Limit));
}
