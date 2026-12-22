//! Incremental checkpoints for approved edit_file/write_file calls only.
use crate::{
    Result,
    chat::{safe, sensitive},
    engine::atomic_checked,
    windows::regular,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Error, ErrorKind, Read, Seek, SeekFrom, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
        FileDispositionInfo, GetFileInformationByHandle, GetFinalPathNameByHandleW,
        SetFileInformationByHandle,
    },
};

const AREA: &str = "backups/checkpoints";
const MAX_FILE: usize = 64 * 1024 * 1024;
const MAX_TRACKED: usize = 32;
const MAX_TURN_BYTES: usize = 128 * 1024 * 1024;
const MAX_RESTORE_BYTES: usize = 192 * 1024 * 1024;
const MAX_LEDGER: usize = 256 * 1024;
const RETAIN: usize = 6;
const ID_LEN: usize = 56;
static SERIAL: AtomicU64 = AtomicU64::new(0);
static LOCK: Mutex<()> = Mutex::new(());

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn hex(s: &str, width: usize) -> bool {
    s.len() == width && s.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
}
pub(crate) fn conversation_key(seed: &str) -> String {
    hash(seed.as_bytes())
}
pub(crate) fn valid_turn_id(id: &str) -> bool {
    hex(id, ID_LEN)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Content {
    sha: String,
    len: usize,
}
impl Content {
    fn bytes(bytes: &[u8]) -> Self {
        Self {
            sha: hash(bytes),
            len: bytes.len(),
        }
    }
    fn from_json(value: &Value) -> Option<Self> {
        let sha = value["sha256"].as_str()?;
        let len = usize::try_from(value["bytes"].as_u64()?).ok()?;
        (hex(sha, 64) && len <= MAX_FILE).then(|| Self {
            sha: sha.into(),
            len,
        })
    }
    fn json(&self) -> Value {
        json!({"sha256":self.sha,"bytes":self.len})
    }
}
#[derive(Clone, Debug)]
struct Change {
    relative: String,
    before: Option<Content>,
    after: Content,
}
#[derive(Clone, Debug)]
struct Record {
    id: String,
    parent: Option<String>,
    changes: Vec<Change>,
}
#[derive(Default)]
struct Ledger {
    records: Vec<Record>,
    revision: u64,
    sha: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Turn(Arc<TurnState>);
struct TurnState {
    install: PathBuf,
    project: PathBuf,
    project_id: String,
    conversation: String,
    id: String,
    ready: AtomicBool,
}

fn exact_local(path: &Path) -> Result<PathBuf> {
    let canonical = safe(path, ".")?;
    let _ = crate::lsp_proto::plain_windows_path(&canonical)?;
    if !canonical.is_dir() {
        return Err("Pasta canônica indisponível.".into());
    }
    Ok(canonical)
}

fn checkpoint_sensitive(path: &Path) -> bool {
    sensitive(path)
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    ".git" | ".svn" | ".hg" | ".ssh" | ".aws" | ".gnupg"
                )
            })
}

fn bound(project: &Path, install: &Path) -> Result<()> {
    if project.ancestors().any(checkpoint_sensitive) {
        return Err(
            "A raiz do projeto está em um caminho sensível; checkpoint indisponível.".into(),
        );
    }
    let project = crate::lsp_proto::plain_windows_path(project)?.to_ascii_lowercase();
    let area = crate::lsp_proto::plain_windows_path(install)?
        .trim_end_matches('/')
        .to_ascii_lowercase()
        + "/"
        + AREA;
    let within = |a: &str, b: &str| {
        a.strip_prefix(b.trim_end_matches('/'))
            .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('/'))
    };
    if within(&project, &area) || within(&area, &project) {
        return Err("O projeto não pode conter nem ser a pasta reservada de checkpoints.".into());
    }
    Ok(())
}

fn relative(input: &str) -> Result<String> {
    if input.is_empty() || input.len() > 512 || input.contains(':') {
        return Err("Caminho de checkpoint inválido.".into());
    }
    let mut out = Vec::new();
    for c in Path::new(input).components() {
        let Component::Normal(name) = c else {
            return Err("Caminho de checkpoint não é relativo.".into());
        };
        let s = name.to_str().ok_or("Nome de arquivo não é UTF-8.")?;
        if checkpoint_sensitive(Path::new(s))
            || s.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
        {
            return Err(
                "Arquivo sensível ou metadado de versão não é capturado; edição cancelada.".into(),
            );
        }
        out.push(s);
    }
    if out.is_empty() {
        return Err("Caminho de checkpoint vazio.".into());
    }
    Ok(out.join("/"))
}

fn project_path(root: &Path, input: &str) -> Result<(String, PathBuf)> {
    let rel = relative(input)?;
    let path = safe(root, &rel)?;
    Ok((rel, path))
}

fn directory(path: &Path) -> std::io::Result<File> {
    let dir = OpenOptions::new()
        .access_mode(FILE_TRAVERSE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let flags = dir.metadata()?.file_attributes();
    if flags & FILE_ATTRIBUTE_DIRECTORY == 0 || flags & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Pasta de checkpoint não é regular.",
        ));
    }
    Ok(dir)
}

fn guard_root(canonical: &Path) -> Result<Vec<File>> {
    let mut guards = vec![];
    let list = canonical.ancestors().collect::<Vec<_>>();
    for ancestor in list.into_iter().rev() {
        guards.push(directory(ancestor)?);
    }
    if exact_local(canonical)? != canonical {
        return Err("Raiz do checkpoint mudou durante a operação.".into());
    }
    Ok(guards)
}

fn child_dir(root: &Path, relative: &str, create: bool) -> Result<(PathBuf, File)> {
    let path = safe(root, relative)?;
    let handle = match directory(&path) {
        Ok(handle) => handle,
        Err(e) if e.kind() == ErrorKind::NotFound && create => {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
            directory(&path)?
        }
        Err(e) => return Err(e.into()),
    };
    if safe(root, relative)? != path {
        return Err("Pasta de checkpoint mudou durante a operação.".into());
    }
    Ok((path, handle))
}

fn verify_handle(file: &File, expected: &Path) -> Result<()> {
    let mut attributes = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut attributes) } == 0 {
        return Err(Error::last_os_error().into());
    }
    if attributes.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || attributes.nNumberOfLinks != 1
    {
        return Err("Arquivo de checkpoint não é regular ou possui links.".into());
    }
    let mut name = [0u16; 4096];
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            name.as_mut_ptr(),
            name.len() as u32,
            0,
        )
    } as usize;
    if len == 0 || len >= name.len() {
        return Err("Caminho final de arquivo não confirmado.".into());
    }
    let canonical = PathBuf::from(String::from_utf16(&name[..len])?);
    let output = crate::lsp_proto::plain_windows_path(&canonical)?;
    let requested = crate::lsp_proto::plain_windows_path(expected)?;
    // Files can be named with a different ASCII case on ordinary NTFS;
    // do not allow a different directory or an alias with different components.
    if !output.eq_ignore_ascii_case(&requested) {
        return Err("Arquivo abriu em outro caminho; operação cancelada.".into());
    }
    Ok(())
}

fn read_from(file: &mut File, max: usize) -> Result<Vec<u8>> {
    let current = usize::try_from(file.metadata()?.len())?;
    if current > max {
        return Err("Arquivo acima do limite do checkpoint.".into());
    }
    file.seek(SeekFrom::Start(0))?;
    let mut out = Vec::with_capacity(current);
    file.take((max + 1) as u64).read_to_end(&mut out)?;
    if out.len() != current {
        return Err("Arquivo mudou durante a leitura do checkpoint.".into());
    }
    Ok(out)
}

fn get(path: &Path, max: usize) -> Result<Option<Vec<u8>>> {
    match regular(path) {
        Ok(mut file) => {
            verify_handle(&file, path)?;
            Ok(Some(read_from(&mut file, max)?))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn exists(path: &Path, max: usize) -> Result<Vec<u8>> {
    get(path, max)?.ok_or_else(|| "Arquivo do checkpoint ausente.".into())
}

fn project_key(project: &Path, guards: &[File]) -> Result<String> {
    let guard = guards.last().ok_or("Projeto sem guarda de identidade.")?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(guard.as_raw_handle(), &mut info) } == 0 {
        return Err(Error::last_os_error().into());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err("Identidade da pasta de projeto não confirmada.".into());
    }
    let mut identity = crate::lsp_proto::plain_windows_path(project)?.into_bytes();
    identity.push(0);
    identity.extend(info.dwVolumeSerialNumber.to_le_bytes());
    identity.extend(info.nFileIndexHigh.to_le_bytes());
    identity.extend(info.nFileIndexLow.to_le_bytes());
    Ok(hash(&identity))
}

struct Store {
    folder: PathBuf,
    conversation: String,
    project: String,
    _guard: Vec<File>,
    _lock: File,
}
impl Store {
    fn open(install: &Path, project: &Path, conversation: &str, create: bool) -> Result<Self> {
        if !hex(conversation, 64) {
            return Err("Chave da conversa inválida.".into());
        }
        bound(project, install)?;
        let mut guard = guard_root(install)?;
        let project_guards = guard_root(project)?;
        let project_id = project_key(project, &project_guards)?;
        guard.extend(project_guards);
        let mut folder = install.to_owned();
        for name in ["backups", "checkpoints", conversation] {
            let (next, handle) = child_dir(&folder, name, create)?;
            folder = next;
            guard.push(handle);
        }
        let path = safe(&folder, "ledger.lock")?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .truncate(false)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        verify_handle(&lock, &path)?;
        Ok(Self {
            folder,
            conversation: conversation.into(),
            project: project_id,
            _guard: guard,
            _lock: lock,
        })
    }
    fn check_pending(&self) -> Result<()> {
        let path = safe(&self.folder, "pending.json")?;
        if get(&path, MAX_LEDGER)?.is_some() {
            return Err("Há uma operação de checkpoint interrompida. O manifesto e as imagens foram preservados; nenhuma nova alteração pode usar esta cadeia até revisão.".into());
        }
        Ok(())
    }
    fn journal(&self, value: Value) -> Result<File> {
        let bytes = serde_json::to_vec(&value)?;
        if bytes.len() > MAX_LEDGER {
            return Err("Intenção de checkpoint acima do limite.".into());
        }
        let path = safe(&self.folder, "pending.json")?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        verify_handle(&file, &path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(file)
    }
    fn read(&self) -> Result<Ledger> {
        let path = safe(&self.folder, "manifest.json")?;
        let Some(bytes) = get(&path, MAX_LEDGER)? else {
            return Ok(Ledger::default());
        };
        let value: Value = serde_json::from_slice(&bytes)?;
        if value["format"] != 1
            || value["conversa"] != self.conversation
            || value["projeto_sha256"] != self.project
        {
            return Err("Manifesto não pertence a esta conversa e projeto.".into());
        }
        let rows = value["turnos"]
            .as_array()
            .filter(|rows| rows.len() <= RETAIN)
            .ok_or("Turnos de checkpoint inválidos.")?;
        let mut records: Vec<Record> = vec![];
        for row in rows {
            let id = row["id"]
                .as_str()
                .filter(|s| hex(s, ID_LEN))
                .ok_or("ID de checkpoint inválido.")?;
            let parent = match &row["pai"] {
                Value::Null => None,
                Value::String(p) if hex(p, ID_LEN) && p != id => Some(p.clone()),
                _ => return Err("Vínculo de checkpoint inválido.".into()),
            };
            if records.iter().any(|r| r.id == id)
                || records
                    .last()
                    .is_some_and(|r| parent.as_deref() != Some(&r.id))
            {
                return Err(
                    "O histórico de checkpoints contém uma lacuna ou ramo divergente.".into(),
                );
            }
            let values = row["arquivos"]
                .as_array()
                .filter(|rows| !rows.is_empty() && rows.len() <= MAX_TRACKED)
                .ok_or("Arquivos de checkpoint inválidos.")?;
            let mut changes: Vec<Change> = vec![];
            let mut total = 0usize;
            for item in values {
                let path = item["caminho"].as_str().ok_or("Caminho ausente.")?;
                if relative(path)? != path
                    || changes
                        .iter()
                        .any(|e| e.relative.eq_ignore_ascii_case(path))
                {
                    return Err("Caminho não canônico ou repetido no checkpoint.".into());
                }
                let before = if item["antes"].is_null() {
                    None
                } else {
                    Some(Content::from_json(&item["antes"]).ok_or("SHA anterior inválido.")?)
                };
                let after = Content::from_json(&item["depois"]).ok_or("SHA posterior inválido.")?;
                total = total.saturating_add(before.as_ref().map_or(0, |b| b.len));
                if total > MAX_TURN_BYTES {
                    return Err("Checkpoint acima do teto de bytes por turno.".into());
                }
                changes.push(Change {
                    relative: path.into(),
                    before,
                    after,
                });
            }
            records.push(Record {
                id: id.into(),
                parent,
                changes,
            });
        }
        let revision = value["revisao"]
            .as_u64()
            .ok_or("Revisão do manifesto inválida.")?;
        Ok(Ledger {
            records,
            revision,
            sha: Some(hash(&bytes)),
        })
    }
    fn persist(&self, old: &Ledger, records: &[Record]) -> Result<()> {
        let rows=records.iter().map(|record| {
            let files=record.changes.iter().map(|c|json!({
                "caminho":c.relative,"antes":c.before.as_ref().map(Content::json),"depois":c.after.json()
            })).collect::<Vec<_>>();
            json!({"id":record.id,"pai":record.parent,"arquivos":files})
        }).collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&json!({
            "format":1,"conversa":self.conversation,"projeto_sha256":self.project,
            "revisao":old.revision.checked_add(1).ok_or("Revisões excessivas.")?,"turnos":rows
        }))?;
        if bytes.len() > MAX_LEDGER {
            return Err("Manifesto de checkpoints acima do limite.".into());
        }
        let path = safe(&self.folder, "manifest.json")?;
        atomic_checked(&path, &bytes, || {
            if safe(&self.folder, "manifest.json")? != path
                || get(&path, MAX_LEDGER)?.map(|b| hash(&b)) != old.sha
            {
                return Err("O manifesto mudou antes de publicar o checkpoint.".into());
            }
            Ok(())
        })
    }
    fn blob(&self, id: &str, source: &Content) -> Result<PathBuf> {
        if !hex(id, ID_LEN) || !hex(&source.sha, 64) {
            return Err("Identidade de dados do checkpoint inválida.".into());
        }
        safe(&self.folder, &format!("{id}/{}.bin", source.sha))
    }
    fn prune(&self, record: &Record) {
        let Ok((path, guard)) = child_dir(&self.folder, &record.id, false) else {
            return;
        };
        // Never remove unidentified paths; candidate directories are guarded.
        for change in &record.changes {
            let Some(content) = change.before.as_ref() else {
                continue;
            };
            let Ok(blob) = self.blob(&record.id, content) else {
                continue;
            };
            // Exclusive mutation handle verifies link count and final destination again.
            if let Ok((file, bytes)) = lock_target(&blob, true, MAX_FILE)
                && Content::bytes(&bytes) == *content
            {
                let _ = disposition(&file, true);
            }
        }
        drop(guard);
        let _ = fs::remove_dir(path);
    }
}

fn lock_target(path: &Path, deleting: bool, limit: usize) -> Result<(File, Vec<u8>)> {
    regular(path)?;
    let access = GENERIC_READ | GENERIC_WRITE | if deleting { DELETE } else { 0 };
    let mut file = OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    verify_handle(&file, path)?;
    let bytes = read_from(&mut file, limit)?;
    Ok((file, bytes))
}

fn disposition(file: &File, delete: bool) -> std::io::Result<()> {
    let mut state = FILE_DISPOSITION_INFO { DeleteFile: delete };
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_mut(&mut state).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

fn update(file: &mut File, bytes: &[u8]) -> Result<()> {
    file.seek(SeekFrom::Start(0))?;
    file.write_all(bytes)?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()?;
    Ok(())
}

/// A read-only result for an interrupted, newly created artifact.
pub(crate) enum CreationEvidence {
    /// No record for this path and no file at the destination.
    Absent,
    /// This exact original turn retained a complete creation and the final bytes still match.
    Committed,
}

impl Turn {
    pub(crate) fn new(install: &Path, project: &Path, conversation: &str) -> Result<Self> {
        let install = exact_local(install)?;
        let project = exact_local(project)?;
        bound(&project, &install)?;
        let project_id = project_key(&project, &guard_root(&project)?)?;
        if !hex(conversation, 64) {
            return Err("Chave da conversa inválida.".into());
        }
        let id = format!(
            "{:032x}{:08x}{:016x}",
            crate::stamp(),
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        );
        Ok(Self(Arc::new(TurnState {
            install,
            project,
            project_id,
            conversation: conversation.into(),
            id,
            ready: AtomicBool::new(false),
        })))
    }
    pub(crate) fn id(&self) -> Option<String> {
        self.0
            .ready
            .load(Ordering::Acquire)
            .then(|| self.0.id.clone())
    }

    /// Identifies the intended receipt even before this turn publishes anything.
    /// It is not itself a receipt and grants no write/restore permission.
    pub(crate) fn intent_id(&self) -> &str {
        &self.0.id
    }

    pub(crate) fn creation_evidence(
        &self,
        intent: &str,
        path: &str,
        after: &[u8],
    ) -> Result<CreationEvidence> {
        if !hex(intent, ID_LEN) || after.len() > MAX_FILE {
            return Err("Intencao de publicacao invalida.".into());
        }
        let state = &self.0;
        let _lock = LOCK.lock().map_err(|_| "Checkpoints indisponiveis.")?;
        let guards = guard_root(&state.project)?;
        if project_key(&state.project, &guards)? != state.project_id {
            return Err("Identidade do projeto de checkpoint mudou.".into());
        }
        let (rel, dest) = project_path(&state.project, path)?;
        let _parent = guard_root(dest.parent().ok_or("Arquivo sem pasta pai.")?)?;
        let current = get(&dest, MAX_FILE)?.as_deref().map(Content::bytes);
        let wanted = Content::bytes(after);
        let convo = safe(&state.install, &format!("{AREA}/{}", state.conversation))?;
        match convo.symlink_metadata() {
            Err(err) if err.kind() == ErrorKind::NotFound && current.is_none() => {
                return Ok(CreationEvidence::Absent);
            }
            Err(err) => return Err(err.into()),
            Ok(_) => (),
        }
        let store = Store::open(&state.install, &state.project, &state.conversation, false)?;
        store.check_pending()?;
        let ledger = store.read()?;
        let mut matches = ledger.records.iter().rev().filter_map(|row| {
            row.changes
                .iter()
                .find(|change| change.relative.eq_ignore_ascii_case(&rel))
                .map(|change| (row, change))
        });
        match matches.next() {
            Some((row,change)) if row.id==intent && change.relative==rel && change.before.is_none()
                && change.after==wanted && current.as_ref()==Some(&wanted) => Ok(CreationEvidence::Committed),
            None if current.is_none()=>Ok(CreationEvidence::Absent),
            _=>Err("Checkpoint, destino ou hash nao comprova a publicacao original. Revisao manual necessaria.".into())
        }
    }

    /// Durable proof that the current turn applied an approved edit whose final
    /// bytes are still on disk. The no-pending check also prevents a crash
    /// between journal and manifest from being mistaken for a confirmed edit.
    pub(crate) fn edit_evidence(
        &self,
        path: &str,
        before: &[u8],
        after: &[u8],
        same_turn_predecessor: bool,
    ) -> Result<()> {
        if before.len() > MAX_FILE || after.len() > MAX_FILE || before == after {
            return Err("Conteúdo da edição aprovada inválido.".into());
        }
        let state = &self.0;
        if !state.ready.load(Ordering::Acquire) {
            return Err("Edição não confirmada no checkpoint.".into());
        }
        let _lock = LOCK.lock().map_err(|_| "Checkpoints indisponiveis.")?;
        let guards = guard_root(&state.project)?;
        if project_key(&state.project, &guards)? != state.project_id {
            return Err("Identidade do projeto de checkpoint mudou.".into());
        }
        let (rel, dest) = project_path(&state.project, path)?;
        if rel != path {
            return Err("Caminho da edição diverge do registro canônico do checkpoint.".into());
        }
        let _parent = guard_root(dest.parent().ok_or("Arquivo sem pasta pai.")?)?;
        if get(&dest, MAX_FILE)?.as_deref() != Some(after) {
            return Err("O conteúdo atual não corresponde à edição aprovada no checkpoint.".into());
        }
        let convo = safe(&state.install, &format!("{AREA}/{}", state.conversation))?;
        if convo.symlink_metadata().is_err() {
            return Err("Checkpoint da conversa não encontrado.".into());
        }
        let store = Store::open(&state.install, &state.project, &state.conversation, false)?;
        store.check_pending()?;
        let ledger = store.read()?;
        let record = ledger
            .records
            .last()
            .ok_or("Registro de edição ausente no checkpoint.")?;
        if record.id != state.id {
            return Err("O último checkpoint não pertence a este turno.".into());
        }
        let change = record
            .changes
            .iter()
            .find(|change| change.relative == rel)
            .ok_or("Caminho sem registro de edição no checkpoint atual.")?;
        if change.after != Content::bytes(after) {
            return Err("O manifesto do checkpoint não confirma o conteúdo aprovado.".into());
        }
        match &change.before {
            Some(previous) if *previous == Content::bytes(before) => Ok(()),
            Some(_) if same_turn_predecessor => Ok(()),
            None if same_turn_predecessor => Ok(()),
            Some(_) => Err(
                "A imagem anterior do checkpoint diverge da publicação editada; revisão manual necessária."
                    .into(),
            ),
            None => Err("A publicação original não coincide com o início deste turno.".into()),
        }
    }

    pub(crate) fn apply(
        &self,
        path: &str,
        expected: Option<[u8; 32]>,
        after: &[u8],
        apply: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if after.len() > MAX_FILE {
            return Err("O arquivo supera o limite de 64 MiB do checkpoint.".into());
        }
        let state = &self.0;
        let _lock = LOCK.lock().map_err(|_| "Checkpoints indisponíveis.")?;
        let project_guards = guard_root(&state.project)?;
        if project_key(&state.project, &project_guards)? != state.project_id {
            return Err("A pasta do projeto foi substituída; checkpoint indisponível.".into());
        }
        let (rel, path) = project_path(&state.project, path)?;
        let next = Content::bytes(after);
        let wanted = expected
            .as_ref()
            .map(|value| value.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let bytes = get(&path, MAX_FILE)?;
        let original = bytes.as_deref().map(Content::bytes);
        if original.as_ref().map(|current| &current.sha) != wanted.as_ref() {
            return Err("Arquivo mudou antes do checkpoint; não foi alterado.".into());
        }
        if original.as_ref() == Some(&next) {
            return apply();
        }
        let store = Store::open(&state.install, &state.project, &state.conversation, true)?;
        store.check_pending()?;
        let ledger = store.read()?;
        let mut records = ledger.records.clone();
        if state.ready.load(Ordering::Acquire) {
            if records.last().is_none_or(|record| record.id != state.id) {
                return Err("O turno já foi fechado ou o histórico de checkpoints mudou.".into());
            }
        } else {
            if records.iter().any(|record| record.id == state.id) {
                return Err("ID de checkpoint já em uso.".into());
            }
            let parent = records.last().map(|row| row.id.clone());
            records.push(Record {
                id: state.id.clone(),
                parent,
                changes: vec![],
            });
        }
        let record = records.last_mut().ok_or("Turno de checkpoint ausente.")?;
        let existing = record
            .changes
            .iter_mut()
            .find(|change| change.relative.eq_ignore_ascii_case(&rel));
        let (_directory, _checkpoint_guard) = child_dir(&store.folder, &state.id, true)?;
        let mut staged = None;
        if let Some(entry) = existing {
            if entry.relative != rel || original.as_ref() != Some(&entry.after) {
                return Err(
                    "Arquivo mudou fora das edições rastreadas; checkpoint recusado.".into(),
                );
            }
            entry.after = next.clone();
        } else {
            if record.changes.len() >= MAX_TRACKED
                || record
                    .changes
                    .iter()
                    .filter_map(|c| c.before.as_ref())
                    .map(|c| c.len)
                    .sum::<usize>()
                    .saturating_add(original.as_ref().map_or(0, |c| c.len))
                    > MAX_TURN_BYTES
            {
                return Err(
                    "Limite de arquivos ou espaço por checkpoint atingido; arquivo inalterado."
                        .into(),
                );
            }
            if let Some(content) = original.as_ref() {
                let blob = store.blob(&state.id, content)?;
                let raw = bytes.as_deref().ok_or("Imagem anterior ausente.")?;
                match OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .share_mode(FILE_SHARE_READ)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(&blob)
                {
                    Ok(mut file) => {
                        verify_handle(&file, &blob)?;
                        file.write_all(raw)?;
                        file.sync_all()?;
                        staged = Some((blob, content.clone()));
                    }
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                        if Content::bytes(&exists(&blob, MAX_FILE)?) != *content {
                            return Err("Imagem anterior de checkpoint divergente.".into());
                        }
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            record.changes.push(Change {
                relative: rel.clone(),
                before: original.clone(),
                after: next.clone(),
            });
        }
        let discarded = (records.len() > RETAIN).then(|| records.remove(0));
        let journal = store.journal(json!({
            "acao":"editar","turno":state.id,"revisao_anterior":ledger.sha,
            "caminho":rel,"antes":original.as_ref().map(Content::json),"depois":next.json(),
        }))?;
        if let Err(error) = apply() {
            let intact = get(&path, MAX_FILE)
                .is_ok_and(|bytes| bytes.map(|b| Content::bytes(&b)) == original);
            if intact {
                disposition(&journal, true)?;
                if let Some((blob, content)) = staged
                    && let Ok((handle, bytes)) = lock_target(&blob, true, MAX_FILE)
                    && Content::bytes(&bytes) == content
                {
                    let _ = disposition(&handle, true);
                }
                return Err(error);
            }
            return Err(format!("Falha de edição com estado final diferente ou não verificável: {error}. A intenção e as imagens foram preservadas no checkpoint {}.",state.id).into());
        }
        if !exists(&path, MAX_FILE).is_ok_and(|bytes| Content::bytes(&bytes) == next) {
            return Err(format!("Edição aplicada sem confirmação do hash final. A intenção e as imagens foram preservadas no checkpoint {}.",state.id).into());
        }
        if let Err(error) = store.persist(&ledger, &records) {
            return Err(format!("Edição aplicada, mas o manifesto não foi atualizado: {error}. O original preservado está no checkpoint {}.",state.id).into());
        }
        state.ready.store(true, Ordering::Release);
        disposition(&journal, true).map_err(|error| {
            format!(
                "Edição e manifesto confirmados, mas não foi possível limpar a intenção: {error}."
            )
        })?;
        drop(journal);
        if let Some(old) = discarded {
            store.prune(&old)
        }
        Ok(())
    }
}

#[derive(Clone)]
struct RestorePath {
    relative: String,
    original: Option<(String, Content)>,
    current: Content,
}

fn range(ledger: &Ledger, id: &str) -> Result<(usize, Vec<RestorePath>)> {
    let index = ledger
        .records
        .iter()
        .position(|record| record.id == id)
        .ok_or("Checkpoint expirado, já revertido ou inexistente.")?;
    let mut paths: BTreeMap<String, RestorePath> = BTreeMap::new();
    for record in &ledger.records[index..] {
        for item in &record.changes {
            let key = item.relative.to_ascii_lowercase();
            if let Some(before) = paths.get_mut(&key) {
                if before.relative != item.relative || item.before.as_ref() != Some(&before.current)
                {
                    return Err(
                        "A cadeia tem uma alteração externa ou uma lacuna; nada foi restaurado."
                            .into(),
                    );
                }
                before.current = item.after.clone();
            } else {
                paths.insert(
                    key,
                    RestorePath {
                        relative: item.relative.clone(),
                        original: item.before.clone().map(|c| (record.id.clone(), c)),
                        current: item.after.clone(),
                    },
                );
            }
        }
    }
    let bytes = paths
        .values()
        .map(|p| p.current.len + p.original.as_ref().map_or(0, |(_, c)| c.len))
        .sum::<usize>();
    if bytes > MAX_RESTORE_BYTES {
        return Err(
            "Faixa de restauração acima do limite; restaure turnos mais recentes primeiro.".into(),
        );
    }
    Ok((index, paths.into_values().collect()))
}

pub(crate) struct RestorePlan {
    install: PathBuf,
    project: PathBuf,
    conversation: String,
    id: String,
    manifest: String,
    text: String,
}
impl RestorePlan {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

fn restore_values(
    store: &Store,
    project: &Path,
    path: &RestorePath,
) -> Result<(PathBuf, Option<Vec<u8>>)> {
    let (_, target) = project_path(project, &path.relative)?;
    let original = path
        .original
        .as_ref()
        .map(|(id, content)| -> Result<Vec<u8>> {
            let image = exists(&store.blob(id, content)?, content.len)?;
            if Content::bytes(&image) != *content {
                return Err("Imagem anterior com SHA-256 divergente.".into());
            }
            Ok(image)
        })
        .transpose()?;
    Ok((target, original))
}

pub(crate) fn preview(
    install: &Path,
    project: &Path,
    conversation: &str,
    id: &str,
) -> Result<RestorePlan> {
    let install = exact_local(install)?;
    let project = exact_local(project)?;
    let _lock = LOCK.lock().map_err(|_| "Checkpoints indisponíveis.")?;
    let _project = guard_root(&project)?;
    let store = Store::open(&install, &project, conversation, false)?;
    store.check_pending()?;
    let ledger = store.read()?;
    let (index, paths) = range(&ledger, id)?;
    let mut text = format!(
        "Voltar ao início do turno selecionado?\n\nInclui esse turno e {} turno(s) posterior(es) rastreado(s), somente neste projeto. Comandos de shell e outras mudanças não são capturados. Arquivos criados serão removidos; pastas não são removidas. Uma divergência de SHA-256 bloqueia a restauração. Não há transação atômica conjunta no Windows. Em uma interrupção abrupta, as imagens atuais ficam no backup para revisão; não há recuperação automática.\n\n",
        ledger.records.len() - index - 1
    );
    for path in paths {
        let (target, _) = restore_values(&store, &project, &path)?;
        let actual = exists(&target, path.current.len)?;
        if Content::bytes(&actual) != path.current {
            return Err(format!(
                "Arquivo alterado fora da cadeia: {}. Nada foi restaurado.",
                path.relative
            )
            .into());
        }
        let action = if path.original.is_some() {
            "Restaurar"
        } else {
            "Remover arquivo criado"
        };
        use std::fmt::Write as _;
        let _ = writeln!(text, "{action}: {}", path.relative);
        if text.len() > 24_000 {
            return Err(
                "A prévia excede o limite de exibição; escolha um turno mais recente.".into(),
            );
        }
    }
    let manifest = ledger
        .sha
        .ok_or("Manifesto de checkpoint não encontrado.")?;
    Ok(RestorePlan {
        install,
        project,
        conversation: conversation.into(),
        id: id.into(),
        manifest,
        text,
    })
}

struct LockedTarget {
    relative: String,
    file: File,
    current: Vec<u8>,
    original: Option<Vec<u8>>,
}
fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        return Err("Restauração cancelada.".into());
    }
    Ok(())
}

struct Recovery {
    path: PathBuf,
    images: BTreeMap<String, Content>,
    guard: File,
}

impl Recovery {
    fn stage(store: &Store, files: &[LockedTarget], cancel: &AtomicBool) -> Result<Self> {
        let name = format!(
            "restore-{:032x}{:08x}{:016x}",
            crate::stamp(),
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        );
        let path = safe(&store.folder, &name)?;
        fs::create_dir(&path)?;
        let (confirmed, guard) = child_dir(&store.folder, &name, false)?;
        if confirmed != path {
            return Err("Pasta de recuperação mudou durante a criação.".into());
        }
        let mut recovery = Self {
            path,
            images: BTreeMap::new(),
            guard,
        };
        let attempt = (|| -> Result<()> {
            for entry in files {
                check_cancel(cancel)?;
                let image = Content::bytes(&entry.current);
                if recovery.images.contains_key(&image.sha) {
                    continue;
                }
                let path = safe(&recovery.path, &format!("{}.bin", image.sha))?;
                let mut file = OpenOptions::new()
                    .create_new(true)
                    .read(true)
                    .write(true)
                    .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
                    .share_mode(FILE_SHARE_READ)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(&path)?;
                let written = (|| -> Result<()> {
                    verify_handle(&file, &path)?;
                    file.write_all(&entry.current)?;
                    file.sync_all()?;
                    if Content::bytes(&read_from(&mut file, image.len)?) != image {
                        return Err("Não foi possível verificar a imagem de recuperação.".into());
                    }
                    Ok(())
                })();
                if let Err(error) = written {
                    let _ = disposition(&file, true);
                    return Err(error);
                }
                recovery.images.insert(image.sha.clone(), image);
            }
            Ok(())
        })();
        if let Err(error) = attempt {
            recovery.discard(store);
            return Err(error);
        }
        Ok(recovery)
    }
    fn discard(self, store: &Store) {
        if store.check_pending().is_err() {
            return;
        }
        for image in self.images.values() {
            let Ok(path) = safe(&self.path, &format!("{}.bin", image.sha)) else {
                continue;
            };
            if let Ok((file, bytes)) = lock_target(&path, true, image.len)
                && Content::bytes(&bytes) == *image
            {
                let _ = disposition(&file, true);
            }
        }
        drop(self.guard);
        let _ = fs::remove_dir(self.path);
    }
}

fn restore_journal(
    store: &Store,
    plan: &RestorePlan,
    files: &[LockedTarget],
    cancel: &AtomicBool,
) -> Result<(Recovery, File)> {
    let recovery = Recovery::stage(store, files, cancel)?;
    let folder = recovery
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Pasta de recuperação inválida.")?;
    let journal=store.journal(json!({
        "acao":"restaurar","turno":plan.id,"manifesto_anterior":plan.manifest,"pasta_imagens_atuais":folder,
        "arquivos":files.iter().map(|p|{
            let current=Content::bytes(&p.current);
            json!({"caminho":p.relative,"imagem_atual":format!("{}.bin",current.sha),"antes":current.json(),
                   "depois":p.original.as_deref().map(|b|Content::bytes(b).json())})
        }).collect::<Vec<_>>(),
    }))?;
    Ok((recovery, journal))
}

pub(crate) fn restore(plan: &RestorePlan, cancel: &AtomicBool) -> Result<String> {
    check_cancel(cancel)?;
    let _lock = LOCK.lock().map_err(|_| "Checkpoints indisponíveis.")?;
    let mut guards = guard_root(&plan.project)?;
    let store = Store::open(&plan.install, &plan.project, &plan.conversation, false)?;
    store.check_pending()?;
    let ledger = store.read()?;
    if ledger.sha.as_deref() != Some(&plan.manifest) {
        return Err("Os checkpoints mudaram após a prévia; revise novamente.".into());
    }
    let (index, paths) = range(&ledger, &plan.id)?;
    // Preflight all hashes while holding destination handles. No removals or
    // writes are attempted until every source and destination is validated.
    let mut files = Vec::new();
    let mut held = std::collections::HashSet::new();
    for path in paths {
        check_cancel(cancel)?;
        let (target, original) = restore_values(&store, &plan.project, &path)?;
        let mut parents = target
            .ancestors()
            .skip(1)
            .take_while(|dir| *dir != plan.project)
            .collect::<Vec<_>>();
        while let Some(dir) = parents.pop() {
            if held.insert(dir.to_owned()) {
                guards.push(directory(dir)?);
            }
        }
        if project_path(&plan.project, &path.relative)?.1 != target {
            return Err("Caminho mudou após a prévia.".into());
        }
        let (file, current) = lock_target(&target, original.is_none(), path.current.len)?;
        if Content::bytes(&current) != path.current {
            return Err(format!(
                "Arquivo alterado fora da cadeia: {}. Nada foi restaurado.",
                path.relative
            )
            .into());
        }
        files.push(LockedTarget {
            relative: path.relative,
            file,
            current,
            original,
        });
    }
    let (recovery, journal) = restore_journal(&store, plan, &files, cancel)?;
    let mut applied = 0usize;
    let operation = (|| -> Result<()> {
        for entry in &mut files {
            check_cancel(cancel)?;
            applied += 1;
            if let Some(original) = entry.original.as_deref() {
                update(&mut entry.file, original)?;
                if read_from(&mut entry.file, original.len())? != original {
                    return Err("Verificação do arquivo restaurado falhou.".into());
                }
            } else {
                disposition(&entry.file, true)?;
            }
        }
        check_cancel(cancel)?;
        store.persist(&ledger, &ledger.records[..index])
    })();
    if let Err(error) = operation {
        let mut failures = Vec::new();
        for entry in files[..applied].iter_mut().rev() {
            let result = (|| -> Result<()> {
                if entry.original.is_some() {
                    update(&mut entry.file, &entry.current)?;
                } else {
                    disposition(&entry.file, false)?;
                }
                if read_from(&mut entry.file, entry.current.len())? != entry.current {
                    return Err("Bytes da reversão não confirmados.".into());
                }
                Ok(())
            })();
            if result.is_err() {
                failures.push(entry.relative.as_str());
            }
        }
        if !failures.is_empty() {
            return Err(format!("Restauração interrompida ({error}); reversão não confirmada para: {}. As imagens de checkpoint foram mantidas.",failures.join(", ")).into());
        }
        disposition(&journal,true).map_err(|cleanup|format!("{error} Os arquivos voltaram ao estado inicial, mas não foi possível limpar a intenção: {cleanup}."))?;
        drop(journal);
        recovery.discard(&store);
        return Err(
            format!("{error} As alterações iniciadas pela restauração foram revertidas.").into(),
        );
    }
    let count = files.len();
    let removals = files
        .iter()
        .filter(|p| p.original.is_none())
        .map(|p| p.relative.clone())
        .collect::<Vec<_>>();
    drop(files);
    // An approved open reader may delay final Windows deletion.
    for path in removals {
        let target = project_path(&plan.project, &path)?.1;
        if !target
            .symlink_metadata()
            .is_err_and(|error| error.kind() == ErrorKind::NotFound)
        {
            return Err(format!("O manifesto da restauração foi atualizado, mas não foi possível confirmar a remoção de {path}. A intenção foi preservada.").into());
        }
    }
    disposition(&journal, true).map_err(|error| {
        format!("Restauração confirmada, mas não foi possível limpar a intenção: {error}.")
    })?;
    drop(journal);
    recovery.discard(&store);
    for record in &ledger.records[index..] {
        store.prune(record);
    }
    Ok(format!(
        "{count} arquivo(s) restaurado(s) ao início do turno selecionado. Mudanças de comandos e pastas não foram revertidas."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Sandbox {
        root: PathBuf,
        install: PathBuf,
        project: PathBuf,
        key: String,
    }
    impl Sandbox {
        fn new() -> Result<Self> {
            let root = std::env::temp_dir().join(format!(
                "gume-checkpoint-fixture-{}-{}-{}",
                std::process::id(),
                crate::stamp(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root)?;
            let install = root.join("install");
            let project = root.join("project");
            fs::create_dir(&install)?;
            fs::create_dir(&project)?;
            Ok(Self {
                root,
                install,
                project,
                key: conversation_key("fixture"),
            })
        }
        fn turn(&self) -> Result<Turn> {
            Turn::new(&self.install, &self.project, &self.key)
        }
        fn plan(&self, turn: &Turn) -> Result<RestorePlan> {
            preview(&self.install, &self.project, &self.key, &turn.id().unwrap())
        }
        fn replace(&self, turn: &Turn, rel: &str, after: &[u8]) -> Result<()> {
            let path = self.project.join(rel);
            let expected = match fs::read(&path) {
                Ok(old) => Some(Sha256::digest(old).into()),
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            turn.apply(rel, expected, after, || {
                fs::write(&path, after)?;
                Ok(())
            })
        }
    }
    impl Drop for Sandbox {
        fn drop(&mut self) {
            if let (Ok(root), Ok(temp)) = (
                self.root.canonicalize(),
                std::env::temp_dir().canonicalize(),
            ) && root.parent() == Some(temp.as_path())
                && root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|s| s.starts_with("gume-checkpoint-fixture-"))
                && root
                    .symlink_metadata()
                    .is_ok_and(|data| data.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
            {
                let _ = fs::remove_dir_all(root);
            }
        }
    }

    #[test]
    fn restores_inclusive_chain_original_bytes_and_removes_creation() -> Result<()> {
        let fixture = Sandbox::new()?;
        let source = fixture.project.join("base.rs");
        fs::write(&source, b"antes\r\n")?;
        let first = fixture.turn()?;
        assert!(first.id().is_none());
        fixture.replace(&first, "base.rs", b"intermediario")?;
        fixture.replace(&first, "base.rs", b"segunda escrita")?;
        fixture.replace(&first, "criado.txt", b"criado")?;
        let second = fixture.turn()?;
        fixture.replace(&second, "base.rs", b"fim")?;
        fixture.replace(&second, "criado.txt", b"criado modificado")?;
        let plan = fixture.plan(&first)?;
        assert!(plan.text().contains("Inclui esse turno e 1"));
        assert!(plan.text().contains("Restaurar: base.rs"));
        assert!(plan.text().contains("Remover arquivo criado: criado.txt"));
        restore(&plan, &AtomicBool::new(false))?;
        assert_eq!(fs::read(source)?, b"antes\r\n");
        assert!(!fixture.project.join("criado.txt").exists());
        assert!(fixture.plan(&first).is_err());
        Ok(())
    }

    #[test]
    fn drift_after_review_leaves_every_file_as_it_is() -> Result<()> {
        let fixture = Sandbox::new()?;
        fs::write(fixture.project.join("a.txt"), b"a antes")?;
        fs::write(fixture.project.join("z.txt"), b"z antes")?;
        let turn = fixture.turn()?;
        fixture.replace(&turn, "a.txt", b"a depois")?;
        fixture.replace(&turn, "z.txt", b"z depois")?;
        let plan = fixture.plan(&turn)?;
        fs::write(fixture.project.join("z.txt"), b"externo!")?;
        assert!(restore(&plan, &AtomicBool::new(false)).is_err());
        assert_eq!(fs::read(fixture.project.join("a.txt"))?, b"a depois");
        assert_eq!(fs::read(fixture.project.join("z.txt"))?, b"externo!");
        Ok(())
    }

    #[test]
    fn gap_and_sensitive_paths_fail_closed() -> Result<()> {
        let fixture = Sandbox::new()?;
        assert!(Turn::new(&fixture.install, &fixture.root, &fixture.key).is_err());
        let first = fixture.turn()?;
        assert!(
            first
                .apply(".env", None, b"fixture", || panic!(
                    "arquivo sensível não deve ser escrito"
                ))
                .is_err()
        );
        fixture.replace(&first, "dados.txt", b"primeira")?;
        fs::write(fixture.project.join("dados.txt"), b"externa")?;
        let second = fixture.turn()?;
        fixture.replace(&second, "dados.txt", b"segunda")?;
        assert!(fixture.plan(&first).is_err());
        assert_eq!(fs::read(fixture.project.join("dados.txt"))?, b"segunda");
        Ok(())
    }

    #[test]
    fn interrupted_restore_keeps_current_bytes_and_pending_intent() -> Result<()> {
        let fixture = Sandbox::new()?;
        let path = fixture.project.join("base.txt");
        let created = fixture.project.join("novo.txt");
        fs::write(&path, b"original")?;
        let turn = fixture.turn()?;
        fixture.replace(&turn, "base.txt", b"atual")?;
        fixture.replace(&turn, "novo.txt", b"criado")?;
        let plan = fixture.plan(&turn)?;
        let store = Store::open(&plan.install, &plan.project, &fixture.key, false)?;
        let (file, current) = lock_target(&path.canonicalize()?, false, MAX_FILE)?;
        let (created_file, created_bytes) = lock_target(&created.canonicalize()?, true, MAX_FILE)?;
        let mut files = [
            LockedTarget {
                relative: "base.txt".into(),
                file,
                current,
                original: Some(b"original".to_vec()),
            },
            LockedTarget {
                relative: "novo.txt".into(),
                file: created_file,
                current: created_bytes,
                original: None,
            },
        ];
        let (recovery, journal) = restore_journal(&store, &plan, &files, &AtomicBool::new(false))?;
        let folder = recovery.path.clone();
        update(&mut files[0].file, b"original")?;
        disposition(&files[1].file, true)?;
        // Stop after benign filesystem mutations, without committing the intent.
        drop(files);
        drop(journal);
        recovery.discard(&store);
        assert_eq!(fs::read(&path)?, b"original");
        assert!(!created.exists());
        assert!(store.check_pending().is_err());
        let intent: Value =
            serde_json::from_slice(&exists(&safe(&store.folder, "pending.json")?, MAX_LEDGER)?)?;
        assert_eq!(intent["arquivos"][0]["antes"]["sha256"], hash(b"atual"));
        assert_eq!(
            fs::read(folder.join(format!("{}.bin", hash(b"atual"))))?,
            b"atual"
        );
        assert_eq!(
            fs::read(folder.join(format!("{}.bin", hash(b"criado"))))?,
            b"criado"
        );
        Ok(())
    }

    #[test]
    fn changed_directory_identity_and_sensitive_project_root_are_refused() -> Result<()> {
        let fixture = Sandbox::new()?;
        let sensitive_project = fixture.project.join(".ssh");
        fs::create_dir(&sensitive_project)?;
        assert!(Turn::new(&fixture.install, &sensitive_project, &fixture.key).is_err());
        let path = fixture.project.join("base.txt");
        fs::write(&path, b"original")?;
        let turn = fixture.turn()?;
        fixture.replace(&turn, "base.txt", b"atual")?;
        let plan = fixture.plan(&turn)?;
        let root = fixture.root.canonicalize()?;
        let before = fixture.project.canonicalize()?;
        let archived = root.join("fixture-previous-project");
        assert_eq!(before.parent(), Some(root.as_path()));
        assert_eq!(archived.parent(), Some(root.as_path()));
        fs::rename(before, archived)?;
        fs::create_dir(&fixture.project)?;
        fs::write(&path, b"atual")?;
        assert!(fixture.plan(&turn).is_err());
        assert!(restore(&plan, &AtomicBool::new(false)).is_err());
        assert!(fixture.replace(&turn, "base.txt", b"posterior").is_err());
        assert_eq!(fs::read(path)?, b"atual");
        Ok(())
    }
    #[test]
    fn uncertain_mutation_keeps_intent_and_image() -> Result<()> {
        let fixture = Sandbox::new()?;
        let path = fixture.project.join("state.txt");
        fs::write(&path, b"original")?;
        let turn = fixture.turn()?;
        let expected = Some(Sha256::digest(b"original").into());
        assert!(
            turn.apply("state.txt", expected, b"alterado", || {
                fs::write(&path, b"alterado")?;
                Err("retorno simulado após mudança".into())
            })
            .is_err()
        );
        let area = fixture.install.join(AREA).join(&fixture.key);
        assert!(area.join("pending.json").is_file());
        let blob = area
            .join(&turn.0.id)
            .join(format!("{}.bin", hash(b"original")));
        assert_eq!(fs::read(blob)?, b"original");
        assert!(turn.id().is_none());
        assert!(fixture.replace(&turn, "state.txt", b"mais uma").is_err());
        assert_eq!(fs::read(path)?, b"alterado");
        Ok(())
    }
}
