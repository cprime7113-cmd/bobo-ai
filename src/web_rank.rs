//! Pure search-result ranking and local privacy guard. No requests are sent here.
use regex::Regex;
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Focus {
    General,
    Docs,
    Code,
}

impl Focus {
    pub(crate) fn parse(value: Option<&str>) -> Result<Self, &'static str> {
        match value {
            None | Some("geral") => Ok(Self::General),
            Some("docs") => Ok(Self::Docs),
            Some("codigo") => Ok(Self::Code),
            _ => Err("Foco de busca invalido: use geral, docs ou codigo."),
        }
    }

    fn priority(self, source: Source) -> u32 {
        match (self, source) {
            (Self::Docs, Source::Official) | (Self::Code, Source::Repository) => 6,
            (Self::Code, Source::Official) => 2,
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Source {
    Official,
    Repository,
    Community,
    General,
}

impl Source {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Official => "oficial",
            Self::Repository => "repositorio",
            Self::Community => "comunidade",
            Self::General => "geral",
        }
    }

    fn bonus(self) -> u32 {
        match self {
            Self::Official => 3,
            Self::Repository => 2,
            Self::Community => 1,
            Self::General => 0,
        }
    }
}

pub(crate) struct Candidate {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

pub(crate) struct Ranked {
    pub candidate: Candidate,
    pub source: Source,
    pub domain: String,
}

pub(crate) fn source_for_host(host: &str) -> Source {
    let host = host.trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    // Deliberately exact: an arbitrary host called docs.* does not imply authority.
    match host {
        "rust-lang.org"
        | "doc.rust-lang.org"
        | "docs.rs"
        | "slint.dev"
        | "releases.slint.dev"
        | "kernel.org"
        | "docs.kernel.org"
        | "docs.python.org"
        | "developer.mozilla.org"
        | "learn.microsoft.com"
        | "docs.microsoft.com"
        | "docs.github.com"
        | "docs.gitlab.com"
        | "docs.docker.com"
        | "kubernetes.io"
        | "nodejs.org"
        | "typescriptlang.org"
        | "react.dev"
        | "nextjs.org"
        | "vuejs.org"
        | "go.dev"
        | "pkg.go.dev"
        | "developer.android.com"
        | "developer.apple.com"
        | "docs.aws.amazon.com"
        | "cloud.google.com"
        | "docs.djangoproject.com" => Source::Official,
        "github.com"
        | "api.github.com"
        | "gitea.com"
        | "raw.githubusercontent.com"
        | "gitlab.com"
        | "bitbucket.org"
        | "codeberg.org"
        | "sr.ht"
        | "git.sr.ht"
        | "crates.io"
        | "npmjs.com"
        | "pypi.org"
        | "huggingface.co" => Source::Repository,
        "stackoverflow.com"
        | "stackexchange.com"
        | "superuser.com"
        | "serverfault.com"
        | "reddit.com"
        | "old.reddit.com"
        | "news.ycombinator.com"
        | "users.rust-lang.org"
        | "internals.rust-lang.org"
        | "discuss.python.org"
        | "dev.to" => Source::Community,
        host if host.ends_with(".stackexchange.com") => Source::Community,
        _ => Source::General,
    }
}

fn tracking(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.starts_with("utm_")
        || matches!(
            key.as_str(),
            "fbclid" | "gclid" | "dclid" | "msclkid" | "mc_cid" | "mc_eid"
        )
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
}

fn terms(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    words(query)
        .filter(|s| {
            !matches!(
                s.as_str(),
                "redigido"
                    | "a"
                    | "an"
                    | "and"
                    | "as"
                    | "com"
                    | "da"
                    | "de"
                    | "do"
                    | "das"
                    | "dos"
                    | "e"
                    | "for"
                    | "in"
                    | "o"
                    | "of"
                    | "os"
                    | "para"
                    | "the"
                    | "to"
                    | "um"
                    | "uma"
                    | "with"
            ) && seen.insert(s.clone())
        })
        .collect()
}

pub(crate) fn rank(query: &str, focus: Focus, candidates: Vec<Candidate>) -> Vec<Ranked> {
    let query_terms = terms(&crate::auto_policy::fold(query));
    let mut rows = Vec::new();
    for candidate in candidates {
        let Ok(request) = ureq::get(&candidate.url).request_url() else {
            continue;
        };
        let url = request.as_url();
        if !matches!(url.scheme(), "https" | "http")
            || !url.username().is_empty()
            || url.password().is_some()
            || candidate.url.chars().any(|c| c.is_control() || c == '\\')
        {
            continue;
        }
        let Some(host) = url.host_str() else { continue };
        let domain = host.trim_end_matches('.').to_owned();
        let kind = source_for_host(&domain);

        // Ignore fragments, common tracking fields, protocol/default-port and
        // trailing-slash variants for identity only: keep the published URL.
        let host = host.trim_end_matches('.');
        let host = host.strip_prefix("www.").unwrap_or(host);
        let path = url.path().trim_end_matches('/');
        let mut query_pairs: Vec<_> = url.query_pairs().filter(|(k, _)| !tracking(k)).collect();
        // Stable sort preserves the order of repeated keys.
        query_pairs.sort_by(|(a, _), (b, _)| a.cmp(b));
        let key = (
            host.to_owned(),
            url.port(),
            path.to_owned(),
            query_pairs
                .into_iter()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect::<Vec<_>>(),
        );

        let title: HashSet<_> = words(&crate::auto_policy::fold(&candidate.title)).collect();
        let path_words: HashSet<_> = words(&crate::auto_policy::fold(path)).collect();
        let snippet: HashSet<_> = words(&crate::auto_policy::fold(&candidate.snippet)).collect();
        let mut coverage = 0;
        let mut relevance = 0;
        for term in &query_terms {
            let points = if title.contains(term) {
                8
            } else if path_words.contains(term) {
                5
            } else if snippet.contains(term) {
                4
            } else {
                0
            };
            coverage += usize::from(points > 0);
            relevance += points;
        }
        // Authority is only a small bonus, never a substitute for a hit.
        let bonus = if coverage > 0 {
            kind.bonus() + focus.priority(kind)
        } else {
            0
        };
        let score = (coverage, relevance + bonus);
        rows.push((
            score,
            key,
            Ranked {
                candidate,
                source: kind,
                domain,
            },
        ));
    }
    // Strongest duplicate wins. Only equally scored, relevant cards compete
    // for publisher exposure; an unrelated host never jumps a stronger hit.
    rows.sort_by_key(|(score, _, _)| Reverse(*score));
    let mut seen = HashSet::new();
    let mut ranked: Vec<_> = rows
        .into_iter()
        .filter_map(|(score, key, row)| seen.insert(key).then_some((score, row)))
        .collect();
    let mut exposure: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    while out.len() < 8 && !ranked.is_empty() {
        let score = ranked[0].0;
        let index = if score.0 == 0 {
            0 // No lexical signal: retain provider order.
        } else {
            ranked
                .iter()
                .take_while(|(s, _)| *s == score)
                .enumerate()
                .min_by_key(|(_, (_, r))| {
                    exposure
                        .get(r.domain.strip_prefix("www.").unwrap_or(&r.domain))
                        .copied()
                        .unwrap_or(0)
                })
                .map_or(0, |(i, _)| i)
        };
        let (_, row) = ranked.remove(index);
        *exposure
            .entry(
                row.domain
                    .strip_prefix("www.")
                    .unwrap_or(&row.domain)
                    .to_owned(),
            )
            .or_default() += 1;
        out.push(row);
    }
    out
}

pub(crate) struct SanitizedQuery {
    pub text: String,
    pub redacted: bool,
    pub has_terms: bool,
}

pub(crate) fn sanitize_query(raw: &str) -> SanitizedQuery {
    static PATTERNS: LazyLock<[Regex; 5]> = LazyLock::new(|| {
        [
            // Redact unquoted values through whitespace; punctuation may be part of the secret.
            Regex::new(
                r#"(?i)\b(?:password|secret)\s*=\s*(?:"[^"\r\n]*(?:"|$)|'[^'\r\n]*(?:'|$)|[^\s]+)"#,
            )
            .unwrap(),
            Regex::new(
                r#"(?i)\bbearer[ \t]+(?:"[^"\r\n]*(?:"|$)|'[^'\r\n]*(?:'|$)|[a-z0-9_~.+/=-]+)"#,
            )
            .unwrap(),
            Regex::new(r"(?i)\b(?:sk-|ghp_)[a-z0-9_-]+").unwrap(),
            Regex::new(r"(?i)[\p{L}\p{N}._%+\-]+@(?:[\p{L}\p{N}\-]+\.)+\p{L}{2,}").unwrap(),
            // Unquoted Windows paths can contain spaces. Discard the suffix
            // instead of guessing where a private path name ends.
            Regex::new(
                r#"(?ix)
            "(?:file:/+|[a-z]:[\\/]|\\\\|\.\.?\\|~\\|%[a-z_][a-z0-9_]*%[\\/])[^"\r\n]*(?:"|$)
          | '(?:file:/+|[a-z]:[\\/]|\\\\|\.\.?\\|~\\|%[a-z_][a-z0-9_]*%[\\/])[^'\r\n]*(?:'|$)
          | (?:\bfile:/+|\b[a-z]:[\\/]|\.\.?\\|~\\|%[a-z_][a-z0-9_]*%[\\/]|\\\\)[^\r\n]*
        "#,
            )
            .unwrap(),
        ]
    });
    const MASK: &str = "[redigido]";
    let mut text = raw.to_owned();
    let mut redacted = false;
    for pattern in PATTERNS.iter() {
        if let std::borrow::Cow::Owned(replaced) = pattern.replace_all(&text, MASK) {
            text = replaced;
            redacted = true;
        }
    }
    let has_terms = words(&text.replace(MASK, " ")).next().is_some();
    SanitizedQuery {
        text,
        redacted,
        has_terms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, url: &str, snippet: &str) -> Candidate {
        Candidate {
            title: title.into(),
            url: url.into(),
            snippet: snippet.into(),
        }
    }

    #[test]
    fn focus_prioritizes_and_classifies_exact_hosts() {
        assert_eq!(Focus::parse(None), Ok(Focus::General));
        assert_eq!(Focus::parse(Some("docs")), Ok(Focus::Docs));
        assert_eq!(Focus::parse(Some("codigo")), Ok(Focus::Code));
        assert!(Focus::parse(Some("outro")).is_err());
        let values = || {
            vec![
                item("Rust", "https://doc.rust-lang.org/book/", ""),
                item("Rust", "https://github.com/rust-lang/rust", ""),
                item("Rust", "https://users.rust-lang.org/t/rust", ""),
                item("Rust", "https://doc.rust-lang.org.example.org/rust", ""),
            ]
        };
        assert_eq!(
            rank("rust", Focus::General, values())
                .iter()
                .map(|r| r.source.label())
                .collect::<Vec<_>>(),
            ["oficial", "repositorio", "comunidade", "geral"]
        );
        let docs = rank("rust", Focus::Docs, values());
        assert_eq!(docs.len(), 4);
        assert_eq!(docs[0].source, Source::Official);
        assert_eq!(docs[0].domain, "doc.rust-lang.org");
        let code = rank("rust", Focus::Code, values());
        assert_eq!(code.len(), 4);
        assert_eq!(code[0].source, Source::Repository);
        assert_eq!(source_for_host("www.rust-lang.org"), Source::Official);
    }

    #[test]
    fn relevance_wins_and_limit_is_stable() {
        let mut rows = vec![item(
            "Stable release",
            "https://doc.rust-lang.org/stable/",
            "",
        )];
        for i in 0..10 {
            rows.push(item(
                "Rust ownership",
                &format!("https://example.org/guide/{i}"),
                "",
            ));
        }
        let rows = rank("Rust ownership", Focus::General, rows);
        assert_eq!(rows.len(), 8);
        assert!(rows[0].candidate.url.ends_with("/0"));
        assert!(rows[7].candidate.url.ends_with("/7"));
    }

    #[test]
    fn dedup_keeps_best_hit_and_distinct_query_values() {
        let rows = rank(
            "rust",
            Focus::General,
            vec![
                item(
                    "Guide",
                    "http://WWW.example.org:80/book/?lang=pt&v=2&utm_source=search#toc",
                    "",
                ),
                item("Rust", "https://example.org/book?v=2&lang=pt", ""),
                item("Rust", "https://example.org/book?v=3&lang=pt", ""),
            ],
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].candidate.title, "Rust");
        assert!(rows[1].candidate.url.contains("v=3"));
    }

    #[test]
    fn equal_relevant_cards_do_not_starve_other_hosts_before_the_cutoff() {
        let mut rows: Vec<_> = (0..9)
            .map(|i| {
                item(
                    "product catalog",
                    &format!(
                        "https://{}editorial.example/a{i}",
                        if i % 2 == 0 { "www." } else { "" }
                    ),
                    "",
                )
            })
            .collect();
        rows.push(item(
            "product catalog",
            "https://second.example/catalog",
            "",
        ));
        rows.push(item("product catalog", "https://third.example/catalog", ""));
        rows.push(item(
            "nothing relevant",
            "https://unrelated.example/page",
            "",
        ));
        let ranked = rank("product catalog", Focus::General, rows);
        assert_eq!(ranked.len(), 8);
        assert!(ranked[0].candidate.url.ends_with("/a0"));
        assert_eq!(ranked[1].domain, "second.example");
        assert_eq!(ranked[2].domain, "third.example");
        assert!(!ranked.iter().any(|r| r.domain == "unrelated.example"));
        assert!(ranked[3].candidate.url.ends_with("/a1"));
    }

    #[test]
    fn diversity_never_buys_a_lower_tier_or_changes_zero_hit_ties() {
        let mut rows = vec![
            item("alpha beta", "https://a.example/1", ""),
            item("alpha beta", "https://www.a.example/2", ""),
            item("alpha", "https://b.example/b", ""),
        ];
        rows.push(item("other", "https://d.example/c", ""));
        let a = rank("alpha beta", Focus::General, rows);
        assert!(a[1].candidate.url.ends_with("/2"));
        assert_eq!(a[2].domain, "b.example");
        let b = rank(
            "semantics",
            Focus::General,
            vec![
                item("x", "https://a.example/x", ""),
                item("y", "https://a.example/y", ""),
                item("z", "https://b.example/z", ""),
            ],
        );
        assert_eq!(
            b.iter()
                .map(|r| r.candidate.title.as_str())
                .collect::<Vec<_>>(),
            ["x", "y", "z"]
        );
    }

    #[test]
    fn portuguese_accents_only_affect_local_matching() {
        for q in [
            "catalogo de cafe",
            "cat\u{00e1}logo de caf\u{00e9}",
            "cata\u{0301}logo de cafe\u{0301}",
        ] {
            let rows = rank(
                q,
                Focus::General,
                vec![
                    item("Cafe", "https://first.example/page", ""),
                    item(
                        "Cat\u{00e1}logo de caf\u{00e9}",
                        "https://second.example/page",
                        "",
                    ),
                ],
            );
            assert_eq!(rows[0].domain, "second.example");
            assert_eq!(rows[0].candidate.title, "Cat\u{00e1}logo de caf\u{00e9}");
            assert_eq!(sanitize_query(q).text, q);
        }
    }
    #[test]
    fn redacts_sensitive_text_and_preserves_useful_query() {
        let result = sanitize_query(
            r#"Rust erro "C:\Users\Pessoa Nome\arquivo.rs" privado@example.org sk-proj-EXEMPLO ghp_EXEMPLO Authorization: Bearer EXEMPLO.a+/= password='segredo com espacos' secret=oculto ownership"#,
        );
        assert!(result.redacted && result.has_terms);
        for raw in [
            "Pessoa",
            "arquivo.rs",
            "privado",
            "EXEMPLO",
            "segredo",
            "oculto",
        ] {
            assert!(!result.text.contains(raw), "redaction missed {raw}");
        }
        assert!(result.text.starts_with("Rust erro "));
        assert!(result.text.ends_with(" ownership"));
        let only_path = sanitize_query(r"\\server\pasta reservada\segredo.rs");
        assert_eq!(only_path.text, "[redigido]");
        assert!(!only_path.has_terms);
        assert_eq!(
            sanitize_query(r"link D:\Minha Pasta\arquivo.rs").text,
            "link [redigido]"
        );
        let normal = sanitize_query("Rust cargo test");
        assert_eq!(normal.text, "Rust cargo test");
        assert!(!normal.redacted);
    }
}
