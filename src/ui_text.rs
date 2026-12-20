use std::fmt::Write as _;

use slint::StyledText;

use crate::TextRun;

#[path = "prose.rs"]
mod prose;

pub(crate) fn assistant(original: &str, runs: &mut [TextRun]) -> Option<StyledText> {
    prose::assistant(original, runs)
}

const MAX_MIXED_BYTES: usize = 96 * 1024;
const MAX_RUNS: usize = 129;

/// Native Slint text with real inline hit testing, wrapping and mouse selection.
/// Raw text is never interpreted as markup. Only the renderer's opaque local
/// link IDs are placed in a destination; the application verifies them again.
pub(crate) fn styled(original: &str, runs: &[TextRun]) -> StyledText {
    let Some(encoded) = encode(original, runs) else {
        return StyledText::from_plain_text(original);
    };
    StyledText::from_markdown(&encoded).unwrap_or_else(|_| StyledText::from_plain_text(original))
}

fn encode(original: &str, runs: &[TextRun]) -> Option<String> {
    if original.len() > MAX_MIXED_BYTES || runs.len() > MAX_RUNS {
        return None;
    }
    let mut rest = original;
    let mut encoded = String::with_capacity(original.len());
    let mut linked = false;
    for run in runs {
        let visible = run.text.as_str();
        rest = rest.strip_prefix(visible)?;
        if run.link_id > 0 && !visible.is_empty() {
            linked = true;
            encoded.push_str("[<u>");
            literal(&mut encoded, visible);
            let _ = write!(encoded, "</u>]({})", run.link_id);
        } else {
            literal(&mut encoded, visible);
        }
    }
    (rest.is_empty() && linked).then_some(encoded)
}

/// Entity references bring punctuation and whitespace into the parsed text
/// without allowing CommonMark blocks, HTML, links or formatting from output.
/// In particular, a line starting with spaces or a bullet remains literal.
fn literal(out: &mut String, input: &str) {
    for ch in input.chars() {
        if ch.is_ascii_punctuation()
            || ch.is_ascii_whitespace()
            || ch.is_control()
            || ch == '\u{e541}'
        {
            let _ = write!(out, "&#{};", u32::from(ch));
        } else {
            out.push(ch);
        }
    }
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

    #[test]
    fn only_the_registered_path_generates_a_link() {
        let start = " [evil](https://example.org) <script>\n  - ";
        let path = r"D:\Café QA\índice & notas [1].html";
        let original = format!("{start}{path}, pronto.\n\n");
        let runs = [run(start, 0), run(path, 391), run(", pronto.\n\n", 0)];
        let actual = encode(&original, &runs).unwrap();
        assert_eq!(actual.matches("](").count(), 1);
        assert!(actual.contains("</u>](391)"));
        assert!(!actual.contains("<script>"));
        assert!(actual.contains("&#10;&#32;&#32;&#45;&#32;"));
        assert!(StyledText::from_markdown(&actual).is_ok());
    }

    #[test]
    fn malformed_or_unlinked_run_sets_fall_back_to_the_original() {
        assert!(encode("abc", &[run("x", 3)]).is_none());
        assert!(encode("abc", &[run("abc", 0)]).is_none());
        assert!(encode("abc", &[run("ab", 3)]).is_none());
    }
}
