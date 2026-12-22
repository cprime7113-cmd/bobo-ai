//! Task-bound project creation and staged text publication (Windows).
use crate::{
    Result,
    chat::{safe, sensitive},
    checkpoint, windows,
};
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    mem::{offset_of, size_of},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};
use windows_sys::Win32::Storage::FileSystem::*;

const MAX_CHUNK: usize = 3072;
const MAX_FILE: usize = 128 * 1024;
const MAX_TOTAL: usize = 512 * 1024;
const MAX_ENTRIES: usize = 16;
const MAX_STAGE: usize = (MAX_TOTAL * 6) + 16384;
const STAGE_DIR: &str = "rascunhos-agente-v1";
const TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub(crate) struct Context<'a> {
    pub install: &'a Path,
    pub project: &'a Path,
    pub task_id: &'a str,
    pub workdir: Option<&'a str>,
    pub checkpoint: Option<&'a checkpoint::Turn>,
    pub cancel: &'a AtomicBool,
}

pub(crate) struct Artifact {
    pub path: String,
    pub bytes: usize,
    pub sha256: String,
}

pub(crate) struct Outcome {
    pub frames: Vec<String>,
    pub value: Value,
    pub workdir: Option<String>,
    pub artifact: Option<Artifact>,
    pub verified: Option<bool>,
}

impl Outcome {
    fn only(value: Value) -> Self {
        Self {
            value,
            frames: vec![],
            workdir: None,
            artifact: None,
            verified: None,
        }
    }
}

pub(crate) fn is_tool(name: &str) -> bool {
    matches!(
        name,
        "start_project"
            | "write_begin"
            | "write_chunk"
            | "write_status"
            | "write_finish"
            | "verify_project"
    )
}

pub(crate) fn is_readonly(name: &str) -> bool {
    matches!(name, "write_status" | "verify_project")
}

pub(crate) fn tools() -> Vec<Value> {
    fn tool(name: &str, desc: &str, props: Value, required: &[&str]) -> Value {
        json!({"type":"function","function":{"name":name,"description":desc,"parameters":{
            "type":"object","properties":props,"required":required,"additionalProperties":false
        }}})
    }
    let path = || json!({"type":"string","description":"Caminho relativo ao workspace da tarefa. Use / e uma pasta pai existente."});
    vec![
        tool(
            "start_project",
            "Cria subpasta exclusiva uma vez, sem sobrescrever. Use em projeto vazio; decida um nome curto e siga com ferramentas.",
            json!({"name":{"type":"string"}}),
            &["name"],
        ),
        tool(
            "write_begin",
            "Abre rascunho durável de arquivo novo, sem publicar. expected_bytes é opcional; se informado é exato. Não use write_file para artefato grande.",
            json!({"path":path(),"expected_bytes":{"type":"integer"}}),
            &["path"],
        ),
        tool(
            "write_chunk",
            "Acrescenta texto UTF-8 ao rascunho, no máximo 3072 bytes. offset é o comprimento em bytes retornado pela etapa anterior. Em caso de diferença use write_status.",
            json!({"path":path(),"offset":{"type":"integer"},"text":{"type":"string"}}),
            &["path", "offset", "text"],
        ),
        tool(
            "write_status",
            "Mostra bytes atuais, SHA-256, estado, e bytes faltantes se o tamanho era conhecido. Use após retomar e antes de publicar.",
            json!({"path":path()}),
            &["path"],
        ),
        tool(
            "write_finish",
            "Publica um arquivo novo por inteiro, só após revisão individual. Copie bytes e sha256 exatos retornados em write_status ou write_chunk. Nunca sobrescreve.",
            json!({"path":path(),"bytes":{"type":"integer"},"sha256":{"type":"string"}}),
            &["path", "bytes", "sha256"],
        ),
        tool(
            "verify_project",
            "Verifica existência, tamanho e hash dos entregáveis locais. kind=html também verifica estrutura HTML mínima e ligações locais estáticas (não executa JS). Informe todos os entregáveis.",
            json!({"paths":{"type":"array","items":path()},"kind":{"type":"string","enum":["files","html"]}}),
            &["paths"],
        ),
    ]
}

fn hash(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut a, b| {
            let _ = write!(a, "{b:02x}");
            a
        })
}

fn hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn task_id(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        return Err(io::Error::new(
            ErrorKind::Interrupted,
            "Criação cancelada. Nenhuma aprovação é reaproveitada.",
        )
        .into());
    }
    Ok(())
}

fn safe_part(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 96
        && !part.starts_with('.')
        && !part.ends_with('.')
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !sensitive(Path::new(part))
}

fn relative(s: &str) -> Result<String> {
    if s.len() <= 240 && s.split('/').count() <= 8 && s.split('/').all(safe_part) {
        Ok(s.into())
    } else {
        Err("Caminho inválido: use nomes relativos simples, sem links, pontos iniciais ou segredos.".into())
    }
}

fn root_name(s: &str) -> Result<String> {
    if s.len() <= 48 && safe_part(s) && !s.contains('.') {
        Ok(s.into())
    } else {
        Err(
            "Nome de projeto inválido: use até 48 letras ASCII, números, hífen ou sublinhado."
                .into(),
        )
    }
}

fn arg_map<'a>(args: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>> {
    let map = args
        .as_object()
        .ok_or("Argumentos devem ser objeto JSON.")?;
    if map.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err("Argumento desconhecido na ferramenta de criação.".into());
    }
    Ok(map)
}

fn string<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    map.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Campo {key} precisa ser texto.").into())
}

fn integer(value: &Value) -> Option<usize> {
    value.as_u64().and_then(|n| usize::try_from(n).ok())
}

fn number(map: &Map<String, Value>, key: &str) -> Result<usize> {
    map.get(key)
        .and_then(integer)
        .ok_or_else(|| format!("Campo {key} precisa ser inteiro não negativo.").into())
}

fn attributes(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

fn dir_handle(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = attributes(&file)?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
        != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err("Diretório com link ou sem identidade de projeto.".into());
    }
    Ok(file)
}

struct Anchor {
    path: PathBuf,
    id: String,
    ancestors: Vec<String>,
    _guards: Vec<File>,
}

fn anchor(input: &Path) -> Result<Anchor> {
    let plain = crate::lsp_proto::plain_windows_path(input)?;
    let volume = [u16::from(plain.as_bytes()[0]), 58, 92, 0];
    if unsafe { GetDriveTypeW(volume.as_ptr()) } != 3 {
        return Err("Projeto ou armazenamento em disco nao local.".into());
    }
    let source: Vec<_> = input.ancestors().filter(|p| p.has_root()).collect();
    let mut guards = Vec::new();
    let mut ancestors = Vec::new();
    for path in source.into_iter().rev() {
        if sensitive(path) {
            return Err("Pasta sensível não pode ser usada para criação.".into());
        }
        let file = dir_handle(path)?;
        let info = attributes(&file)?;
        ancestors.push(format!(
            "{:08x}{:08x}{:08x}",
            info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
        ));
        guards.push(file);
    }
    let path = safe(input, ".")?;
    let _ = crate::lsp_proto::plain_windows_path(&path)?;
    let id = ancestors.last().ok_or("Raiz sem identidade.")?.clone();
    Ok(Anchor {
        path,
        id,
        ancestors,
        _guards: guards,
    })
}

pub(crate) fn classify(project: &Path) -> Result<bool> {
    let project = anchor(project)?;
    let mut items = fs::read_dir(&project.path)?;
    let Some(note) = items.next() else {
        return Ok(true);
    };
    let note = note?;
    if items.next().transpose()?.is_some()
        || !note
            .path()
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| ["md", "txt"].iter().any(|s| ext.eq_ignore_ascii_case(s)))
        || sensitive(&note.path())
    {
        return Ok(false);
    }
    Ok(windows::regular(&note.path())
        .is_ok_and(|file| file.metadata().is_ok_and(|meta| meta.len() <= 64 * 1024)))
}

fn vacant(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => Err("Destino já existe. Nada foi sobrescrito.".into()),
    }
}

fn no_link(file: &File) -> Result<()> {
    let info = attributes(file)?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || info.nNumberOfLinks != 1
    {
        return Err("Use arquivo regular sem links.".into());
    }
    Ok(())
}

fn rename(file: &File, dest: &Path, replace: bool) -> io::Result<()> {
    let name = dest
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = (name.len() - 1) * size_of::<u16>();
    let len = size_of::<FILE_RENAME_INFO>() + bytes;
    let mut buf = vec![0usize; len.div_ceil(size_of::<usize>())];
    let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let ok = unsafe {
        (*info).Anonymous.ReplaceIfExists = replace;
        (*info).FileNameLength = bytes as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            buf.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(),
            name.len(),
        );
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            len as u32,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn delete(file: &File) -> io::Result<()> {
    let mut data = FILE_DISPOSITION_INFO { DeleteFile: true };
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_mut(&mut data).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Temp {
    file: File,
    done: bool,
}
impl Temp {
    fn new(path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        no_link(&file)?;
        Ok(Self { file, done: false })
    }
    fn commit(mut self, target: &Path, replace: bool) -> Result<()> {
        rename(&self.file, target, replace)?;
        self.done = true;
        Ok(())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        if !self.done {
            let _ = delete(&self.file);
        }
    }
}

fn remove_regular_if(path: &Path, valid: impl FnOnce(&[u8]) -> bool, max: usize) -> Result<()> {
    let mut file = match OpenOptions::new()
        .access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    no_link(&file)?;
    let mut bytes = Vec::new();
    (&mut file).take((max + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > max || !valid(&bytes) {
        return Err("Rascunho inesperado preservado; não foi removido.".into());
    }
    delete(&file)?;
    Ok(())
}

const PHASE_DRAFT: &str = "draft";
const PHASE_COMMIT: &str = "publishing";
const PHASE_DONE: &str = "published";

struct Stage {
    project: Anchor,
    stage_dir: Anchor,
    key: String,
    file: PathBuf,
    _lock: File,
    value: Value,
}

impl Stage {
    fn open(ctx: &Context<'_>, create: bool) -> Result<Option<Self>> {
        if !task_id(ctx.task_id) {
            return Err("Identificador de tarefa inválido.".into());
        }
        let project = anchor(ctx.project)?;
        let install = anchor(ctx.install)?;
        if install.ancestors.contains(&project.id) {
            return Err(
                "Diretório privado de rascunhos não pode estar na área selecionada do projeto."
                    .into(),
            );
        }
        let dir = install.path.join(STAGE_DIR);
        if create {
            match fs::create_dir(&dir) {
                Ok(()) => (),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.into()),
            }
        } else if vacant(&dir).is_ok() {
            return Ok(None);
        }
        let stage_dir = anchor(&dir)?;
        if stage_dir.ancestors.contains(&project.id) || project.ancestors.contains(&stage_dir.id) {
            return Err(
                "Projeto e armazenamento privado de rascunhos nao podem conter um ao outro.".into(),
            );
        }
        let key = hash(format!("{}\0{}", project.id, ctx.task_id).as_bytes());
        let path = stage_dir.path.join(format!("{key}.json"));
        let lock_path = stage_dir.path.join(format!("{key}.lock"));
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&lock_path)?;
        no_link(&lock)?;
        if lock.metadata()?.len() != 0 {
            return Err("Bloqueio de rascunho inválido; nada foi alterado.".into());
        }
        let read = match windows::regular(&path) {
            Ok(mut file) => {
                let stale = file
                    .metadata()?
                    .modified()
                    .ok()
                    .and_then(|time| SystemTime::now().duration_since(time).ok())
                    .is_some_and(|age| age > TTL);
                let mut buffer = Vec::new();
                (&mut file)
                    .take((MAX_STAGE + 1) as u64)
                    .read_to_end(&mut buffer)?;
                if buffer.len() > MAX_STAGE {
                    return Err("Rascunho acima do limite de armazenamento.".into());
                }
                let draft: Value = serde_json::from_slice(&buffer)?;
                if draft["schema"] != 1
                    || draft["task"] != ctx.task_id
                    || draft["project"] != project.id
                {
                    return Err("Rascunho não pertence a esta tarefa e a este projeto.".into());
                }
                validate_stage(&draft)?;
                drop(file);
                Some((draft, stale))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if !create && read.is_none() {
            delete(&lock)?;
            return Ok(None);
        }
        let expired = read.as_ref().is_some_and(|(_, stale)| *stale);
        let value = read.map_or_else(||json!({"schema":1,"task":ctx.task_id,"project":project.id,"workspace":null,"files":{}}),|(draft,_)|draft);
        let stage = Self {
            project,
            stage_dir,
            key,
            file: path,
            _lock: lock,
            value,
        };
        if expired {
            stage.discard()?;
            return Err(
                "Rascunho venceu após sete dias; a área temporária da tarefa foi limpa.".into(),
            );
        }
        Ok(Some(stage))
    }

    fn required(ctx: &Context<'_>, create: bool) -> Result<Self> {
        Self::open(ctx, create)?
            .ok_or_else(|| "Sessão de escrita ausente; faça write_begin.".into())
    }

    fn save(&self) -> Result<()> {
        #[cfg(test)]
        if let Some(error) = fail_stage_save(&self.file) {
            return Err(error.into());
        }
        validate_stage(&self.value)?;
        let bytes = serde_json::to_vec(&self.value)?;
        if bytes.len() > MAX_STAGE {
            return Err("Armazenamento de rascunhos acima do limite.".into());
        }
        let scratch = self.stage_dir.path.join(format!("{}.part", self.key));
        // Crashes leave only an app-owned private candidate under the task lock.
        remove_regular_if(&scratch, |_| true, MAX_STAGE)?;
        let mut temp = Temp::new(&scratch)?;
        temp.file.write_all(&bytes)?;
        temp.file.sync_all()?;
        let replace = vacant(&self.file).is_err();
        if replace {
            let _ = windows::regular(&self.file)?;
        }
        temp.commit(&self.file, replace)
    }

    fn workspace(&self, ctx: &Context<'_>) -> Result<Option<Anchor>> {
        let record = &self.value["workspace"];
        if record.is_null() {
            if ctx.workdir.is_some() {
                return Err("Raiz de trabalho da tarefa não está vinculada.".into());
            }
            return Ok(None);
        }
        let (name, dir) = self.confirm_workspace()?;
        if ctx.workdir != Some(name) {
            return Err("Raiz de trabalho mudou; recupere o vínculo antes de escrever.".into());
        }
        Ok(Some(dir))
    }

    fn confirm_workspace(&self) -> Result<(&str, Anchor)> {
        let record = &self.value["workspace"];
        let name = record["name"]
            .as_str()
            .ok_or("Nome de workspace ausente.")?;
        root_name(name)?;
        let id=record["dir"].as_str().ok_or("Criação interrompida antes de confirmar a identidade; não reutilizarei uma pasta desconhecida.")?;
        let directory = anchor(&safe(&self.project.path, name)?)?;
        if directory.id != id || !directory.ancestors.contains(&self.project.id) {
            return Err("Identidade da raiz de trabalho mudou.".into());
        }
        Ok((name, directory))
    }

    fn workspace_paths(&self, name: &str) -> Result<(PathBuf, PathBuf)> {
        let target = safe(&self.project.path, &root_name(name)?)?;
        let temp = self
            .project
            .path
            .join(format!(".gume-scaffold-{}", &self.key[..24]));
        Ok((target, staging_path(temp)?))
    }

    fn recover(&mut self) -> Result<Option<String>> {
        let record = self.value["workspace"].clone();
        if record.is_null() {
            return Ok(None);
        }
        let name = record["name"]
            .as_str()
            .ok_or("Nome de workspace ausente.")?;
        let (target, temp) = self.workspace_paths(name)?;
        let pending = record["temp_id"].as_str();
        let stable = record["dir"].as_str();
        if let Some(dir) = maybe_directory(&target)? {
            if stable.or(pending) != Some(dir.id.as_str()) || maybe_directory(&temp)?.is_some() {
                return Err(
                    "Destino de scaffold sem identidade comprovada; nada sera adotado ou removido."
                        .into(),
                );
            }
            if stable.is_none() {
                self.value["workspace"] = json!({"name":name,"dir":dir.id});
                self.save()?;
            }
            return Ok(Some(name.into()));
        }
        if stable.is_some() {
            return Err(
                "Pasta confirmada do projeto desapareceu; revise antes de prosseguir.".into(),
            );
        }
        if let Some(staged) = maybe_directory(&temp)?
            && (pending != Some(staged.id.as_str())
                || fs::read_dir(&staged.path)?.next().transpose()?.is_some())
        {
            return Err(
                "Scaffold temporario sem identidade comprovada ou nao vazio. Evidencia preservada."
                    .into(),
            );
        }
        if pending.is_some() && maybe_directory(&temp)?.is_none() {
            return Err(
                "Scaffold identificado desapareceu; preserve a evidencia e revise o projeto."
                    .into(),
            );
        }
        Ok(None)
    }

    fn discard_workspace(&self) -> Result<()> {
        let record = &self.value["workspace"];
        if record.is_null() {
            return Ok(());
        }
        let name = record["name"]
            .as_str()
            .ok_or("Nome de workspace ausente.")?;
        let (target, temp) = self.workspace_paths(name)?;
        let expected = record["dir"].as_str().or(record["temp_id"].as_str());
        let (final_id, temp_id) = (
            maybe_directory(&target)?.map(|d| d.id),
            maybe_directory(&temp)?.map(|d| d.id),
        );
        if temp_id.is_some() && fs::read_dir(&temp)?.next().transpose()?.is_some() {
            return Err("Scaffold temporario nao vazio; evidencia preservada.".into());
        }
        if final_id.is_some() && temp_id.is_some() {
            return Err("Duas pastas de scaffold encontradas; evidencias preservadas.".into());
        }
        for (folder, id) in [(target, final_id), (temp, temp_id)] {
            if let Some(id) = id {
                if Some(id.as_str()) != expected {
                    return Err("Scaffold sem identidade comprovada; nao foi removido.".into());
                }
                if self
                    .entries()
                    .values()
                    .all(|entry| entry["phase"] != PHASE_DONE)
                    && fs::read_dir(&folder)?.next().transpose()?.is_none()
                {
                    let held = mutable_directory(&folder)?;
                    if file_id(&held)? != id {
                        return Err("Identidade do scaffold mudou antes da limpeza.".into());
                    }
                    // Windows refuses a nonempty directory, even if it changed during inspection.
                    delete(&held)?;
                }
            }
        }
        Ok(())
    }

    fn target(
        &self,
        ctx: &Context<'_>,
        supplied: &str,
    ) -> Result<(String, PathBuf, Anchor, Option<Anchor>)> {
        let rel = relative(supplied)?;
        let work = self.workspace(ctx)?;
        let root = work.as_ref().unwrap_or(&self.project);
        let target = safe(&root.path, &rel)?;
        let parent = anchor(target.parent().ok_or("Arquivo sem pasta pai.")?)?;
        if !parent.ancestors.contains(&root.id) {
            return Err("Arquivo escapou da raiz de trabalho.".into());
        }
        let qualified = ctx
            .workdir
            .map_or(rel.clone(), |dir| format!("{dir}/{rel}"));
        Ok((qualified, target, parent, work))
    }

    fn entries(&self) -> &Map<String, Value> {
        self.value["files"].as_object().expect("validated stage")
    }

    fn entry(&self, key: &str) -> Result<&Value> {
        let found = self
            .entries()
            .get(&key.to_ascii_lowercase())
            .ok_or("Rascunho não encontrado; use write_begin.")?;
        if found["path"] != key {
            return Err("Grafia do caminho diverge do rascunho autorizado.".into());
        }
        Ok(found)
    }

    fn set(&mut self, key: &str, record: Value) {
        self.value["files"][key.to_ascii_lowercase()] = record;
    }

    fn discard(&self) -> Result<()> {
        // Only task-owned unpublished data. Finished artifacts are never removed here.
        for e in self.entries().values().filter(|entry| {
            entry["phase"] == PHASE_COMMIT
                || (entry["phase"] == PHASE_DRAFT && entry["temp_id"].is_string())
        }) {
            let rel = e["path"].as_str().ok_or("Caminho sem identidade.")?;
            let path = safe(&self.project.path, &relative(rel)?)?;
            let parent = anchor(path.parent().ok_or("Arquivo sem pasta pai.")?)?;
            if !parent.ancestors.contains(&self.project.id) {
                return Err("Pai de temporário escapou do projeto.".into());
            }
            if e["checkpoint_started"] == true || vacant(&path).is_err() {
                return Err("Publicacao sem recibo definitivo preservada para revisao; nada sera descartado.".into());
            }
            let tmp = publication_temp(&path, &self.key, rel)?;
            if let Some(wanted) = e["temp_id"].as_str() {
                let file = match OpenOptions::new()
                    .access_mode(FILE_GENERIC_READ | DELETE)
                    .share_mode(FILE_SHARE_READ)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(&tmp)
                {
                    Ok(file) => Some(file),
                    Err(error) if error.kind() == ErrorKind::NotFound => None,
                    Err(error) => return Err(error.into()),
                };
                if let Some(file) = file {
                    no_link(&file)?;
                    if file_id(&file)? != wanted {
                        return Err("Temporário mudou; foi preservado.".into());
                    }
                    delete(&file)?;
                }
            } else if vacant(&tmp).is_err() {
                return Err("Temporário não confirmado foi preservado para inspeção.".into());
            }
        }
        self.discard_workspace()?;
        let scratch = self.stage_dir.path.join(format!("{}.part", self.key));
        remove_regular_if(&scratch, |_| true, MAX_STAGE)?;
        remove_regular_if(&self.file, |_| true, MAX_STAGE)?;
        delete(&self._lock)?;
        Ok(())
    }
}

fn validate_stage(value: &Value) -> Result<()> {
    let entries = value["files"]
        .as_object()
        .ok_or("Tabela inválida de rascunhos.")?;
    if entries.len() > MAX_ENTRIES {
        return Err("Limite de 16 arquivos por tarefa.".into());
    }
    let mut total = 0usize;
    for (key, entry) in entries {
        let path = entry["path"]
            .as_str()
            .filter(|p| relative(p).is_ok())
            .ok_or("Caminho de rascunho inválido.")?;
        if key != &path.to_ascii_lowercase() {
            return Err("Identidade de rascunho inválida.".into());
        }
        let phase = entry["phase"].as_str().ok_or("Fase de escrita ausente.")?;
        if !matches!(phase, PHASE_DRAFT | PHASE_COMMIT | PHASE_DONE) {
            return Err("Fase de escrita inválida.".into());
        }
        let body = entry["body"].as_str().ok_or("Rascunho não textual.")?;
        let len = integer(&entry["bytes"])
            .filter(|n| *n <= MAX_FILE)
            .ok_or("Tamanho de rascunho inválido.")?;
        let digest = entry["sha256"]
            .as_str()
            .filter(|s| hex64(s))
            .ok_or("SHA-256 inválido.")?;
        if phase == PHASE_DONE {
            if !body.is_empty() {
                return Err("Recibo de publicação contém dados inesperados.".into());
            }
            if !entry["file_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty() && id.len() <= 128)
            {
                return Err("Recibo de publicação sem identidade de arquivo.".into());
            }
        } else if body.len() != len || hash(body.as_bytes()) != digest {
            return Err("Comprimento ou SHA-256 do rascunho mudou.".into());
        }
        let approved = &entry["approved_edit"];
        if !approved.is_null() {
            if phase != PHASE_DONE {
                return Err("Registro de edição aprovada fora de publicação confirmada.".into());
            }
            if approved.as_object().is_none() {
                return Err("Registro de edição aprovada inválido.".into());
            }
            if approved["task"].as_str() != value["task"].as_str()
                || approved["project"].as_str() != value["project"].as_str()
                || approved["path"].as_str() != Some(path)
                || approved["workspace"].is_null()
                    && value["workspace"]["name"].is_string()
                || approved["workspace"].is_string()
                    && approved["workspace"].as_str() != value["workspace"]["name"].as_str()
                || !approved["workspace"].is_string() && !approved["workspace"].is_null()
                || approved["checkpoint"]
                    .as_str()
                    .is_none_or(|id| !checkpoint::valid_turn_id(id))
                || approved["file_id"].as_str() != entry["file_id"].as_str()
            {
                return Err("Registro de edição aprovada diverge do recibo publicado.".into());
            }
            let before_sha = approved["before"]["sha256"]
                .as_str()
                .filter(|s| hex64(s))
                .ok_or("Edição aprovada sem SHA-256 anterior.")?;
            let before_len = integer(&approved["before"]["bytes"])
                .filter(|n| *n <= MAX_FILE)
                .ok_or("Edição aprovada sem tamanho anterior.")?;
            let after_sha = approved["after"]["sha256"]
                .as_str()
                .filter(|s| hex64(s))
                .ok_or("Edição aprovada sem SHA-256 posterior.")?;
            let after_len = integer(&approved["after"]["bytes"])
                .filter(|n| *n <= MAX_FILE)
                .ok_or("Edição aprovada sem tamanho posterior.")?;
            if after_sha != digest
                || after_len != len
                || before_sha == after_sha
                || before_len > MAX_FILE
            {
                return Err("Cadeia da edição aprovada diverge do recibo publicado.".into());
            }
        }
        if !entry["expected"].is_null()
            && !integer(&entry["expected"]).is_some_and(|n| n >= len && n <= MAX_FILE)
        {
            return Err("Comprimento esperado do rascunho inválido.".into());
        }
        total = total.saturating_add(body.len());
    }
    if total > MAX_TOTAL {
        return Err("Limite de 512 KiB acumulados em rascunho.".into());
    }
    Ok(())
}

fn file_id(file: &File) -> Result<String> {
    let info = attributes(file)?;
    Ok(format!(
        "{:08x}{:08x}{:08x}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

fn mutable_directory(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let attr = attributes(&file)?;
    if attr.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
        != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err("Scaffold temporario nao e uma pasta regular.".into());
    }
    Ok(file)
}

fn maybe_directory(path: &Path) -> Result<Option<Anchor>> {
    match path.symlink_metadata() {
        Ok(_) => anchor(path).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

// Resume an interrupted write only at its original path. Existing identity
// checks still apply. Never pick one of two competing staging files.
fn staging_path(current: PathBuf) -> Result<PathBuf> {
    let Some(name) = current.file_name().and_then(|v| v.to_str()).and_then(|n| n.strip_prefix(".gume-")) else {
        return Err("Nome temporário inesperado.".into());
    };
    let legacy = current.with_file_name(format!(".{}-{name}", crate::engine::LEGACY_PROFILE.trim_end_matches("AI").to_ascii_lowercase()));
    let present = |p: &Path| match fs::symlink_metadata(p) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    };
    if present(&legacy)? {
        if present(&current)? {
            return Err("Duas operações temporárias encontradas. Revise antes de continuar.".into());
        }
        return Ok(legacy);
    }
    Ok(current)
}

#[test]
fn old_and_new_staging_names_cannot_overlap() {
    let dir = std::env::temp_dir().join(format!("gume-stage-{}", crate::stamp()));
    fs::create_dir(&dir).unwrap();
    let current = dir.join(".gume-scaffold-review");
    let legacy = dir.join(format!(".{}-scaffold-review", crate::engine::LEGACY_PROFILE.trim_end_matches("AI").to_ascii_lowercase()));
    assert_eq!(staging_path(current.clone()).unwrap(), current);
    fs::create_dir(&legacy).unwrap();
    assert_eq!(staging_path(current.clone()).unwrap(), legacy);
    fs::create_dir(&current).unwrap();
    assert!(staging_path(current.clone()).is_err());
    fs::remove_dir(current).unwrap();
    fs::remove_dir(legacy).unwrap();
    fs::remove_dir(dir).unwrap();
}

fn publication_temp(path: &Path, key: &str, rel: &str) -> Result<PathBuf> {
    let leaf = hash(format!("{key}\0{rel}").as_bytes());
    staging_path(path
        .parent()
        .ok_or("Temporário sem pasta pai.")?
        .join(format!(".gume-publicacao-{}.tmp", &leaf[..24])))
}

pub(crate) fn recover_workspace(ctx: &Context<'_>) -> Result<Option<String>> {
    let Some(mut stage) = Stage::open(ctx, false)? else {
        return Ok(None);
    };
    stage.recover()
}
pub(crate) fn cleanup(ctx: &Context<'_>, explicit_cancel: bool) -> Result<()> {
    if explicit_cancel && let Some(stage) = Stage::open(ctx, false)? {
        stage.discard()?;
    }
    Ok(())
}

fn start(
    ctx: &Context<'_>,
    name: &str,
    approve: impl FnOnce(String) -> Result<()>,
) -> Result<Outcome> {
    let name = root_name(name)?;
    if ctx.workdir.is_some() {
        return Err("A tarefa já tem uma pasta de trabalho.".into());
    }
    let preview_root = anchor(ctx.project)?;
    vacant(&safe(&preview_root.path, &name)?)?;
    let preview_id = preview_root.id;
    approve(format!(
        "Criar a subpasta nova {name}/ no projeto selecionado? Nenhum arquivo existente será sobrescrito."
    ))?;
    cancelled(ctx.cancel)?;
    let mut stage = Stage::required(ctx, true)?;

    if preview_id != stage.project.id || !stage.entries().is_empty() {
        return Err("Projeto ou rascunhos mudaram; reveja a criação.".into());
    }
    let old = stage.value["workspace"].clone();
    if !old.is_null() && (old["name"] != name || old["dir"].is_string()) {
        return Err("A tarefa ja tem outra raiz de trabalho ou uma publicacao confirmada.".into());
    }
    let (target, scratch) = stage.workspace_paths(&name)?;
    vacant(&target)?;
    let previously_owned = old["temp_id"].as_str();
    if old.is_null() {
        stage.value["workspace"] = json!({"name":name,"dir":null,"temp_id":null});
        stage.save()?;
    }
    let creation = (|| -> Result<()> {
        cancelled(ctx.cancel)?;
        let prior = maybe_directory(&scratch)?;
        if let Some(old) = prior {
            if previously_owned != Some(old.id.as_str()) {
                return Err("Pasta temporaria sem identidade comprovada; foi preservada.".into());
            }
        } else {
            if previously_owned.is_some() {
                return Err(
                    "Scaffold identificado desapareceu; nao sera recriado silenciosamente.".into(),
                );
            }
            fs::create_dir(&scratch)?;
        }
        let guard = mutable_directory(&scratch)?;
        let identity = file_id(&guard)?;
        if previously_owned.is_some_and(|old| old != identity)
            || fs::read_dir(&scratch)?.next().transpose()?.is_some()
        {
            return Err("Scaffold temporario mudou ou nao esta vazio; foi preservado.".into());
        }
        stage.value["workspace"]["temp_id"] = json!(identity);
        stage.save()?;
        cancelled(ctx.cancel)?;
        vacant(&target)?;
        // Same directory/volume, exact already-persisted identity, no overwrite.
        rename(&guard, &target, false)?;
        drop(guard);
        stage.value["workspace"] = json!({"name":name,"dir":identity});
        stage.save()?;
        cancelled(ctx.cancel)
    })();
    if let Err(err) = creation {
        if ctx.cancel.load(Ordering::Acquire) {
            // Preserve the durable intent if this exact folder cannot be removed safely.
            if let Err(cleanup) = stage.discard() {
                return Err(format!("{err} Limpeza preservou evidencia: {cleanup}").into());
            }
        }
        return Err(err);
    }

    let mut out = Outcome::only(
        json!({"status":"project_started","workdir":name,"next":"write_begin com caminho relativo a esta subpasta."}),
    );
    out.workdir = Some(name);
    Ok(out)
}

fn entry_status(entry: &Value) -> Value {
    let len = integer(&entry["bytes"]).unwrap_or(0);
    json!({"status":entry["phase"],"path":entry["path"],"bytes":len,"sha256":entry["sha256"],
        "remaining_bytes":integer(&entry["expected"]).map(|expected|expected.saturating_sub(len)),
        "chunk_limit_bytes":MAX_CHUNK})
}

fn begin(ctx: &Context<'_>, path: &str, expected: Option<usize>) -> Result<Outcome> {
    if expected.is_some_and(|size| size == 0 || size > MAX_FILE) {
        return Err("expected_bytes precisa ser de 1 a 131072.".into());
    }
    let mut stage = Stage::required(ctx, true)?;
    let (key, target, _parent, _work) = stage.target(ctx, path)?;
    if stage.entries().contains_key(&key.to_ascii_lowercase()) {
        let draft = stage.entry(&key)?;
        if integer(&draft["expected"]) != expected {
            return Err("Rascunho já existe com outro tamanho esperado.".into());
        }
        return Ok(Outcome::only(entry_status(draft)));
    }
    vacant(&target)?;
    let entry = json!({"phase":PHASE_DRAFT,"path":key,"body":"","expected":expected,"bytes":0,"sha256":hash(b"")});
    let out = Outcome::only(entry_status(&entry));
    cancelled(ctx.cancel)?;
    stage.set(&key, entry);
    stage.save()?;
    Ok(out)
}

// Only constructed in chunk's pre-mutation cursor check. Copied strings from errors,
// model-supplied status, and a generic I/O failure must never certify a safe retry.
#[derive(Debug)]
pub(crate) struct DraftOffsetMismatch {
    path: String,
    bytes: usize,
    sha256: String,
}

impl DraftOffsetMismatch {
    pub(crate) fn same_draft(&self, status: &Value) -> bool {
        status["status"] == PHASE_DRAFT
            && status["path"].as_str() == Some(self.path.as_str())
            && integer(&status["bytes"]) == Some(self.bytes)
            && status["sha256"].as_str() == Some(self.sha256.as_str())
    }
}

impl std::fmt::Display for DraftOffsetMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Offset incorreto: esperado {} bytes. Use write_status antes de tentar.", self.bytes)
    }
}
impl std::error::Error for DraftOffsetMismatch {}

pub(crate) fn valid_chunk(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_CHUNK && !text.contains('\0')
}

#[test]
fn chunk_preflight_uses_utf8_bytes() {
    assert!(valid_chunk(&"á".repeat(1536)));
    assert!(!valid_chunk(&"á".repeat(1537)));
    assert!(!valid_chunk(""));
    assert!(!valid_chunk("x\0y"));
}

fn chunk(ctx: &Context<'_>, path: &str, offset: usize, text: &str) -> Result<Outcome> {
    if !valid_chunk(text) {
        return Err("O bloco precisa conter de 1 a 3072 bytes UTF-8, sem NUL.".into());
    }
    #[cfg(all(test,feature="qa"))]
    let expanded;
    #[cfg(all(test,feature="qa"))]
    let text = if crate::photo_qa::enabled() && path.ends_with(".html") && text.contains("gume-photo-") {
        expanded = crate::photo_qa::expand(text)?;
        expanded.as_str()
    } else {text};
    let mut stage = Stage::required(ctx, false)?;
    let (key, target, _parent, _work) = stage.target(ctx, path)?;
    let mut entry = stage.entry(&key)?.clone();
    if entry["phase"] != PHASE_DRAFT {
        return Err(
            "Rascunho não aceita blocos depois de publicar ou se a publicação está incerta.".into(),
        );
    }
    vacant(&target)?;
    let body = entry["body"].as_str().ok_or("Rascunho não textual.")?;
    if offset != body.len() {
        if body.get(offset..offset.saturating_add(text.len())) == Some(text) {
            return Ok(Outcome::only(entry_status(&entry)));
        }
        return Err(DraftOffsetMismatch {
            path: key,
            bytes: body.len(),
            sha256: entry["sha256"].as_str().ok_or("Rascunho sem digest validado.")?.to_owned(),
        }.into());
    }
    let len = body.len() + text.len();
    if len > MAX_FILE || integer(&entry["expected"]).is_some_and(|expected| len > expected) {
        return Err("Bloco ultrapassa o limite ou o comprimento esperado.".into());
    }
    let body = format!("{body}{text}");
    entry["bytes"] = json!(len);
    entry["sha256"] = json!(hash(body.as_bytes()));
    entry["body"] = json!(body);
    let out = Outcome::only(entry_status(&entry));
    cancelled(ctx.cancel)?;
    stage.set(&key, entry);
    stage.save()?;
    Ok(out)
}

pub(crate) fn preview_index(t: &crate::task::Task) -> Option<&crate::task::Artifact> {
    if t.phase != crate::task::Phase::Completed
        || !t.verification.as_ref().is_some_and(|v| v.passed)
        || crate::task::continuity::has_unresolved_effect(t)
    {
        return None;
    }
    let [a] = t.artifacts.as_slice() else { return None };
    let expected = t.workspace.as_ref().map_or_else(|| "index.html".to_owned(), |w| format!("{w}/index.html"));
    a.path.replace('\\', "/").eq_ignore_ascii_case(&expected).then_some(a)
}

pub(crate) fn preview_page(t: &crate::task::Task, project: &Path) -> Result<String> {
    let index = preview_index(t).ok_or("A tarefa não tem um index.html único e verificado.")?;
    let project = safe(project, ".")?;
    if project != t.project {
        return Err("A pasta ativa mudou.".into());
    }
    let data = read_limited(&safe(&project, &index.path)?, MAX_FILE)?;
    if data.len() as u64 != index.bytes || hash(&data) != index.sha256 {
        return Err("O arquivo mudou. Verifique o projeto novamente.".into());
    }
    let text = std::str::from_utf8(&data)?.trim();
    crate::local_preview::html(text).filter(|page| page == text)
        .ok_or_else(|| "A prévia exige HTML completo com CSS e JavaScript embutidos.".into())
}

fn read_limited(path: &Path, max: usize) -> Result<Vec<u8>> {
    let mut file = windows::regular(path)?;
    let mut bytes = Vec::new();
    (&mut file).take((max + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err("Arquivo acima do limite de verificação.".into());
    }
    Ok(bytes)
}

fn read_limited_identity(path: &Path, max: usize) -> Result<(Vec<u8>, String)> {
    let mut file = windows::regular(path)?;
    let id = file_id(&file)?;
    let mut bytes = Vec::new();
    (&mut file).take((max + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err("Arquivo acima do limite de verificação.".into());
    }
    Ok((bytes, id))
}

// Pre-write refusal for a published path. Nothing was written, so the caller
// may resolve the pending edit as a known negative; a stale disk state also
// invalidates the previous verification.
#[derive(Debug)]
pub(crate) struct EditNotApplied {
    cause: String,
    stale: bool,
}

impl EditNotApplied {
    fn new(cause: impl Into<String>, stale: bool) -> Self {
        Self {
            cause: cause.into(),
            stale,
        }
    }
    pub(crate) fn stale(&self) -> bool {
        self.stale
    }
}
impl std::fmt::Display for EditNotApplied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.cause)
    }
}
impl std::error::Error for EditNotApplied {}

pub(crate) struct EditGuard {
    key: String,
    workspace_relative: String,
    target: PathBuf,
    parent_id: String,
    project_id: String,
    before: Vec<u8>,
    old_sha: String,
    old_bytes: usize,
    old_file_id: String,
    prior_turn: Option<String>,
}

impl EditGuard {
    pub(crate) fn before_digest(&self) -> [u8; 32] {
        Sha256::digest(&self.before).into()
    }
    pub(crate) fn disk_matches_before(&self) -> bool {
        read_limited_identity(&self.target, MAX_FILE)
            .is_ok_and(|(bytes, id)| {
                id == self.old_file_id
                    && bytes.len() == self.old_bytes
                    && hash(&bytes) == self.old_sha
            })
    }
}

fn edit_relative(path: &str) -> Result<String> {
    if path.len() > 512 || path.contains(':') || path.starts_with(['/', '\\']) {
        return Err("Caminho de edição relativo inválido.".into());
    }
    let mut parts = Vec::new();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(name) => parts.push(
                name.to_str()
                    .ok_or("Nome de arquivo da edição não é UTF-8.")?,
            ),
            _ => return Err("Caminho de edição não é relativo simples.".into()),
        }
    }
    if parts.is_empty() {
        return Err("Caminho de edição vazio.".into());
    }
    Ok(parts.join("/"))
}

fn edit_chain(entry: &Value, key: &str, ctx: &Context<'_>, stage: &Stage) -> Result<()> {
    let approved = &entry["approved_edit"];
    if approved.is_null() {
        return Ok(());
    }
    if approved["task"].as_str() != Some(ctx.task_id)
        || approved["project"].as_str() != Some(stage.project.id.as_str())
        || approved["workspace"].as_str() != ctx.workdir
        || approved["path"].as_str() != Some(key)
        || approved["after"]["sha256"].as_str() != entry["sha256"].as_str()
        || integer(&approved["after"]["bytes"]) != integer(&entry["bytes"])
        || approved["file_id"].as_str() != entry["file_id"].as_str()
    {
        return Err("Cadeia da edição aprovada diverge do recibo publicado.".into());
    }
    Ok(())
}

/// Validates that an edit_file target is a confirmed publication of this task
/// and that disk still holds exactly that approved content before any write.
/// Returns Ok(None) when this task has no creation stage (ordinary edit_file).
pub(crate) fn prepare_edit(ctx: &Context<'_>, path: &str) -> Result<Option<EditGuard>> {
    let Some(stage) = Stage::open(ctx, false)? else {
        return Ok(None);
    };
    let refuse = |cause: String, stale: bool| -> Result<Option<EditGuard>> {
        Err(EditNotApplied::new(cause, stale).into())
    };
    let project_rel = match edit_relative(path) {
        Ok(rel) => rel,
        Err(error) => return refuse(error.to_string(), false),
    };
    let workspace_relative = match ctx.workdir {
        Some(dir) => {
            let prefix = format!("{dir}/");
            let Some(rest) = project_rel.strip_prefix(&prefix) else {
                return refuse(
                    "Caminho da edição diverge da raiz de trabalho publicada.".into(),
                    false,
                );
            };
            rest.to_owned()
        }
        None => project_rel.clone(),
    };
    let (key, target, parent, _work) = match stage.target(ctx, &workspace_relative) {
        Ok(found) => found,
        Err(error) => return refuse(format!("Edição diverge da publicação confirmada: {error}"), false),
    };
    let entry = match stage.entry(&key) {
        Ok(entry) => entry.clone(),
        Err(error) => {
            return refuse(
                format!("Arquivo sem publicação confirmada para edição: {error}"),
                false,
            );
        }
    };
    if entry["phase"] != PHASE_DONE {
        return refuse(
            "Somente arquivo com publicação confirmada aceita edição reconciliável.".into(),
            entry["phase"] == PHASE_COMMIT,
        );
    }
    if project_rel != key {
        return refuse(
            "Caminho canônico da edição diverge da publicação confirmada.".into(),
            false,
        );
    }
    let old_sha = entry["sha256"]
        .as_str()
        .filter(|s| hex64(s))
        .ok_or_else(|| EditNotApplied::new("Recibo publicado sem SHA-256 válido.", true))?
        .to_owned();
    let old_bytes = integer(&entry["bytes"])
        .filter(|n| *n <= MAX_FILE)
        .ok_or_else(|| EditNotApplied::new("Recibo publicado sem tamanho válido.", true))?;
    let old_file_id = entry["file_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| EditNotApplied::new("Recibo publicado sem identidade de arquivo.", true))?
        .to_owned();
    if entry["parent_id"].as_str() != Some(parent.id.as_str()) {
        return refuse(
            "Pasta pai da publicação mudou; edição bloqueada para revisão manual.".into(),
            true,
        );
    }
    if let Err(error) = edit_chain(&entry, &key, ctx, &stage) {
        return refuse(error.to_string(), true);
    }
    if ctx.checkpoint.is_none() {
        return refuse(
            "Checkpoint obrigatório para editar arquivo de publicação confirmada.".into(),
            false,
        );
    }
    let mut file = match open_owned(&target, Some(&old_file_id), false) {
        Ok(Some(file)) => file,
        Ok(None) => {
            return refuse(
                "Arquivo publicado ausente; edição não pode ser reconciliada.".into(),
                true,
            );
        }
        Err(error) => {
            return refuse(
                format!("Arquivo publicado ausente, trocado ou sem a identidade aprovada: {error}"),
                true,
            );
        }
    };
    let mut before = Vec::new();
    (&mut file).take((MAX_FILE + 1) as u64).read_to_end(&mut before)?;
    if before.len() > MAX_FILE
        || before.len() != old_bytes
        || hash(&before) != old_sha
    {
        return refuse(
            "Arquivo publicado mudou fora da tarefa; edição bloqueada antes de gravar.".into(),
            true,
        );
    }
    let prior_turn = entry["approved_edit"]["checkpoint"]
        .as_str()
        .or_else(|| entry["checkpoint_intent"].as_str())
        .map(str::to_owned);
    Ok(Some(EditGuard {
        key,
        workspace_relative,
        target,
        parent_id: parent.id,
        project_id: stage.project.id.clone(),
        before,
        old_sha,
        old_bytes,
        old_file_id,
        prior_turn,
    }))
}

/// Reconciles the published receipt after edit_file succeeded. Requires the
/// exact approved content on disk, the original receipt unchanged, and durable
/// checkpoint evidence from the current turn before saving the new receipt.
pub(crate) fn reconcile_edit(
    ctx: &Context<'_>,
    guard: &EditGuard,
    old: &str,
    new: &str,
) -> Result<()> {
    let before_text = std::str::from_utf8(&guard.before)
        .map_err(|_| "Arquivo publicado não é UTF-8; recibo não pode ser reconciliado.")?;
    let (expected_after, _line) = exact_edit(before_text, old, new)
        .map_err(|error| format!("Edição aprovada não corresponde ao conteúdo publicado: {error}"))?;
    if expected_after.len() > MAX_FILE {
        return Err("Edição excede o limite de 128 KiB do arquivo publicado.".into());
    }
    let expected_bytes = expected_after.as_bytes();
    let new_sha = hash(expected_bytes);
    let mut stage = Stage::required(ctx, false)?;
    if stage.project.id != guard.project_id {
        return Err("Projeto da publicação mudou durante a edição; recibo não atualizado.".into());
    }
    let (key, target, parent, _work) = stage.target(ctx, &guard.workspace_relative)?;
    if key != guard.key || target != guard.target || parent.id != guard.parent_id {
        return Err("Caminho ou pasta da publicação mudou durante a edição; recibo não atualizado.".into());
    }
    let old_entry = stage.entry(&guard.key)?.clone();
    if old_entry["phase"] != PHASE_DONE
        || old_entry["path"].as_str() != Some(guard.key.as_str())
        || old_entry["sha256"].as_str() != Some(guard.old_sha.as_str())
        || integer(&old_entry["bytes"]) != Some(guard.old_bytes)
        || old_entry["file_id"].as_str() != Some(guard.old_file_id.as_str())
    {
        return Err("Recibo da publicação mudou durante a edição; recibo não atualizado.".into());
    }
    edit_chain(&old_entry, &guard.key, ctx, &stage)?;
    // Read the written file through a verified regular handle and capture its
    // replacement identity (atomic rename changes file_id).
    let mut file = windows::regular(&target)?;
    let new_file_id = file_id(&file)?;
    let mut current = Vec::new();
    (&mut file).take((MAX_FILE + 1) as u64).read_to_end(&mut current)?;
    drop(file);
    if current.len() > MAX_FILE || current != expected_bytes {
        return Err("Arquivo em disco não corresponde à edição aprovada; recibo não atualizado.".into());
    }
    let turn = ctx
        .checkpoint
        .ok_or("Checkpoint ausente; edição não pode ser reconciliada.")?;
    let turn_id = turn
        .id()
        .ok_or("Edição não confirmada no checkpoint; recibo não atualizado.")?;
    let same_turn_predecessor = guard.prior_turn.as_deref() == Some(turn_id.as_str());
    turn.edit_evidence(
        &guard.key,
        &guard.before,
        expected_bytes,
        same_turn_predecessor,
    )?;
    let mut entry = old_entry;
    entry["sha256"] = json!(new_sha);
    entry["bytes"] = json!(expected_after.len());
    entry["file_id"] = json!(new_file_id);
    entry["body"] = json!("");
    entry["expected"] = Value::Null;
    entry["approved_edit"] = json!({
        "task": ctx.task_id,
        "project": guard.project_id.clone(),
        "workspace": ctx.workdir,
        "path": guard.key.clone(),
        "before": {"bytes": guard.old_bytes, "sha256": guard.old_sha.clone()},
        "after": {"bytes": expected_after.len(), "sha256": new_sha.clone()},
        "checkpoint": turn_id.clone(),
        "file_id": new_file_id.clone(),
    });
    stage.set(&guard.key, entry);
    stage.save().map_err(|error| {
        format!(
            "Edição aplicada e checkpoint confirmado, mas o recibo de publicação não pôde ser salvo: {error}. Não repita silenciosamente."
        )
    })?;
    Ok(())
}

fn open_owned(path: &Path, expected: Option<&str>, allow_delete: bool) -> Result<Option<File>> {
    let access = FILE_GENERIC_READ | if allow_delete { DELETE } else { 0 };
    match OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => {
            no_link(&file)?;
            if expected != Some(file_id(&file)?.as_str()) {
                return Err("Arquivo existente sem a identidade esperada; evidencia preservada para revisao manual.".into());
            }
            Ok(Some(file))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn reconciled(
    stage: &mut Stage,
    ctx: &Context<'_>,
    key: &str,
    target: &Path,
    parent: &Anchor,
) -> Result<()> {
    let mut entry = stage.entry(key)?.clone();
    if entry["phase"] != PHASE_COMMIT {
        return Ok(());
    }
    if entry["parent_id"] != parent.id {
        return Err(
            "Pasta pai da publicacao mudou; evidencia preservada para revisao manual.".into(),
        );
    }
    let body = entry["body"]
        .as_str()
        .ok_or("Rascunho recuperado invalido.")?;
    let started = entry["checkpoint_started"] == true;
    let evidence = || {
        let turn = ctx
            .checkpoint
            .ok_or("Checkpoint ausente; a publicacao precisa de revisao manual.")?;
        let intended = entry["checkpoint_intent"]
            .as_str()
            .ok_or("Intencao original de checkpoint ausente.")?;
        turn.creation_evidence(intended, key, body.as_bytes())
    };
    let expected = entry["temp_id"].as_str();
    let scratch = publication_temp(target, &stage.key, key)?;
    let parked = open_owned(&scratch, expected, false)?;
    let destination = open_owned(target, expected, false)?;
    if let Some(mut output) = destination {
        if !started || parked.is_some() {
            return Err(
                "Destino identificado, mas a publicacao segue incerta. Revisao manual necessaria."
                    .into(),
            );
        }
        let mut final_bytes = Vec::new();
        (&mut output)
            .take((MAX_FILE + 1) as u64)
            .read_to_end(&mut final_bytes)?;
        if final_bytes != body.as_bytes()
            || !matches!(evidence()?, checkpoint::CreationEvidence::Committed)
        {
            return Err("Destino nao comprovado por identidade, conteudo e checkpoint. Evidencia preservada.".into());
        }
        entry["file_id"] = entry["temp_id"].clone();
        entry["phase"] = json!(PHASE_DONE);
        entry["body"] = json!("");
        stage.set(key, entry);
        stage.save()?;
        return Ok(());
    }
    if started && (parked.is_none() || !matches!(evidence()?, checkpoint::CreationEvidence::Absent))
    {
        return Err("Publicacao incerta: o destino sumiu sem prova de que nunca foi publicado. Revisao manual necessaria.".into());
    }
    // Status changes only metadata; parked data remains until fresh approval or cancellation.
    entry["phase"] = json!(PHASE_DRAFT);
    entry["checkpoint_started"] = json!(false);
    stage.set(key, entry);
    stage.save()
}

fn receipt(entry: &Value, target: &Path) -> Result<Outcome> {
    let bytes = integer(&entry["bytes"]).ok_or("Recibo sem tamanho.")?;
    let sha = entry["sha256"].as_str().ok_or("Recibo sem SHA-256.")?;
    let mut read = Vec::new();
    if let Some(id) = entry["file_id"].as_str() {
        let file = open_owned(target, Some(id), false)?.ok_or("Arquivo publicado ausente.")?;
        file.take((MAX_FILE + 1) as u64).read_to_end(&mut read)?;
    } else {
        read = read_limited(target, MAX_FILE)?;
    }
    if read.len() != bytes || hash(&read) != sha {
        return Err("Arquivo mudou depois de publicado.".into());
    }
    let path = entry["path"].as_str().ok_or("Recibo sem caminho.")?;
    let mut out = Outcome::only(entry_status(entry));
    out.artifact = Some(Artifact {
        path: path.into(),
        bytes,
        sha256: sha.into(),
    });
    Ok(out)
}

#[derive(Debug)]
pub(crate) struct BeforePublish {
    draft: DraftOffsetMismatch,
    cause: String,
}
impl BeforePublish {
    pub(crate) fn same_draft(&self, status: &Value) -> bool {
        self.draft.same_draft(status)
    }
}
impl std::fmt::Display for BeforePublish {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Arquivo não publicado. {}", self.cause)
    }
}
impl std::error::Error for BeforePublish {}

#[cfg(test)]
thread_local! {
    static FAIL_NEXT_TEMP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, feature = "qa"))]
thread_local! {
    static FORCE_BROWSER_UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, feature = "qa"))]
pub(crate) fn force_browser_unavailable_once() {
    FORCE_BROWSER_UNAVAILABLE.with(|flag| flag.set(true));
}

#[cfg(test)]
static FAIL_STAGE_SAVE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub(crate) fn fail_next_stage_save_for(marker: &str) {
    *FAIL_STAGE_SAVE.lock().expect("stage failure hook") = Some(marker.to_owned());
}

#[cfg(test)]
fn fail_stage_save(file: &Path) -> Option<io::Error> {
    let mut hook = FAIL_STAGE_SAVE.lock().ok()?;
    if hook
        .as_deref()
        .is_some_and(|marker| file.to_string_lossy().contains(marker))
    {
        *hook = None;
        return Some(io::Error::other("falha simulada ao persistir recibo de publicação"));
    }
    None
}

fn publish_temp(path: &Path) -> Result<Temp> {
    #[cfg(test)]
    if FAIL_NEXT_TEMP.with(|fail| fail.replace(false)) {
        return Err(io::Error::from_raw_os_error(2).into());
    }
    Temp::new(path)
}

fn finish(
    ctx: &Context<'_>,
    path: &str,
    bytes: usize,
    sha: &str,
    approve: impl FnOnce(String) -> Result<()>,
    check_output: impl FnOnce(&str) -> Result<()>,
) -> Result<Outcome> {
    if bytes == 0 || bytes > MAX_FILE || !hex64(sha) {
        return Err("Informe bytes e SHA-256 exatos exibidos por write_status.".into());
    }
    let (body, project_id, parent_id, key) = {
        let mut stage = Stage::required(ctx, false)?;
        let (key, target, parent, _work) = stage.target(ctx, path)?;
        reconciled(&mut stage, ctx, &key, &target, &parent)?;
        let entry = stage.entry(&key)?;
        if integer(&entry["bytes"]) != Some(bytes)
            || entry["sha256"] != sha
            || integer(&entry["expected"]).is_some_and(|limit| limit != bytes)
        {
            if entry["phase"] == PHASE_DRAFT {
                vacant(&target)?;
                return Err(BeforePublish {
                    draft: DraftOffsetMismatch {
                        path: key.clone(),
                        bytes: integer(&entry["bytes"]).ok_or("Tamanho ausente")?,
                        sha256: entry["sha256"].as_str().ok_or("Hash ausente")?.to_owned(),
                    },
                    cause: "Comprimento ou SHA-256 não corresponde. Confira write_status.".into(),
                }.into());
            }
            return Err("Publicação anterior com metadados diferentes. Verifique o destino.".into());
        }
        if entry["phase"] == PHASE_DONE {
            return receipt(entry, &target);
        }
        if entry["phase"] != PHASE_DRAFT {
            return Err("Publicação anterior ficou incerta. Não vou repetir nem sobrescrever; confira o arquivo e o checkpoint.".into());
        }
        vacant(&target)?;
        (
            entry["body"]
                .as_str()
                .ok_or("Rascunho não textual.")?
                .to_owned(),
            stage.project.id.clone(),
            parent.id,
            key,
        )
    };
    let checkpoint = ctx
        .checkpoint
        .ok_or("Checkpoint obrigatório para publicar; nada foi gravado no projeto.")?;
    check_output(&body)?;
    let first = body
        .chars()
        .take(480)
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '�'
            } else {
                c
            }
        })
        .collect::<String>();
    approve(format!(
        "Publicar arquivo novo {key} ({bytes} bytes UTF-8)? Não sobrescreve arquivos.\nSHA-256: {sha}\nPrévia de até 480 caracteres:\n{first}"
    ))?;
    cancelled(ctx.cancel)?;
    let mut stage = Stage::required(ctx, false)?;
    let (resolved, target, parent, _work) = stage.target(ctx, path)?;
    if stage.project.id != project_id || parent.id != parent_id || resolved != key {
        return Err("Caminho ou pasta mudou depois da revisão.".into());
    }
    let mut entry = stage.entry(&key)?.clone();
    if entry["phase"] != PHASE_DRAFT
        || entry["body"].as_str() != Some(body.as_str())
        || integer(&entry["bytes"]) != Some(bytes)
        || entry["sha256"] != sha
    {
        return Err("Rascunho mudou depois da revisão. Revise novamente.".into());
    }
    vacant(&target)?;
    let scratch = publication_temp(&target, &stage.key, &key)?;
    if let Some(file) = open_owned(&scratch, entry["temp_id"].as_str(), true)? {
        delete(&file)?;
    }
    vacant(&scratch)?;
    entry["phase"] = json!(PHASE_COMMIT);
    entry["parent_id"] = json!(parent.id);
    entry["checkpoint_intent"] = json!(checkpoint.intent_id());
    entry["checkpoint_started"] = json!(false);
    entry["temp_id"] = Value::Null;
    stage.set(&key, entry.clone());
    stage.save()?;
    let applied = (|| -> Result<()> {
        cancelled(ctx.cancel)?;
        // No target rename or checkpoint has started. Recheck the same
        // stage and absent destination before allowing a different operation.
        let mut file = match publish_temp(&scratch) {
            Ok(file) => file,
            Err(error) => {
                vacant(&scratch)?;
                vacant(&target)?;
                reconciled(&mut stage, ctx, &key, &target, &parent)?;
                return Err(BeforePublish {
                    draft: DraftOffsetMismatch {
                        path: key.clone(), bytes, sha256: sha.to_owned(),
                    },
                    cause: format!("Não foi possível criar o temporário na pasta de destino ({error}). Verifique o acesso à pasta."),
                }.into());
            }
        };
        entry["temp_id"] = json!(file_id(&file.file)?);
        stage.set(&key, entry.clone());
        stage.save()?;
        file.file.write_all(body.as_bytes())?;
        file.file.sync_all()?;
        cancelled(ctx.cancel)?;
        entry["checkpoint_started"] = json!(true);
        stage.set(&key, entry.clone());
        stage.save()?;
        checkpoint.apply(&key, None, body.as_bytes(), || {
            cancelled(ctx.cancel)?;
            vacant(&target)?;
            file.commit(&target, false)
        })
    })();
    applied?;
    entry["file_id"] = entry["temp_id"].clone();
    entry["phase"] = json!(PHASE_DONE);
    entry["body"] = json!("");
    entry
        .as_object_mut()
        .ok_or("Recibo sem objeto.")?
        .remove("temp_id");
    stage.set(&key, entry.clone());
    stage.save().map_err(|e|format!("Arquivo publicado e checkpoint confirmado, mas o recibo não pôde ser salvo: {e}. Não repita silenciosamente."))?;
    receipt(&entry, &target)
}

fn status(ctx: &Context<'_>, path: &str) -> Result<Outcome> {
    let mut stage = Stage::required(ctx, false)?;
    let (key, target, parent, _work) = stage.target(ctx, path)?;
    reconciled(&mut stage, ctx, &key, &target, &parent)?;
    let entry = stage.entry(&key)?;
    if entry["phase"] == PHASE_DONE {
        receipt(entry, &target)
    } else {
        Ok(Outcome::only(entry_status(entry)))
    }
}

static HTML_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:^|[\s<])(?:src|href|poster|action)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>]+))"#,
    )
    .expect("bounded HTML attribute regex")
});

static HTML_COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->").expect("HTML comment regex"));

fn checked_link(relative_file: &str, link: &str) -> Result<Option<String>> {
    let value = link.trim();
    let low = value.to_ascii_lowercase();
    if value.is_empty()
        || value.starts_with('#')
        || ["https://", "http://", "mailto:", "tel:"]
            .iter()
            .any(|prefix| low.starts_with(prefix))
    {
        return Ok(None);
    }
    let clean = value.split(['?', '#']).next().unwrap_or_default();
    if clean.is_empty() || clean.contains(['\\', '%', ':', '&']) || clean.starts_with("//") {
        return Err("Ligação não portável ou fora da política de referência local.".into());
    }
    let mut segments: Vec<&str> = if clean.starts_with('/') {
        Vec::new()
    } else {
        relative_file
            .rsplit_once('/')
            .map_or_else(Vec::new, |(dir, _)| dir.split('/').collect())
    };
    for segment in clean.trim_start_matches('/').split('/') {
        match segment {
            "" | "." => (),
            ".." if segments.pop().is_some() => (),
            s if safe_part(s) => segments.push(s),
            _ => return Err("Ligação local sai da raiz do projeto ou tem nome inválido.".into()),
        }
    }
    if clean.ends_with('/') || segments.is_empty() {
        segments.push("index.html");
    }
    relative(&segments.join("/")).map(Some)
}

fn pinned_file(root: &Anchor, rel: &str) -> Result<(PathBuf, Anchor)> {
    let path = safe(&root.path, rel)?;
    let parent = anchor(path.parent().ok_or("Arquivo sem pasta pai.")?)?;
    if !parent.ancestors.contains(&root.id) {
        return Err("Arquivo saiu da raiz permitida.".into());
    }
    Ok((path, parent))
}

// Only actual static references belong to the file checker. Keep the
// opening tag (including script src), exclude closed raw script bodies.
fn static_markup(html: &str) -> std::borrow::Cow<'_,str> {
    static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r#"(?is)(<script(?:[\t\n\r /](?:[^>"']|"[^"]*"|'[^']*')*)?>).*?(</script\s*>)"#
    ).unwrap());
    SCRIPT.replace_all(html, "$1$2")
}

// An advisory only: this scanner cannot replace an HTML parser.
// Never include the source or embedded data in the tool transcript.
fn script_hint(html: &str) -> Option<String> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r#"(?is)<!--.*?-->|<(textarea|title|style)(?:\s[^>]*)?>.*?</(?:textarea|title|style)\s*>|<script(?:[\t\n\r /](?:[^>"']|"[^"]*"|'[^']*')*)?>.*?</script\s*>|(?P<stray></?script(?:\s[^>]*)?>)"#
    ).unwrap());
    TAG.captures_iter(html).find_map(|c| c.name("stray")).map(|tag| {
        let line=1+html[..tag.start()].bytes().filter(|&b| b==b'\n').count();
        format!("Indício de tag script sem par na linha {line}. Confira os limites dos blocos JavaScript antes de alterar referências.")
    })
}

fn inline_photo(attribute: &str, value: &str) -> bool {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    if !attribute.trim_start_matches(|c:char| c=='<' || c.is_whitespace()).get(..3)
        .is_some_and(|key| key.eq_ignore_ascii_case("src")) {return false}
    let Some(payload) = value.strip_prefix("data:image/jpeg;base64,") else { return false };
    if payload.len()>MAX_FILE { return false; }
    STANDARD.decode(payload).ok().is_some_and(|bytes|
        matches!(crate::vision::decode_raster(&bytes), Ok((_,image::ImageFormat::Jpeg))))
}

fn html_checks(root: &Anchor, rel: &str, text: &str) -> Vec<&'static str> {
    let mut errors = vec![];
    let markup = static_markup(text);
    let stripped = HTML_COMMENT.replace_all(&markup, "");
    let lower = stripped.to_ascii_lowercase();
    if !lower
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with("<!doctype html")
        || !lower.contains("<html")
        || !lower.contains("<head")
        || !lower.contains("<title")
        || !lower.contains("</title>")
        || !lower.contains("<body")
        || !lower.contains("</body>")
        || !lower.contains("</html>")
    {
        errors.push("Estrutura HTML mínima ausente (doctype, html, head, title, body).");
    }
    let mut count = 0;
    for link in HTML_LINK.captures_iter(&stripped) {
        count += 1;
        if count > 256 {
            errors.push("Mais de 256 ligações; a página não foi validada por inteiro.");
            break;
        }
        let v = (1..=3)
            .find_map(|group| link.get(group))
            .map_or("", |s| s.as_str());
        if inline_photo(link.get(0).unwrap().as_str(), v) {continue;}
        match checked_link(rel, v) {
            Ok(None) => (),
            Ok(Some(p)) => {
                if !pinned_file(root,&p).is_ok_and(|(path,_pin)|windows::regular(&path).is_ok())
                    && !errors.contains(&"Uma ou mais referências locais não existem ou não são arquivos regulares.")
                {
                    errors.push("Uma ou mais referências locais não existem ou não são arquivos regulares.");
                }
            }
            Err(_)
                if !errors
                    .contains(&"Uma ou mais referências locais não são seguras ou portáveis.") =>
            {
                errors.push("Uma ou mais referências locais não são seguras ou portáveis.");
            }
            Err(_) => (),
        }
    }
    errors
}

fn verify(ctx: &Context<'_>, paths: &[Value], kind: &str) -> Result<Outcome> {
    if paths.is_empty() || paths.len() > MAX_ENTRIES || !matches!(kind, "html" | "files") {
        return Err("Informe de 1 a 16 entregáveis e kind files ou html.".into());
    }
    let stage = Stage::open(ctx, false)?;
    let base = anchor(ctx.project)?;
    let work = match stage.as_ref() {
        Some(stage) => stage.workspace(ctx)?,
        None if ctx.workdir.is_none() => None,
        None => return Err("Workspace da tarefa não pode ser confirmado.".into()),
    };
    let root = work.as_ref().unwrap_or(&base);
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    let mut valid = true;
    let mut html = 0usize;
    #[allow(unused_mut)]
    let mut observations = BTreeSet::<String>::new();
    #[allow(unused_mut)]
    let mut unavailable = false;
    let mut frames = Vec::new();
    let mut uncertain_cart = false;
    let mut proven_issue = false;
    let mut bytes_total = 0usize;
    for item in paths {
        cancelled(ctx.cancel)?;
        let rel = relative(
            item.as_str()
                .ok_or("Caminho do entregável precisa ser texto.")?,
        )?;
        if !seen.insert(rel.to_ascii_lowercase()) {
            return Err("Entregável duplicado.".into());
        }
        let is_html = Path::new(&rel)
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html"));
        html += usize::from(is_html);
        let next = pinned_file(root, &rel)
            .and_then(|(path, _pin)| read_limited_identity(&path, MAX_FILE));
        match next {
            Ok((bytes, identity)) if !bytes.is_empty() => {
                bytes_total += bytes.len();
                if bytes_total > MAX_TOTAL {
                    return Err("Total de entregáveis acima do limite de verificação.".into());
                }
                let mut issues = vec![];
                let mut hint = None;
                if kind == "html" && is_html {
                    match std::str::from_utf8(&bytes) {
                        Ok(text) => {
                            issues = html_checks(root, &rel, text);
                            hint = script_hint(text);
                            if hint.is_some() {
                                issues.push("Bloco JavaScript com abertura ou fechamento sem par.");
                            }
                        }
                        Err(_) => issues.push("HTML não é UTF-8."),
                    }
                }
                if let Some(stage) = stage.as_ref() {
                    let q = ctx
                        .workdir
                        .map_or(rel.clone(), |dir| format!("{dir}/{rel}"));
                    if let Some(entry) = stage.entries().get(&q.to_ascii_lowercase())
                        && (entry["phase"] != PHASE_DONE
                            || entry["sha256"] != hash(&bytes)
                            || integer(&entry["bytes"]) != Some(bytes.len())
                            || entry["file_id"].as_str() != Some(identity.as_str()))
                    {
                        issues.push(
                            "O arquivo não corresponde a uma publicação confirmada desta tarefa.",
                        );
                    }
                }
                {
                    #[cfg(all(test,feature="qa"))]
                    let (forced,live) = (FORCE_BROWSER_UNAVAILABLE.with(|flag| flag.replace(false)),
                        std::env::var("GUME_LIVE_SHOP").as_deref()==Ok("1"));
                    #[cfg(not(all(test,feature="qa")))]
                    let (forced,live) = (false, store_session() && Path::new(&rel).file_name()
                        .is_some_and(|file|file.eq_ignore_ascii_case("index.html")));
                    if kind == "html" && is_html && issues.is_empty() && (live || forced) {
                        match if forced {
                            Err("Navegador de QA indisponível".into())
                        } else {
                            browser_check(&bytes)
                        } {
                            Ok(report) => {
                                if frames.is_empty() { frames = report.frames; }
                                proven_issue |= report.report.iter().flatten().any(|flag| *flag);
                                if let Some(cart) = report.cart {
                                    for (width, state) in [390,760,1366].into_iter().zip(cart) {
                                        if let Some(issue) = state.problem() {
                                            uncertain_cart |= state.uncertain();
                                            proven_issue |= !state.uncertain();
                                            observations.insert(format!("{width} px — {issue}"));
                                            if !issues.contains(&issue) { issues.push(issue); }
                                        } else {
                                            observations.insert(format!("{width} px — carrinho verificado no primeiro produto. Pagamento e estética não avaliados."));
                                        }
                                    }
                                } else {
                                    observations.insert("Abertura em Chromium isolado a 390, 760 e 1366 px. Interações e estética não avaliadas.".into());
                                }
                                for ((width, flags),location) in [390,760,1366].into_iter().zip(report.report).zip(report.locations) {
                                    if flags[2] && let Some((kind,line,column)) = location {
                                        observations.insert(format!("{width} px — {kind:?} na linha {line}, coluna {column} do HTML renderizado."));
                                    }
                                    for (msg, flag) in [
                                        "Conteúdo oculto está visível.",
                                        "Excesso de largura na página ou controle parcialmente cortado por um contêiner.",
                                        "Erro JavaScript na abertura.",
                                        "Imagem não carregada.",
                                        "Uma camada sobreposta bloqueia controles mesmo após rolagem.",
                                        "CSS exposto como texto na página. Confira abertura e fechamento dos blocos de estilo.",
                                        "Nenhuma foto incorporada foi renderizada. Confira inicialização e montagem do conteúdo visível.",
                                        "Há produto sem imagem visível no catálogo. Confira as fotos de cada item e verifique novamente.",
                                    ].into_iter().zip(flags) {
                                        if flag {
                                            observations.insert(format!("{width} px — {msg}"));
                                            if !issues.contains(&msg) { issues.push(msg); }
                                        }
                                    }
                                }
                            }
                            Err(_) => {
                                unavailable = true;
                                issues.push("Verificador visual indisponível.");
                            }
                        }
                        cancelled(ctx.cancel)?;
                    }
                }
                valid &= issues.is_empty();
                let mut row=json!({"path":rel,"bytes":bytes.len(),"sha256":hash(&bytes),"ok":issues.is_empty(),"issues":issues});
                if let Some(hint)=hint { row["hint"]=json!(hint); }
                rows.push(row);
            }
            _ => {
                valid = false;
                rows.push(json!({"path":rel,"ok":false,"issues":["Arquivo ausente, vazio, vinculado, ilegível ou acima do limite."]}));
            }
        }
    }
    let missing_staged: Vec<_> = stage
        .as_ref()
        .into_iter()
        .flat_map(|s| s.entries().values())
        .filter_map(|entry| {
            let path = entry["path"].as_str()?;
            let path = ctx.workdir.map_or(Some(path), |dir| {
                path.strip_prefix(dir)
                    .and_then(|tail| tail.strip_prefix('/'))
            })?;
            (entry["phase"] != PHASE_DONE || !seen.contains(&path.to_ascii_lowercase()))
                .then_some(path)
        })
        .collect();
    valid &= (kind != "html" || html > 0) && missing_staged.is_empty();
    let limitations = if unavailable {
        json!(["Navegador indisponível. Verificação inconclusiva por falha da infraestrutura."])
    } else if !observations.is_empty() {
        json!(observations)
    } else if kind == "html" {
        json!([
            "Inspeção estática: não executa navegador/JavaScript, não valida renderização ou responsividade, não testa formulários, rede, srcset ou URLs de CSS."
        ])
    } else {
        json!(["A verificação files comprova apenas leitura, tamanho e hash; não executa testes."])
    };
    let mut out = Outcome::only(
        json!({"status":"verified","passed":valid,"verified":valid,"checks":rows,"limitations":limitations,
        "missing_html":kind=="html"&&html==0,"pending_or_unchecked_drafts":missing_staged}),
    );
    if pause_cart(uncertain_cart,proven_issue,unavailable) {
        out.value["cart_inconclusive"]=json!(true);
    }
    if unavailable { out.value["browser_unavailable"] = json!(true); }
    if valid { out.frames = frames; }
    out.verified = Some(valid);
    Ok(out)
}

pub(crate) fn execute(
    name: &str,
    args: &Value,
    ctx: &Context<'_>,
    approve: impl FnOnce(String) -> Result<()>,
    check_output: impl FnOnce(&str) -> Result<()>,
) -> Result<Outcome> {
    cancelled(ctx.cancel)?;
    match name {
        "start_project" => start(ctx, string(arg_map(args, &["name"])?, "name")?, approve),
        "write_begin" => {
            let map = arg_map(args, &["path", "expected_bytes"])?;
            let expected = map
                .get("expected_bytes")
                .map(|val| integer(val).ok_or("expected_bytes deve ser inteiro."))
                .transpose()?;
            begin(ctx, string(map, "path")?, expected)
        }
        "write_chunk" => {
            let map = arg_map(args, &["path", "offset", "text"])?;
            chunk(
                ctx,
                string(map, "path")?,
                number(map, "offset")?,
                string(map, "text")?,
            )
        }
        "write_status" => status(ctx, string(arg_map(args, &["path"])?, "path")?),
        "write_finish" => {
            let map = arg_map(args, &["path", "bytes", "sha256"])?;
            finish(
                ctx,
                string(map, "path")?,
                number(map, "bytes")?,
                string(map, "sha256")?,
                approve,
                check_output,
            )
        }
        "verify_project" => {
            let map = arg_map(args, &["paths", "kind"])?;
            let paths = map
                .get("paths")
                .and_then(Value::as_array)
                .ok_or("paths precisa ser lista.")?;
            let kind = map
                .get("kind")
                .map(|value| value.as_str().ok_or("kind precisa ser texto."))
                .transpose()?
                .unwrap_or("files");
            verify(ctx, paths, kind)
        }
        _ => Err("Ferramenta de criação desconhecida.".into()),
    }
}

pub(crate) fn exact_edit(before: &str, old: &str, new: &str) -> Result<(String, usize)> {
    if old.trim().is_empty() {
        return Err("edit_empty_match: trecho original vazio.".into());
    }
    let lines = old.replace("\r\n", "\n");
    let expected = if before.contains("\r\n") {
        lines.replace('\n', "\r\n")
    } else {
        lines
    };
    let first = before.find(&expected).ok_or(
        "edit_no_match: trecho original não encontrado; releia o arquivo e escolha trecho exato.",
    )?;
    if before.rfind(&expected) != Some(first) {
        return Err(
            "edit_ambiguous: mais de uma correspondência; releia e inclua contexto suficiente."
                .into(),
        );
    }
    let (after, line) =
        crate::long::patch(before, old, new).ok_or("edit_invalid_patch: alteração inválida.")?;
    if after == before {
        return Err("edit_no_change: o novo texto é igual ao original.".into());
    }
    Ok((after, line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    struct Fixture {
        root: PathBuf,
        install: PathBuf,
        project: PathBuf,
    }
    impl Fixture {
        fn new() -> Result<Self> {
            static ID: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "gume-create-{}-{}-{}",
                std::process::id(),
                crate::stamp(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root)?;
            let fixture = Self {
                install: root.join("install"),
                project: root.join("workspace"),
                root,
            };
            fs::create_dir(&fixture.install)?;
            fs::create_dir(&fixture.project)?;
            Ok(fixture)
        }
        fn context<'a>(
            &'a self,
            cancel: &'a AtomicBool,
            workdir: Option<&'a str>,
            checkpoint: Option<&'a checkpoint::Turn>,
        ) -> Context<'a> {
            Context {
                install: &self.install,
                project: &self.project,
                task_id: "qa-test-task16",
                workdir,
                checkpoint,
                cancel,
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            // Only an exclusively created diagnostic directory beneath process TEMP.
            if let (Ok(actual), Ok(temp)) = (
                self.root.canonicalize(),
                std::env::temp_dir().canonicalize(),
            ) && actual.parent() == Some(temp.as_path())
                && actual
                    .file_name()
                    .is_some_and(|s| s.to_string_lossy().starts_with("gume-create-"))
            {
                let _ = fs::remove_dir_all(actual);
            }
        }
    }
    fn allowed(_: String) -> Result<()> {
        Ok(())
    }
    fn no_review(_: String) -> Result<()> {
        Err("A ferramenta não deveria solicitar aprovação.".into())
    }
    fn original(_: &str) -> Result<()> {
        Ok(())
    }

    #[test]
    fn script_hint_reports_line_without_leaking_content() {
        let hint=script_hint("<script>ok()</script>\nsecret\n</script>").unwrap();
        assert!(hint.contains("linha 3") && !hint.contains("secret"));
        assert!(script_hint("<script>ok()</script>function render(){}\n</script>").unwrap().contains("linha 2"));
        assert!(script_hint("<script>missingEnd").is_some());
        assert!(script_hint("<script>let html='<script>';</script><!-- </script> -->").is_none());
        assert!(script_hint("<textarea></script></textarea>").is_none());
    }

    #[test]
    fn script_expressions_are_not_local_paths() -> Result<()> {
        let f = Fixture::new()?;
        let a = anchor(&f.project)?;
        let page = |extra: &str| format!(r#"<!doctype html><html><head><title>A</title></head><body><script>let x = '<img src="'+p.photo+'">';</script>{extra}</body></html>"#);
        assert!(html_checks(&a, "index.html", &page("")).is_empty());
        for extra in [r#"<script src="missing.js"></script>"#,r#"<img src="../out">"#,
            r#"<img src="missing.png">"#,r#"<img src="data:image/jpeg;base64,AAAA">"#,
            r#"<img src="data:text/html;base64,AAAA">"#] {
            assert!(!html_checks(&a, "index.html", &page(extra)).is_empty(),"{extra}");
        }
        Ok(())
    }

    #[cfg(feature="qa")]
    #[test]
    #[ignore = "requires a disposable QA site and explicit loopback validation"]
    fn recheck_original_photo_site() -> Result<()> {
        let path = PathBuf::from(std::env::var("GUME_ORIGINAL_HTML")?).canonicalize()?;
        let folder = anchor(path.parent().ok_or("parent")?)?;
        let body = read_limited(&path, MAX_FILE)?;
        assert_eq!(hash(&body),std::env::var("GUME_ORIGINAL_SHA")?);
        let text=std::str::from_utf8(&body)?;
        let problems=html_checks(&folder,"index.html",text);
        assert!(problems.is_empty(),"{problems:?}");
        assert_eq!(browser_check(&body)?.report,[[false;8];3]);
        let page=crate::local_preview::html(text).ok_or("invalid preview")?;
        assert_eq!(page,text.trim());
        let site=crate::local_preview::Site::start(page)?;
        site.verify()?;
        println!("HTTP preview verified {}",site.url());
        assert_eq!(read_limited(&path, MAX_FILE)?,body);
        Ok(())
    }

    #[test]
    fn scaffold_recovers_only_its_identity_and_requires_review_before_rename() -> Result<()> {
        let f = Fixture::new()?;
        let cancel = AtomicBool::new(false);
        let ctx = f.context(&cancel, None, None);
        let target = {
            let mut stage = Stage::required(&ctx, true)?;
            let (target, scratch) = stage.workspace_paths("loja-retomada")?;
            fs::create_dir(&scratch)?;
            let dir = mutable_directory(&scratch)?;
            stage.value["workspace"] =
                json!({"name":"loja-retomada","dir":null,"temp_id":file_id(&dir)?});
            stage.save()?;
            target
        };
        assert!(recover_workspace(&ctx)?.is_none());
        assert!(
            execute(
                "start_project",
                &json!({"name":"loja-retomada"}),
                &ctx,
                no_review,
                original
            )
            .is_err()
        );
        assert!(!target.exists());
        // Persisted identity is reused only after this new approval.
        assert_eq!(
            execute(
                "start_project",
                &json!({"name":"loja-retomada"}),
                &ctx,
                allowed,
                original
            )?
            .workdir
            .as_deref(),
            Some("loja-retomada")
        );
        assert_eq!(fs::read_dir(&f.project)?.count(), 1);

        let second = Fixture::new()?;
        let ctx = second.context(&cancel, None, None);
        {
            let mut stage = Stage::required(&ctx, true)?;
            let (target, scratch) = stage.workspace_paths("loja-recebida")?;
            fs::create_dir(&scratch)?;
            let dir = mutable_directory(&scratch)?;
            stage.value["workspace"] =
                json!({"name":"loja-recebida","dir":null,"temp_id":file_id(&dir)?});
            stage.save()?;
            rename(&dir, &target, false)?;
            // Crash after the rename, before updating the receipt.
        }
        assert_eq!(recover_workspace(&ctx)?.as_deref(), Some("loja-recebida"));
        assert!(Stage::required(&ctx, false)?.value["workspace"]["dir"].is_string());
        let stage = Stage::required(&ctx, false)?;
        let (target, _scratch) = stage.workspace_paths("loja-recebida")?;
        drop(stage);
        fs::rename(&target, second.project.join("outro-nome"))?;
        fs::create_dir(&target)?;
        assert!(recover_workspace(&ctx).is_err());
        assert!(cleanup(&ctx, true).is_err());
        assert!(target.is_dir());
        assert!(Stage::required(&ctx, false).is_ok());
        Ok(())
    }

    const TEST_BODY: &str = "arquivo sint de publicacao";
    fn interrupted(
        ctx: &Context<'_>,
        turn: &checkpoint::Turn,
        path: &str,
        published: bool,
    ) -> Result<(PathBuf, PathBuf)> {
        begin(ctx, path, None)?;
        chunk(ctx, path, 0, TEST_BODY)?;
        let mut stage = Stage::required(ctx, false)?;
        let (key, target, parent, _work) = stage.target(ctx, path)?;
        let scratch = publication_temp(&target, &stage.key, &key)?;
        let mut park = Temp::new(&scratch)?;
        park.file.write_all(TEST_BODY.as_bytes())?;
        park.file.sync_all()?;
        let mut entry = stage.entry(&key)?.clone();
        entry["phase"] = json!(PHASE_COMMIT);
        entry["parent_id"] = json!(parent.id);
        entry["temp_id"] = json!(file_id(&park.file)?);
        entry["checkpoint_started"] = json!(true);
        entry["checkpoint_intent"] = json!(turn.intent_id());
        stage.set(&key, entry);
        stage.save()?;
        if published {
            turn.apply(&key, None, TEST_BODY.as_bytes(), || {
                park.commit(&target, false)
            })?;
        } else {
            // Represent a durable parked file after an interrupted process.
            park.done = true;
        }
        Ok((target, scratch))
    }

    #[test]
    fn resumed_status_accepts_only_durable_checkpoint_and_exact_file_identity() -> Result<()> {
        let cancel = AtomicBool::new(false);
        let conversation = checkpoint::conversation_key("crash receipt A2");
        let f = Fixture::new()?;
        let original_turn = checkpoint::Turn::new(&f.install, &f.project, &conversation)?;
        let ctx = f.context(&cancel, None, Some(&original_turn));
        let (target, _scratch) = interrupted(&ctx, &original_turn, "index.html", true)?;
        let resumed = checkpoint::Turn::new(&f.install, &f.project, &conversation)?;
        let completed = f.context(&cancel, None, Some(&resumed));
        assert_ne!(original_turn.intent_id(), resumed.intent_id());
        let observed = status(&completed, "index.html")?;
        assert_eq!(observed.value["status"], PHASE_DONE);
        assert_eq!(
            observed.artifact.ok_or("Recibo nao recuperado.")?.sha256,
            hash(TEST_BODY.as_bytes())
        );
        assert_eq!(fs::read_to_string(&target)?, TEST_BODY);

        let other = Fixture::new()?;
        let turn = checkpoint::Turn::new(&other.install, &other.project, &conversation)?;
        let ctx = other.context(&cancel, None, Some(&turn));
        let (target, _scratch) = interrupted(&ctx, &turn, "index.html", true)?;
        // Same bytes and valid old checkpoint, but replaced OS file identity.
        fs::rename(&target, other.project.join("original-preservado.html"))?;
        fs::write(&target, TEST_BODY)?;
        assert!(status(&ctx, "index.html").is_err());
        assert!(cleanup(&ctx, true).is_err());
        assert_eq!(
            Stage::required(&ctx, false)?.entry("index.html")?["phase"],
            PHASE_COMMIT
        );
        assert_eq!(fs::read_to_string(&target)?, TEST_BODY);

        let pending = Fixture::new()?;
        let turn = checkpoint::Turn::new(&pending.install, &pending.project, &conversation)?;
        let ctx = pending.context(&cancel, None, Some(&turn));
        interrupted(&ctx, &turn, "index.html", true)?;
        fs::write(
            pending
                .install
                .join("backups/checkpoints")
                .join(conversation)
                .join("pending.json"),
            "{}",
        )?;
        assert!(status(&ctx, "index.html").is_err());
        assert_eq!(
            Stage::required(&ctx, false)?.entry("index.html")?["phase"],
            PHASE_COMMIT
        );
        Ok(())
    }

    #[test]
    fn resumed_status_resets_proved_unpublished_but_preserves_ambiguous_outcome() -> Result<()> {
        let f = Fixture::new()?;
        let cancel = AtomicBool::new(false);
        let turn = checkpoint::Turn::new(
            &f.install,
            &f.project,
            &checkpoint::conversation_key("absent receipt A2"),
        )?;
        let ctx = f.context(&cancel, None, Some(&turn));
        let (target, parked) = interrupted(&ctx, &turn, "draft.html", false)?;
        assert_eq!(status(&ctx, "draft.html")?.value["status"], PHASE_DRAFT);
        assert!(parked.is_file() && !target.exists());
        assert!(
            finish(
                &ctx,
                "draft.html",
                TEST_BODY.len(),
                &hash(TEST_BODY.as_bytes()),
                no_review,
                original
            )
            .is_err()
        );
        assert!(parked.is_file() && !target.exists());
        assert!(
            finish(
                &ctx,
                "draft.html",
                TEST_BODY.len(),
                &hash(TEST_BODY.as_bytes()),
                allowed,
                original
            )?
            .artifact
            .is_some()
        );
        assert!(target.is_file() && !parked.exists());

        let (target, parked) = interrupted(&ctx, &turn, "ambiguous.html", false)?;
        fs::remove_file(parked)?;
        assert!(!target.exists());
        assert!(status(&ctx, "ambiguous.html").is_err());
        assert!(cleanup(&ctx, true).is_err());
        assert_eq!(
            Stage::required(&ctx, false)?.entry("ambiguous.html")?["phase"],
            PHASE_COMMIT
        );
        Ok(())
    }

    #[test]
    fn stage_and_project_cannot_contain_each_other() -> Result<()> {
        let f = Fixture::new()?;
        let cancel = AtomicBool::new(false);
        let ctx = f.context(&cancel, None, None);
        let stage = Stage::required(&ctx, true)?;
        let within = stage.stage_dir.path.join("nao-usar");
        fs::create_dir(&within)?;
        drop(stage);
        let mut protected = f.context(&cancel, None, None);
        protected.project = &within;
        assert!(Stage::required(&protected, true).is_err());
        Ok(())
    }

    #[test]
    fn shop_temp_failure_requires_new_approval_and_preview_checks_disk() -> Result<()> {
        use crate::task::{Task, Budget, Verification, Phase};
        let f = Fixture::new()?;
        fs::write(f.project.join("prova.txt"), "preservar")?;
        let cancel = AtomicBool::new(false);
        let conversation = checkpoint::conversation_key("shop recovery");
        let turn = checkpoint::Turn::new(&f.install, &f.project, &conversation)?;
        let ctx = f.context(&cancel, None, Some(&turn));
        let body = "<!doctype html><html><body>Loja de jogos</body></html>";
        let name = "index.html";
        begin(&ctx, name, None)?;
        chunk(&ctx, name, 0, body)?;
        let sha = hash(body.as_bytes());
        FAIL_NEXT_TEMP.with(|flag| flag.set(true));
        let err = finish(&ctx, name, body.len(), &sha, allowed, original).err().unwrap();
        let rejected = err.downcast_ref::<BeforePublish>().unwrap();
        let mut state = status(&ctx, name)?.value;
        assert!(rejected.same_draft(&state));
        state["path"] = json!("other.html");
        assert!(!rejected.same_draft(&state));
        assert!(!f.project.join(name).exists() && turn.id().is_none());
        assert!(finish(&ctx, name, body.len(), &sha, no_review, original).is_err());
        let published = finish(&ctx, name, body.len(), &sha, allowed, original)?;
        assert!(published.artifact.is_some());
        let mut task = Task::new("shop-test".into(), conversation, f.project.clone(),
            "crie um site de loja".into(), Budget::default())?;
        task.artifact(crate::task::Artifact {path:name.into(), bytes:body.len() as u64, sha256:sha})?;
        task.phase = Phase::Completed;
        assert!(preview_index(&task).is_none());
        task.verification = Some(Verification { passed:true, checks:vec!["html".into()], limitations:vec![] });
        let page = preview_page(&task, &f.project)?;
        assert_eq!(page, body);
        let site = crate::local_preview::Site::start(page)?;
        assert!(site.url().starts_with("http://127.0.0.1:"));
        drop(site);
        fs::write(f.project.join(name), body.replace("jogos","livro"))?;
        assert!(preview_page(&task, &f.project).is_err());
        assert_eq!(fs::read_to_string(f.project.join("prova.txt"))?, "preservar");
        Ok(())
    }

    #[test]
    fn builds_website_in_chunks_reopens_and_records_only_publication() -> Result<()> {
        let f = Fixture::new()?;
        let cancel = AtomicBool::new(false);
        let initial = f.context(&cancel, None, None);
        assert!(classify(&f.project)?);
        assert!(
            execute(
                "start_project",
                &json!({"name":"loja-teste"}),
                &initial,
                no_review,
                original
            )
            .is_err()
        );
        assert!(!f.project.join("loja-teste").exists());
        let start = execute(
            "start_project",
            &json!({"name":"loja-teste"}),
            &initial,
            allowed,
            original,
        )?;
        assert_eq!(start.workdir.as_deref(), Some("loja-teste"));
        assert_eq!(recover_workspace(&initial)?.as_deref(), Some("loja-teste"));
        let checkpoint = checkpoint::Turn::new(
            &f.install,
            &f.project,
            &checkpoint::conversation_key("fixture A2"),
        )?;
        let ctx = f.context(&cancel, Some("loja-teste"), Some(&checkpoint));
        let pieces = [
            "<!doctype html><html lang='pt-BR'><head><title>Loja teste</title></head>",
            "<body><h1>Café de amostra</h1><p>Catálogo fictício</p></body></html>",
        ];
        let joined = pieces.concat();
        execute(
            "write_begin",
            &json!({"path":"index.html","expected_bytes":joined.len()}),
            &ctx,
            no_review,
            original,
        )?;
        let target = f.project.join("loja-teste/index.html");
        let mut offset = 0;
        for piece in pieces {
            let args = json!({"path":"index.html","offset":offset,"text":piece});
            let staged = execute("write_chunk", &args, &ctx, no_review, original)?;
            offset += piece.len();
            assert_eq!(staged.value["bytes"], offset);
            assert_eq!(
                execute("write_chunk", &args, &ctx, no_review, original)?.value["bytes"],
                offset
            );
            assert!(!target.exists());
        }
        assert!(checkpoint.id().is_none());
        let status = execute(
            "write_status",
            &json!({"path":"index.html"}),
            &ctx,
            no_review,
            original,
        )?;
        assert_eq!(status.value["sha256"], hash(joined.as_bytes()));
        assert!(
            execute(
                "write_finish",
                &json!({"path":"index.html","bytes":offset,"sha256":"0".repeat(64)}),
                &ctx,
                no_review,
                original
            )
            .is_err()
        );
        let finish = json!({"path":"index.html","bytes":status.value["bytes"],"sha256":status.value["sha256"]});
        assert!(execute("write_finish", &finish, &ctx, no_review, original).is_err());
        assert!(!target.exists());
        let published = execute("write_finish", &finish, &ctx, allowed, original)?;
        let artifact = published.artifact.ok_or("Recibo de teste ausente.")?;
        assert_eq!(artifact.path, "loja-teste/index.html");
        assert_eq!(artifact.bytes, joined.len());
        assert_eq!(artifact.sha256, hash(joined.as_bytes()));
        assert_eq!(fs::read_to_string(&target)?, joined);
        assert!(checkpoint.id().is_some());
        assert!(
            execute("write_finish", &finish, &ctx, no_review, original)?
                .artifact
                .is_some()
        );
        let verify = execute(
            "verify_project",
            &json!({"paths":["index.html"],"kind":"html"}),
            &ctx,
            no_review,
            original,
        )?;
        assert_eq!(verify.verified, Some(true));
        assert_eq!(fs::read_dir(target.parent().unwrap())?.count(), 1);
        Ok(())
    }

    #[test]
    fn cancellation_discards_drafts_and_removes_only_owned_empty_scaffold() -> Result<()> {
        let f = Fixture::new()?;
        fs::write(f.project.join("notas.md"), "Uma nota sintética")?;
        assert!(classify(&f.project)?);
        let cancel = AtomicBool::new(false);
        execute(
            "start_project",
            &json!({"name":"vitrine"}),
            &f.context(&cancel, None, None),
            allowed,
            original,
        )?;
        let ctx = f.context(&cancel, Some("vitrine"), None);
        execute(
            "write_begin",
            &json!({"path":"index.html"}),
            &ctx,
            no_review,
            original,
        )?;
        execute(
            "write_chunk",
            &json!({"path":"index.html","offset":0,"text":"parcial sintético"}),
            &ctx,
            no_review,
            original,
        )?;
        cleanup(&ctx, false)?;
        assert_eq!(recover_workspace(&ctx)?.as_deref(), Some("vitrine"));
        cancel.store(true, Ordering::Release);
        cleanup(&ctx, true)?;
        assert!(!f.project.join("vitrine").exists());
        assert!(f.project.join("notas.md").exists());
        assert!(recover_workspace(&ctx)?.is_none());
        Ok(())
    }

    #[test]
    fn external_appearance_after_approval_never_clobbers() -> Result<()> {
        let f = Fixture::new()?;
        let cancel = AtomicBool::new(false);
        let checkpoint = checkpoint::Turn::new(
            &f.install,
            &f.project,
            &checkpoint::conversation_key("race A2"),
        )?;
        let ctx = f.context(&cancel, None, Some(&checkpoint));
        execute(
            "write_begin",
            &json!({"path":"index.html"}),
            &ctx,
            no_review,
            original,
        )?;
        let status = execute(
            "write_chunk",
            &json!({"path":"index.html","offset":0,"text":"conteudo novo"}),
            &ctx,
            no_review,
            original,
        )?;
        let target = f.project.join("index.html");
        let raced = execute(
            "write_finish",
            &json!({"path":"index.html","bytes":status.value["bytes"],"sha256":status.value["sha256"]}),
            &ctx,
            |_| {
                fs::write(&target, "edicao externa")?;
                Ok(())
            },
            original,
        );
        assert!(raced.is_err());
        assert_eq!(fs::read_to_string(&target)?, "edicao externa");
        assert!(checkpoint.id().is_none());
        assert_eq!(fs::read_dir(&f.project)?.count(), 1);
        Ok(())
    }

    #[test]
    fn reports_broken_local_links_and_strict_arguments() -> Result<()> {
        let f = Fixture::new()?;
        let cancel = AtomicBool::new(false);
        let ctx = f.context(&cancel, None, None);
        fs::write(
            f.project.join("index.html"),
            "<!doctype html><html><head><title>x</title></head><body><a href='./styles.css'>x</a></body></html>",
        )?;
        assert!(
            execute(
                "write_begin",
                &json!({"path":"../x"}),
                &ctx,
                no_review,
                original
            )
            .is_err()
        );
        assert!(
            execute(
                "write_begin",
                &json!({"path":"new.html","unknown":1}),
                &ctx,
                no_review,
                original
            )
            .is_err()
        );
        let args = json!({"paths":["index.html"],"kind":"html"});
        assert_eq!(
            execute("verify_project", &args, &ctx, no_review, original)?.verified,
            Some(false)
        );
        fs::write(f.project.join("styles.css"), "body { color: #222 }")?;
        assert_eq!(
            execute("verify_project", &args, &ctx, no_review, original)?.verified,
            Some(true)
        );
        assert!(
            exact_edit("foo foo", "foo", "bar")
                .unwrap_err()
                .to_string()
                .contains("edit_ambiguous")
        );
        assert!(
            exact_edit("foo", "no", "bar")
                .unwrap_err()
                .to_string()
                .contains("edit_no_match")
        );
        assert_eq!(exact_edit("foo", "foo", "bar")?, ("bar".into(), 1));
        Ok(())
    }

    #[test]
    fn creation_tools_have_equal_schema_and_dispatch_names() {
        let tools = tools();
        assert_eq!(tools.len(), 6);
        assert!(
            tools
                .iter()
                .all(|item| item["function"]["name"].as_str().is_some_and(is_tool))
        );
        assert!(is_readonly("write_status") && is_readonly("verify_project"));
        assert!(!is_readonly("write_finish") && !is_tool("run_command"));
    }
}

pub(crate) fn store_review() -> bool {
    store_session() || (cfg!(test) && std::env::var("GUME_QA_CART").as_deref()==Ok("1"))
}
fn store_session() -> bool {
    !cfg!(test) && std::env::var("GUME_VERIFY_STORE").as_deref()==Ok("1")
}

#[derive(Debug, serde::Deserialize)]
enum ScriptFault { TypeError, SyntaxError, ReferenceError, RangeError, Error }

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserReport {
    report: [[bool;8];3],
    locations: [Option<(ScriptFault,u32,u32)>;3],
    #[serde(default)]
    cart: Option<[CartState;3]>,
    #[serde(default)]
    frames: Vec<String>,
}

#[derive(Debug, serde::Deserialize)]
enum CartState { Passed, Missing, Wrong, Quantity, Duplicate, Price, Remove, AfterRemoval, Absent, Panel, Unclear, Script }

fn pause_cart(uncertain:bool, proven:bool, unavailable:bool)->bool {
    uncertain && !proven && !unavailable
}

#[test]
fn inconclusive_cart_does_not_request_blind_edits() {
    for state in [CartState::Panel,CartState::Unclear,CartState::AfterRemoval,CartState::Absent] {
        assert!(pause_cart(state.uncertain(),false,false));
        assert!(!pause_cart(state.uncertain(),true,false));
        assert!(!pause_cart(state.uncertain(),false,true));
    }
    for state in [CartState::Passed,CartState::Wrong,CartState::Quantity,CartState::Price,CartState::Remove] {
        assert!(!pause_cart(state.uncertain(),false,false));
    }
}
impl CartState {
    fn uncertain(&self)->bool {
        matches!(self,Self::Panel|Self::Unclear|Self::AfterRemoval|Self::Absent)
    }

    fn problem(&self) -> Option<&'static str> {
        Some(match self {
            Self::Passed => return None,
            Self::Missing => "Produto ausente após adicionar.",
            Self::Wrong => "Carrinho mostra outro produto.",
            Self::Quantity => "Quantidade incorreta no carrinho.",
            Self::Duplicate => "Produto duplicado no carrinho.",
            Self::Price => "Subtotal incorreto no carrinho.",
            Self::AfterRemoval => "Após clicar em remover o último produto, o estado vazio do carrinho não ficou comprovado. Adicionar, aumentar e diminuir passaram.",
            Self::Remove => "Remoção incompleta no carrinho.",
            Self::Absent => "Não foi possível confirmar um botão para adicionar produto.",
            Self::Panel => "Não foi possível confirmar o painel visível do carrinho e seu estado vazio.",
            Self::Unclear => "Carrinho inconclusivo. Confira nomes dos controles, produto, quantidade e subtotal visível.",
            Self::Script => "Erro JavaScript durante o teste do carrinho.",
        })
    }
}

fn browser_check(html:&[u8])->Result<BrowserReport> {
    use std::process::{Command,Stdio};
    use std::io::Write as _;
    let mut cmd=Command::new(r"C:/Program Files/nodejs/node.exe");
    cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"),"/tools/browser-check.cjs")).arg("--render-audit").arg("--item-audit").arg("--error-location");
    cmd.env_remove("GUME_QUALITY_QA").env_remove("GUME_QA_VISUALS_REQUIRED").env_remove("GUME_QA_CATALOG_EXPECTED");
    let cart = store_session() || (cfg!(test) && std::env::var("GUME_QA_CART").as_deref()==Ok("1"));
    if store_session() {
        cmd.current_dir(env!("CARGO_MANIFEST_DIR")).env_remove("NODE_OPTIONS").env_remove("NODE_EXTRA_CA_CERTS");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
    }
    if cart { cmd.arg("--cart-audit").arg("--visual-review"); }
    #[cfg(all(test,feature="qa"))]
    if crate::photo_qa::enabled() { cmd.arg("--require-photo"); }
    let mut child=cmd
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    child.stdin.take().unwrap().write_all(html)?;
    let out=child.wait_with_output()?;
    if !out.status.success(){return Err("Navegador de QA indisponível".into())}
    let audit: BrowserReport = serde_json::from_slice(&out.stdout)?;
    if cart != audit.cart.is_some() { return Err("Cart report missing".into()); }
    if cart { eprintln!("cart audit {:?}",audit.cart); }
    if audit.locations.iter().flatten().any(|(_,line,col)| {
        !(1..=131073).contains(line) || !(1..=131073).contains(col)
    }) { return Err("Invalid browser location".into()); }
    eprintln!("browser flags {:?} locations {:?}",audit.report,audit.locations);
    Ok(audit)
}
