//! Privacy boundary for the activity trail. Runtime callers submit typed fields,
//! never raw tool output. Durable storage projects the same fields again.
use crate::{
    activity::{Entry, Kind, Status, Trail},
    chat, web_rank,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use std::path::Path;

const MAX_PATH_BYTES: usize = 240;
const MAX_PART_BYTES: usize = 80;
const MAX_PARTS: usize = 20;
pub(crate) const MAX_ACTIONS: usize = crate::activity::MAX_ENTRIES;
const MAX_SCAN_ROWS: usize = 400;
const MAX_OMITTED: u32 = 1_000_000;
const MAX_EPOCH_MS: u64 = 253_402_300_799_999;
const MAX_DURATION_MS: u64 = 7 * 86_400_000;
const MAX_LINE: u64 = 10_000_000;
const SCHEMA: u64 = 1;
const COMMAND: &str = "Comando local";
const WEB_QUERY: &str = "Consulta pública";
const PROJECT_QUERY: &str = "Busca no projeto";
const PRIVATE_PATH: &str = "Caminho não exibido";

fn hidden_chars(s: &str) -> bool {
    s.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    })
}

fn contains_private(s: &str) -> bool {
    let lower = s.to_lowercase();
    [
        "password",
        "passwd",
        "passphrase",
        "credencial",
        "credential",
        "secret",
        "segredo",
        "access_token",
        "api_key",
        "apikey",
        "bearer",
        "authorization",
        "private_key",
        "private key",
        "x-amz-",
        "github_pat_",
        "ghp_",
        "gho_",
        "xoxb-",
        "eyjhb",
        "-----begin",
        "reasoning",
        "raciocínio",
        "hidden thought",
        "chain of thought",
        "authorization",
        "glpat-",
        "ya29.",
        "akia",
        "reasoning_content",
        "stdout",
        "stderr",
    ]
    .iter()
    .any(|prefix| lower.contains(prefix))
        || web_rank::sanitize_query(s).redacted
}

pub(crate) fn unsafe_display_text(s: &str) -> bool {
    hidden_chars(s) || contains_private(s)
}

fn device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default();
    matches!(stem, "con" | "prn" | "aux" | "nul" | "clock$")
        || ["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|number| {
                number.chars().count() == 1
                    && number
                        .chars()
                        .any(|c| matches!(c, '1'..='9' | '¹' | '²' | '³'))
            })
        })
}

/// Strict display/storage subset, not an authorization or filesystem resolver.
pub(crate) fn relative_path(raw: &str) -> Option<String> {
    if raw == "." {
        return Some(raw.into());
    }
    if raw.is_empty()
        || raw.len() > MAX_PATH_BYTES
        || raw.trim() != raw
        || hidden_chars(raw)
        || contains_private(raw)
    {
        return None;
    }
    let mut parts = 0;
    for part in raw.split(['/', '\\']) {
        parts += 1;
        if parts > MAX_PARTS
            || part.is_empty()
            || part.len() > MAX_PART_BYTES
            || part == "."
            || part == ".."
            || part.trim() != part
            || part.ends_with('.')
            || !part
                .chars()
                .all(|c| c.is_alphanumeric() || " _.-()[]+,'".contains(c))
            || chat::sensitive(Path::new(part))
        {
            return None;
        }
        let lower = part.to_ascii_lowercase();
        if device(&lower)
            || matches!(
                lower.as_str(),
                ".git"
                    | ".hg"
                    | ".svn"
                    | ".config"
                    | ".vscode"
                    | "private"
                    | "confidential"
                    | "appdata"
            )
            || lower.starts_with(".auth")
            || lower.starts_with("token")
        {
            return None;
        }
    }
    Some(raw.replace('\\', "/"))
}

fn symbol(raw: &str) -> Option<&str> {
    let name_ok = raw.len() >= 3
        && raw.len() <= 48
        && raw
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && raw.contains('_')
        && !contains_private(raw)
        && !raw.to_ascii_lowercase().contains("token");
    name_ok.then_some(raw)
}

fn quoted(raw: &str) -> String {
    format!("“{raw}”")
}

/// Use only after the runtime has observed per-command approval. No argument
/// text, shell expressions, paths or output are returned.
pub(crate) fn approved_command(raw: &str) -> String {
    const APPROVED_LABELS: &[&str] = &[
        "cargo test",
        "cargo check",
        "cargo build",
        "cargo fmt",
        "cargo clippy",
        "npm test",
        "npm run",
        "pnpm test",
        "go test",
        "pytest",
        "python -m pytest",
        "rustfmt",
    ];
    if raw.len() > 1024 || hidden_chars(raw) || raw.contains([';', '&', '|', '<', '>', '`']) {
        return COMMAND.into();
    }
    APPROVED_LABELS
        .iter()
        .copied()
        .find(|label| {
            let raw = raw.trim();
            raw == *label
                || raw
                    .strip_prefix(*label)
                    .is_some_and(|tail| tail.starts_with(' '))
        })
        .unwrap_or(COMMAND)
        .into()
}

/// Use only for a public query whose outbound dispatch was observed. Data that
/// cannot be displayed safely retains the generic label, not a partly redacted
/// echo of model/tool arguments.
pub(crate) fn approved_public_query(raw: &str) -> String {
    if raw.len() > 96 || hidden_chars(raw) || contains_private(raw) {
        return WEB_QUERY.into();
    }
    let terms: Vec<_> = raw.split_whitespace().collect();
    if !(2..=9).contains(&terms.len())
        || terms.iter().any(|word| {
            word.len() > 26
                || !word.chars().all(|c| c.is_alphabetic() || c == '-')
                || matches!(
                    word.to_ascii_lowercase().as_str(),
                    "token"
                        | "senha"
                        | "cookie"
                        | "internal"
                        | "interno"
                        | "confidential"
                        | "privado"
                        | "privada"
                )
        })
    {
        return WEB_QUERY.into();
    }
    quoted(&terms.join(" "))
}

fn line_suffix(target: &str, path: &str) -> String {
    // Only retain the two structured numeric shapes generated by `target`.
    let suffix = target.strip_prefix(path);
    let line = |s: &str| s.parse::<u64>().ok().filter(|n| (1..=MAX_LINE).contains(n));
    if let Some(number) = suffix
        .and_then(|s| s.strip_prefix(" · linha "))
        .and_then(line)
    {
        return format!("{path} · linha {number}");
    }
    if let Some((lo, hi)) = suffix
        .and_then(|s| s.strip_prefix(" · linhas "))
        .and_then(|s| s.split_once('–'))
        .and_then(|(a, b)| Some((line(a)?, line(b)?)))
        && lo < hi
    {
        return format!("{path} · linhas {lo}–{hi}");
    }
    path.into()
}

fn path_target(args: &Value, raw: &str, numbered: bool) -> (String, Option<String>) {
    let Some(path) = relative_path(raw) else {
        return (PRIVATE_PATH.into(), None);
    };
    let line = |field: &str| args[field].as_u64().filter(|n| (1..=MAX_LINE).contains(n));
    let mut text = path.clone();
    if numbered && let Some(from) = line("start_line").or_else(|| line("line")) {
        if let Some(to) = line("end_line").filter(|n| *n > from) {
            text = format!("{path} · linhas {from}–{to}");
        } else {
            text = format!("{path} · linha {from}");
        }
    }
    (text, Some(path))
}

pub(crate) fn target(tool: &str, args: &Value) -> (String, Option<String>) {
    let path = || args["path"].as_str();
    let plain = |label: &str| (label.to_owned(), None);
    match tool {
        "read_file" | "edit_file" | "write_file" | "write_begin" | "write_chunk"
        | "write_status" | "write_finish" => {
            path().map_or_else(|| plain(PRIVATE_PATH), |path| path_target(args, path, true))
        }
        "list_files" | "repo_map" => path_target(args, path().unwrap_or("."), false),
        "verify_project" => {
            path().map_or_else(|| plain("Projeto"), |path| path_target(args, path, false))
        }
        "search_files" => {
            let description = args["query"]
                .as_str()
                .and_then(symbol)
                .map_or_else(|| PROJECT_QUERY.into(), quoted);
            (description, path().and_then(relative_path))
        }
        "run_command" | "command_start" | "command_status" | "command_stop" => plain(COMMAND),
        "web_search" => plain(WEB_QUERY),
        "web_fetch" | "repo_read" => plain("Fonte pública"),
        "research_note" | "research_finish" => plain("Evidências públicas"),
        "task_plan" | "start_project" => plain("Plano da tarefa"),
        _ => plain(""),
    }
}

const DETAILS: &[(&str, &str)] = &[
    ("erro", "A ferramenta retornou um erro."),
    ("falhou", "A ferramenta retornou um erro."),
    ("erro_ferramenta", "A ferramenta retornou um erro."),
    ("falha_da_ferramenta", "A ferramenta retornou um erro."),
    ("falha_backup", "Não foi possível criar o backup."),
    (
        "erro_verificador",
        "O verificador não confirmou o resultado.",
    ),
    ("sem_confirmacao", "A ferramenta não confirmou a ação."),
    (
        "acao_sem_confirmacao",
        "A ferramenta recusou ou não confirmou a ação.",
    ),
    ("recusada", "A ação não foi autorizada."),
    ("acesso_recusado", "A ação não foi autorizada."),
    ("interrompida", "A ação foi interrompida."),
    ("tempo_limite", "A ação atingiu o tempo limite."),
    (
        "argumentos_invalidos",
        "Os parâmetros da ação não eram válidos.",
    ),
    ("repeticao_bloqueada", "A repetição da ação foi bloqueada."),
    ("falha_verificacao", "A verificação não foi aprovada."),
    ("verificacao_falhou", "A verificação não foi aprovada."),
    ("orcamento_atingido", "O limite da tarefa foi atingido."),
];

pub(crate) fn safe_detail(code: &str) -> Option<String> {
    DETAILS
        .iter()
        .find_map(|(key, value)| (*key == code || *value == code).then(|| (*value).into()))
}

pub(crate) fn durable_entry(entry: &Entry) -> Entry {
    let mut safe = entry.clone();
    let text = safe.target.as_str();
    let quote = || text.strip_prefix('“').and_then(|s| s.strip_suffix('”'));
    let wants_path = matches!(
        safe.kind,
        Kind::Read
            | Kind::Search
            | Kind::List
            | Kind::Edit
            | Kind::Write
            | Kind::Verify
            | Kind::Backup
    );
    safe.path = safe
        .path
        .as_deref()
        .filter(|_| wants_path)
        .and_then(relative_path);
    safe.target = match safe.kind {
        Kind::Read | Kind::List | Kind::Edit | Kind::Write => safe
            .path
            .as_deref()
            .map_or_else(|| PRIVATE_PATH.into(), |p| line_suffix(text, p)),
        Kind::Search => quote().and_then(symbol).map_or_else(
            || {
                if safe.path.as_deref() == Some(text) {
                    text.into()
                } else {
                    PROJECT_QUERY.into()
                }
            },
            quoted,
        ),
        Kind::Verify => safe
            .path
            .as_deref()
            .map_or_else(|| "Projeto".into(), str::to_owned),
        Kind::Command => {
            // Do not apply the argument extractor to arbitrary stored strings:
            // only an exact canonical label emitted by that extractor survives.
            let label = approved_command(text);
            if label == text { label } else { COMMAND.into() }
        }
        Kind::WebSearch => quote().map_or_else(|| WEB_QUERY.into(), approved_public_query),
        Kind::WebRead => {
            if text == "Evidências públicas" {
                text.into()
            } else {
                "Fonte pública".into()
            }
        }
        Kind::Plan => "Plano da tarefa".into(),
        Kind::Backup => safe.path.as_deref().map_or_else(String::new, str::to_owned),
        Kind::Other => String::new(),
    };
    safe.detail = safe.detail.as_deref().and_then(safe_detail);
    safe.started_ms = safe.started_ms.min(MAX_EPOCH_MS);
    safe.duration_ms = safe.duration_ms.map(|d| d.min(MAX_DURATION_MS));
    safe
}

pub(crate) fn encode_trail(trail: &Trail) -> Value {
    if trail.entries.is_empty() && trail.omitted == 0 && trail.started_ms.is_none() {
        return Value::Null;
    }
    let mut trail = trail.clone();
    trail.normalize();
    let entries: Vec<_> = trail.entries.iter().take(MAX_ACTIONS).map(|entry| {
        let safe = durable_entry(entry);
        // Explicit projection: a future runtime field can't accidentally go to disk.
        json!({
            "id": safe.id, "sequence": safe.sequence, "kind": safe.kind,
            "target": safe.target, "path": safe.path, "detail": safe.detail,
            "status": safe.status, "started_ms": safe.started_ms, "duration_ms": safe.duration_ms
        })
    }).collect();
    json!({
        "version": SCHEMA, "entries": entries, "omitted": trail.omitted.min(MAX_OMITTED),
        "workdir": trail.workdir.as_deref().and_then(relative_path),
        "sequence": trail.sequence,
        "started_ms": trail.started_ms.map(|ms| ms.min(MAX_EPOCH_MS)),
        "ended_ms": trail.ended_ms.map(|ms| ms.min(MAX_EPOCH_MS)),
        "active_ms": trail.active_ms.map(|ms| ms.min(MAX_DURATION_MS))
    })
}

fn decode_entry(row: &Value) -> Option<Entry> {
    let text = |key: &str, limit: usize| row[key].as_str().filter(|s| s.len() <= limit);
    let kind = serde_json::from_value::<Kind>(json!(text("kind", 32)?)).ok()?;
    let status = serde_json::from_value::<Status>(json!(text("status", 32)?)).ok()?;
    let id = row["id"].as_u64().filter(|x| (1..u64::MAX).contains(x))?;
    let sequence = row["sequence"]
        .as_u64()
        .filter(|x| (1..u64::MAX).contains(x))?;
    Some(durable_entry(&Entry {
        id,
        sequence,
        kind,
        status,
        target: text("target", MAX_PATH_BYTES + 60)
            .unwrap_or_default()
            .into(),
        path: text("path", MAX_PATH_BYTES).map(str::to_owned),
        detail: text("detail", 96).map(str::to_owned),
        started_ms: row["started_ms"].as_u64()?,
        duration_ms: row["duration_ms"].as_u64(),
    }))
}

pub(crate) fn decode_trail(value: &Value) -> Trail {
    let mut trail = Trail::default();
    if value["version"].as_u64() != Some(SCHEMA) {
        return trail;
    }
    let Some(rows) = value["entries"].as_array() else {
        return trail;
    };
    // Newest bounded window; normalize keeps recent rows and errors among these.
    trail.entries = rows[rows.len().saturating_sub(MAX_SCAN_ROWS)..]
        .iter()
        .filter_map(decode_entry)
        .collect();
    trail.omitted = value["omitted"]
        .as_u64()
        .unwrap_or_default()
        .saturating_add(rows.len().saturating_sub(trail.entries.len()) as u64)
        .min(u64::from(MAX_OMITTED)) as u32;
    trail.workdir = value["workdir"].as_str().and_then(relative_path);
    trail.started_ms = value["started_ms"]
        .as_u64()
        .filter(|ms| *ms <= MAX_EPOCH_MS);
    trail.ended_ms = value["ended_ms"].as_u64().filter(|ms| *ms <= MAX_EPOCH_MS);
    trail.active_ms = value["active_ms"]
        .as_u64()
        .filter(|ms| *ms <= MAX_DURATION_MS);
    // Rebuild the sequence from trusted bounded entries, not a standalone
    // number that could prevent any future activity from being added.
    trail.sequence = trail
        .entries
        .iter()
        .map(|row| row.sequence)
        .max()
        .unwrap_or(0);
    trail.normalize();
    trail
}

pub(crate) fn serialize_trail<S: Serializer>(trail: &Trail, s: S) -> Result<S::Ok, S::Error> {
    encode_trail(trail).serialize(s)
}

pub(crate) fn deserialize_trail<'de, D: Deserializer<'de>>(d: D) -> Result<Trail, D::Error> {
    Ok(decode_trail(&Value::deserialize(d)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_targets_never_echo_unapproved_inputs() {
        let (text, path) = target(
            "read_file",
            &json!({
                "path":r"src\Operação café.rs", "start_line":1, "end_line":12,
                "content":"PRIVATE-FILE-CONTENT", "reasoning_content":"HIDDEN"
            }),
        );
        assert_eq!(text, "src/Operação café.rs · linhas 1–12");
        assert_eq!(path.as_deref(), Some("src/Operação café.rs"));
        let (text, _) = target("search_files", &json!({"query":"open_public_url"}));
        assert_eq!(text, "“open_public_url”");
        assert_eq!(
            target(
                "run_command",
                &json!({"command":"cargo test --password=FIXTURE"})
            )
            .0,
            COMMAND
        );
        assert_eq!(approved_command("cargo test -- --nocapture"), "cargo test");
        assert_eq!(approved_command("Invoke-OtherThing FIXTURE"), COMMAND);
        assert_eq!(
            approved_public_query("referências atuais para cafeteria"),
            "“referências atuais para cafeteria”"
        );
        assert_eq!(
            approved_public_query("https://example.org/?secret=FIXTURE"),
            WEB_QUERY
        );
        assert_eq!(
            target(
                "web_search",
                &json!({"query":"referências atuais para cafeteria"})
            )
            .0,
            WEB_QUERY
        );
        assert!(safe_detail("RAW-STDOUT").is_none());
        assert_eq!(
            safe_detail("tempo_limite").as_deref(),
            Some("A ação atingiu o tempo limite.")
        );
    }

    #[test]
    fn paths_with_private_or_invalid_components_are_never_stored() {
        for candidate in [
            r"C:\Users\fixture\secret.txt",
            r"..\a.rs",
            r"\\fixture\share",
            "https://example.org/file",
            "folder/.env.dev",
            "folder/credentials.json",
            "folder/id_rsa.pub",
            "folder/.ssh/config",
            "folder/CON",
            "folder/COM¹.txt",
            "one/aux.txt",
            "folder/item.",
            "a//b",
            "some%USER%/file",
            "folder/secrets/API",
            "folder/.git/config",
            "path/joão@example.org",
            "folder/foo\u{202e}bar",
        ] {
            assert!(relative_path(candidate).is_none(), "{candidate}");
        }
        assert!(relative_path(&"a".repeat(250)).is_none());
        assert_eq!(
            relative_path("src/Seleção, QA/task-runner.rs").as_deref(),
            Some("src/Seleção, QA/task-runner.rs")
        );
        assert_eq!(
            relative_path("src/loja/index.html").as_deref(),
            Some("src/loja/index.html")
        );
        assert_eq!(
            relative_path("criação/Estoque (outono).md").as_deref(),
            Some("criação/Estoque (outono).md")
        );
    }

    #[test]
    fn bounded_trail_keeps_recent_and_error_rows() {
        let mut trail = Trail::default();
        for number in 1..=260 {
            trail.entries.push(Entry {
                id: number,
                sequence: number,
                kind: Kind::List,
                target: ".".into(),
                path: Some(".".into()),
                status: if number == 1 {
                    Status::Error
                } else {
                    Status::Completed
                },
                detail: if number == 1 {
                    safe_detail("erro")
                } else {
                    None
                },
                started_ms: number,
                duration_ms: Some(1),
            });
        }
        let data = encode_trail(&trail);
        let roundtrip = decode_trail(&data);
        assert_eq!(roundtrip.entries.len(), MAX_ACTIONS);
        assert_eq!(roundtrip.omitted, 60);
        assert_eq!(roundtrip.entries[0].status, Status::Error);
        assert_eq!(roundtrip.entries.last().unwrap().sequence, 260);
    }
}
