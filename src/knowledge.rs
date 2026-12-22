//! Local Markdown library. A checksum detects corruption, not the author of a note.
use crate::{Result, chat::safe, web_rank::sanitize_query, windows::regular};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Error, ErrorKind, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
};

const FOLDER: &str = "conhecimento";
const CATEGORIES: [&str; 7] = [
    "Rust",
    "Slint",
    "JavaScript",
    "React",
    "Windows",
    "Documentacoes",
    "Solucoes-validadas",
];
const MAX_NOTE: usize = 256 * 1024;
const MAX_HEADER: usize = 8 * 1024;
const MAX_TOTAL: usize = 16 * 1024 * 1024;
const MAX_FILES: usize = 768;
const MAX_VISITS: usize = 1024;
const MAX_TTL: u32 = 3650;
static SAVE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Draft {
    pub title: String,
    pub category: String,
    pub content: String,
    pub source: String,
    pub version: Option<String>,
    pub ttl_days: u32,
    pub tags: Vec<String>,
    pub project: Option<String>,
    pub validated_local: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Note {
    pub draft: Draft,
    pub fetched_at: u64,
}

fn clean_line(s: &str, size: usize) -> bool {
    !s.is_empty()
        && s.len() <= size
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn private(s: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)
            -{4,}\s*begin[^\r\n]{0,40}private\s+key\b
            | \b(?:api[ _-]?key|access[ _-]?token|auth[ _-]?token|client[ _-]?secret|password|secret|authorization)\s*[:=]\s*[^ \t\r\n]+
            | \b(?:github_pat_|gh[ousr]_|xox[baprs]-|AKIA)[a-z0-9_-]{8,}
            | \beyJ[a-zA-Z0-9_-]{8,}\.[a-zA-Z0-9_-]{8,}\.[a-zA-Z0-9_-]{8,}\b
            | /(?:users|home|root)(?:/|\\)
            | \$(?:env:)?(?:home|userprofile)(?:/|\\)
            | \b(?:token|sig|key|apikey|password|secret|credential)\s*=[^ \t\r\n&]+",
        )
        .expect("knowledge privacy pattern")
    });
    PATTERN.is_match(s) || sanitize_query(s).redacted
}

fn decoded_once(s: &str) -> Option<String> {
    let raw = s.as_bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    let mut changed = false;
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && let Some(high) = raw.get(i + 1).and_then(|b| char::from(*b).to_digit(16))
            && let Some(low) = raw.get(i + 2).and_then(|b| char::from(*b).to_digit(16))
        {
            decoded.push((high * 16 + low) as u8);
            changed = true;
            i += 3;
        } else {
            decoded.push(raw[i]);
            i += 1;
        }
    }
    changed.then(|| String::from_utf8_lossy(&decoded).into_owned())
}

fn private_url_part(s: &str) -> bool {
    let mut candidate = s.to_owned();
    for _ in 0..3 {
        if private(&candidate) || candidate.chars().any(char::is_control) {
            return true;
        }
        let Some(next) = decoded_once(&candidate) else {
            return false;
        };
        candidate = next;
    }
    private(&candidate)
        || candidate.chars().any(char::is_control)
        || decoded_once(&candidate).is_some()
}

/// Bound every field and reject sensitive input without quoting it back.
/// This is also called on persistence and on disk data, not just previews.
pub(crate) fn prepare(mut draft: Draft) -> Result<Draft> {
    if draft.title.len() > 512
        || draft.category.len() > 64
        || draft.content.len() > MAX_NOTE
        || draft.source.len() > 2048
        || draft.version.as_ref().is_some_and(|v| v.len() > 128)
        || draft.project.as_ref().is_some_and(|v| v.len() > 64)
        || draft.tags.len() > 12
        || draft.tags.iter().any(|v| v.len() > 64)
    {
        return Err("Nota excede os limites da biblioteca.".into());
    }
    draft.title = draft.title.trim().to_owned();
    draft.source = draft.source.trim().to_owned();
    draft.content = draft.content.trim().replace("\r\n", "\n");
    draft.category = CATEGORIES
        .into_iter()
        .find(|category| category.eq_ignore_ascii_case(draft.category.trim()))
        .ok_or("Categoria da biblioteca invalida.")?
        .to_owned();
    draft.version = draft.version.map(|v| v.trim().to_owned());
    draft.project = draft.project.map(|v| v.trim().to_owned());
    for tag in &mut draft.tags {
        *tag = tag.trim().to_owned();
    }
    if !clean_line(&draft.title, 240)
        || !clean_line(&draft.source, 2048)
        || draft.content.is_empty()
        || draft.content.chars().any(|c| {
            (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || !(1..=MAX_TTL).contains(&draft.ttl_days)
        || draft.version.as_ref().is_some_and(|v| !clean_line(v, 128))
        || draft.tags.iter().any(|t| !clean_line(t, 64))
        || draft.project.as_ref().is_some_and(|p| {
            p.is_empty()
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
    {
        return Err("Campos, identificador de projeto ou validade da nota invalidos.".into());
    }
    if [&draft.title, &draft.content, &draft.source]
        .into_iter()
        .chain(draft.version.iter())
        .chain(draft.project.iter())
        .chain(draft.tags.iter())
        .any(|s| private(s))
    {
        return Err("Nota recusada: possivel credencial ou caminho privado. Remova o dado e tente novamente.".into());
    }
    if draft.source.contains("://") {
        if !crate::windows::public_url(&draft.source) {
            return Err("Origem da nota precisa ser um link HTTP(S) publico.".into());
        }
        let request = ureq::get(&draft.source).request_url()?;
        let mut url = request.as_url().clone();
        if private_url_part(url.path())
            || url
                .query_pairs()
                .any(|(key, value)| private_url_part(&format!("{key}={value}")))
        {
            return Err("Origem da nota recusada: URL possivelmente privada.".into());
        }
        // Um fragmento pode carregar dados introduzidos pelo sitio ou pelo usuario.
        // A biblioteca conserva a origem verificavel, nao o estado privado da pagina.
        url.set_fragment(None);
        draft.source = url.to_string();
    }
    // This also checks the eventual on-disk size, including metadata overhead,
    // before the approval UI displays anything.
    encode(&draft, 0)?;
    Ok(draft)
}

fn hash(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn is_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn iso_utc(secs: u64) -> Option<String> {
    if secs > 253_402_300_799 {
        return None;
    }
    fn leap(year: u32) -> bool {
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
    }
    let mut days = secs / 86_400;
    let mut year = 1970;
    while days >= 365 + u64::from(leap(year)) {
        days -= 365 + u64::from(leap(year));
        year += 1;
    }
    let months: [u64; 12] = [
        31,
        28 + u64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    for len in months {
        if days < len {
            break;
        }
        days -= len;
        month += 1;
    }
    let day = days + 1;
    let hour = secs / 3600 % 24;
    let minute = secs / 60 % 60;
    let second = secs % 60;
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}

fn encode(draft: &Draft, fetched_at: u64) -> Result<String> {
    let mut metadata = json!({
        "title": draft.title,
        "category": draft.category,
        "source": draft.source,
        "fetched_at": fetched_at,
        "fetched_at_iso": iso_utc(fetched_at).ok_or("Data UTC invalida.")?,
        "ttl_days": draft.ttl_days,
        "validated_local": draft.validated_local,
        "content_sha256": hash(&draft.content),
        "tags": draft.tags
    });
    if let Some(version) = &draft.version {
        metadata["version"] = json!(version);
    }
    if let Some(project) = &draft.project {
        metadata["project"] = json!(project);
    }
    let record_hash = hash(serde_json::to_vec(&metadata)?);
    metadata["record_sha256"] = json!(record_hash);
    let header = serde_json::to_string(&metadata)?;
    // JSON flow mapping is valid front matter and never emits a physical newline.
    if header.len() > MAX_HEADER || header.len() + draft.content.len() + 9 > MAX_NOTE {
        return Err("Nota acima do limite de 256 KiB com metadados.".into());
    }
    Ok(format!("---\n{header}\n---\n{}", draft.content))
}

fn decode(text: &str, category: &str, key: &str) -> Option<Note> {
    let (header, content) = text.strip_prefix("---\n")?.split_once("\n---\n")?;
    if header.len() > MAX_HEADER || header.contains('\n') || hash(content) != key {
        return None;
    }
    let mut meta: Value = serde_json::from_str(header).ok()?;
    let expected = meta.as_object_mut()?.remove("record_sha256")?;
    if expected.as_str()? != hash(serde_json::to_vec(&meta).ok()?)
        || meta.get("category")?.as_str()? != category
        || meta.get("content_sha256")?.as_str()? != key
    {
        return None;
    }
    let fetched_at = meta.get("fetched_at")?.as_u64()?;
    if meta.get("fetched_at_iso")?.as_str()? != iso_utc(fetched_at)? {
        return None;
    }
    let optional = |key| match meta.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(s) => Some(Some(s.as_str()?.to_owned())),
    };
    let draft = Draft {
        title: meta.get("title")?.as_str()?.to_owned(),
        category: category.to_owned(),
        content: content.to_owned(),
        source: meta.get("source")?.as_str()?.to_owned(),
        version: optional("version")?,
        ttl_days: u32::try_from(meta.get("ttl_days")?.as_u64()?).ok()?,
        tags: meta
            .get("tags")?
            .as_array()?
            .iter()
            .map(|tag| tag.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?,
        project: optional("project")?,
        validated_local: meta.get("validated_local")?.as_bool()?,
    };
    (prepare(draft.clone()).ok()? == draft).then_some(Note { draft, fetched_at })
}

/// Retain a non-delete-sharing handle for every ancestor we use. Existing
/// reparse points are rejected from the handle's own metadata, not just by name.
fn guard_dir(path: &Path) -> std::io::Result<File> {
    let handle = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let attrs = handle.metadata()?.file_attributes();
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 || attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Pasta de biblioteca invalida",
        ));
    }
    Ok(handle)
}

fn guarded_child(root: &Path, relative: &str, create: bool) -> Result<(PathBuf, File)> {
    let path = safe(root, relative)?;
    let guard = match guard_dir(&path) {
        Ok(handle) => handle,
        Err(err) if create && err.kind() == ErrorKind::NotFound => {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err.into()),
            }
            guard_dir(&path)?
        }
        Err(err) => return Err(err.into()),
    };
    if safe(root, relative)? != path {
        return Err("Pasta de biblioteca mudou durante a operacao.".into());
    }
    Ok((path, guard))
}

fn validated_read(path: &Path, category: &str, remaining: &mut usize) -> Option<Note> {
    if path.extension()?.to_str()? != "md" {
        return None;
    }
    let key = path.file_stem()?.to_str()?;
    if !is_hash(key) {
        return None;
    }
    let file = regular(path).ok()?;
    let bytes = usize::try_from(file.metadata().ok()?.len()).ok()?;
    let read_max = bytes.checked_add(1)?;
    if bytes > MAX_NOTE || read_max > *remaining {
        return None;
    }
    *remaining -= read_max;
    let mut buffer = Vec::with_capacity(bytes);
    file.take(read_max as u64).read_to_end(&mut buffer).ok()?;
    if buffer.len() != bytes {
        return None;
    }
    decode(std::str::from_utf8(&buffer).ok()?, category, key)
}

fn root_guard(root: &Path) -> Result<(PathBuf, File)> {
    let canonical = safe(root, ".")?;
    let guard = guard_dir(&canonical)?;
    if safe(root, ".")? != canonical {
        return Err("Raiz da biblioteca mudou durante a operacao.".into());
    }
    Ok((canonical, guard))
}

fn named_note(root: &Path, category: &str, key: &str) -> Result<PathBuf> {
    safe(root, &format!("{FOLDER}/{category}/{key}.md"))
}

fn atomic_new(root: &Path, category: &str, key: &str, content: &[u8]) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let target = named_note(root, category, key)?;
    let temp_name = format!(".{}-{}.tmp", std::process::id(), crate::stamp());
    let temp = safe(root, &format!("{FOLDER}/{category}/{temp_name}"))?;
    let mut handle = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let result = (|| {
        handle.write_all(content)?;
        handle.sync_all()?;
        drop(handle);
        regular(&temp)?;
        named_note(root, category, key)?;
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let from = wide(&temp);
        let to = wide(&target);
        // The parent directory handles are held by save. Never replace an
        // existing content-addressed file, even if another writer raced us.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(Error::last_os_error().into());
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub(crate) fn save(root: &Path, draft: &Draft) -> Result<String> {
    let draft = prepare(draft.clone())?;
    let key = hash(&draft.content);
    let fetched_at = now();
    let content = encode(&draft, fetched_at)?;
    let _lock = SAVE_LOCK.lock().map_err(|_| "Biblioteca indisponivel.")?;
    let (root, _root) = root_guard(root)?;
    let (_, _library) = guarded_child(&root, FOLDER, true)?;
    for category in CATEGORIES {
        let Ok((_, _category)) = guarded_child(&root, &format!("{FOLDER}/{category}"), false)
        else {
            continue;
        };
        let Ok(path) = named_note(&root, category, &key) else {
            continue;
        };
        if let Some(existing) = validated_read(&path, category, &mut (MAX_NOTE + 1)) {
            if existing.draft == draft {
                return Ok("Nota identica ja consta na biblioteca; nenhuma copia criada.".into());
            }
            return Err("Conflito: ja existe uma nota com o mesmo conteudo e metadados diferentes. Nenhuma nota foi alterada.".into());
        }
    }
    let (_, _category) = guarded_child(&root, &format!("{FOLDER}/{}", draft.category), true)?;
    atomic_new(&root, &draft.category, &key, content.as_bytes())?;
    let path = named_note(&root, &draft.category, &key)?;
    let saved = validated_read(&path, &draft.category, &mut (MAX_NOTE + 1))
        .filter(|note| note.draft == draft && note.fetched_at == fetched_at);
    if saved.is_none() {
        return Err("Nota gravada, mas nao foi possivel confirmar sua integridade.".into());
    }
    Ok(format!("Nota salva em {}.", draft.category))
}

pub(crate) fn load(root: &Path) -> Result<Vec<Note>> {
    let (root, _root) = root_guard(root)?;
    let dir = safe(&root, FOLDER)?;
    let _library = match guard_dir(&dir) {
        Ok(handle) => handle,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    let mut notes = Vec::new();
    let mut remaining = MAX_TOTAL;
    for category in CATEGORIES {
        let Ok((folder, _category)) = guarded_child(&root, &format!("{FOLDER}/{category}"), false)
        else {
            continue;
        };
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        let mut names = Vec::new();
        for entry in entries.take(MAX_VISITS).flatten() {
            let name = entry.file_name();
            let path = Path::new(&name);
            if path.extension().and_then(|s| s.to_str()) == Some("md")
                && let Some(key) = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|key| is_hash(key))
            {
                names.push(key.to_owned());
            }
        }
        names.sort_unstable();
        for key in names {
            if notes.len() == MAX_FILES || remaining == 0 {
                return Ok(notes);
            }
            if let Ok(path) = named_note(&root, category, &key)
                && let Some(note) = validated_read(&path, category, &mut remaining)
            {
                notes.push(note);
            }
        }
    }
    Ok(notes)
}

pub(crate) fn inventory(root: &Path) -> Result<String> {
    let folder = root.join(FOLDER);
    let notes = load(root)?;
    let now = now();
    let expired = notes
        .iter()
        .filter(|n| {
            n.fetched_at
                .saturating_add(u64::from(n.draft.ttl_days) * 86_400)
                <= now
        })
        .count();
    let validated = notes.iter().filter(|n| n.draft.validated_local).count();
    let mut counts = [0usize; CATEGORIES.len()];
    for note in &notes {
        if let Some(i) = CATEGORIES
            .iter()
            .position(|category| *category == note.draft.category)
        {
            counts[i] += 1;
        }
    }
    let categories = CATEGORIES
        .into_iter()
        .zip(counts)
        .map(|(name, count)| format!("{name}: {count}"))
        .collect::<Vec<_>>()
        .join(" | ");
    Ok(format!(
        "Biblioteca: {} | contagem de notas validas dentro dos limites de leitura: {} | validadas localmente: {validated} | vencidas: {expired}\n{categories}",
        folder.display(),
        notes.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Draft {
        Draft {
            title: "Documentacao de ownership".into(),
            category: "Rust".into(),
            content: "Uma referencia emprestada nao transfere ownership.\n\nVeja o exemplo.".into(),
            source: "https://doc.rust-lang.org/book/".into(),
            version: Some("1.85.0".into()),
            ttl_days: 30,
            tags: vec!["memÔö£Ôöéria".into()],
            project: Some("fixture-rust".into()),
            validated_local: false,
        }
    }

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "gume-kb-fixture-{}-{}",
                std::process::id(),
                crate::stamp()
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn note_integrity_covers_body_and_metadata() {
        let draft = prepare(fixture()).unwrap();
        let text = encode(&draft, 1_709_164_800).unwrap();
        let key = hash(&draft.content);
        let got = decode(&text, "Rust", &key).unwrap();
        assert_eq!(got.draft, draft);
        assert_eq!(got.fetched_at, 1_709_164_800);
        assert_eq!(iso_utc(1_709_164_800).unwrap(), "2024-02-29T00:00:00Z");
        assert!(
            decode(
                &text.replace("Veja o exemplo", "Texto alterado"),
                "Rust",
                &key
            )
            .is_none()
        );
        assert!(
            decode(
                &text.replace("validated_local\":false", "validated_local\":true"),
                "Rust",
                &key
            )
            .is_none()
        );
        assert!(decode(&text, "React", &key).is_none());
    }

    #[test]
    fn note_privacy_and_limits_fail_before_persistence() {
        for marker in [
            "sk-testfixture",
            "ghp_testfixture",
            "Bearer fixture-test-secret",
            "password=local-fixture",
            "api_key: fixture",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "C:\\Users\\fixture\\file.rs",
            "/home/fixture/example",
        ] {
            let mut draft = fixture();
            draft.content = marker.into();
            let message = prepare(draft).unwrap_err().to_string();
            assert!(!message.contains(marker));
        }
        let mut draft = fixture();
        draft.source = "https://example.com/?password=fixture-value".into();
        assert!(prepare(draft).is_err());
        let mut draft = fixture();
        draft.category = "../Rust".into();
        assert!(prepare(draft).is_err());
        let mut draft = fixture();
        draft.project = Some("C:\\Users\\fixture".into());
        assert!(prepare(draft).is_err());
        let mut draft = fixture();
        draft.content = "x".repeat(MAX_NOTE);
        assert!(prepare(draft).is_err());
    }

    #[test]
    fn safe_load_ignores_corrupt_oversized_and_hard_linked_notes() {
        let temp = Temp::new();
        let note = fixture();
        save(&temp.0, &note).unwrap();
        let category = temp.0.join(FOLDER).join("Rust");
        fs::write(category.join(format!("{}.md", "a".repeat(64))), b"corrupt").unwrap();
        fs::write(
            category.join(format!("{}.md", "b".repeat(64))),
            vec![0u8; MAX_NOTE + 1],
        )
        .unwrap();
        assert_eq!(load(&temp.0).unwrap().len(), 1);
        let real = category.join(format!("{}.md", hash(&note.content)));
        fs::hard_link(real, temp.0.join("fixture-link.md")).unwrap();
        assert!(load(&temp.0).unwrap().is_empty());
        assert!(save(&temp.0, &note).is_err());
    }

    #[test]
    fn same_content_conflicts_with_distinct_metadata() {
        let temp = Temp::new();
        let draft = fixture();
        assert!(save(&temp.0, &draft).unwrap().contains("salva"));
        assert!(save(&temp.0, &draft).unwrap().contains("identica"));
        let mut alternate = draft.clone();
        alternate.category = "Documentacoes".into();
        assert!(
            save(&temp.0, &alternate)
                .unwrap_err()
                .to_string()
                .contains("Conflito")
        );
        alternate.category = draft.category.clone();
        alternate.validated_local = true;
        assert!(save(&temp.0, &alternate).is_err());
        let notes = load(&temp.0).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].draft, draft);
    }

    #[test]
    fn source_discards_fragments_and_checks_encoded_paths() {
        let mut draft = fixture();
        draft.source = "https://docs.rs/some/page#opaque-private-state".into();
        assert_eq!(
            prepare(draft.clone()).unwrap().source,
            "https://docs.rs/some/page"
        );
        draft.source = "https://docs.rs/%43%3A%255CUsers%255Cfixture".into();
        assert!(prepare(draft.clone()).is_err());
        draft.source = "https://docs.rs/some/page?pass%2577ord=fixture".into();
        assert!(prepare(draft).is_err());
    }
    #[test]
    #[ignore = "writes and reads an isolated knowledge-library fixture"]
    fn live_knowledge_roundtrip() {
        let temp = Temp::new();
        let draft = fixture();
        assert!(!temp.0.join(FOLDER).exists());
        assert!(save(&temp.0, &draft).unwrap().contains("salva"));
        assert!(save(&temp.0, &draft).unwrap().contains("identica"));
        let notes = load(&temp.0).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].draft, draft);
        let summary = inventory(&temp.0).unwrap();
        assert!(summary.contains("Rust: 1"));
        assert!(summary.contains("vencidas: 0"));
    }
}
