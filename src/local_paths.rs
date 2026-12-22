//! Display-only recognition and handle-checked resolution of local Windows paths.
use crate::Result;
use std::{
    fs::{File, OpenOptions},
    io::{self, ErrorKind},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::*;

const SCAN_BYTES: usize = 16 * 1024;
const MAX_CANDIDATES: usize = 12;
const MAX_WIDE: usize = 247;
const MAX_PARTS: usize = 40;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Segment<'a> {
    pub text: &'a str,
    pub candidate: bool,
}
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Scope<'a> {
    pub conversation: Option<&'a Path>,
    pub task: Option<&'a Path>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    File,
    Directory,
}
pub(crate) struct Resolved {
    pub path: PathBuf,
    pub kind: Kind,
    identity: Identity,
    _guards: Vec<File>,
}
type Identity = (u32, u64);
impl Resolved {
    pub(crate) fn identity(&self) -> (u32, u64) {
        self.identity
    }
}
fn slash(c: char) -> bool {
    matches!(c, '/' | '\\')
}
fn forbidden(c: char) -> bool {
    c.is_control()
        || matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'
    |'\u{2060}'..='\u{206f}'|'\u{feff}'|'<'|'>'|'"'|'|'|'?'|'*'|':'|'%'|'$'|'!')
}
fn drive(s: &str) -> Option<u8> {
    match s.as_bytes() {
        [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic() => {
            Some(letter.to_ascii_uppercase())
        }
        _ => None,
    }
}
fn device(s: &str) -> bool {
    let stem = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|tail| {
            matches!(
                tail,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
#[derive(Clone, Copy)]
struct Parsed<'a> {
    volume: Option<u8>,
    components: &'a str,
}
fn syntax(raw: &str) -> Option<Parsed<'_>> {
    if raw.is_empty()
        || raw.len() > MAX_WIDE * 4
        || raw.encode_utf16().count() > MAX_WIDE
        || raw.starts_with(['/', '\\', ' ', '~', '!', '\'', '\x60', '+', '-'])
        || raw.ends_with(' ')
    {
        return None;
    }
    let volume = drive(raw);
    let components = if volume.is_some() { &raw[3..] } else { raw };
    if components.starts_with(['/', '\\']) {
        return None;
    }
    let parts = components.strip_suffix(slash).unwrap_or(components);
    if !(parts.is_empty() && volume.is_some())
        && parts.split(slash).enumerate().any(|(i, s)| {
            i >= MAX_PARTS
                || if s == "." || s == ".." {
                    volume.is_some()
                } else {
                    s.is_empty()
                        || s.starts_with(' ')
                        || s.ends_with([' ', '.'])
                        || s.chars().any(forbidden)
                        || device(s)
                }
        })
    {
        return None;
    }
    Some(Parsed {
        volume,
        components: parts,
    })
}
fn extension(s: &str) -> bool {
    let file = s.rsplit(slash).next().unwrap_or(s);
    file.rsplit_once('.').is_some_and(|(stem, suffix)| {
        !stem.is_empty()
            && (1..=12).contains(&suffix.len())
            && suffix.as_bytes()[0].is_ascii_alphabetic()
            && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}
fn command(s: &str) -> bool {
    let s = s.trim_start();
    let s = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .unwrap_or(s);
    let Some((first, _)) = s.split_once(char::is_whitespace) else {
        return false;
    };
    let head = first.to_ascii_lowercase();
    matches!(
        head.as_str(),
        "$" | ">"
            | "cargo"
            | "git"
            | "rustc"
            | "npm"
            | "npx"
            | "pnpm"
            | "node"
            | "python"
            | "python3"
            | "powershell"
            | "powershell.exe"
            | "pwsh"
            | "cmd"
            | "cmd.exe"
            | "curl"
            | "sh"
            | "bash"
            | "zsh"
            | "make"
            | "cmake"
            | "dotnet"
            | "go"
            | "pip"
            | "cd"
            | "dir"
            | "copy"
            | "move"
            | "rm"
            | "echo"
            | "type"
    ) || ["get-", "set-", "new-", "invoke-", "remove-"]
        .iter()
        .any(|p| head.starts_with(p))
        || s.get(..16)
            .is_some_and(|p| p.eq_ignore_ascii_case("executar comando"))
}
fn accepted(raw: &str, delimited: bool) -> bool {
    syntax(raw).is_some()
        && !command(raw)
        && (drive(raw).is_some()
            || raw.contains(slash)
            || extension(raw)
            || (delimited && raw != "." && raw != ".."))
}
fn fence(line: &str) -> Option<(u8, usize, bool)> {
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return None;
    }
    let line = &line[indent..];
    let marker = *line.as_bytes().first()?;
    if marker != b'\x60' && marker != b'~' {
        return None;
    }
    let n = line.bytes().take_while(|&b| b == marker).count();
    (n >= 3).then(|| (marker, n, line[n..].trim().is_empty()))
}
fn scheme(s: &str) -> bool {
    [
        "https://",
        "http://",
        "file:",
        "shell:",
        "smb:",
        "ftp:",
        "javascript:",
        "data:",
    ]
    .iter()
    .any(|p| {
        s.get(..p.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(p))
    })
}
fn boundary(s: &str, i: usize) -> bool {
    s[..i].chars().next_back().is_none_or(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '(' | '[' | '{' | '=' | '"' | '\'' | '“' | '‘' | '<' | '>' | ';' | ','
            )
    })
}
fn bare_end(line: &str, start: usize, absolute: bool) -> usize {
    let mut parens = 0usize;
    let mut brackets = 0usize;
    for (n, c) in line[start..].char_indices() {
        if (!absolute && c.is_whitespace())
            || matches!(
                c,
                '\t' | '\n'
                    | '\r'
                    | '"'
                    | '\''
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '\x60'
                    | ';'
                    | '<'
                    | '>'
                    | '{'
                    | '}'
            )
        {
            return start + n;
        }
        if absolute && c == ' ' && extension(&line[start..start + n]) {
            let tail = line[start + n..]
                .split([',', ';', ')', '\n'])
                .next()
                .unwrap_or_default();
            if !tail.contains(slash) || tail.split_whitespace().any(|word| drive(word).is_some()) {
                return start + n;
            }
        }
        match c {
            '(' => parens += 1,
            ')' if parens != 0 => parens -= 1,
            ')' => return start + n,
            '[' => brackets += 1,
            ']' if brackets != 0 => brackets -= 1,
            ']' => return start + n,
            ',' if line[start + n + 1..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace) =>
            {
                return start + n;
            }
            _ => (),
        }
    }
    line.len()
}
fn scan_line(line: &str, remaining: usize, truncated: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if command(line) {
        return out;
    }
    let mut i = 0;
    while i < line.len() && out.len() < remaining {
        let rest = &line[i..];
        let c = rest.chars().next().expect("UTF-8 boundary");
        let next = i + c.len_utf8();
        if c == '\x60' {
            let opening = rest.bytes().take_while(|&b| b == b'\x60').count();
            let begin = i + opening;
            let mut cursor = begin;
            let mut closed = false;
            while let Some(at) = line[cursor..].find('\x60') {
                let at = cursor + at;
                let n = line[at..].bytes().take_while(|&b| b == b'\x60').count();
                if n == opening {
                    if opening == 1 && accepted(&line[begin..at], true) {
                        out.push((begin, at));
                    }
                    i = at + n;
                    closed = true;
                    break;
                }
                cursor = at + n;
            }
            if !closed {
                break;
            }
            continue;
        }
        if !boundary(line, i) {
            i = next;
            continue;
        }
        if scheme(rest) || matches!(c, '/' | '\\' | '%' | '$' | '!' | '~') {
            i = rest
                .find(char::is_whitespace)
                .map_or(line.len(), |at| i + at)
                .max(next);
            continue;
        }
        if let Some(close) = match c {
            '"' => Some('"'),
            '\'' => Some('\''),
            '“' => Some('”'),
            '‘' => Some('’'),
            _ => None,
        } {
            if let Some(at) = line[next..].find(close) {
                let end = next + at;
                if accepted(&line[next..end], true) {
                    out.push((next, end));
                }
                i = end + close.len_utf8();
                continue;
            }
            i = next;
            continue;
        }
        if !(c.is_alphanumeric() || matches!(c, '.' | '_')) {
            i = next;
            continue;
        }
        let cut = bare_end(line, i, drive(rest).is_some());
        let token = line[i..cut].trim_end_matches(['.', ' ', ',', '\r', '\n']);
        if !(truncated && cut == line.len()) && accepted(token, false) {
            out.push((i, i + token.len()));
        }
        i = cut.max(next);
    }
    out
}

/// Literal slices only; caller decides message role and whether the block is a CodeCard.
pub(crate) fn segments(text: &str) -> Vec<Segment<'_>> {
    let mut end = text.len().min(SCAN_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut active_fence = None;
    let mut offset = 0usize;
    let mut consumed = 0;
    let mut count = 0;
    let mut result = Vec::new();
    for line in text[..end].split_inclusive('\n') {
        if let Some((marker, n, closing)) = fence(line) {
            if let Some((open, required)) = active_fence {
                if open == marker && n >= required && closing {
                    active_fence = None;
                }
            } else {
                active_fence = Some((marker, n));
            }
        } else if active_fence.is_none() {
            let truncated = end < text.len() && offset + line.len() == end && !line.ends_with('\n');
            for (first, last) in scan_line(line, MAX_CANDIDATES - count, truncated) {
                let (a, b) = (offset + first, offset + last);
                if consumed < a {
                    result.push(Segment {
                        text: &text[consumed..a],
                        candidate: false,
                    });
                }
                result.push(Segment {
                    text: &text[a..b],
                    candidate: true,
                });
                consumed = b;
                count += 1;
            }
        }
        if count == MAX_CANDIDATES {
            break;
        }
        offset += line.len();
    }
    if consumed < text.len() || result.is_empty() {
        result.push(Segment {
            text: &text[consumed..],
            candidate: false,
        });
    }
    result
}

struct Checked {
    path: PathBuf,
    kind: Kind,
    chain: Vec<Identity>,
    guards: Vec<File>,
}
impl Checked {
    fn id(&self) -> Identity {
        *self.chain.last().expect("opened root or object")
    }
    fn into_resolved(self) -> Resolved {
        let identity = self.id();
        Resolved {
            path: self.path,
            kind: self.kind,
            identity,
            _guards: self.guards,
        }
    }
}

fn disk_only(letter: u8) -> Result<()> {
    // Only known local DOS volumes. Check before opening even the root directory.
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    match unsafe { GetDriveTypeW(root.as_ptr()) } {
        2 | 3 | 5 | 6 => Ok(()), // removable, fixed, CD-ROM, RAM disk
        _ => Err("Use apenas uma unidade local disponível, não uma unidade de rede.".into()),
    }
}

fn object(file: &File) -> io::Result<(Identity, Kind)> {
    let mut attr = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut attr) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
        || attr.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) != 0
    {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Dispositivo, link ou junção não permitido.",
        ));
    }
    let kind = if attr.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        Kind::Directory
    } else {
        Kind::File
    };
    if kind == Kind::File && attr.nNumberOfLinks != 1 {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Arquivo com mais de um link não permitido.",
        ));
    }
    let id = (
        attr.dwVolumeSerialNumber,
        (u64::from(attr.nFileIndexHigh) << 32) | u64::from(attr.nFileIndexLow),
    );
    Ok((id, kind))
}

fn normalized_name(file: &File) -> Result<PathBuf> {
    let mut buf = [0u16; MAX_WIDE + 16];
    let len = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0)
    } as usize;
    if len == 0 || len >= buf.len() {
        return Err("Não foi possível confirmar o caminho local.".into());
    }
    let value = String::from_utf16(&buf[..len])?;
    let plain = value.strip_prefix(r"\\?\").unwrap_or(&value);
    let letter = syntax(plain)
        .and_then(|parsed| parsed.volume)
        .ok_or("Destino canônico não é um caminho local válido.")?;
    disk_only(letter)?;
    Ok(PathBuf::from(plain))
}

/// Walk absolute DOS names from the volume root, rejecting a reparse point
/// before proceeding to its descendants. Retain read-attribute handles without
/// delete sharing until the caller has finished the reveal. The read-data/list
/// access bit is necessary for Windows sharing checks; only metadata is queried.
fn pin(absolute: &str) -> Result<Option<Checked>> {
    let parts = syntax(absolute).ok_or("Caminho local inválido ou longo demais.")?;
    let letter = parts
        .volume
        .ok_or("Use caminho absoluto de uma unidade local.")?;
    disk_only(letter)?;
    let mut current = PathBuf::from(format!("{}:\\", char::from(letter)));
    let mut chain = Vec::new();
    let mut guards = Vec::new();
    let mut kind = Kind::Directory;
    let names = std::iter::once("").chain(parts.components.split(slash).filter(|s| !s.is_empty()));
    for name in names {
        if kind != Kind::Directory {
            return Err("Um componente do caminho não é uma pasta.".into());
        }
        if !name.is_empty() {
            current.push(name);
        }
        let file = match OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_READ_DATA)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&current)
        {
            Ok(handle) => handle,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let (id, next) = object(&file)?;
        kind = next;
        chain.push(id);
        guards.push(file);
    }
    if absolute.ends_with(slash) && kind != Kind::Directory {
        return Err("A referência indica uma pasta, mas o destino é arquivo.".into());
    }
    let name = normalized_name(guards.last().ok_or("Caminho sem identidade.")?)?;
    Ok(Some(Checked {
        path: name,
        kind,
        chain,
        guards,
    }))
}

fn scope_root(path: &Path) -> Result<Checked> {
    // Rust creates a verbatim DOS prefix when canonicalizing on Windows.
    // This exception is only for internal scope paths, never for rendered text.
    let source = path.to_str().ok_or("Raiz de projeto sem caminho válido.")?;
    let source = source.strip_prefix(r"\\?\").unwrap_or(source);
    let root = pin(source)?.ok_or("Raiz de projeto inexistente.")?;
    if root.kind != Kind::Directory {
        return Err("Raiz de projeto não é pasta.".into());
    }
    Ok(root)
}

fn joined(root: &Path, floor: usize, tail: &str, require_folder: bool) -> Result<Option<String>> {
    let base = root
        .to_str()
        .and_then(syntax)
        .ok_or("Raiz canônica inválida.")?;
    let letter = base.volume.ok_or("Raiz sem unidade local.")?;
    let mut names: Vec<_> = base
        .components
        .split(slash)
        .filter(|s| !s.is_empty())
        .collect();
    for part in tail.split(slash) {
        match part {
            "." => (),
            ".." => {
                if names.len() <= floor {
                    return Ok(None);
                }
                names.pop();
            }
            name => names.push(name),
        }
    }
    let mut out = format!("{}:\\{}", char::from(letter), names.join("\\"));
    if require_folder && !out.ends_with('\\') {
        out.push('\\');
    }
    Ok(Some(out))
}

/// Shared by rendering and the click handler. Always call again on click.
pub(crate) fn resolve(raw: &str, scope: Scope<'_>) -> Result<Resolved> {
    let parsed = syntax(raw).ok_or("Caminho local inválido ou não permitido.")?;
    if parsed.volume.is_some() {
        return pin(raw)?
            .map(Checked::into_resolved)
            .ok_or_else(|| "Caminho local não encontrado.".into());
    }
    let conversation = scope_root(
        scope
            .conversation
            .ok_or("Caminho relativo sem a pasta desta conversa.")?,
    )?;
    let task = scope.task.map(scope_root).transpose()?;
    if task
        .as_ref()
        .is_some_and(|folder| !folder.chain.contains(&conversation.id()))
    {
        return Err("A pasta da tarefa não pertence ao projeto da conversa.".into());
    }
    if parsed.components == "." {
        return Ok(task.unwrap_or(conversation).into_resolved());
    }
    let floor = conversation.chain.len() - 1;
    let mut chosen = None::<Checked>;
    let mut any_inside = false;
    for root in [task.as_ref(), Some(&conversation)].into_iter().flatten() {
        let Some(candidate) = joined(&root.path, floor, parsed.components, raw.ends_with(slash))?
        else {
            continue;
        };
        any_inside = true;
        let Some(hit) = pin(&candidate)? else {
            continue;
        };
        if !hit.chain.contains(&conversation.id()) {
            return Err("O caminho sai da pasta da conversa.".into());
        }
        if chosen.as_ref().is_some_and(|other| other.id() != hit.id()) {
            return Err("Caminho relativo ambíguo; informe a pasta ou um caminho absoluto.".into());
        }
        chosen = Some(hit);
    }
    if !any_inside {
        return Err("O caminho sai da pasta da conversa.".into());
    }
    chosen
        .map(Checked::into_resolved)
        .ok_or_else(|| "Caminho local não encontrado.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    fn candidate(text: &str) -> Vec<&str> {
        let parts = segments(text);
        assert_eq!(parts.iter().map(|p| p.text).collect::<String>(), text);
        parts
            .into_iter()
            .filter_map(|span| span.candidate.then_some(span.text))
            .collect()
    }

    #[test]
    fn absolute_relative_unicode_and_punctuation_keep_original_bytes() {
        let t = [
            r"Arquivos produzidos: X:\FixtureWorkspace\projetos\painel-workspace\index.html.",
            r#"Veja (D:/pasta café/arquivo final.html), "src\fixture.rs";"#,
            "Os arquivos \x60js/app.js\x60 e \x60css/style.css\x60.",
            "1. \x60loja/index.html\x60\r\n- “D:\\Pasta café (2026)\\material”, e \x60docs\x60.",
            r"Abra D:\Pasta 1\documento,2.txt e leia o conteúdo.",
        ]
        .join("\r\n");
        assert_eq!(
            candidate(&t),
            vec![
                r"X:\FixtureWorkspace\projetos\painel-workspace\index.html",
                "D:/pasta café/arquivo final.html",
                r"src\fixture.rs",
                "js/app.js",
                "css/style.css",
                "loja/index.html",
                r"D:\Pasta café (2026)\material",
                "docs",
                r"D:\Pasta 1\documento,2.txt",
            ]
        );
    }

    #[test]
    fn suppresses_urls_code_fences_commands_and_unsafe_tokens() {
        let t = concat!(
            "https://example.test/src/app.rs https://example.test/?file=D:/x.js <https://example.test/?file=C:/url.rs>\n",
            "file://D:/doc.txt shell:D:/doc.txt \\\\host\\share\\sheet.csv %TEMP%\\x.txt $home\\y.txt\n",
            "\x60\x60\x60rust\nD:\\secreto\\faz.rs\n\x60\x60\x60\n",
            "~~~ powershell\nC:\\segredo\\fixture.txt\n~~~\n",
            "\x60\x60src/inline.rs\x60\x60 e \x60cargo test src/lib.rs\x60\n",
            "cargo test src/a.rs\n- git add src/b.rs\n",
            "Agora \x60public/index.html\x60.\n"
        );
        assert_eq!(candidate(t), vec!["public/index.html"]);
        assert!(candidate("\x60\x60\x60\nD:\\local\\file.txt").is_empty());
    }

    #[test]
    fn bounds_output_without_trimming_unscanned_unicode() {
        let many = (0..80)
            .map(|i| format!("\x60src/{i}.rs\x60 "))
            .collect::<String>();
        assert_eq!(candidate(&many).len(), MAX_CANDIDATES);
        let late = format!("{}\x60src/final.rs\x60", "é".repeat(SCAN_BYTES));
        assert!(candidate(&late).is_empty());
        let cut = format!("{} \x60src/parte.rs\x60", "a".repeat(SCAN_BYTES - 8));
        assert!(candidate(&cut).is_empty());
    }

    #[test]
    fn blocks_nonlocal_devices_streams_and_variable_syntax() {
        let none = Scope::default();
        for raw in [
            r"\\remote\share\foo",
            r"\\?\C:\foo",
            r"\\.\C:\dev",
            r"\\?\UNC\host\share",
            r"C:\path\plan.txt:stream",
            r"C:folder",
            r"\rooted",
            r"D://remote/file.txt",
            r"file://D:/notes.txt",
            r"shell:Desktop",
            r"%TEMP%\file",
            r"$env:TEMP\file",
            r"D:\dir\!USER!\sample",
            r"D:\dir\CON.txt",
            r"D:\AUX",
            r"D:\LPT².txt",
            "D:\\path\\name\0.txt",
            "D:\\path\\\u{202e}fake.txt",
            r"D:\folder.\x",
            r"D:\folder \x",
            "/unix/absoluto",
            r"D:\folder\..\file",
        ] {
            assert!(syntax(raw).is_none(), "{raw:?}");
            assert!(resolve(raw, none).is_err(), "{raw:?}");
        }
        assert!(syntax(&format!(r"D:\{}.txt", "á".repeat(250))).is_none());
        assert!(resolve("src/lib.rs", none).is_err());
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Result<Self> {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().canonicalize()?.join(format!(
                "Gume-S17-A2-{}-{}-{}",
                std::process::id(),
                crate::stamp(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root)?;
            Ok(Self(root))
        }
        fn expected(path: &Path) -> Result<PathBuf> {
            let once = path.canonicalize()?;
            let text = once.to_str().ok_or("fixture Unicode")?;
            Ok(PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            if let (Ok(actual), Ok(temp)) =
                (self.0.canonicalize(), std::env::temp_dir().canonicalize())
                && actual.parent() == Some(temp.as_path())
                && actual
                    .file_name()
                    .is_some_and(|s| s.to_string_lossy().starts_with("Gume-S17-A2-"))
            {
                let _ = fs::remove_dir_all(actual);
            }
        }
    }

    #[test]
    fn inline_and_absolute_artifacts_share_a_pinned_identity_without_guessing() -> Result<()> {
        use crate::TextRun;
        let f = Fixture::new()?;
        let task = f.0.join("site-workspace");
        fs::create_dir_all(task.join("js"))?;
        let page = task.join("index.html");
        fs::write(&page, b"fixture")?;
        fs::write(task.join("js").join("app.js"), b"fixture")?;
        let absolute = Fixture::expected(&page)?;
        let original = format!(
            "Artefatos: `index.html`, `js/app.js` e {}.\n`ausente.js`",
            absolute.display()
        );
        let scope = Scope {
            conversation: Some(&f.0),
            task: Some(&task),
        };
        let mut ids = Vec::new();
        let mut runs: Vec<TextRun> = segments(&original)
            .into_iter()
            .map(|p| {
                let token = if p.candidate
                    && let Ok(hit) = resolve(p.text, scope)
                {
                    ids.push(hit.identity());
                    ids.len() as i32
                } else {
                    0
                };
                TextRun {
                    text: p.text.into(),
                    link_id: token,
                }
            })
            .collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], ids[2]);
        assert_ne!(ids[0], ids[1]);
        assert!(crate::ui_text::assistant(&original, &mut runs).is_some());
        assert_eq!(runs.iter().filter(|r| r.link_id > 0).count(), 3);
        assert!(
            resolve(
                "index.html",
                Scope {
                    conversation: Some(&f.0),
                    task: None
                }
            )
            .is_err()
        );
        fs::write(f.0.join("index.html"), b"ambiguous")?;
        assert!(resolve("index.html", scope).is_err());
        Ok(())
    }

    #[test]
    fn resolves_existing_files_folders_task_and_local_absolute() -> Result<()> {
        let f = Fixture::new()?;
        let conv = f.0.join("projeto");
        let task = conv.join("trabalho");
        let docs = task.join("pastas Válidas");
        fs::create_dir_all(&docs)?;
        let file = docs.join("nota, versão 2.txt");
        fs::write(&file, b"fixture")?;
        assert_eq!(
            candidate("Use \x60pastas Válidas\x60."),
            vec!["pastas Válidas"]
        );
        let outside = f.0.join("externo.txt");
        fs::write(&outside, b"fixture local externa")?;
        let scope = Scope {
            conversation: Some(&conv),
            task: Some(&task),
        };
        let found = resolve("pastas Válidas/nota, versão 2.txt", scope)?;
        assert_eq!(found.kind, Kind::File);
        assert_eq!(found.path, Fixture::expected(&file)?);
        assert_eq!(
            resolve("trabalho/pastas Válidas/", scope)?.kind,
            Kind::Directory
        );
        assert_eq!(
            resolve(r"..\trabalho\pastas Válidas", scope)?.kind,
            Kind::Directory
        );
        assert_eq!(
            resolve(Fixture::expected(&outside)?.to_str().unwrap(), scope)?.path,
            Fixture::expected(&outside)?
        );
        assert!(resolve("exemplo-inexistente.html", scope).is_err());
        assert!(resolve(r"..\..\externo.txt", scope).is_err());
        assert!(resolve("pastas Válidas/nota, versão 2.txt/", scope).is_err());
        assert!(
            resolve(
                "pastas Válidas/nota, versão 2.txt",
                Scope {
                    conversation: Some(&task),
                    task: Some(&conv)
                }
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn rejects_ambiguity_and_revalidates_disappeared_and_replaced_targets() -> Result<()> {
        let f = Fixture::new()?;
        let task = f.0.join("work");
        fs::create_dir(&task)?;
        let first = f.0.join("demo.html");
        let second = task.join("demo.html");
        fs::write(&first, b"primeira")?;
        fs::write(&second, b"segunda")?;
        let scope = Scope {
            conversation: Some(&f.0),
            task: Some(&task),
        };
        assert!(resolve("demo.html", scope).is_err());
        let selected = resolve("work/demo.html", scope)?;
        assert_eq!(selected.path, Fixture::expected(&second)?);
        assert!(
            fs::remove_file(&second).is_err(),
            "selected path must stay pinned along reveal"
        );
        let old = selected.identity();
        drop(selected);
        fs::rename(&second, task.join("old.html"))?;
        assert!(resolve("work/demo.html", scope).is_err());
        fs::write(&second, b"segunda")?;
        assert_ne!(resolve("work/demo.html", scope)?.identity(), old);
        Ok(())
    }

    #[test]
    fn refuses_hardlinks_and_reparse_when_fixture_creation_is_supported() -> Result<()> {
        let f = Fixture::new()?;
        let root = f.0.join("real");
        fs::create_dir(&root)?;
        let original = root.join("arquivo.txt");
        fs::write(&original, b"fixture")?;
        fs::hard_link(&original, f.0.join("link-duro.txt"))?;
        let scope = Scope {
            conversation: Some(&f.0),
            task: None,
        };
        assert!(resolve("link-duro.txt", scope).is_err());
        let symlink = f.0.join("atalho");
        match std::os::windows::fs::symlink_dir(&root, &symlink) {
            Ok(()) => {
                assert!(resolve("atalho", scope).is_err());
                assert!(resolve("atalho/arquivo.txt", scope).is_err());
                fs::remove_dir(symlink)?;
            }
            Err(error)
                if error.kind() == ErrorKind::PermissionDenied
                    || error.raw_os_error() == Some(1314) =>
            {
                eprintln!(
                    "symlink fixture unavailable without Windows privilege; hardlink still tested."
                );
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
}
