//! Versioned local task journal. This envelope never carries authorizations.
use crate::{
    Result,
    chat::{safe, sensitive},
    engine, history, task, web_rank, windows,
};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
};

const VERSION: u64 = 1;
const RECORD_LIMIT: usize = 1_048_576;
const HISTORY_LIMIT: u64 = 16 * 1024 * 1024;
const RECORD_SCAN_LIMIT: usize = 4_096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DirectoryId {
    volume: u32,
    high: u32,
    low: u32,
}

impl DirectoryId {
    fn opened(path: &Path) -> Result<(File, Self)> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err("A pasta da tarefa não é um diretório local regular.".into());
        }
        Ok((
            file,
            Self {
                volume: info.dwVolumeSerialNumber,
                high: info.nFileIndexHigh,
                low: info.nFileIndexLow,
            },
        ))
    }

    fn value(self) -> Value {
        json!([self.volume, self.high, self.low])
    }

    fn decode(value: &Value) -> Result<Self> {
        let values = value
            .as_array()
            .filter(|xs| xs.len() == 3)
            .ok_or("Identidade de pasta inválida.")?;
        let field = |index: usize| {
            values[index]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("Identidade de pasta inválida.")
        };
        Ok(Self {
            volume: field(0)?,
            high: field(1)?,
            low: field(2)?,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct HistoryLink {
    filename: String,
    transcript_digest: String,
}

impl HistoryLink {
    fn read(root: &Path, filename: &str, conversation: &str) -> Result<Self> {
        if Path::new(filename).file_name() != Some(OsStr::new(filename))
            || Path::new(filename).extension() != Some(OsStr::new("json"))
        {
            return Err("Vínculo de conversa inválido.".into());
        }
        let stem = Path::new(filename)
            .file_stem()
            .and_then(OsStr::to_str)
            .ok_or("Histórico sem identificador.")?;
        if crate::checkpoint::conversation_key(stem) != conversation {
            return Err("Identidade da conversa não corresponde à tarefa.".into());
        }
        let path = safe(root, &format!("historico/{filename}"))?;
        let mut opened = windows::regular(&path)?;
        let mut data = Vec::new();
        (&mut opened)
            .take(HISTORY_LIMIT + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > HISTORY_LIMIT {
            return Err("Histórico excede o limite para vínculo de tarefa.".into());
        }
        let value: Value =
            serde_json::from_slice(data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&data))?;
        // Pin and title are presentation metadata and must not invalidate a task.
        let comparable = json!({
            "messages": value.get("messages").unwrap_or(&value),
            "workspace": value["workspace_dir"],
            "checkpoints": value["checkpoints"],
        });
        let bytes = serde_json::to_vec(&comparable)?;
        Ok(Self {
            filename: filename.to_owned(),
            transcript_digest: format!("{:x}", Sha256::digest(bytes)),
        })
    }

    fn value(&self) -> Value {
        json!({"file":self.filename,"transcript":self.transcript_digest})
    }

    fn decode(value: &Value) -> Result<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        let filename = value["file"]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 255)
            .ok_or("Nome do vínculo inválido.")?;
        let digest = value["transcript"]
            .as_str()
            .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("Revisão do vínculo inválida.")?;
        Ok(Some(Self {
            filename: filename.to_owned(),
            transcript_digest: digest.to_owned(),
        }))
    }
}

pub(crate) struct SavedTask {
    pub task: task::Task,
    project_id: DirectoryId,
    history: Option<HistoryLink>,
    digest: [u8; 32],
}

fn component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn directory(root: &Path, conversation: &str) -> Result<PathBuf> {
    if !component(conversation) {
        return Err("Identificador da conversa inválido.".into());
    }
    safe(root, &format!("tarefas/conv-{conversation}"))
}

fn path(root: &Path, conversation: &str, id: &str) -> Result<PathBuf> {
    if !component(conversation) || !component(id) {
        return Err("Identificador de tarefa inválido.".into());
    }
    safe(root, &format!("tarefas/conv-{conversation}/task-{id}.json"))
}

fn optional_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    let file = match windows::regular(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(RECORD_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > RECORD_LIMIT {
        return Err("Registro da tarefa excede o limite local.".into());
    }
    Ok(Some(bytes))
}

fn decode(bytes: &[u8], conversation: &str, id: &str) -> Result<SavedTask> {
    let value: Value = serde_json::from_slice(bytes)?;
    if value["version"].as_u64() != Some(VERSION) {
        return Err("Versão de registro de tarefa não suportada.".into());
    }
    let task = task::Task::decode(value["task"].clone())?;
    if task.conversation != conversation || task.id != id || !task.project.is_absolute() {
        return Err("O registro de tarefa não corresponde à conversa ou projeto.".into());
    }
    let identity = DirectoryId::decode(&value["project_identity"])?;
    let history = HistoryLink::decode(&value["history"])?;
    Ok(SavedTask {
        task,
        project_id: identity,
        history,
        digest: Sha256::digest(bytes).into(),
    })
}

/// Keep typed locations/keys intact. Redact human/model text before touching disk.
pub(crate) fn redact_text(input: &str) -> String {
    static EXTRA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?i)\b(?:api[_ -]?key|access[_ -]?token|passphrase|client[_ -]?secret)\s*[:=]\s*(?:"[^"\r\n]*(?:"|$)|'[^'\r\n]*(?:'|$)|[^\s]+)"#
    ).expect("static redaction pattern")
    });
    if input.to_ascii_uppercase().contains("PRIVATE KEY-----") {
        return "[conteúdo de chave privada omitido]".into();
    }
    web_rank::sanitize_query(&EXTRA.replace_all(input, "[redigido]")).text
}

fn sanitize(value: &mut Value, key: &str) {
    match value {
        Value::Object(object) => {
            object.retain(|field, node| {
                if matches!(
                    field.to_ascii_lowercase().as_str(),
                    "authorization"
                        | "approvals"
                        | "permissions"
                        | "reasoning"
                        | "reasoning_content"
                        | "chain_of_thought"
                        | "credential"
                        | "cookie"
                ) {
                    return false;
                }
                sanitize(node, field);
                true
            });
        }
        Value::Array(items) => items.iter_mut().for_each(|node| sanitize(node, key)),
        Value::String(text) if !matches!(key, "id" | "conversation" | "sha256" | "phase") => {
            *text = redact_text(text);
        }
        _ => {}
    }
}

fn validate_project(project: &Path) -> Result<DirectoryId> {
    let canonical = safe(project, ".")?;
    if canonical != project {
        return Err("Raiz persistida da tarefa não é canônica.".into());
    }
    Ok(DirectoryId::opened(project)?.1)
}

fn checked_commit(
    root: &Path,
    task: &task::Task,
    identity: DirectoryId,
    link: Option<&HistoryLink>,
    prior: Option<&[u8]>,
) -> Result<()> {
    let dest = path(root, &task.conversation, &task.id)?;
    let parent = directory(root, &task.conversation)?;
    let (_anchor, parent_id) = DirectoryId::opened(&parent)?;
    let mut payload = task.encode()?;
    // Preserve the locally typed project path. Nested evidence/project fields
    // are neither identity nor authority, so remove those from the exemption.
    if let Some(object) = payload.as_object_mut() {
        for (key, item) in object {
            if key != "project" {
                sanitize(item, key);
            }
        }
    }
    let bytes = serde_json::to_vec(&json!({
        "version":VERSION,
        "project_identity":identity.value(),
        "history":link.map(HistoryLink::value),
        "task":payload,
    }))?;
    if bytes.len() > RECORD_LIMIT {
        return Err("Registro da tarefa excede o limite local.".into());
    }
    decode(&bytes, &task.conversation, &task.id)?;
    if prior == Some(bytes.as_slice()) {
        return Ok(());
    }
    engine::atomic_checked(&dest, &bytes, || {
        if path(root, &task.conversation, &task.id)? != dest
            || DirectoryId::opened(&parent)?.1 != parent_id
            || optional_bytes(&dest)?.as_deref() != prior
        {
            return Err("O registro mudou antes de salvar. Reabra a tarefa.".into());
        }
        Ok(())
    })
}

fn prepare_parent(root: &Path, conversation: &str) -> Result<()> {
    let base = safe(root, "tarefas")?;
    match fs::create_dir(&base) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    DirectoryId::opened(&base)?;
    let directory = directory(root, conversation)?;
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    DirectoryId::opened(&directory)?;
    Ok(())
}

pub(crate) fn register(root: &Path, task: &task::Task, history_path: &Path) -> Result<()> {
    // Share the same safety/revision path used by the sidebar.
    let (_, _) = history::load(root, history_path)?;
    let file = history_path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or("Arquivo de conversa inválido.")?;
    let link = HistoryLink::read(root, file, &task.conversation)?;
    let identity = validate_project(&task.project)?;
    prepare_parent(root, &task.conversation)?;
    checked_commit(root, task, identity, Some(&link), None)
}

pub(crate) fn save(root: &Path, task: &task::Task) -> Result<()> {
    let identity = validate_project(&task.project)?;
    prepare_parent(root, &task.conversation)?;
    let path = path(root, &task.conversation, &task.id)?;
    let bytes = optional_bytes(&path)?;
    let saved = bytes
        .as_deref()
        .map(|data| decode(data, &task.conversation, &task.id))
        .transpose()?;
    if let Some(saved) = &saved {
        if saved.project_id != identity
            || saved.task.project != task.project
            || saved.task.objective != redact_text(&task.objective)
        {
            return Err("Mudou a identidade do projeto ou a solicitação original.".into());
        }
        if let Some(link) = &saved.history
            && HistoryLink::read(root, &link.filename, &task.conversation)? != *link
        {
            return Err(
                "A conversa foi alterada por fora. A tarefa foi pausada por segurança.".into(),
            );
        }
    }
    let link = saved.as_ref().and_then(|saved| saved.history.as_ref());
    checked_commit(root, task, identity, link, bytes.as_deref())
}

pub(crate) fn load_latest(root: &Path, conversation: &str) -> Result<Option<SavedTask>> {
    let dir = directory(root, conversation)?;
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut latest: Option<String> = None;
    for (index, item) in entries.enumerate() {
        if index >= RECORD_SCAN_LIMIT {
            return Err("Limite de registros locais da conversa excedido.".into());
        }
        let item = item?;
        let name = item.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_prefix("task-"))
            .and_then(|s| s.strip_suffix(".json"))
            .filter(|id| component(id))
        else {
            continue;
        };
        if latest.as_deref().is_none_or(|prev| id > prev) {
            latest = Some(id.to_owned());
        }
    }
    let Some(id) = latest else {
        return Ok(None);
    };
    let path = path(root, conversation, &id)?;
    let data = optional_bytes(&path)?.ok_or("O registro mudou ao abrir a conversa.")?;
    decode(&data, conversation, &id).map(Some)
}

fn current(root: &Path, saved: &SavedTask) -> Result<Vec<u8>> {
    let path = path(root, &saved.task.conversation, &saved.task.id)?;
    let bytes = optional_bytes(&path)?.ok_or("Registro da tarefa ausente.")?;
    if <[u8; 32]>::from(Sha256::digest(&bytes)) != saved.digest {
        return Err("O registro foi alterado; reabra a conversa.".into());
    }
    Ok(bytes)
}

pub(crate) fn recover(root: &Path, mut saved: SavedTask) -> Result<SavedTask> {
    use task::Phase;
    if matches!(
        saved.task.phase,
        Phase::Understanding
            | Phase::Planned
            | Phase::Researching
            | Phase::Consolidating
            | Phase::Synthesizing
            | Phase::Executing
            | Phase::Verifying
    ) {
        let bytes = current(root, &saved)?;
        saved.task.phase = Phase::Interrupted;
        saved.task.activity = "Interrompida antes da próxima confirmação durável.".into();
        saved.task.updated_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u128::from(u64::MAX)) as u64;
        saved.task.trail.interrupt_running(saved.task.updated_ms);
        checked_commit(
            root,
            &saved.task,
            saved.project_id,
            saved.history.as_ref(),
            Some(&bytes),
        )?;
        let path = path(root, &saved.task.conversation, &saved.task.id)?;
        let bytes = optional_bytes(&path)?.ok_or("A tarefa foi removida durante a recuperação.")?;
        return decode(&bytes, &saved.task.conversation, &saved.task.id);
    }
    Ok(saved)
}

// Only call for an observed length or digest mismatch, not a read failure.
fn artifact_changed_summary(task: &task::Task) -> String {
    let summary = task::continuity::summary(task, task::continuity::Comparison::ArtifactChanged);
    format!("Um artefato mudou. Retomada bloqueada, sem repetir gravações. Estado resumido (sem caminhos): {summary}")
}

pub(crate) fn resume(
    root: &Path,
    saved: &SavedTask,
    conversation: &str,
    project: &Path,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<task::Task> {
    // Cancellation must also abort legacy or read-only records with zero artifacts.
    let check_cancel = || -> Result<()> {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Retomada cancelada durante a verificação.".into());
        }
        Ok(())
    };
    check_cancel()?;
    if saved.task.conversation != conversation
        || saved.task.project != safe(project, ".")?
        || saved.project_id != validate_project(&saved.task.project)?
        || !matches!(
            saved.task.phase,
            task::Phase::Paused | task::Phase::Interrupted | task::Phase::AwaitingInput
        )
    {
        return Err("Não é possível retomar nesta conversa ou projeto.".into());
    }
    current(root, saved)?;
    let link = saved
        .history
        .as_ref()
        .ok_or("A tarefa não tem vínculo retomável com o histórico.")?;
    if HistoryLink::read(root, &link.filename, conversation)? != *link {
        return Err("O conteúdo da conversa mudou. Reabra antes de retomar.".into());
    }
    for artifact in &saved.task.artifacts {
        let path = safe(&saved.task.project, &artifact.path)?;
        if sensitive(&path) {
            return Err("Um artefato não pode ser validado por privacidade.".into());
        }
        let file = windows::regular(&path)?;
        if artifact.bytes > 256 * 1024 * 1024 {
            return Err("Artefato excede o limite da retomada. Não foi revalidado.".into());
        }
        if file.metadata()?.len() != artifact.bytes {
            return Err(artifact_changed_summary(&saved.task).into());
        }
        let mut hash = Sha256::new();
        let mut limited = file.take(artifact.bytes.saturating_add(1));
        let mut buffer = [0; 32 * 1024];
        let mut size = 0u64;
        loop {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err("Retomada cancelada durante a verificação.".into());
            }
            let count = limited.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            hash.update(&buffer[..count]);
        }
        if size != artifact.bytes
            || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&artifact.sha256)
        {
            return Err(artifact_changed_summary(&saved.task).into());
        }
    }
    check_cancel()?;
    let mut task = saved.task.clone();
    // Never resume a process/tool from an activity summary; only its row.
    task.trail.interrupt_running(task::wall_ms());
    Ok(task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Result<Self> {
            let root = std::env::temp_dir().join(format!("Gume-S16-Store-{}", crate::stamp()));
            fs::create_dir(&root)?;
            fs::create_dir(root.join("historico"))?;
            fs::create_dir(root.join("workspace"))?;
            Ok(Self(root))
        }
        fn task(&self, objective: &str) -> Result<(task::Task, PathBuf)> {
            let project = safe(&self.0.join("workspace"), ".")?;
            let history = self.0.join("historico/fixture.json");
            history::save(
                &self.0,
                &history,
                None,
                &serde_json::to_vec(
                    &json!({"messages":[],"workspace_dir":project,"title":"Fixture","task_shell":true}),
                )?,
            )?;
            let key = crate::checkpoint::conversation_key("fixture");
            Ok((
                task::Task::new(
                    "001".into(),
                    key,
                    project,
                    objective.into(),
                    task::Budget::default(),
                )?,
                history,
            ))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn request_is_durable_redacted_and_reopened_as_interrupted() -> Result<()> {
        let fixture = Fixture::new()?;
        let secret = "sk-FIXTURE-DRAFT-NOT-REAL";
        let (task, history) = fixture.task(&format!("Crie um site; token de teste {secret}"))?;
        register(&fixture.0, &task, &history)?;
        let path = path(&fixture.0, &task.conversation, &task.id)?;
        let bytes = fs::read_to_string(path)?;
        assert!(bytes.contains("Crie um site") && !bytes.contains(secret));
        assert!(bytes.contains("\"version\":1"));
        let found = load_latest(&fixture.0, &task.conversation)?.ok_or("Registro ausente")?;
        let found = recover(&fixture.0, found)?;
        assert_eq!(found.task.phase, task::Phase::Interrupted);
        assert!(
            resume(
                &fixture.0,
                &found,
                &task.conversation,
                &task.project,
                &AtomicBool::new(false)
            )
            .is_ok()
        );
        Ok(())
    }

    #[test]
    fn activity_trail_is_sanitized_recovered_and_resumed() -> Result<()> {
        use crate::activity::{Entry, Kind, Status};
        let fixture = Fixture::new()?;
        let (mut task, history) = fixture.task("Ler arquivo de fixture")?;
        // Old task records have no trail field at all.
        let mut legacy = task.encode()?;
        legacy.as_object_mut().unwrap().remove("trail");
        assert!(task::Task::decode(legacy)?.trail.entries.is_empty());

        let secret = "sk-FIXTURE-NOT-A-REAL-TOKEN";
        task.trail.entries.push(Entry {
            id: 7,
            sequence: 7,
            kind: Kind::Read,
            path: Some("src/ação.rs".into()),
            target: format!("RACIOCINIO-OCULTO {secret}"),
            detail: Some("STDOUT-RAW-FIXTURE".into()),
            status: Status::Running,
            started_ms: task::wall_ms(),
            duration_ms: None,
        });
        task.trail.entries.push(Entry {
            id: 8,
            sequence: 8,
            kind: Kind::WebRead,
            path: None,
            target: "https://example.invalid/page?credential=FIXTURE-PRIVATE".into(),
            detail: Some("RAW-FILE-BODY".into()),
            status: Status::Completed,
            started_ms: task::wall_ms(),
            duration_ms: Some(20),
        });
        task.trail.sequence = 8;
        task.trail.workdir = Some("projeto-fixture".into());
        register(&fixture.0, &task, &history)?;
        let path = path(&fixture.0, &task.conversation, &task.id)?;
        let bytes = fs::read_to_string(&path)?;
        for private in [
            secret,
            "RACIOCINIO-OCULTO",
            "STDOUT-RAW-FIXTURE",
            "RAW-FILE-BODY",
            "FIXTURE-PRIVATE",
        ] {
            assert!(!bytes.contains(private), "{private} leaked");
        }
        let found = load_latest(&fixture.0, &task.conversation)?.ok_or("Registro ausente")?;
        assert_eq!(found.task.trail.entries[0].status, Status::Running);
        let found = recover(&fixture.0, found)?;
        assert_eq!(found.task.trail.entries[0].id, 7);
        assert_eq!(found.task.trail.entries[0].sequence, 7);
        assert_eq!(found.task.trail.entries[0].status, Status::Interrupted);
        assert_eq!(found.task.trail.entries[0].target, "src/ação.rs");
        assert_eq!(found.task.trail.entries[1].status, Status::Completed);
        let reopened = resume(
            &fixture.0,
            &found,
            &task.conversation,
            &task.project,
            &AtomicBool::new(false),
        )?;
        assert_eq!(reopened.trail.entries.len(), 2);
        assert_eq!(reopened.trail.workdir.as_deref(), Some("projeto-fixture"));
        Ok(())
    }

    #[test]
    fn recover_interrupts_consolidation_and_synthesis() -> Result<()> {
        for phase in [task::Phase::Consolidating, task::Phase::Synthesizing] {
            let fixture = Fixture::new()?;
            let (mut record, history) = fixture.task("Compare fontes públicas já abertas")?;
            register(&fixture.0, &record, &history)?;
            record.phase = phase;
            record.usage.steps = 4;
            record.usage.searches = 3;
            save(&fixture.0, &record)?;
            let saved = load_latest(&fixture.0, &record.conversation)?.ok_or("Registro ausente")?;
            let saved = recover(&fixture.0, saved)?;
            assert_eq!(saved.task.phase, task::Phase::Interrupted);
            assert_eq!(saved.task.usage.steps, 4);
            assert_eq!(saved.task.usage.searches, 3);
            assert_eq!(
                load_latest(&fixture.0, &record.conversation)?
                    .ok_or("Registro recuperado ausente")?
                    .task
                    .phase,
                task::Phase::Interrupted
            );
        }
        Ok(())
    }

    #[test]
    fn resume_is_bound_to_directory_and_published_content() -> Result<()> {
        let fixture = Fixture::new()?;
        let (mut task, history) = fixture.task("Crie uma página local")?;
        register(&fixture.0, &task, &history)?;
        let contents = b"<p>Fixture</p>";
        let dest = task.project.join("index.html");
        fs::write(&dest, contents)?;
        task.artifacts.push(task::Artifact {
            path: "index.html".into(),
            bytes: contents.len() as u64,
            sha256: format!("{:x}", Sha256::digest(contents)),
        });
        task.phase = task::Phase::Paused;
        save(&fixture.0, &task)?;
        let found = load_latest(&fixture.0, &task.conversation)?.ok_or("Registro ausente")?;
        let cancel = AtomicBool::new(false);
        assert!(
            resume(
                &fixture.0,
                &found,
                &task.conversation,
                &task.project,
                &cancel
            )
            .is_ok()
        );
        fs::write(&dest, b"<p>Alterado</p>")?;
        assert!(
            resume(
                &fixture.0,
                &found,
                &task.conversation,
                &task.project,
                &cancel
            )
            .is_err()
        );
        fs::write(&dest, contents)?;
        fs::rename(&task.project, fixture.0.join("old-workspace"))?;
        fs::create_dir(&task.project)?;
        fs::write(&dest, contents)?;
        assert!(
            resume(
                &fixture.0,
                &found,
                &task.conversation,
                &task.project,
                &cancel
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn legacy_history_listing_does_not_modify_original() -> Result<()> {
        let fixture = Fixture::new()?;
        let path = fixture.0.join("historico/legacy.json");
        let bytes = br#"["pergunta anterior","resposta anterior"]"#;
        fs::write(&path, bytes)?;
        let rows = history::list(&fixture.0)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "pergunta anterior");
        assert_eq!(fs::read(path)?, bytes);
        Ok(())
    }

    #[test]
    fn continuity_cancel_without_artifacts_or_disk_writes() -> Result<()> {
        let fixture = Fixture::new()?;
        let (mut task, history) = fixture.task("Responder sobre Rust")?;
        task.phase = task::Phase::Paused;
        register(&fixture.0, &task, &history)?;
        let p = path(&fixture.0,&task.conversation,&task.id)?;
        let bytes = fs::read(&p)?;
        let saved = load_latest(&fixture.0,&task.conversation)?.unwrap();
        let error = resume(&fixture.0,&saved,&task.conversation,&task.project,&AtomicBool::new(true)).unwrap_err();
        assert!(error.to_string().contains("Retomada cancelada"));
        assert_eq!(bytes, fs::read(p)?);
        Ok(())
    }

    #[test]
    fn continuity_restart_detects_same_size_external_change_without_leaking_filename() -> Result<()> {
        let fixture = Fixture::new()?;
        let (mut task, history) = fixture.task("Criar um site local")?;
        let local = "CANARIO-ARQUIVO.html";
        let path = task.project.join(local);
        let before = b"<p>A</p>";
        fs::write(&path, before)?;
        task.artifacts.push(task::Artifact {path:local.into(), bytes: before.len() as u64, sha256:format!("{:x}",Sha256::digest(before))});
        task.phase=task::Phase::Paused;
        register(&fixture.0, &task, &history)?;
        let reopened=load_latest(&fixture.0,&task.conversation)?.unwrap();
        fs::write(&path, b"<p>B</p>")?;
        let err=resume(&fixture.0,&reopened,&task.conversation,&task.project,&AtomicBool::new(false)).unwrap_err().to_string();
        assert!(err.contains("divergencia_observada_na_retomada"));
        assert!(!err.contains("CANARIO"));
        assert_eq!(fs::read(path)?, b"<p>B</p>");
        Ok(())
    }
}
