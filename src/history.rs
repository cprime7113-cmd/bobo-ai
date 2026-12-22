use crate::{chat::safe, *};
use sha2::{Digest, Sha256};
use std::{io::Read, time::SystemTime};
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Revision {
    date: SystemTime,
    digest: [u8; 32],
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Metadata {
    pub pinned: bool,
    pub title: Option<String>,
}
impl Metadata {
    pub fn parse(v: &Value) -> Self {
        Self {
            pinned: v["pinned"].as_bool().unwrap_or(false),
            title: v["title"]
                .as_str()
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_owned),
        }
    }
    pub fn apply(&self, mut v: Value) -> Value {
        if v.is_array() {
            v = serde_json::json!({"messages":v})
        }
        v["pinned"] = self.pinned.into();
        v["title"] = serde_json::json!(self.title);
        v
    }
}

const MAX_SOURCES: usize = 16;
const MAX_CANDIDATES: usize = 64;
const MAX_SOURCE_URL: usize = 2048;
const MAX_SOURCE_TITLE: usize = 256;
const MAX_SOURCE_DOMAIN: usize = 253;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WebSource {
    pub url: String,
    pub title: String,
    pub domain: String,
    pub authority: String,
    pub from_cache: bool,
    pub fetched_at: Option<u64>,
}

impl WebSource {
    fn normalize(mut self) -> Option<(String, Self)> {
        if self.url.len() > MAX_SOURCE_URL
            || self.title.len() > MAX_SOURCE_TITLE
            || self.domain.len() > MAX_SOURCE_DOMAIN
            || !matches!(
                self.authority.as_str(),
                "oficial" | "repositorio" | "comunidade" | "geral"
            )
            || self.title.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            || !windows::public_url(&self.url)
        {
            return None;
        }
        // Parsing the request URL is local; no connection is opened here.
        let request = ureq::get(&self.url).request_url().ok()?;
        let mut url = request.as_url().clone();
        let actual = source_domain(url.host_str()?);
        if !actual.eq_ignore_ascii_case(source_domain(&self.domain)) {
            return None;
        }
        self.domain = actual.to_ascii_lowercase();
        self.title = if self.title.trim().is_empty() {
            self.domain.clone()
        } else {
            self.title.trim().to_owned()
        };
        self.url = url.as_str().to_owned();
        if self.url.len() > MAX_SOURCE_URL {
            return None;
        }
        url.set_fragment(None);
        Some((url.as_str().to_owned(), self))
    }

    fn decode(value: &Value) -> Option<Self> {
        let url = value.get("url")?.as_str()?;
        let title = value.get("title")?.as_str()?;
        let domain = value.get("domain")?.as_str()?;
        let authority = value.get("authority")?.as_str()?;
        let from_cache = value.get("from_cache")?.as_bool()?;
        if url.len() > MAX_SOURCE_URL
            || title.len() > MAX_SOURCE_TITLE
            || domain.len() > MAX_SOURCE_DOMAIN
            || authority.len() > "comunidade".len()
        {
            return None;
        }
        Some(Self {
            url: url.to_owned(),
            title: title.to_owned(),
            domain: domain.to_owned(),
            authority: authority.to_owned(),
            from_cache,
            fetched_at: value.get("fetched_at").and_then(Value::as_u64),
        })
    }

    fn encode(&self) -> Value {
        let mut value = serde_json::json!({
            "url": self.url,
            "title": self.title,
            "domain": self.domain,
            "authority": self.authority,
            "from_cache": self.from_cache
        });
        if let Some(at) = self.fetched_at {
            value["fetched_at"] = at.into();
        }
        value
    }
}

fn source_domain(domain: &str) -> &str {
    let domain = domain.strip_suffix('.').unwrap_or(domain);
    domain
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(domain)
}

pub(crate) fn merge_sources(
    current: &mut Vec<WebSource>,
    incoming: impl IntoIterator<Item = WebSource>,
) {
    let mut keys = Vec::new();
    for candidate in std::mem::take(current)
        .into_iter()
        .chain(incoming)
        .take(MAX_CANDIDATES)
    {
        let Some((key, source)) = candidate.normalize() else {
            continue;
        };
        if let Some(i) = keys.iter().position(|known| *known == key) {
            let existing = &mut current[i];
            existing.from_cache &= source.from_cache;
            existing.fetched_at = existing.fetched_at.max(source.fetched_at);
            if existing.title == existing.domain && source.title != source.domain {
                existing.title = source.title;
            }
        } else if current.len() < MAX_SOURCES {
            keys.push(key);
            current.push(source);
        }
    }
}

pub(crate) fn encode_sources(sources: &[Vec<WebSource>]) -> Value {
    let mut rows = Vec::new();
    let last = sources.iter().rposition(|row| !row.is_empty());
    if let Some(last) = last {
        for row in &sources[..=last] {
            let mut sources = Vec::new();
            merge_sources(&mut sources, row.iter().take(MAX_CANDIDATES).cloned());
            rows.push(sources.iter().map(WebSource::encode).collect::<Vec<_>>());
        }
    }
    while rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    if rows.is_empty() {
        Value::Null
    } else {
        serde_json::json!(rows)
    }
}

pub(crate) fn decode_sources(value: &Value, turns: usize) -> Vec<Vec<WebSource>> {
    let mut result = vec![Vec::new(); turns];
    let Some(rows) = value.get("sources").and_then(Value::as_array) else {
        return result;
    };
    for (target, payload) in result.iter_mut().zip(rows) {
        if let Some(items) = payload.as_array() {
            merge_sources(
                target,
                items
                    .iter()
                    .take(MAX_CANDIDATES)
                    .filter_map(WebSource::decode),
            );
        }
    }
    result
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TurnTelemetry {
    pub tokens: u64,
    pub elapsed_ms: u64,
    pub generation_ms: u64,
    pub estimated: bool,
    pub reasoning_ms: Option<u64>,
}

impl TurnTelemetry {
    pub(crate) fn label(&self, sources: usize) -> String {
        let approx = if self.estimated { "~" } else { "" };
        let duration = format!("{:.1}", self.elapsed_ms as f64 / 1000.0).replace('.', ",");
        let speed = if self.generation_ms > 0 && self.tokens > 0 {
            let rate = format!(
                "{:.1}",
                self.tokens as f64 * 1000.0 / self.generation_ms as f64
            )
            .replace('.', ",");
            format!("{approx}{rate} tok/s")
        } else {
            "tok/s indisponivel".into()
        };
        let tokens = if self.tokens == 0 {
            "tokens indisponiveis".to_owned()
        } else {
            format!("{approx}{} tokens", self.tokens)
        };
        let label = if sources == 1 { "fonte" } else { "fontes" };
        format!("{speed} \u{b7} {tokens} \u{b7} {duration} s \u{b7} {sources} {label}")
    }

    fn from_value(v: &Value) -> Option<Self> {
        const MAX_MS: u64 = 7 * 86_400_000;
        let elapsed_ms = v.get("elapsed_ms")?.as_u64()?;
        let generation_ms = v.get("generation_ms")?.as_u64()?;
        let tokens = v.get("tokens")?.as_u64()?;
        if elapsed_ms > MAX_MS || generation_ms > elapsed_ms || tokens > 8_000_000 {
            return None;
        }
        Some(Self {
            tokens,
            elapsed_ms,
            generation_ms,
            estimated: v.get("estimated")?.as_bool()?,
            reasoning_ms: v
                .get("reasoning_ms")
                .and_then(Value::as_u64)
                .filter(|&n| n <= generation_ms),
        })
    }

    fn value(&self) -> Value {
        serde_json::json!({
            "tokens": self.tokens,
            "elapsed_ms": self.elapsed_ms,
            "generation_ms": self.generation_ms,
            "estimated": self.estimated,
            "reasoning_ms": self.reasoning_ms,
        })
    }
}

pub(crate) fn encode_telemetry(turns: &[Option<TurnTelemetry>]) -> Value {
    let Some(last) = turns.iter().rposition(Option::is_some) else {
        return Value::Null;
    };
    Value::Array(
        turns[..=last]
            .iter()
            .map(|v| v.as_ref().map_or(Value::Null, TurnTelemetry::value))
            .collect(),
    )
}

pub(crate) fn decode_telemetry(value: &Value, turns: usize) -> Vec<Option<TurnTelemetry>> {
    let mut slots = vec![None; turns];
    if let Some(rows) = value.get("telemetry").and_then(Value::as_array) {
        for (slot, row) in slots.iter_mut().zip(rows) {
            *slot = TurnTelemetry::from_value(row);
        }
    }
    slots
}

pub(crate) fn encode_trail(trail: &crate::activity::Trail) -> Value {
    crate::activity_privacy::encode_trail(trail)
}

pub(crate) fn decode_trail(value: &Value) -> crate::activity::Trail {
    let mut trail = crate::activity_privacy::decode_trail(value);
    // Any trail read back from a finished history is no longer executing.
    trail.interrupt_running(crate::task::wall_ms());
    trail
}

pub(crate) fn encode_trails(turns: &[crate::activity::Trail]) -> Value {
    let mut rows: Vec<_> = turns.iter().map(encode_trail).collect();
    while rows.last().is_some_and(Value::is_null) {
        rows.pop();
    }
    if rows.is_empty() {
        Value::Null
    } else {
        Value::Array(rows)
    }
}

pub(crate) fn decode_trails(value: &Value, turns: usize) -> Vec<crate::activity::Trail> {
    let mut result = vec![crate::activity::Trail::default(); turns];
    if let Some(rows) = value.get("trails").and_then(Value::as_array) {
        for (slot, row) in result.iter_mut().zip(rows) {
            *slot = decode_trail(row);
        }
    }
    result
}

pub(crate) struct MessageBlock {
    pub code: bool,
    pub language: String,
    pub text: String,
}

fn fence(s: &str) -> Option<(u8, usize, &str)> {
    let s = s.trim_start_matches(' ');
    let b = *s.as_bytes().first()?;
    if !matches!(b, b'~' | 0x60) {
        return None;
    }
    let size = s.bytes().take_while(|&x| x == b).count();
    (size >= 3).then(|| (b, size, s[size..].trim()))
}

pub(crate) fn blocks(text: &str) -> Vec<MessageBlock> {
    const MAX_BLOCKS: usize = 48;
    let mut blocks = Vec::new();
    let mut offset = 0;
    let mut unprocessed = 0;
    let mut active = None;
    let mut lines = text.split_inclusive('\n');
    for line in &mut lines {
        let pos = offset;
        offset += line.len();
        let Some((kind, n, rest)) = fence(line.trim_end_matches(['\r', '\n'])) else {
            continue;
        };
        match active {
            None if blocks.len() + 2 < MAX_BLOCKS
                && rest.len() <= 20
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+#_-".contains(&b)) =>
            {
                active = Some((kind, n, rest, pos, offset));
            }
            Some((opening, length, language, start, body))
                if opening == kind && n >= length && rest.is_empty() =>
            {
                if start > unprocessed {
                    blocks.push(MessageBlock {
                        code: false,
                        language: String::new(),
                        text: text[unprocessed..start].to_owned(),
                    });
                }
                blocks.push(MessageBlock {
                    code: true,
                    language: language.to_owned(),
                    text: text[body..pos].to_owned(),
                });
                active = None;
                unprocessed = offset;
            }
            _ => {}
        }
    }
    if unprocessed < text.len() || blocks.is_empty() {
        blocks.push(MessageBlock {
            code: false,
            language: String::new(),
            text: text[unprocessed..].to_owned(),
        });
    }
    blocks
}

pub(crate) const MAX_DIFF_INPUT: usize = 96 * 1024;
const MAX_DIFF_ROWS: usize = 160;
const MAX_DIFF_LINES: usize = 220;
const MAX_DIFF_ROW: usize = 680;
const DIFF_CONTEXT: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiffLine {
    pub kind: &'static str,
    pub text: String,
}

pub(crate) struct DiffPreview {
    pub rows: Vec<DiffLine>,
    pub truncated: bool,
}

impl DiffPreview {
    fn row(&mut self, kind: &'static str, line: usize, text: &str) {
        if self.rows.len() == MAX_DIFF_ROWS {
            self.truncated = true;
            return;
        }
        let mut visible = String::new();
        for c in text.chars() {
            if (c.is_control() && c != '\t')
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
            {
                visible.push_str(&format!("<U+{:04X}>", c as u32));
            } else {
                visible.push(c);
            }
            if visible.len() > MAX_DIFF_ROW {
                self.truncated = true;
                let mut stop = MAX_DIFF_ROW;
                while !visible.is_char_boundary(stop) {
                    stop -= 1;
                }
                visible.truncate(stop);
                visible.push_str("...");
                break;
            }
        }
        let sign = match kind {
            "add" => "+",
            "remove" => "-",
            _ => " ",
        };
        self.rows.push(DiffLine {
            kind,
            text: format!("{sign} L{line}: {visible}"),
        });
    }
}

pub(crate) fn diff(before: &str, after: &str, start_line: usize) -> DiffPreview {
    let mut view = DiffPreview {
        rows: Vec::new(),
        truncated: false,
    };
    if before.len() > MAX_DIFF_INPUT || after.len() > MAX_DIFF_INPUT {
        view.truncated = true;
        return view;
    }
    let old: Vec<_> = before.split('\n').collect();
    let new: Vec<_> = after.split('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (removed, added) = (
        &old[prefix..old.len() - suffix],
        &new[prefix..new.len() - suffix],
    );
    if removed.len() > MAX_DIFF_LINES || added.len() > MAX_DIFF_LINES {
        view.truncated = true;
        return view;
    }
    for (i, text) in old[..prefix]
        .iter()
        .enumerate()
        .skip(prefix.saturating_sub(DIFF_CONTEXT))
    {
        view.row("context", start_line + i, text);
    }
    let stride = added.len() + 1;
    let mut paths = vec![0u16; (removed.len() + 1) * stride];
    for i in (0..removed.len()).rev() {
        for j in (0..added.len()).rev() {
            paths[i * stride + j] = if removed[i] == added[j] {
                1 + paths[(i + 1) * stride + j + 1]
            } else {
                paths[(i + 1) * stride + j].max(paths[i * stride + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < removed.len() || j < added.len() {
        if i < removed.len() && j < added.len() && removed[i] == added[j] {
            view.row("context", start_line + prefix + i, removed[i]);
            i += 1;
            j += 1;
        } else if i < removed.len()
            && (j == added.len() || paths[(i + 1) * stride + j] >= paths[i * stride + j + 1])
        {
            view.row("remove", start_line + prefix + i, removed[i]);
            i += 1;
        } else {
            view.row("add", start_line + prefix + j, added[j]);
            j += 1;
        }
    }
    for (i, text) in old[old.len() - suffix..]
        .iter()
        .take(DIFF_CONTEXT)
        .enumerate()
    {
        view.row("context", start_line + old.len() - suffix + i, text);
    }
    view
}

#[derive(Clone)]
pub struct Entry {
    pub file: PathBuf,
    pub meta: Metadata,
    pub label: String,
    workspace: String,
    pub revision: Revision,
}
impl Entry {
    pub(crate) fn workspace(&self) -> Option<&Path> {
        let path = Path::new(&self.workspace);
        path.is_absolute().then_some(path)
    }

    pub(crate) fn modified(&self) -> SystemTime {
        self.revision.date
    }
    pub fn matches(&self, filter: &str) -> bool {
        let query = filter.trim().to_lowercase();
        self.label.to_lowercase().contains(&query) || self.workspace.to_lowercase().contains(&query)
    }
}
fn checked_path(root: &Path, path: &Path) -> Result<PathBuf> {
    if path.parent() != Some(root.join("historico").as_path())
        || path.extension().and_then(|s| s.to_str()) != Some("json")
    {
        return Err("Caminho de hist├│rico inv├ílido".into());
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Nome inv├ílido")?;
    safe(root, &format!("historico/{name}"))
}
fn checked_file(root: &Path, path: &Path) -> Result<fs::File> {
    Ok(windows::regular(&checked_path(root, path)?)?)
}
// Derive the revision from the very bytes read by the caller. Reloading the
// sidebar is not a reason to advance a conversation's known revision.
pub fn load(root: &Path, path: &Path) -> Result<(Value, Revision)> {
    let mut file = checked_file(root, path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let date = file.metadata()?.modified()?;
    let data = serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))?;
    Ok((
        data,
        Revision {
            date,
            digest: Sha256::digest(bytes).into(),
        },
    ))
}
pub fn save(root: &Path, path: &Path, expected: Option<Revision>, data: &[u8]) -> Result<Revision> {
    let verify = || -> Result<()> {
        if let Some(rev) = expected {
            return unchanged(root, path, rev);
        }
        checked_path(root, path)?;
        if path.try_exists()? {
            return Err("J├í existe uma conversa neste caminho.".into());
        }
        Ok(())
    };
    verify()?;
    engine::atomic_checked(path, data, verify)?;
    Ok(Revision {
        date: checked_file(root, path)?.metadata()?.modified()?,
        digest: Sha256::digest(data).into(),
    })
}

pub fn list(root: &Path) -> Result<Vec<Entry>> {
    let dir = root.join("historico");
    safe(root, "historico")?;
    fs::create_dir_all(&dir)?;
    let mut rows = Vec::new();
    for file in fs::read_dir(dir)?.flatten().map(|e| e.path()) {
        let Ok((v, revision)) = load(root, &file) else {
            continue;
        };
        let first = v.get("messages").unwrap_or(&v).get(0);
        let text = first.and_then(|first| first.as_str().or_else(|| first["content"].as_str()));
        let meta = Metadata::parse(&v);
        let Some(text) = text.or_else(|| {
            // Only new explicitly marked empty task conversations may appear
            // without a chat pair; no legacy file is rewritten on listing.
            (v["task_shell"] == true && first.is_none())
                .then(|| meta.title.as_deref().unwrap_or("Tarefa local"))
        }) else {
            continue;
        };
        let label = meta.title.clone().unwrap_or_else(|| {
            text.trim()
                .lines()
                .next()
                .unwrap_or("Conversa")
                .chars()
                .take(65)
                .collect()
        });
        let workspace = v["workspace_dir"].as_str().unwrap_or_default().to_owned();

        rows.push(Entry {
            file,
            meta,
            label,
            workspace,
            revision,
        });
    }
    rows.sort_by(|a, b| {
        b.meta
            .pinned
            .cmp(&a.meta.pinned)
            .then(b.revision.date.cmp(&a.revision.date))
            .then(a.file.cmp(&b.file))
    });
    Ok(rows)
}
pub fn update(root: &Path, entry: &Entry, meta: &Metadata) -> Result<Revision> {
    let (original, revision) = load(root, &entry.file)?;
    if revision != entry.revision {
        return Err("A conversa mudou. Reabra o menu.".into());
    }
    Transcript::decode(original.clone())?;
    let data = serde_json::to_vec(&meta.apply(original))?;
    let mut saved = save(root, &entry.file, Some(revision), &data)?;
    // A title change should not move the thread in the chronology.
    let f = fs::File::options().write(true).open(&entry.file)?;
    f.set_modified(revision.date)?;
    saved.date = f.metadata()?.modified()?;
    Ok(saved)
}
fn unchanged(root: &Path, path: &Path, revision: Revision) -> Result<()> {
    let mut f = checked_file(root, path)?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    if f.metadata()?.modified()? != revision.date
        || <[u8; 32]>::from(h.finalize()) != revision.digest
    {
        return Err("A conversa mudou. Reabra a conversa antes de salvar.".into());
    }
    Ok(())
}
pub fn remove(root: &Path, entry: &Entry, confirmed: bool) -> Result<()> {
    if !confirmed {
        return Err("Confirma├º├úo necess├íria.".into());
    }
    let (v, revision) = load(root, &entry.file)?;
    if revision != entry.revision {
        return Err("A conversa mudou. Reabra o menu.".into());
    }
    Transcript::decode(v)?;
    unchanged(root, &entry.file, revision)?;
    fs::remove_file(&entry.file)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn activity_sidecar_legacy_order_and_privacy() {
        use crate::activity::{Entry, Kind, Status, Trail};
        let mut original = Trail::default();
        original.entries.push(Entry {
            id: 3,
            sequence: 3,
            kind: Kind::Command,
            status: Status::Completed,
            target: "cargo test --password HIDDEN-FIXTURE-ARGUMENT".into(),
            path: Some("C:/Users/FIXTURE-PERSONAL/file.txt".into()),
            detail: Some("PRIVATE-STDOUT-FIXTURE".into()),
            started_ms: 99,
            duration_ms: Some(7),
        });
        assert!(
            decode_trails(&json!(["old", "reply"]), 1)[0]
                .entries
                .is_empty()
        );
        assert!(
            decode_trails(&json!({"trails":[{"version":99,"entries":[]}]}), 1)[0]
                .entries
                .is_empty()
        );
        let rows = encode_trails(&[Trail::default(), original, Trail::default()]);
        let text = rows.to_string();
        assert!(!text.contains("HIDDEN-FIXTURE"));
        assert!(!text.contains("FIXTURE-PERSONAL"));
        assert!(!text.contains("PRIVATE-STDOUT"));
        let slots = decode_trails(&json!({"trails":rows}), 3);
        assert!(slots[0].entries.is_empty());
        assert!(slots[2].entries.is_empty());
        let entry = &slots[1].entries[0];
        assert_eq!(entry.id, 3);
        assert_eq!(entry.target, "Comando local");
        assert_eq!(entry.duration_ms, Some(7));
        assert!(entry.detail.is_none());
    }

    #[test]
    fn reply_telemetry_is_optional_and_turn_aligned() {
        let meta = TurnTelemetry {
            tokens: 42,
            elapsed_ms: 3000,
            generation_ms: 2000,
            estimated: true,
            reasoning_ms: None,
        };
        assert!(meta.label(1).contains("~21,0 tok/s"));
        let rows = vec![None, Some(meta.clone()), None];
        let transcript = json!({"telemetry": encode_telemetry(&rows)});
        assert_eq!(decode_telemetry(&transcript, 3), rows);
        assert_eq!(decode_telemetry(&json!(["old", "reply"]), 1), vec![None]);
        assert_eq!(
            decode_telemetry(&json!({"telemetry":[{"tokens":999}]}), 1),
            vec![None]
        );
    }

    #[test]
    fn code_blocks_are_literal_bounded_and_keep_unclosed_fences_as_text() {
        let content =
            "Inicio\n\x60\x60\x60\x60rust\nfn ok() {}\n\x60\x60\x60\n\x60\x60\x60\x60\nfim";
        let rows = blocks(content);
        assert_eq!(rows.len(), 3);
        assert!(rows[1].code && rows[1].language == "rust");
        assert_eq!(rows[1].text, "fn ok() {}\n\x60\x60\x60\n");
        assert!(!blocks("\x60\x60\x60rs\nincompleto")[0].code);
        assert!(!blocks("\x60\x60\x60<x>\ncorpo\n\x60\x60\x60")[0].code);
    }

    #[test]
    fn diff_preserves_change_order_and_bounds_without_utf8_damage() {
        let view = diff("a\nantigo\nfim", "a\nnovo\nfim", 10);
        let kinds = view.rows.iter().map(|r| r.kind).collect::<Vec<_>>();
        assert_eq!(kinds, ["context", "remove", "add", "context"]);
        assert_eq!(view.rows[1].text, "- L11: antigo");
        assert_eq!(view.rows[2].text, "+ L11: novo");
        let big = diff("remover", &"\u{1f680}".repeat(MAX_DIFF_ROW), 1);
        assert!(big.truncated);
        assert!(big.rows.iter().all(|row| !row.text.contains('\u{fffd}')));
    }

    fn citation(path: &str) -> WebSource {
        WebSource {
            url: format!("https://docs.rs/{path}"),
            title: "Documentacao Rust".into(),
            domain: "docs.rs".into(),
            authority: "oficial".into(),
            from_cache: false,
            fetched_at: None,
        }
    }

    #[test]
    fn source_roundtrip_preserves_turn_alignment_and_optional_timestamps() {
        let first = citation("first");
        let mut third = citation("third");
        third.from_cache = true;
        third.fetched_at = Some(1_700_000_000);
        let per_turn = vec![vec![first], vec![], vec![third], vec![]];
        let sources = encode_sources(&per_turn);
        assert_eq!(sources.as_array().unwrap().len(), 3);
        assert!(sources[0][0].get("fetched_at").is_none());
        assert_eq!(sources[2][0]["from_cache"], true);
        let document =
            Metadata::default().apply(json!({"messages": ["a", "b"], "sources": sources}));
        assert_eq!(decode_sources(&document, 4), per_turn);
        assert_eq!(decode_sources(&document, 1), per_turn[..1]);
        assert!(encode_sources(&[vec![], vec![]]).is_null());
    }

    #[test]
    fn sources_are_optional_in_legacy_and_malformed_transcripts() {
        for legacy in [
            json!(["first user", "first response"]),
            json!({"messages": ["first question", "first reply"]}),
            json!({"messages": ["first question", "first reply"], "sources": "wrong type"}),
            json!({"messages": ["first question", "first reply"], "sources": [false, [{"url": "file:///C:/secret.txt"}]]}),
        ] {
            assert_eq!(decode_sources(&legacy, 2), vec![Vec::<WebSource>::new(); 2]);
            assert!(Transcript::decode(legacy).is_ok());
        }
    }

    #[test]
    fn sources_deduplicate_and_reject_invalid_entries_with_stable_cap() {
        let mut cached = citation("start#one");
        cached.from_cache = true;
        cached.fetched_at = Some(7);
        let mut fresh = citation("start#two");
        fresh.fetched_at = Some(11);
        let mut local = citation("invalid");
        local.url = "file:///C:/private".into();
        let mut spoofed = citation("mislabelled");
        spoofed.domain = "official.example.com".into();
        let mut unknown = citation("unknown");
        unknown.authority = "trusted".into();
        let mut overlong = citation("overlong");
        overlong.title = "a".repeat(MAX_SOURCE_TITLE + 1);
        let mut sources = vec![cached];
        merge_sources(
            &mut sources,
            [fresh, local, spoofed, unknown, overlong]
                .into_iter()
                .chain((0..MAX_SOURCES).map(|n| citation(&format!("page{n}")))),
        );
        assert_eq!(sources.len(), MAX_SOURCES);
        assert_eq!(sources[0].url, "https://docs.rs/start#one");
        assert_eq!(sources[0].fetched_at, Some(11));
        assert!(!sources[0].from_cache);
        assert_eq!(sources[1].url, "https://docs.rs/page0");
        let document = json!({"sources": [encode_sources(&[sources.clone()])[0].clone()]});
        assert_eq!(decode_sources(&document, 1), vec![sources]);
    }

    #[test]
    fn sidebar_refresh_never_authorizes_overwrite() {
        let root = std::env::temp_dir().join(format!("gume-history-{}", stamp()));
        let dir = root.join("historico");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("thread.json");
        assert!(save(&root, &dir.join("AUX.json"), None, b"").is_err());
        assert!(save(&root, &root.join("thread.json"), None, b"").is_err());
        let initial = save(&root, &path, None, br#"["pergunta","resposta"]"#).unwrap();
        let (data, loaded) = load(&root, &path).unwrap();
        assert_eq!(initial, loaded);
        assert_eq!(data[0], "pergunta");
        let newer = br#"["outro","conteudo"]"#;
        fs::write(&path, newer).unwrap();
        let rows = list(&root).unwrap();
        assert_ne!(rows[0].revision, loaded);
        assert!(save(&root, &path, Some(loaded), b"stale").is_err());
        assert!(save(&root, &path, None, b"stale").is_err());
        assert_eq!(fs::read(&path).unwrap(), newer);
        let after = update(
            &root,
            &rows[0],
            &Metadata {
                pinned: true,
                title: None,
            },
        )
        .unwrap();
        assert_eq!(load(&root, &path).unwrap().1, after);
        assert!(save(&root, &path, Some(after), br#"["a","b"]"#).is_ok());
        fs::remove_dir_all(root).unwrap()
    }
    #[test]
    fn catalog() {
        let dir = std::env::temp_dir().join(format!("hist-{}", stamp()));
        let h = dir.join("historico");
        fs::create_dir_all(&h).unwrap();
        let old = h.join("a.json");
        let new = h.join("b.json");
        fs::write(&old, br#"["old","answer"]"#).unwrap();
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(600))
            .unwrap();
        fs::write(
            &new,
            json!({"messages":["new","reply"],"workspace_dir":"D:/Projeto Azul","title":" "})
                .to_string(),
        )
        .unwrap();
        let rows = list(&dir).unwrap();
        assert_eq!(rows[0].label, "new");
        assert!(rows[0].matches("AZUL"));
        assert_eq!(rows[1].meta, Metadata::default());
        let m = Metadata {
            pinned: true,
            title: Some("Resumo".into()),
        };
        update(&dir, &rows[1], &m).unwrap();
        let rows = list(&dir).unwrap();
        assert!(rows[0].matches("resumo") && !rows[0].matches("azul"));
        assert_eq!(rows[0].file, old);
        assert_eq!(
            Transcript::decode(engine::read(&old).unwrap())
                .unwrap()
                .meta,
            m
        );
        let mut bad = rows[0].clone();
        bad.file = dir.join("other.json");
        assert!(remove(&dir, &bad, true).is_err());
        assert!(remove(&dir, &rows[0], false).is_err());
        assert!(old.exists());
        remove(&dir, &rows[0], true).unwrap();
        assert!(!old.exists() && new.exists());
        fs::write(&new, br#"["changed","answer"]"#).unwrap();
        fs::File::options()
            .write(true)
            .open(&new)
            .unwrap()
            .set_modified(rows[1].revision.date)
            .unwrap();
        assert!(remove(&dir, &rows[1], true).is_err());
        assert!(update(&dir, &rows[1], &m).is_err());
        fs::remove_file(new).unwrap();
        fs::remove_dir(h).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
