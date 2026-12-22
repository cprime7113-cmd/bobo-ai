//! Bounded, non-executing HTML reader for technical references.
use super::{LazyLock, MAX, Regex, Target, entities, redirect};

#[path = "article_gate.rs"]
mod article_gate;

pub(super) fn article_read(html: &str, mime: &str, target: &Target) -> Option<crate::article_cards::ArticleRead> {
    article_gate::inspect(html, mime, &target.url, &target.path)
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    static ATTR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)\s+([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap()
    });
    ATTR.captures_iter(tag)
        .find(|c| c[1].eq_ignore_ascii_case(name))
        .and_then(|c| (2..=4).find_map(|i| c.get(i).map(|v| v.as_str())))
}
fn lang(tag: &str) -> Option<&str> {
    attr(tag, "class")?
        .split_whitespace()
        .find_map(|item| {
            item.strip_prefix("language-")
                .or_else(|| item.strip_prefix("lang-"))
        })
        .filter(|x| {
            x.len() <= 40
                && x.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+#_-".contains(c))
        })
}
fn line(out: &mut String) {
    if out.ends_with(' ') {
        out.pop();
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n')
    }
}
fn words(out: &mut String, text: &str, cell: bool) {
    for c in entities(text).chars() {
        if c.is_whitespace() {
            if !out.is_empty() && !out.ends_with([' ', '\n']) {
                out.push(' ')
            }
        } else if cell && c == '|' {
            out.push_str("\\|")
        } else if !c.is_control() {
            out.push(c)
        }
    }
}
fn fence(out: &mut String, code: &str, language: &str) {
    line(out);
    let ticks = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let mark = "`".repeat(3.max(ticks + 1));
    out.push_str(&format!(
        "{mark}{language}\n{}\n{mark}\n",
        code.trim_matches('\n')
    ));
}
fn markup_tokens() -> &'static Regex {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)<!--.*?(?:-->|\z)|</?[a-zA-Z!](?:[^<>"']|"[^"]*"|'[^']*')*>|[^<]+|<"#)
            .unwrap()
    });
    &TAG
}
/// Observable HTML structure only; never infer colors, spacing or appearance
/// from it or fetch CSS, JS, trackers, fonts or images. Empty JS shells stay empty.
pub(super) fn extract_design(html: &str, base: &Target) -> String {
    let body = extract(html, base);
    if !super::research::useful(&body) {
        return body;
    }
    let names = [
        "header", "nav", "main", "section", "h1", "h2", "ul", "table", "figure", "form", "footer",
    ];
    let mut counts = [0usize; 11];
    let mut skip = String::new();
    for token in markup_tokens().find_iter(html).take(40_000) {
        let tag = token.as_str();
        if !tag.starts_with('<') || tag.starts_with("<!") {
            continue;
        }
        let closing = tag.starts_with("</");
        let name = tag
            .trim_start_matches(['<', '/'])
            .split([' ', '\t', '\n', '\r', '>', '/'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if !skip.is_empty() {
            if closing && name == skip {
                skip.clear()
            };
            continue;
        }
        if !closing
            && matches!(
                name.as_str(),
                "script" | "style" | "template" | "svg" | "head" | "iframe" | "noscript"
            )
        {
            if !tag.ends_with("/>") {
                skip = name
            };
            continue;
        }
        if !closing && let Some(i) = names.iter().position(|n| *n == name) {
            counts[i] += 1;
        }
    }
    let facts = names
        .iter()
        .zip(counts)
        .filter(|(_, n)| *n > 0)
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>();
    if facts.is_empty() {
        body
    } else {
        format!(
            "Estrutura observada no HTML (não é captura visual): {}.\n{body}",
            facts.join(", ")
        )
    }
}
pub(super) fn extract(html: &str, base: &Target) -> String {
    let mut out = String::new();
    let mut skip = String::new();
    let mut depth = 0usize;
    let mut lists: Vec<usize> = vec![];
    let mut link = None;
    let mut block = "";
    let mut code = String::new();
    let mut language = "";
    let mut row = None;
    let mut first = true;
    let mut cells = 0;
    let mut quote = false;
    let mut main = None;
    for m in markup_tokens().find_iter(html) {
        if out.len() > MAX * 2 {
            break;
        }
        let tag = m.as_str();
        if tag.starts_with("<!") {
            continue;
        }
        if tag == "<" || !tag.starts_with('<') {
            if !skip.is_empty() {
                continue;
            }
            if !block.is_empty() {
                code.push_str(&entities(tag))
            } else {
                if quote && out.ends_with('\n') && !tag.trim().is_empty() {
                    out.push_str("> ")
                }
                words(&mut out, tag, row.is_some())
            }
            continue;
        }
        let close = tag.starts_with("</");
        let name = tag
            .trim_start_matches(['<', '/'])
            .split([' ', '\t', '\n', '\r', '>', '/'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let n = name.as_str();
        if !skip.is_empty() {
            if n == skip {
                if close {
                    depth -= 1;
                    if depth == 0 {
                        skip.clear()
                    }
                } else if !matches!(n, "script" | "style") && !tag.ends_with("/>") {
                    depth += 1
                }
            }
            continue;
        }
        if !close
            && matches!(
                n,
                "script"
                    | "style"
                    | "noscript"
                    | "svg"
                    | "nav"
                    | "footer"
                    | "aside"
                    | "iframe"
                    | "head"
            )
        {
            if !tag.ends_with("/>") {
                skip = name;
                depth = 1
            }
            continue;
        }
        if !block.is_empty() {
            if close && n == block {
                fence(&mut out, &code, language);
                block = "";
                code.clear()
            } else if n == "code" && !close {
                language = lang(tag).unwrap_or(language)
            } else if n == "br" {
                code.push('\n')
            }
            continue;
        }
        match (n, close) {
            ("main", false) => {
                line(&mut out);
                main = Some(out.len())
            }
            ("main", true) => {
                if let Some(start) = main.take()
                    && let Some(text) = out.get(start..)
                    && !text.trim().is_empty()
                {
                    return text.trim().to_owned();
                }
            }

            ("pre", false) | ("code", false) if n == "pre" || lang(tag).is_some() => {
                block = if n == "pre" { "pre" } else { "code" };
                language = lang(tag).unwrap_or("")
            }
            ("code", _) => out.push('`'),
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", _) => {
                line(&mut out);
                if !close {
                    out.push_str(&"#".repeat((n.as_bytes()[1] - b'0') as usize));
                    out.push(' ')
                }
            }
            ("blockquote", _) => {
                line(&mut out);
                quote = !close;
                if quote {
                    out.push_str("> ")
                }
            }
            ("ul" | "ol", _) => {
                line(&mut out);
                if close {
                    lists.pop();
                } else if lists.len() < 32 {
                    lists.push(usize::from(n == "ol"))
                }
            }
            ("li", false) => {
                line(&mut out);
                out.push_str(&"  ".repeat(lists.len().saturating_sub(1)));
                if let Some(i) = lists.last_mut().filter(|i| **i > 0) {
                    out.push_str(&format!("{i}. "));
                    *i += 1
                } else {
                    out.push_str("- ")
                }
            }
            ("a", false) => {
                link = attr(tag, "href")
                    .filter(|x| !x.starts_with('#') && !x.is_empty())
                    .and_then(|x| redirect(base, &entities(x)).ok())
                    .map(|x| x.url);
                if link.is_some() {
                    out.push('[')
                }
            }
            ("a", true) => {
                if let Some(url) = link.take() {
                    if out.ends_with("[ ") {
                        out.pop();
                        out.pop();
                        continue;
                    }
                    if out.ends_with('[') {
                        out.pop();
                        continue;
                    }
                    out.push_str(&format!("](<{}>)", url))
                }
            }
            ("table", _) => {
                line(&mut out);
                first = true
            }
            ("tr", false) => {
                line(&mut out);
                row = Some(out.len());
                cells = 0;
                out.push('|')
            }
            ("td" | "th", false) if row.is_some() => {
                cells += 1;
                out.push(' ')
            }
            ("td" | "th", true) if row.is_some() => {
                if out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(" |")
            }
            ("tr", true) => {
                if let Some(start) = row.take() {
                    if cells == 0 {
                        out.truncate(start)
                    } else {
                        out.push('\n');
                        if first {
                            out.push('|');
                            out.push_str(&" --- |".repeat(cells));
                            out.push('\n');
                            first = false
                        }
                    }
                }
            }
            ("p" | "br" | "div" | "section" | "article" | "hr" | "li", _) if row.is_none() => {
                line(&mut out)
            }
            _ => {}
        }
    }
    if !block.is_empty() {
        fence(&mut out, &code, language)
    }
    out.trim().to_owned()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn creative_structure_is_observed_not_rendered_and_never_loads_assets() {
        let t = super::super::target("https://example.org/store").unwrap();
        let html = "<head><script>fake <nav></script></head><header></header><nav>menu</nav><main><h1>Catálogo</h1><p>Página de exemplo com diversos itens, navegação clara e hierarquia textual legível para visitantes.</p><img src='/track.gif'></main><footer></footer>";
        let reading = extract_design(html, &t);
        assert!(
            reading.contains("nav: 1")
                && reading.contains("h1: 1")
                && reading.contains("não é captura visual")
        );
        assert!(!reading.contains("track.gif") && !reading.contains("fake"));
        assert!(!extract_design("<script>empty</script>", &t).contains("Estrutura observada"));
    }
    #[test]
    fn main_and_table() {
        let t = super::super::target("https://docs.rs/").unwrap();
        assert_eq!(
            extract(
                "<p>menu</p><main><table><tr><th>A|B</th></tr></table></main>noise",
                &t
            ),
            "| A\\|B |\n| --- |"
        );
    }
    #[test]
    fn technical() {
        let url = super::super::target("https://docs.rs/a").unwrap();
        let text = extract(
            r#"<nav>noise</nav><script>noise</script><!--noise--><h2>API</h2><ol><li>A</li><li>B</li></ol><ul><li>C</li></ul><blockquote>Note</blockquote><pre><code class="language-rust"><span>fn</span> main() {
    a &lt; b
}</code></pre><a href="/b">Link</a><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table><footer>noise</footer>"#,
            &url,
        );
        for part in [
            "## API",
            "1. A\n2. B",
            "- C",
            "> Note",
            "```rust\nfn main() {\n    a < b\n}\n```",
            "[Link](<https://docs.rs/b>)",
            "| A | B |\n| --- | --- |\n| 1 | 2 |",
        ] {
            assert!(text.contains(part), "{text}")
        }
        assert!(!text.contains("noise"));
    }
}
