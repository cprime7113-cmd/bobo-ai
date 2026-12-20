//! Display-only projection of a deliberately small CommonMark subset.
//! Offset events identify syntax in the ORIGINAL UTF-8 bytes; never forward
//! author HTML, link destinations, decoded entities, or parser text as markup.
use std::{cmp::Reverse, fmt::Write as _, ops::Range};

use pulldown_cmark::{CowStr, Event, Parser, Tag};
use slint::StyledText;

use super::{MAX_MIXED_BYTES, MAX_RUNS, TextRun, literal};

const MAX_EDITS: usize = 4096;
const MAX_DEPTH: usize = 96;
const RULE: &str = "────────────────";
enum View<'a> {
    Opaque,
    Mark(&'static str),
    Code(CowStr<'a>),
    Link(usize),
}
struct Edit<'a>(Range<usize>, View<'a>);

/// The original remains on the history block. Mutating the projection IDs
/// ensures the keyboard menu never offers a link hidden by inert markup.
pub(super) fn assistant(original: &str, runs: &mut [TextRun]) -> Option<StyledText> {
    let (markdown, used) = encode_prose(original, runs)?;
    let rich = StyledText::from_markdown(&markdown).ok()?;
    for (run, used) in runs.iter_mut().zip(used) {
        if !used {
            run.link_id = 0;
        }
    }
    Some(rich)
}

fn encode_prose(original: &str, runs: &[TextRun]) -> Option<(String, Vec<bool>)> {
    if original.len() > MAX_MIXED_BYTES || runs.len() > MAX_RUNS || original.contains('\u{e541}') {
        return None;
    }
    let mut verified = Vec::new();
    let mut pos = 0;
    for (i, run) in runs.iter().enumerate() {
        let visible = run.text.as_str();
        if !original[pos..].starts_with(visible) {
            return None;
        }
        let end = pos + visible.len();
        if run.link_id > 0 && end != pos {
            verified.push((pos..end, i));
        }
        pos = end;
    }
    if pos != original.len() {
        return None;
    }

    // Most chat bubbles are plain. Do not allocate a parsed tree/encoded
    // shadow for them, particularly when replaying completed turns.
    if verified.is_empty()
        && !original.bytes().any(|b| {
            matches!(
                b,
                b'*' | b'_' | b'>' | b'+' | b'-' | b'`' | b'#' | b'0'..=b'9'
            )
        })
    {
        return None;
    }
    let parser = Parser::new(original);
    let mut edits = Vec::new();
    for (_, def) in parser.reference_definitions().iter() {
        edits.push(Edit(def.span.clone(), View::Opaque));
        if edits.len() >= MAX_EDITS {
            return None;
        }
    }
    let mut anchor_start = None;
    let mut quote_ranges = Vec::<Range<usize>>::new();
    let mut depth = 0usize;
    // Unsupported link/image, HTML, and code blocks are atomic and literal,
    // including their labels. Never even use the URL reported by the parser.
    for (event, r) in parser.into_offset_iter() {
        if matches!(event, Event::Start(_)) {
            depth += 1;
        }
        match event {
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Start(
                Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_) | Tag::HtmlBlock,
            )
            | Event::Html(_) => edits.push(Edit(r, View::Opaque)),
            Event::InlineHtml(tag) => {
                let tag = tag.as_ref().trim();
                let anchor = tag.get(..2).is_some_and(|s| s.eq_ignore_ascii_case("<a"))
                    && tag[2..].starts_with(|c: char| c.is_ascii_whitespace() || c == '>');
                if anchor && !tag.ends_with("/>") {
                    anchor_start.get_or_insert(r.start);
                }
                if tag.eq_ignore_ascii_case("</a>")
                    && let Some(start) = anchor_start.take()
                {
                    edits.push(Edit(start..r.end, View::Opaque));
                }
                edits.push(Edit(r, View::Opaque));
            }
            Event::Start(tag @ (Tag::Emphasis | Tag::Strong)) => {
                let (width, marker) = if matches!(tag, Tag::Strong) {
                    (2, "**")
                } else {
                    (1, "*")
                };
                let text = &original[r.clone()];
                if text.len() >= width * 2
                    && text.as_bytes()[..width]
                        .iter()
                        .all(|b| matches!(b, b'_' | b'*'))
                    && text.as_bytes()[text.len() - width..]
                        .iter()
                        .all(|b| matches!(b, b'_' | b'*'))
                {
                    edits.push(Edit(r.start..r.start + width, View::Mark(marker)));
                    edits.push(Edit(r.end - width..r.end, View::Mark(marker)));
                }
            }
            Event::Start(Tag::Heading { .. }) => atx(original, r, &mut edits),
            Event::Start(Tag::Item) => {
                let text = &original[r.clone()];
                let count = text.bytes().take_while(u8::is_ascii_digit).count();
                let n = if text.starts_with(['-', '+', '*']) {
                    1
                } else if count > 0 && text[count..].starts_with(['.', ')']) {
                    count + 1
                } else {
                    0
                };
                if n == 1 {
                    edits.push(Edit(r.start..r.start + 1, View::Mark("•")));
                } else if n > 1 {
                    // Keep the exact user-written number and indentation.
                    edits.push(Edit(r.start + count..r.start + n, View::Mark("&#46;")));
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                if quote_ranges.last().is_none_or(|last| r.start >= last.end) {
                    quote_ranges.push(r);
                }
            }
            Event::Code(body) => edits.push(Edit(r, View::Code(body))),
            Event::Rule => {
                let len = original[r.clone()].trim_end_matches(['\r', '\n']).len();
                edits.push(Edit(r.start..r.start + len, View::Mark(RULE)));
            }
            _ => {}
        }
        if edits.len() + quote_ranges.len() > MAX_EDITS || depth > MAX_DEPTH {
            return None;
        }
    }
    // Replace quote gutters only inside a real block quote. Source line
    // endings are preserved, including CRLF. Nested gutters stay visible.
    if let Some(start) = anchor_start {
        edits.push(Edit(start..original.len(), View::Opaque));
    }
    for range in quote_ranges {
        let mut pos = range.start;
        for line in original[range].split_inclusive('\n') {
            let mut prefix = 0;
            let bytes = line.as_bytes();
            while prefix < bytes.len() && matches!(bytes[prefix], b' ' | b'>' | b'\t') {
                if bytes[prefix] == b'>' {
                    edits.push(Edit(pos + prefix..pos + prefix + 1, View::Mark("│")));
                }
                prefix += 1;
            }
            pos += line.len();
            if edits.len() > MAX_EDITS {
                return None;
            }
        }
    }

    for (r, idx) in &verified {
        edits.push(Edit(r.clone(), View::Link(*idx)));
    }
    if edits.iter().all(|e| matches!(e.1, View::Opaque)) {
        return None;
    }
    edits.sort_by_key(|Edit(r, view)| {
        (
            r.start,
            match view {
                View::Opaque => 0,
                View::Code(_) => 1,
                View::Link(_) => 2,
                View::Mark(_) => 3,
            },
            Reverse(r.end),
        )
    });

    let mut out = String::with_capacity(original.len());
    let mut used = vec![false; runs.len()];
    let mut changed = false;
    let mut cursor = 0;
    for Edit(r, view) in edits {
        if r.start < cursor {
            continue;
        }
        literal(&mut out, &original[cursor..r.start]);
        let bytes = &original[r.clone()];
        match view {
            View::Opaque => literal(&mut out, bytes),
            View::Mark(mark) => {
                out.push_str(mark);
                changed = true;
            }
            View::Link(idx) => {
                link(&mut out, bytes, runs[idx].link_id);
                used[idx] = true;
                changed = true;
            }
            View::Code(body) => {
                // Only a single delimiter surrounding exactly one already
                // verified path may become a hyperlink; never split code.
                if let Some((_, idx)) = verified.iter().find(|(path, _)| {
                    path.start == r.start + 1
                        && path.end + 1 == r.end
                        && bytes.starts_with('`')
                        && bytes.ends_with('`')
                        && &original[path.clone()] == body.as_ref()
                }) {
                    link(&mut out, &body, runs[*idx].link_id);
                    used[*idx] = true;
                } else {
                    // The recognized span is a complete CommonMark code token.
                    // Re-emit only its validated, balanced single-line syntax.
                    // Code payload is not HTML/Markdown; Slint code spans do
                    // not decode entities. A private format sentinel above
                    // fails closed for the entire block.
                    if bytes.contains(['\r', '\n']) {
                        literal(&mut out, &body);
                    } else {
                        out.push_str(bytes);
                    }
                }
                changed = true;
            }
        }
        cursor = r.end;
    }
    literal(&mut out, &original[cursor..]);
    changed.then_some((out, used))
}

/// Slint does not implement heading blocks. For a real, single-line ATX
/// heading only, use strong text and discard its verified delimiters. Setext,
/// hash-like filenames, and an empty heading remain literal.
fn atx(original: &str, range: Range<usize>, edits: &mut Vec<Edit<'_>>) {
    let raw = original[range.clone()].trim_end_matches(['\r', '\n']);
    let hashes = raw.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes)
        || !raw[hashes..].starts_with([' ', '\t'])
        || raw.contains(['\r', '\n'])
    {
        return;
    }
    let text = raw[hashes..].trim_start_matches([' ', '\t']);
    let start = raw.len() - text.len();
    let trimmed = raw.trim_end_matches([' ', '\t']);
    let before_hashes = trimmed.trim_end_matches('#');
    let body = if trimmed.len() > before_hashes.len() && before_hashes.ends_with([' ', '\t']) {
        before_hashes.trim_end_matches([' ', '\t'])
    } else {
        trimmed
    };
    if body.len() > start {
        edits.push(Edit(range.start..range.start + start, View::Mark("**")));
        edits.push(Edit(
            range.start + body.len()..range.start + raw.len(),
            View::Mark("**"),
        ));
    }
}

fn link(out: &mut String, visible: &str, id: i32) {
    out.push_str("[<u>");
    literal(out, visible);
    let _ = write!(out, "</u>]({id})");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, link_id: i32) -> TextRun {
        TextRun {
            text: text.into(),
            link_id,
        }
    }

    fn projection(input: &str, runs: &mut [TextRun]) -> StyledText {
        let rich = assistant(input, runs).expect("expected styled projection");
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            input
        );
        rich
    }

    #[test]
    fn native_weights_italics_and_inline_code_even_without_links() {
        for (raw, native) in [
            ("**peso**", "**peso**"),
            ("__peso__", "**peso**"),
            ("*leve*", "*leve*"),
            ("_leve_", "*leve*"),
            ("`Array<T>`", "`Array<T>`"),
            ("`[falso](41)`", "`[falso](41)`"),
            ("***ambos***", "***ambos***"),
        ] {
            let actual = projection(raw, &mut [run(raw, 0)]);
            assert_eq!(actual, StyledText::from_markdown(native).unwrap(), "{raw}");
            assert_ne!(actual, StyledText::from_plain_text(raw), "{raw}");
        }
    }

    #[test]
    fn prose_lists_quotes_rules_newlines_and_unicode_preserve_the_source() {
        let raw = "Oi, ação!\r\n\r\n- **um**\r\n- dois\r\n\r\n3. três\r\n\r\n> nota\r\n> outra\r\n\r\n---\r\nfim";
        let mut runs = [run(raw, 0)];
        let (out, _) = encode_prose(raw, &runs).unwrap();
        assert!(out.contains("•&#32;**um**"), "{out}");
        assert!(out.contains("3&#46;&#32;três"), "{out}");
        assert!(out.contains("│&#32;nota&#13;&#10;│&#32;outra"), "{out}");
        assert!(out.contains(RULE), "{out}");
        assert!(out.contains("&#13;&#10;&#13;&#10;"), "{out}");
        projection(raw, &mut runs);
    }

    #[test]
    fn aliases_html_reference_definitions_and_source_urls_never_become_links() {
        let before = "**ok** [";
        let middle = "](file:///D:/unsafe) <a href='https://outside.test'>";
        let after = "</a> ![x](https://outside.test/x) <script>alert(1)</script>\n\n[r]: ";
        let tail = "\n\n[leia][r] e https://example.test/path";
        let mut runs = [
            run(before, 0),
            run("index.html", 71),
            run(middle, 0),
            run("local.js", 72),
            run(after, 0),
            run("docs/a.txt", 73),
            run(tail, 0),
        ];
        let raw: String = runs.iter().map(|r| r.text.as_str()).collect();
        let (encoded, _) = encode_prose(&raw, &runs).unwrap();
        assert!(!encoded.contains("]("), "{encoded}");
        assert!(
            !encoded.contains("<a") && !encoded.contains("<script>"),
            "{encoded}"
        );
        projection(&raw, &mut runs);
        assert!(runs.iter().all(|r| r.link_id == 0));
    }

    #[test]
    fn only_a_whole_verified_inline_path_becomes_an_opaque_native_link() {
        let mut runs = vec![
            run("Veja `", 0),
            run("index.html", 24),
            run("`, `", 0),
            run("js/app.js", 25),
            run("`, `ausente.md` e ", 0),
            run(r"D:\pasta\index.html", 26),
            run(". `cargo test ", 0),
            run("src/lib.rs", 27),
            run("`", 0),
        ];
        let raw: String = runs.iter().map(|r| r.text.as_str()).collect();
        let (encoded, _) = encode_prose(&raw, &runs).unwrap();
        assert_eq!(encoded.matches("](").count(), 3, "{encoded}");
        assert!(encoded.contains("[<u>index&#46;html</u>](24)"));
        assert!(encoded.contains("[<u>js&#47;app&#46;js</u>](25)"));
        assert!(encoded.contains("`ausente.md`"));
        projection(&raw, &mut runs);
        assert_eq!(
            runs.iter()
                .filter(|r| r.link_id > 0)
                .map(|r| r.link_id)
                .collect::<Vec<_>>(),
            [24, 25, 26]
        );
    }

    #[test]
    fn inert_inside_fences_and_no_crossing_codecard_boundary() {
        let raw = "**antes**\n```rs\n**literal** [x](51) `index.html`\n```\n_depois_";
        let blocks = crate::history::blocks(raw);
        assert_eq!(blocks.len(), 3);
        assert!(!blocks[0].code && blocks[1].code && !blocks[2].code);
        assert_eq!(blocks[1].text, "**literal** [x](51) `index.html`\n");
        let before = "**antes**\n```rs\n**literal** `";
        let mut runs = [run(before, 0), run("index.html", 25), run("`", 0)];
        let input = format!("{before}index.html`");
        let (enc, _) = encode_prose(&input, &runs).unwrap();
        assert_eq!(enc.matches("**").count(), 2);
        assert!(!enc.contains("]("));
        projection(&input, &mut runs);
        assert_eq!(runs[1].link_id, 0);
    }

    #[test]
    fn verified_atx_headings_are_strong_without_promoting_html_or_destinations() {
        for raw in ["# Resultado", "### Resultado ###", "###### Resultado\r\n"] {
            let mut runs = [run(raw, 0)];
            let (encoded, _) = encode_prose(raw, &runs).unwrap();
            assert!(encoded.starts_with("**Resultado**"), "{encoded}");
            if !raw.ends_with('\n') {
                assert_eq!(
                    projection(raw, &mut runs),
                    StyledText::from_markdown("**Resultado**").unwrap()
                );
            }
        }
        for raw in ["####### grande", "#sem-espaço", "somente\n========="] {
            assert!(assistant(raw, &mut [run(raw, 0)]).is_none(), "{raw}");
        }
        let raw = "# [x](https://example.test) <i>texto</i>";
        let (encoded, _) = encode_prose(raw, &[run(raw, 0)]).unwrap();
        assert!(
            encoded.starts_with("**") && encoded.ends_with("**"),
            "{encoded}"
        );
        assert!(
            !encoded.contains("](") && !encoded.contains("<i>"),
            "{encoded}"
        );
    }

    #[test]
    fn plain_unmatched_entities_and_limits_fail_closed() {
        for raw in [
            "sem estilo",
            "**aberto",
            "<script>alert(1)</script>",
            "[clique](https://outside.test)",
            "&#42;xx&#42;",
            "\u{e541}**a**",
        ] {
            assert!(assistant(raw, &mut [run(raw, 0)]).is_none(), "{raw}");
        }
        assert!(assistant("**ok**", &mut [run("ok", 1)]).is_none());
        let big = "**x**".repeat(MAX_MIXED_BYTES / 5 + 1);
        assert!(assistant(&big, &mut [run(&big, 0)]).is_none());
        let dense = "**x** ".repeat(MAX_EDITS);
        assert!(assistant(&dense, &mut [run(&dense, 0)]).is_none());
    }
}
