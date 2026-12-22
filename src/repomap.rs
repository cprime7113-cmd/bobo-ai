//! Bounded, local structural navigation. This is a lexical sketch, not an AST.
use crate::{Result, chat, windows::regular};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher},
    fs,
    hash::{Hash, Hasher},
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime},
};

const DEFAULT_BYTES: usize = 8_000;
const MAX_BYTES: usize = 24_000;
const MAX_FILE: usize = 512 * 1024;
const MAX_READ: usize = 24 * 1024 * 1024;
const MAX_FILES: usize = 800;
const MAX_ENTRIES: usize = 8_000;
const MAX_TOKENS: usize = 50_000;
const MAX_SYMBOLS: usize = 400;
const MAX_REFS: usize = 1_200;

#[derive(Clone, Default)]
pub(crate) struct Cache {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Default)]
struct Inner {
    root: PathBuf,
    files: BTreeMap<PathBuf, Arc<Indexed>>,
    last: String,
    last_paths: Vec<PathBuf>,
}

pub(crate) struct MapReport {
    pub text: String,
    pub files: usize,
    pub symbols: usize,
    pub elapsed_ms: u128,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Lang {
    Rust,
    Slint,
    Ecma,
    Python,
    Go,
}

impl Lang {
    fn from_path(p: &Path) -> Option<Self> {
        match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "rs" => Some(Self::Rust),
            "slint" => Some(Self::Slint),
            "ts" | "tsx" | "js" | "jsx" => Some(Self::Ecma),
            "py" => Some(Self::Python),
            "go" => Some(Self::Go),
            _ => None,
        }
    }
}

struct Indexed {
    bytes: usize,
    mtime: Option<SystemTime>,
    sha256: [u8; 32],
    data: Arc<Sketch>,
}

#[derive(Default)]
struct Sketch {
    symbols: Vec<Symbol>,
    refs: BTreeSet<u64>,
    limited: bool,
}

struct Symbol {
    line: usize,
    kind: &'static str,
    name: String,
    target: Option<String>,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    word: &'a str,
    line: usize,
}

fn canceled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Mapa cancelado.".into());
    }
    Ok(())
}

fn blocked(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    chat::sensitive(Path::new(name))
        || lower.starts_with('.')
        || matches!(
            lower.as_str(),
            "target"
                | "node_modules"
                | "dist"
                | "build"
                | "venv"
                | "__pycache__"
                | "vendor"
                | "coverage"
                | "artifacts"
                | "conhecimento"
                | "historico"
                | "memorias"
                | "backups"
        )
        || lower.contains("private_key")
        || lower.contains("private-key")
        || lower.ends_with(".min.js")
        || lower.ends_with(".generated.js")
        || crate::web_rank::sanitize_query(name).redacted
        || name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

/// Holds the directory identity while children are opened by name. Do not
/// share DELETE, which would permit replacing or renaming a guarded directory.
fn guard_dir(path: &Path) -> std::io::Result<fs::File> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let attrs = file.metadata()?.file_attributes();
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 || attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Pasta invalida para o mapa.",
        ));
    }
    Ok(file)
}

fn guard_ancestors(root: &Path, relative: &Path) -> Result<Vec<fs::File>> {
    let mut handles = Vec::new();
    let mut prefix = PathBuf::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err("Pasta invalida para o mapa.".into());
        };
        if handles.len() >= 32 {
            return Err("Caminho excede a profundidade do mapa.".into());
        }
        prefix.push(name);
        let name = prefix.to_str().ok_or("Pasta invalida para o mapa.")?;
        let path = chat::safe(root, name)?;
        handles.push(guard_dir(&path)?);
        if chat::safe(root, name)? != path {
            return Err("Pasta mudou durante a indexacao.".into());
        }
    }
    Ok(handles)
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn selected(root: &Path, path: &str) -> Result<(PathBuf, PathBuf)> {
    let path = if path.is_empty() { "." } else { path };
    if path.len() > 1024
        || Path::new(path).components().any(|part| match part {
            Component::Normal(x) => x.to_str().is_none_or(blocked),
            Component::CurDir => false,
            _ => true,
        })
    {
        return Err("Pasta fora do escopo do mapa.".into());
    }
    let absolute = chat::safe(root, path)?;
    let relative = absolute
        .strip_prefix(root)
        .map_err(|_| "Pasta fora do escopo do mapa.")?
        .to_owned();
    let meta = absolute.symlink_metadata()?;
    if meta.file_attributes() & 0x400 != 0 || !meta.is_dir() {
        return Err("O mapa requer uma pasta regular do projeto.".into());
    }
    Ok((absolute, relative))
}

fn identifier(text: &str) -> bool {
    let mut chars = text.chars();
    text.len() <= 80
        && chars
            .next()
            .is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | '$'))
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
}

fn signature_name(text: &str) -> bool {
    identifier(text)
        && !chat::sensitive(Path::new(text))
        && !crate::web_rank::sanitize_query(text).redacted
}

fn reference_key(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn line_breaks(s: &[u8]) -> usize {
    s.iter().filter(|&&b| b == b'\n').count()
}

fn rust_raw(input: &[u8]) -> Option<usize> {
    let input = if input.starts_with(b"br") || input.starts_with(b"cr") {
        &input[1..]
    } else {
        input
    };
    if input.first() != Some(&b'r') {
        return None;
    }
    let hashes = input[1..].iter().take_while(|&&b| b == b'#').count();
    (input.get(hashes + 1) == Some(&b'"')).then_some(hashes)
}

fn raw_end(bytes: &[u8], mut i: usize, hashes: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b'"'
            && bytes
                .get(i + 1..i + 1 + hashes)
                .is_some_and(|s| s.iter().all(|&c| c == b'#'))
        {
            return i + 1 + hashes;
        }
        i += 1;
    }
    i
}

fn quoted_end(bytes: &[u8], mut i: usize, quote: u8, repeat: usize, escape: bool) -> usize {
    while i < bytes.len() {
        if escape && bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
        } else if bytes
            .get(i..i + repeat)
            .is_some_and(|x| x.iter().all(|&b| b == quote))
        {
            return i + repeat;
        } else {
            i += 1;
        }
    }
    i
}

fn ecma_regex_end(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut in_set = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' | b'\r' => return None,
            b'\\' => {
                if matches!(bytes.get(i + 1), None | Some(b'\n' | b'\r')) {
                    return None;
                }
                i += 1;
            }
            b'[' => in_set = true,
            b']' => in_set = false,
            b'/' if !in_set => {
                i += 1;
                while bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
                    i += 1;
                }
                return Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn lex(text: &str, lang: Lang) -> (Vec<Token<'_>>, bool) {
    let bytes = text.as_bytes();
    let mut tokens: Vec<Token<'_>> = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < bytes.len() {
        if tokens.len() == MAX_TOKENS {
            return (tokens, true);
        }
        let start = i;
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            line += usize::from(b == b'\n');
            i += 1;
            continue;
        }
        if (lang == Lang::Python && b == b'#')
            || (lang != Lang::Python && bytes[i..].starts_with(b"//"))
        {
            i += bytes[i..]
                .iter()
                .position(|&b| b == b'\n')
                .unwrap_or(bytes.len() - i);
            continue;
        }
        if lang != Lang::Python && bytes[i..].starts_with(b"/*") {
            i += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else if lang == Lang::Rust && bytes[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            line += line_breaks(&bytes[start..i]);
            continue;
        }
        if lang == Lang::Rust
            && let Some(hashes) = rust_raw(&bytes[i..])
        {
            let prefix = if b == b'r' { 2 } else { 3 };
            i = raw_end(bytes, i + prefix + hashes, hashes);
            line += line_breaks(&bytes[start..i]);
            continue;
        }
        if lang == Lang::Rust && b == b'\'' {
            let rest = &bytes[i + 1..];
            let n = rest
                .iter()
                .take_while(|&&c| c.is_ascii_alphanumeric() || c == b'_')
                .count();
            if n > 0 && rest.get(n) != Some(&b'\'') {
                i += n + 1;
                continue;
            }
        }
        if matches!(b, b'"' | b'\'') || b == b'\x60' && matches!(lang, Lang::Ecma | Lang::Go) {
            let repeat = if lang == Lang::Python && bytes.get(i..i + 3).is_some_and(|s| s == [b; 3])
            {
                3
            } else {
                1
            };
            i = quoted_end(
                bytes,
                i + repeat,
                b,
                repeat,
                !(lang == Lang::Go && b == b'\x60'),
            );
            line += line_breaks(&bytes[start..i]);
            continue;
        }
        if lang == Lang::Ecma
            && b == b'/'
            && tokens.last().is_none_or(|last| {
                matches!(
                    last.word,
                    "=" | ":" | "(" | "[" | "," | "return" | ">" | ";"
                )
            })
            && let Some(end) = ecma_regex_end(bytes, i + 1)
        {
            i = end;
            continue;
        }
        let ch = text[i..].chars().next().expect("lexer character");
        i += ch.len_utf8();
        if ch.is_alphanumeric() || matches!(ch, '_' | '$') {
            while let Some(next) = text[i..].chars().next() {
                if !next.is_alphanumeric() && !matches!(next, '_' | '$') {
                    break;
                }
                i += next.len_utf8();
            }
        }
        tokens.push(Token {
            word: &text[start..i],
            line,
        });
    }
    (tokens, false)
}

fn word<'a>(tokens: &[Token<'a>], i: usize) -> &'a str {
    tokens.get(i).map_or("", |t| t.word)
}

fn skip_group(tokens: &[Token<'_>], start: usize, open: &str, close: &str) -> usize {
    if word(tokens, start) != open {
        return start;
    }
    let mut depth = 0usize;
    for i in start..tokens.len().min(start + 64) {
        let w = word(tokens, i);
        if w == open {
            depth += 1;
        } else if w == close {
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        }
    }
    tokens.len()
}

fn preceding(tokens: &[Token<'_>], i: usize, kind: &str) -> bool {
    tokens[..i]
        .iter()
        .rev()
        .take(8)
        .take_while(|t| t.line == tokens[i].line && !matches!(t.word, ";" | "{" | "}" | "="))
        .any(|t| t.word == kind)
}

fn is_syntax(name: &str) -> bool {
    matches!(
        name,
        "where"
            | "pub"
            | "for"
            | "fn"
            | "async"
            | "move"
            | "const"
            | "impl"
            | "struct"
            | "enum"
            | "trait"
            | "type"
            | "class"
            | "function"
            | "import"
            | "export"
    )
}

fn push_symbol(
    sketch: &mut Sketch,
    token: Token<'_>,
    kind: &'static str,
    name: &str,
    target: Option<&str>,
) {
    if sketch.symbols.len() >= MAX_SYMBOLS {
        sketch.limited = true;
    } else if signature_name(name) && !is_syntax(name) {
        sketch.symbols.push(Symbol {
            line: token.line,
            kind,
            name: name.to_owned(),
            target: target
                .filter(|t| signature_name(t) && !is_syntax(t))
                .map(str::to_owned),
        });
    }
}

fn scan(text: &str, lang: Lang) -> Sketch {
    let (tokens, limited) = lex(text, lang);
    let mut result = Sketch {
        limited,
        ..Sketch::default()
    };
    for (i, t) in tokens.iter().copied().enumerate() {
        if identifier(t.word) {
            let key = reference_key(t.word);
            if result.refs.len() < MAX_REFS {
                result.refs.insert(key);
            } else if !result.refs.contains(&key) {
                result.limited = true;
            }
        }
        let next = word(&tokens, i + 1);
        let before = i.checked_sub(1).map_or("", |idx| word(&tokens, idx));
        let public = |kind, vis| {
            if preceding(&tokens, i, "pub") {
                vis
            } else {
                kind
            }
        };
        let exported = |kind, vis| {
            if preceding(&tokens, i, "export") {
                vis
            } else {
                kind
            }
        };
        let mut name = next;
        let mut target = None;
        let kind = match lang {
            Lang::Rust => match t.word {
                "mod" => public("mod", "pub mod"),
                "struct" => public("struct", "pub struct"),
                "enum" => public("enum", "pub enum"),
                "trait" => public("trait", "pub trait"),
                "fn" => public("fn", "pub fn"),
                "type" => public("type", "pub type"),
                "const" if !matches!(next, "fn" | "unsafe" | "async" | "extern") => {
                    public("const", "pub const")
                }
                "impl" if !matches!(before, ">" | "-" | ":" | "=" | "(" | "<" | "+") => {
                    let first = skip_group(&tokens, i + 1, "<", ">");
                    name = word(&tokens, first);
                    target = (first + 1..tokens.len().min(first + 25))
                        .take_while(|&ix| !matches!(word(&tokens, ix), "{" | ";" | "where"))
                        .find(|&ix| word(&tokens, ix) == "for")
                        .map(|ix| word(&tokens, ix + 1));
                    "impl"
                }
                _ => continue,
            },
            Lang::Slint => match t.word {
                "component" => exported("component", "export component"),
                "struct" => exported("struct", "export struct"),
                "global" => exported("global", "export global"),
                "callback" => "callback",
                "property" => {
                    name = word(&tokens, skip_group(&tokens, i + 1, "<", ">"));
                    "property"
                }
                "import" | "export" if next == "{" => {
                    for j in i + 2..tokens.len().min(i + 30) {
                        let imported = word(&tokens, j);
                        if imported == "}" {
                            break;
                        }
                        if !matches!(imported, "as" | "from") {
                            push_symbol(
                                &mut result,
                                t,
                                if t.word == "import" {
                                    "import"
                                } else {
                                    "export"
                                },
                                imported,
                                None,
                            );
                        }
                    }
                    continue;
                }
                _ => continue,
            },
            Lang::Ecma => match t.word {
                "class" => exported("class", "export class"),
                "interface" => exported("interface", "export interface"),
                "type" if !matches!(before, "import" | "{") => exported("type", "export type"),
                "function" => {
                    if next == "*" {
                        name = word(&tokens, i + 2);
                    }
                    exported("function", "export function")
                }
                "const" | "let" | "var" if preceding(&tokens, i, "export") => {
                    let end = tokens.len().min(i + 40);
                    if !(i + 2..end)
                        .take_while(|&ix| !matches!(word(&tokens, ix), ";" | "export"))
                        .any(|ix| word(&tokens, ix) == "=" && word(&tokens, ix + 1) == ">")
                    {
                        continue;
                    }
                    "export arrow"
                }
                "export" if next == "{" => {
                    for j in i + 2..tokens.len().min(i + 30) {
                        let item = word(&tokens, j);
                        if item == "}" {
                            break;
                        }
                        if !matches!(item, "as" | "type") {
                            push_symbol(&mut result, t, "export", item, None);
                        }
                    }
                    continue;
                }
                _ => continue,
            },
            Lang::Python => match t.word {
                "class" => "class",
                "def" if before == "async" => "async def",
                "def" => "def",
                _ => continue,
            },
            Lang::Go => match t.word {
                "type" => "type",
                "func" => {
                    let name_pos = skip_group(&tokens, i + 1, "(", ")");
                    if word(&tokens, name_pos + 1) != "(" {
                        continue;
                    }
                    name = word(&tokens, name_pos);
                    "func"
                }
                _ => continue,
            },
        };
        push_symbol(&mut result, t, kind, name, target);
    }
    result
}

struct Walk {
    files: Vec<(PathBuf, Arc<Indexed>)>,
    visited: usize,
    read_budget: usize,
    partial: bool,
    reused: usize,
}

fn index_file(
    root: &Path,
    relative: &Path,
    lang: Lang,
    cache: &Inner,
    state: &mut Walk,
) -> Option<Arc<Indexed>> {
    let name = relative.to_str()?;
    let path = chat::safe(root, name).ok()?;
    let file = regular(&path).ok()?;
    let metadata = file.metadata().ok()?;
    let bytes = usize::try_from(metadata.len()).ok()?;
    if bytes > MAX_FILE {
        state.partial = true;
        return None;
    }
    let mtime = metadata.modified().ok();
    let prior = cache.files.get(relative);
    // Hash after reading every bounded input. Reuse the sketch by digest, even
    // when the mtime changed, and detect edits preserving both size and mtime.
    let read_size = bytes.checked_add(1)?;
    if state.read_budget < read_size {
        state.partial = true;
        return None;
    }
    state.read_budget -= read_size;
    let mut raw = Vec::with_capacity(bytes);
    file.take(read_size as u64).read_to_end(&mut raw).ok()?;
    if raw.len() != bytes || raw.contains(&0) {
        return None;
    }
    let sha256: [u8; 32] = Sha256::digest(&raw).into();
    if let Some(cached) = prior.filter(|old| old.sha256 == sha256) {
        state.reused += 1;
        if cached.bytes == bytes && cached.mtime == mtime {
            return Some(cached.clone());
        }
        return Some(Arc::new(Indexed {
            bytes,
            mtime,
            sha256,
            data: cached.data.clone(),
        }));
    }
    let text = std::str::from_utf8(&raw)
        .ok()?
        .trim_start_matches('\u{feff}');
    let data = Arc::new(scan(text, lang));
    state.partial |= data.limited;
    Some(Arc::new(Indexed {
        bytes,
        mtime,
        sha256,
        data,
    }))
}

fn focus_words(focus: Option<&str>) -> Vec<String> {
    let text = focus.unwrap_or_default();
    text.char_indices()
        .nth(400)
        .map_or(text, |(i, _)| &text[..i])
        .split(|ch: char| !ch.is_alphanumeric() && !matches!(ch, '_' | '-'))
        .filter(|word| !word.is_empty())
        .take(16)
        .map(str::to_lowercase)
        .collect()
}

fn focus_matches(s: &str, focus: &[String]) -> u32 {
    if focus.is_empty() {
        return 0;
    }
    let s = s.to_lowercase();
    focus
        .iter()
        .filter(|word| s.contains(word.as_str()))
        .count() as u32
}

fn render(
    files: &[(PathBuf, Arc<Indexed>)],
    focus: &[String],
    max_bytes: usize,
    partial: bool,
) -> (String, usize) {
    let mut counts: BTreeMap<u64, u32> = BTreeMap::new();
    for (_, f) in files {
        for key in &f.data.refs {
            *counts.entry(*key).or_default() += 1;
        }
    }
    let mut groups = Vec::new();
    let mut total_symbols = 0;
    for (path, file) in files {
        let relative = display_path(path);
        let path_score = 120u32 * focus_matches(&relative, focus);
        let mut rows: Vec<_> = file
            .data
            .symbols
            .iter()
            .map(|s| {
                let key = reference_key(&s.name);
                let cross = counts
                    .get(&key)
                    .copied()
                    .unwrap_or_default()
                    .saturating_sub(u32::from(file.data.refs.contains(&key)));
                let score =
                    400 * focus_matches(&s.name, focus) + 12 * focus_matches(s.kind, focus) + cross;
                (score, s)
            })
            .collect();
        total_symbols += rows.len();
        rows.sort_by(|(a, sa), (b, sb)| {
            b.cmp(a)
                .then(sa.line.cmp(&sb.line))
                .then(sa.name.cmp(&sb.name))
        });
        let central = rows.iter().take(10).map(|(score, _)| *score).sum::<u32>() + path_score;
        if !rows.is_empty() {
            groups.push((central, relative, rows));
        }
    }
    groups.sort_by(|(a, p, _), (b, q, _)| b.cmp(a).then(p.cmp(q)));
    let mut chosen = vec![Vec::<String>::new(); groups.len()];
    let mut used = 0;
    let mut shown_symbols = 0;
    let mut shown_files = 0;
    // Round-robin: central files appear first, but no single module consumes
    // the entire default budget before other languages become visible.
    let reserve = 120.min(max_bytes);
    let available = max_bytes - reserve;
    for row in 0..MAX_SYMBOLS {
        let mut any = false;
        for (index, (_, path, rows)) in groups.iter().enumerate() {
            let Some((_, symbol)) = rows.get(row) else {
                continue;
            };
            any = true;
            let target = symbol
                .target
                .as_ref()
                .map_or_else(String::new, |value| format!(" for {value}"));
            let entry = format!(
                "  [L{}] {} {}{}\n",
                symbol.line, symbol.kind, symbol.name, target
            );
            let heading = if chosen[index].is_empty() {
                path.len() + 2
            } else {
                0
            };
            if used + heading + entry.len() > available {
                continue;
            }
            if heading > 0 {
                shown_files += 1;
            }
            used += heading + entry.len();
            chosen[index].push(entry);
            shown_symbols += 1;
        }
        if !any || used + 20 > available {
            break;
        }
    }
    let mut output = String::with_capacity(used + reserve);
    for ((_, path, _), lines) in groups.iter().zip(chosen) {
        if lines.is_empty() {
            continue;
        }
        output.push('\n');
        output.push_str(path);
        output.push('\n');
        for line in lines {
            output.push_str(&line);
        }
    }
    let omitted_files = files.len() - shown_files;
    let omitted_symbols = total_symbols - shown_symbols;
    let suffix = if partial { " Varredura parcial." } else { "" };
    let footer =
        format!("Mapa: {shown_files}/{} arquivos. Omitidos: {omitted_files} arquivos, {omitted_symbols} simbolos.{suffix}\n",files.len());
    if output.len() + footer.len() <= max_bytes {
        output.insert_str(0,&footer);
    }
    (output, total_symbols)
}

impl Cache {
    pub(crate) fn map(
        &self,
        root: &Path,
        path: &str,
        focus: Option<&str>,
        max_bytes: usize,
        cancel: &AtomicBool,
    ) -> Result<MapReport> {
        let start = Instant::now();
        canceled(cancel)?;
        let canonical = chat::safe(root, ".")?;
        let _root_guard = guard_dir(&canonical)?;
        if chat::safe(root, ".")? != canonical {
            return Err("Raiz mudou durante a indexacao.".into());
        }
        let root = canonical;
        let (_, subtree) = selected(&root, path)?;
        let _selected_guards = guard_ancestors(&root, &subtree)?;
        let max_bytes = if max_bytes == 0 {
            DEFAULT_BYTES
        } else {
            max_bytes.min(MAX_BYTES)
        };
        let mut cache = self
            .inner
            .lock()
            .map_err(|_| "Cache de mapa indisponivel.")?;
        if cache.root != root {
            cache.root = root.clone();
            cache.files.clear();
        }
        let mut walk = Walk {
            files: Vec::new(),
            visited: 0,
            read_budget: MAX_READ,
            partial: false,
            reused: 0,
        };
        let mut todo = vec![(subtree.clone(), 0usize)];
        while let Some((directory, depth)) = todo.pop() {
            canceled(cancel)?;
            if walk.visited >= MAX_ENTRIES || walk.files.len() >= MAX_FILES {
                walk.partial = true;
                break;
            }
            let Ok(_directory_guards) = guard_ancestors(&root, &directory) else {
                walk.partial = true;
                continue;
            };
            let Some(dir_name) = directory.to_str() else {
                continue;
            };
            let Ok(absolute) = chat::safe(&root, dir_name) else {
                continue;
            };
            let Ok(entries) = fs::read_dir(absolute) else {
                walk.partial = true;
                continue;
            };
            let remaining = MAX_ENTRIES - walk.visited;
            let entries = entries.take(remaining + 1).collect::<Vec<_>>();
            walk.partial |= entries.len() > remaining;
            walk.visited += entries.len().min(remaining);
            let mut entries = entries
                .into_iter()
                .take(remaining)
                .flatten()
                .collect::<Vec<_>>();
            entries.sort_by_key(fs::DirEntry::file_name);
            for entry in entries.into_iter().rev() {
                canceled(cancel)?;
                if walk.files.len() >= MAX_FILES {
                    walk.partial = true;
                    break;
                }
                let name = entry.file_name();
                if name.to_str().is_none_or(blocked) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.file_attributes() & 0x400 != 0 {
                    continue;
                }
                let relative = directory.join(name);
                if meta.is_dir() {
                    if depth < 20 && todo.len() < MAX_ENTRIES {
                        todo.push((relative, depth + 1));
                    } else {
                        walk.partial = true;
                    }
                } else if meta.is_file()
                    && let Some(lang) = Lang::from_path(&relative)
                    && let Some(index) = index_file(&root, &relative, lang, &cache, &mut walk)
                {
                    walk.partial |= index.data.limited;
                    walk.files.push((relative, index));
                }
            }
        }
        canceled(cancel)?;
        let focus = focus_words(focus);
        let (text, symbols) = render(&walk.files, &focus, max_bytes, walk.partial);
        let elapsed_ms = start.elapsed().as_millis();
        let files = walk.files.len();
        cache.files.retain(|p, _| !p.starts_with(&subtree));
        if cache.files.len() + files > MAX_FILES {
            cache.files.clear();
        }
        cache.last_paths = walk.files.iter().map(|(path, _)| path.clone()).collect();
        cache.files.extend(walk.files);
        cache.last = format!(
            "Mapa: {files} arquivos, {symbols} simbolos em {elapsed_ms} ms ({} reaproveitados).",
            walk.reused
        );
        Ok(MapReport {
            text,
            files,
            symbols,
            elapsed_ms,
        })
    }

    // Only the last successful map. Names are hints, never proof of a binding.
    pub(crate) fn audit_targets(&self, root: &Path, names: &[String]) -> Vec<(String, String, usize)> {
        let Ok(cache) = self.inner.try_lock() else { return vec![] };
        if cache.root != root || names.is_empty() { return vec![]; }
        let mut hits = BTreeMap::<&str, Vec<_>>::new();
        for name in names.iter().take(48) {
            hits.entry(name).or_default();
        }
        for path in &cache.last_paths {
            let Some(file) = cache.files.get(path) else { continue };
            for symbol in &file.data.symbols {
                if let Some(items) = hits.get_mut(symbol.name.as_str())
                    && items.len() < 2
                {
                    items.push((path, symbol.line));
                }
            }
        }
        names.iter().take(48).filter_map(|name| {
            let [(path, line)] = hits.get(name.as_str())?.as_slice() else { return None };
            Some((name.clone(), display_path(path), *line))
        }).collect()
    }

    // Reuse the existing lexical index. No additional filesystem read.
    pub(crate) fn audit_references(&self, root: &Path, seen: &[(String,String,usize)]) -> Vec<(String,String)> {
        let Ok(cache) = self.inner.try_lock() else { return vec![] };
        if cache.root != root { return vec![]; }
        let mut refs = vec![];
        for (name, origin, _) in seen.iter().take(16) {
            let key = reference_key(name);
            let mut matches = cache.last_paths.iter().filter(|path| {
                cache.files.get(*path).is_some_and(|file| file.data.refs.contains(&key))
            }).map(|path| display_path(path)).filter(|path| path != origin && path.len() <= 180)
                .take(5).collect::<Vec<_>>();
            if matches.len() > 4 { continue; }
            matches.sort();
            for path in matches {
                refs.push((name.clone(), path));
                if refs.len() == 6 { return refs; }
            }
        }
        refs
    }

    pub(crate) fn status(&self) -> String {
        match self.inner.try_lock() {
            Ok(cache) if !cache.last.is_empty() => cache.last.clone(),
            Ok(_) => "Mapa: ainda nao indexado.".into(),
            Err(_) => "Mapa: indexacao em andamento.".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(sketch: &Sketch) -> Vec<(usize, &str, &str)> {
        sketch
            .symbols
            .iter()
            .map(|s| (s.line, s.kind, s.name.as_str()))
            .collect()
    }

    #[test]
    fn ecma_invalid_regex_cannot_consume_an_escaped_newline() {
        let result = scan(
            "const regex = /part\\\n tail/;\nexport function after() {}",
            Lang::Ecma,
        );
        assert_eq!(list(&result), vec![(3, "export function", "after")]);
    }
    #[test]
    fn recognizes_five_languages_and_ignores_literals_and_comments() {
        let rust = "// struct Fake;\npub struct Demo;\nconst TEXT: &str = r###\"fn Fake() {}\"###;\nimpl Trait for Demo {}\npub fn run<'a>(x: &'a str) {}";
        let rust = scan(rust, Lang::Rust);
        assert_eq!(
            list(&rust),
            vec![
                (2, "pub struct", "Demo"),
                (3, "const", "TEXT"),
                (4, "impl", "Trait"),
                (5, "pub fn", "run")
            ]
        );
        assert_eq!(rust.symbols[2].target.as_deref(), Some("Demo"));
        let slint = "import { Button } from \"std-widgets.slint\";\nexport component App {\n in property <string> label;\n callback ready();\n}";
        assert_eq!(
            list(&scan(slint, Lang::Slint)),
            vec![
                (1, "import", "Button"),
                (2, "export component", "App"),
                (3, "property", "label"),
                (4, "callback", "ready")
            ]
        );
        let ecma = "const re = /function ReFake/;\nexport interface Api {}\n/* export function Hidden() {} */\nexport const work = (x: string) => x;\nexport function send() {}";
        assert_eq!(
            list(&scan(ecma, Lang::Ecma)),
            vec![
                (2, "export interface", "Api"),
                (4, "export arrow", "work"),
                (5, "export function", "send")
            ]
        );
        let py = "\"\"\"class Fake: pass\nasync def fake(): pass\n\"\"\"\nclass Caixa:\n async def abrir(self): pass\n # def fake(): pass";
        assert_eq!(
            list(&scan(py, Lang::Python)),
            vec![(4, "class", "Caixa"), (5, "async def", "abrir")]
        );
        let go =
            "/* func Hidden() {} */\ntype Item struct{}\nfunc (i Item) Read() {}\nfunc Run(){}";
        assert_eq!(
            list(&scan(go, Lang::Go)),
            vec![(2, "type", "Item"), (3, "func", "Read"), (4, "func", "Run")]
        );
    }

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "gume-map-{}-{}",
                std::process::id(),
                crate::stamp()
            ));
            fs::create_dir(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn audit_targets_only_unique_names_in_last_map() {
        let t = Temp::new();
        let root = chat::safe(&t.0, ".").unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("main.rs"), "fn shared_name() { resolve_mode(); }").unwrap();
        fs::write(root.join("sub/lib.rs"), "fn shared_name() {}\nfn resolve_mode() {}").unwrap();
        let cache = Cache::default();
        let stop = AtomicBool::new(false);
        let names = ["shared_name".to_owned(), "resolve_mode".to_owned()];
        cache.map(&root, ".", None, 2000, &stop).unwrap();
        assert_eq!(cache.audit_targets(&root, &names), [("resolve_mode".into(), "sub/lib.rs".into(), 2)]);
        let targets = cache.audit_targets(&root, &names);
        assert_eq!(cache.audit_references(&root, &targets), [("resolve_mode".into(), "main.rs".into())]);
        assert!(cache.audit_references(&root.join("sub"), &targets).is_empty());
        assert!(cache.audit_targets(&root.join("sub"), &names).is_empty());
        fs::write(root.join("sub/lib.rs"), "fn alternate() {}").unwrap();
        cache.map(&root, "sub", None, 2000, &stop).unwrap();
        assert!(cache.audit_targets(&root, &names).is_empty());
        assert!(cache.audit_references(&root, &targets).is_empty());
    }

    #[test]
    fn fixture_covers_bounds_privacy_and_incremental_results() {
        let temp = Temp::new();
        fs::create_dir(temp.0.join("target")).unwrap();
        for (name, source) in [
            ("main.rs", "pub fn Entrada() { Item(); }"),
            ("model.rs", "pub struct Item {}"),
            ("visao.slint", "export component VisÔö£├║o {}"),
            ("target/copied.rs", "struct Artefato"),
            ("secrets-ignored.rs", "struct Privado"),
            (".env", "struct Privado"),
        ] {
            fs::write(temp.0.join(name), source).unwrap();
        }
        fs::write(temp.0.join("oversize.rs"), vec![b' '; MAX_FILE + 1]).unwrap();
        fs::write(temp.0.join("alias.rs"), "pub struct Hardlink").unwrap();
        fs::hard_link(temp.0.join("alias.rs"), temp.0.join("alias2.rs")).unwrap();
        let cancel = AtomicBool::new(false);
        let cache = Cache::default();
        let got = cache.map(&temp.0, ".", Some("Item"), 410, &cancel).unwrap();
        assert_eq!(got.files, 3);
        assert_eq!(got.symbols, 3);
        assert!(got.text.len() <= 410);
        assert!(got.text.contains("[L1] pub struct Item"));
        assert!(!got.text.contains("Artefato"));
        assert!(!got.text.contains("Privado"));
        assert!(!got.text.contains("Hardlink"));
        let warm = cache.map(&temp.0, ".", Some("Item"), 410, &cancel).unwrap();
        assert_eq!(warm.text, got.text);
        assert!(cache.status().contains("3 reaproveitados"));
        assert!(cache.map(&temp.0, "target", None, 200, &cancel).is_err());
        assert!(
            cache
                .map(&temp.0, ".", None, 13, &cancel)
                .unwrap()
                .text
                .len()
                <= 13
        );
        fs::write(temp.0.join("model.rs"), "pub struct Novo {}").unwrap();
        let updated = cache.map(&temp.0, ".", Some("Novo"), 410, &cancel).unwrap();
        assert!(updated.text.contains("[L1] pub struct Novo"));
        cancel.store(true, Ordering::Relaxed);
        assert!(cache.map(&temp.0, ".", None, 0, &cancel).is_err());
    }

    #[test]
    fn synthetic_map_workload_reports_elapsed_time() {
        let temp = Temp::new();
        for i in 0..160 {
            let (ext, code) = match i % 5 {
                0 => (
                    "rs",
                    format!("pub struct Item{i};\npub fn usage() {{ Shared; }}"),
                ),
                1 => ("ts", format!("export function Item{i}() {{ Shared(); }}")),
                2 => ("py", format!("class Item{i}:\n def call(self): Shared()")),
                3 => ("go", format!("type Item{i} struct{{}}")),
                _ => ("slint", format!("export component Item{i} {{}}")),
            };
            fs::write(temp.0.join(format!("fixture-{i}.{ext}")), code).unwrap();
        }
        let cache = Cache::default();
        let cancel = AtomicBool::new(false);
        let cold = cache.map(&temp.0, ".", None, 0, &cancel).unwrap();
        let warm = cache.map(&temp.0, ".", None, 0, &cancel).unwrap();
        assert_eq!(cold.files, 160);
        assert_eq!(warm.files, cold.files);
        assert_eq!(warm.text, cold.text);
        assert!(cache.status().contains("160 reaproveitados"));
        assert!(
            warm.elapsed_ms < 10_000,
            "warm fixture took {} ms",
            warm.elapsed_ms
        );
        eprintln!(
            "mapa sintetico 160 arquivos: frio {} ms, quente {} ms",
            cold.elapsed_ms, warm.elapsed_ms
        );
    }

    #[test]
    #[ignore = "read-only smoke against the Gume checkout"]
    fn live_repo_map_gume() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let cancel = AtomicBool::new(false);
        let cache = Cache::default();
        let got = cache
            .map(root, "src", Some("app state component"), MAX_BYTES, &cancel)
            .unwrap();
        assert!(got.files > 5 && got.symbols > 50);
        assert!(got.text.len() <= MAX_BYTES);
        assert!(got.text.contains("src/app.rs"));
        assert!(got.text.contains("src/ui.slint"));
        let slint = fs::read_to_string(root.join("src/ui.slint")).unwrap();
        let line = slint
            .lines()
            .position(|l| l.contains("export component App"))
            .unwrap()
            + 1;
        assert!(
            got.text
                .contains(&format!("[L{line}] export component App"))
        );
        eprintln!(
            "Gume: {} arquivos, {} simbolos, {} ms",
            got.files, got.symbols, got.elapsed_ms
        );
    }
}
