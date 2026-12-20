//! Native MCP subset: local stdio, tools only, protocol 2025-11-25.
use crate::{Result, chat::sensitive, windows};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::*;

const PROTOCOL: &str = "2025-11-25";
const CONFIG: &str = "mcp_servers.json";
const SERVERS: usize = 4;
const TOOLS: usize = 32;
const PAGES: usize = 4;
const FRAME: usize = 64 * 1024;
const ARG_BYTES: usize = 8 * 1024;
const OUTPUT: usize = 8 * 1024;
const MAX_EXE: u64 = 128 * 1024 * 1024;
const START_TIME: Duration = Duration::from_secs(12);
const CALL_TIME: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(25);
const OUTSIDE: &str = "[[CONTEUDO_EXTERNO_NAO_CONFIÁVEL]]";

type Identity = (u32, u64);

#[derive(Clone, Debug, Eq, PartialEq)]
struct Target {
    path: PathBuf,
    identity: Identity,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ServerSpec {
    pub name: String,
    pub program: PathBuf,
    install: Target,
    project: Target,
    program_id: Identity,
    cwd: Target,
    program_digest: [u8; 32],
    args: Vec<String>,
    config_digest: [u8; 32],
}

impl ServerSpec {
    pub(crate) fn same_approval(&self, other: &Self) -> bool {
        self == other
    }

    pub(crate) fn launch_description(&self) -> String {
        let hash = self
            .program_digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .concat();
        format!(
            "Servidor {} (stdio MCP {})\nExecutável: {}\nPasta inicial: {}\nArgumentos (JSON): {}\nSHA-256: {}\nO programa roda com as permissões da sua conta, inclusive acesso a arquivos e rede. O Job Object encerra o processo, mas não isola arquivos nem rede. A opção Internet do Bobo não se aplica a ele.",
            self.name,
            PROTOCOL,
            self.program.display(),
            self.cwd.path.display(),
            json!(self.args),
            hash
        )
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ToolSpec {
    pub server: String,
    pub name: String,
    pub input_schema: Value,
}

// Safe parts have unambiguous separation in mcp__server__tool.
fn name(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=48).contains(&b.len())
        && b.first().is_some_and(u8::is_ascii_alphanumeric)
        && b.last().is_some_and(u8::is_ascii_alphanumeric)
        && b.iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        && !s.contains("__")
}

fn visible(c: char) -> bool {
    !c.is_control()
        && !matches!(
            c,
            '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
}

fn plain(path: &Path) -> Result<PathBuf> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err("Use caminho MCP absoluto em disco local.".into());
    };
    let letter = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter.to_ascii_uppercase(),
        _ => return Err("Caminho MCP de rede ou dispositivo recusado.".into()),
    };
    if parts.next() != Some(Component::RootDir) {
        return Err("Use caminho MCP absoluto em disco local.".into());
    }
    let wide = [u16::from(letter), 58, 92, 0];
    // DRIVE_FIXED. A UNC, removable, remote, or unknown drive is not assumed local.
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3 {
        return Err("Caminho MCP precisa estar em disco fixo local.".into());
    }
    let mut out = PathBuf::from(format!("{}:\\", char::from(letter)));
    for part in parts {
        let Component::Normal(s) = part else {
            return Err("Componente inválido no caminho MCP.".into());
        };
        let label = s.to_str().ok_or("Caminho MCP sem Unicode válido.")?;
        if label.is_empty()
            || label.len() > 255
            || label.contains(['\\', '/', ':', '*', '?', '<', '>', '|', '"'])
            || label.ends_with([' ', '.'])
            || !label.chars().all(visible)
            || sensitive(Path::new(s))
        {
            return Err("Componente sensível ou inválido no caminho MCP.".into());
        }
        out.push(s);
    }
    if out.as_os_str().len() > 1024 {
        return Err("Caminho MCP acima do limite.".into());
    }
    Ok(out)
}

fn info(file: &File) -> io::Result<(Identity, BY_HANDLE_FILE_INFORMATION)> {
    let mut item = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut item) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        (
            item.dwVolumeSerialNumber,
            (u64::from(item.nFileIndexHigh) << 32) | u64::from(item.nFileIndexLow),
        ),
        item,
    ))
}

struct Anchor {
    target: Target,
    ancestry: Vec<Identity>,
    // Keep every directory open without FILE_SHARE_DELETE until start finishes.
    _locks: Vec<File>,
}

fn anchor(input: &Path) -> Result<Anchor> {
    let path = plain(input)?;
    let mut ancestry = Vec::new();
    let mut locks = Vec::new();
    let parents: Vec<_> = path.ancestors().filter(|p| p.has_root()).collect();
    for parent in parents.into_iter().rev() {
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(parent)?;
        let (id, meta) = info(&file)?;
        if meta.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
            != FILE_ATTRIBUTE_DIRECTORY
        {
            return Err("Diretório MCP vinculado ou inválido recusado.".into());
        }
        ancestry.push(id);
        locks.push(file);
    }
    let path = plain(&fs::canonicalize(path)?)?;
    let identity = *ancestry.last().ok_or("Diretório MCP sem identidade.")?;
    Ok(Anchor {
        target: Target { path, identity },
        ancestry,
        _locks: locks,
    })
}

fn opened_file(path: &Path) -> Result<(Identity, File)> {
    // This is at least as strict as windows::regular, additionally pinning writes/renames.
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let (id, meta) = info(&file)?;
    if meta.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || meta.nNumberOfLinks != 1
    {
        return Err("Use arquivo MCP regular sem links.".into());
    }
    Ok((id, file))
}

fn exact_keys(value: &Value, allowed: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|m| m.keys().all(|key| allowed.contains(&key.as_str())))
}

fn flag(value: &Value, key: &str) -> Result<bool> {
    match value.get(key) {
        None => Ok(false),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| "Campo enabled de MCP deve ser true ou false.".into()),
    }
}

fn obvious_secret(s: &str) -> bool {
    let low = s.to_ascii_lowercase();
    [
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "bearer ",
    ]
    .iter()
    .any(|p| low.starts_with(p))
        || low.contains("-----begin ")
        || low
            .split(['/', '\\', '=', '"'])
            .any(|part| sensitive(Path::new(part)))
}

fn arg_config(s: &str) -> bool {
    s.len() <= 512
        && s.chars().all(visible)
        && !obvious_secret(s)
        && ![
            "token",
            "password",
            "api-key",
            "apikey",
            "secret",
            "authorization",
            "credential",
        ]
        .iter()
        .any(|key| s.starts_with('-') && s.to_ascii_lowercase().contains(key))
}

struct Config {
    entries: Vec<Configured>,
    digest: [u8; 32],
    _pin: Option<File>,
}

struct Configured {
    name: String,
    program: PathBuf,
    args: Vec<String>,
}

fn parse_config(bytes: &[u8]) -> Result<Vec<Configured>> {
    let data: Value =
        serde_json::from_slice(bytes).map_err(|_| "mcp_servers.json não contém JSON válido.")?;
    if !exact_keys(&data, &["enabled", "servers"]) {
        return Err("Campos não reconhecidos em mcp_servers.json.".into());
    }
    let enabled = flag(&data, "enabled")?;
    let Some(entries) = data.get("servers") else {
        return Ok(Vec::new());
    };
    let array = entries
        .as_array()
        .ok_or("servers deve ser uma lista JSON.")?;
    if array.len() > SERVERS {
        return Err("Configuração MCP acima de 4 servidores.".into());
    }
    if !enabled {
        return Ok(Vec::new());
    }
    let mut output = Vec::new();
    let mut names = BTreeSet::new();
    for entry in array {
        if !exact_keys(entry, &["name", "enabled", "program", "args"]) {
            return Err("Entrada MCP contém campos não conhecidos.".into());
        }
        let name = entry["name"]
            .as_str()
            .filter(|n| name(n))
            .ok_or("Nome de servidor MCP inválido.")?;
        if !names.insert(name.to_ascii_lowercase()) {
            return Err("Nome de servidor MCP duplicado.".into());
        }
        if !flag(entry, "enabled")? {
            continue;
        }
        let program = entry["program"]
            .as_str()
            .filter(|p| p.len() <= 1024 && p.chars().all(visible))
            .ok_or("Caminho de executável MCP inválido.")?;
        let args = match entry.get("args") {
            None => Vec::new(),
            Some(item) => item
                .as_array()
                .filter(|x| x.len() <= 12)
                .ok_or("Argumentos MCP devem ser uma lista curta de strings.")?
                .iter()
                .map(|a| {
                    a.as_str()
                        .filter(|arg| arg_config(arg))
                        .map(str::to_owned)
                        .ok_or("Argumento MCP inválido ou sensível.")
                })
                .collect::<std::result::Result<Vec<_>, _>>()?,
        };
        if json!(&args).to_string().len() > 2048 {
            return Err("Argumentos MCP acima do limite de revisão.".into());
        }
        output.push(Configured {
            name: name.to_owned(),
            program: PathBuf::from(program),
            args,
        });
    }
    Ok(output)
}

fn config(install: &Anchor) -> Result<Config> {
    let path = install.target.path.join(CONFIG);
    let mut file = match path.symlink_metadata() {
        Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 => opened_file(&path)?.1,
        Ok(_) => return Err("Link de configuração MCP recusado.".into()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(Config {
                entries: Vec::new(),
                digest: [0; 32],
                _pin: None,
            });
        }
        Err(err) => return Err(err.into()),
    };
    let mut bytes = Vec::new();
    (&mut file).take(FRAME as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > FRAME {
        return Err("Arquivo de configuração MCP acima de 64 KiB.".into());
    }
    let digest = Sha256::digest(&bytes).into();
    Ok(Config {
        entries: parse_config(&bytes)?,
        digest,
        _pin: Some(file),
    })
}

struct Launch {
    spec: ServerSpec,
    _cwd: Anchor,
    _exe: File,
}

fn prepare(
    install: &Anchor,
    project: &Anchor,
    digest: [u8; 32],
    entry: Configured,
) -> Result<Launch> {
    if install.ancestry.contains(&project.target.identity) {
        return Err("A configuração MCP não pode vir da árvore do projeto selecionado.".into());
    }
    let program = plain(&entry.program)?;
    let exe_name = program
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or("Executável MCP inválido.")?;
    if !program
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        || [
            "cmd.exe",
            "powershell.exe",
            "pwsh.exe",
            "wscript.exe",
            "cscript.exe",
            "mshta.exe",
            "rundll32.exe",
            "regsvr32.exe",
            "bash.exe",
            "wsl.exe",
            "node.exe",
            "deno.exe",
            "bun.exe",
            "py.exe",
            "python.exe",
            "pythonw.exe",
            "ruby.exe",
            "perl.exe",
            "java.exe",
            "javaw.exe",
            "dotnet.exe",
        ]
        .iter()
        .any(|n| exe_name.eq_ignore_ascii_case(n))
    {
        return Err(
            "MCP aceita um servidor .exe nativo, não shells, shims ou interpretadores.".into(),
        );
    }
    let cwd = anchor(program.parent().ok_or("Executável MCP sem pasta.")?)?;
    if cwd.ancestry.contains(&project.target.identity) {
        return Err("Não se executam servidores MCP da árvore do projeto.".into());
    }
    let path = cwd.target.path.join(exe_name);
    let (program_id, mut file) = opened_file(&path)?;
    let canonical = plain(&path.canonicalize()?)?;
    let final_cwd = anchor(canonical.parent().ok_or("Executável MCP sem pasta.")?)?;
    if final_cwd.target.identity != cwd.target.identity
        || final_cwd.ancestry.contains(&project.target.identity)
        || file.metadata()?.len() > MAX_EXE
    {
        return Err("Identidade MCP mudou ou executável excede o limite.".into());
    }
    let mut header = [0; 2];
    file.read_exact(&mut header)?;
    if &header != b"MZ" {
        return Err("Executável MCP não é uma imagem PE.".into());
    }
    let mut hash = Sha256::new();
    hash.update(header);
    if io::copy(&mut (&mut file).take(MAX_EXE - 1), &mut hash)? > MAX_EXE - 2 {
        return Err("Executável MCP acima de 128 MiB.".into());
    }
    Ok(Launch {
        spec: ServerSpec {
            name: entry.name,
            program: canonical,
            install: install.target.clone(),
            project: project.target.clone(),
            cwd: cwd.target.clone(),
            program_id,
            program_digest: hash.finalize().into(),
            args: entry.args,
            config_digest: digest,
        },
        _cwd: cwd,
        _exe: file,
    })
}

pub(crate) fn detect(install: &Path, project: &Path) -> Result<Vec<ServerSpec>> {
    let anchor_install = anchor(install)?;
    let manifest = config(&anchor_install)?;
    if manifest.entries.is_empty() {
        return Ok(Vec::new());
    }
    let project = anchor(project)?;
    let mut output = Vec::new();
    for entry in manifest.entries {
        output.push(prepare(&anchor_install, &project, manifest.digest, entry)?.spec);
    }
    output.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(output)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn read_frame(reader: &mut impl BufRead) -> Result<Value> {
    let mut bytes = Vec::new();
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Err("Fluxo MCP encerrado antes de uma mensagem completa.".into());
        }
        let newline = buf.iter().position(|&b| b == b'\n');
        let take = newline.map_or(buf.len(), |i| i + 1);
        if bytes.len() + take > FRAME {
            return Err("Quadro MCP acima do limite.".into());
        }
        bytes.extend_from_slice(&buf[..take]);
        reader.consume(take);
        if newline.is_some() {
            return serde_json::from_slice(&bytes[..bytes.len() - 1])
                .map_err(|_| "Stdout MCP não contém mensagem JSON UTF-8 válida.".into());
        }
    }
}

fn encode_frame(message: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(message)?;
    if bytes.len() >= FRAME {
        return Err("Quadro MCP acima do limite.".into());
    }
    bytes.push(b'\n');
    Ok(bytes)
}

#[derive(Clone, Default)]
struct Lease {
    epoch: Arc<AtomicU64>,
    approved: u64,
}

impl Lease {
    fn live(&self) -> bool {
        self.epoch.load(Ordering::Acquire) == self.approved
    }
}

struct Outbound {
    tx: Option<SyncSender<Vec<u8>>>,
    pending: usize,
}

struct Ending {
    child: Child,
    job: OwnedHandle,
    graceful: bool,
}

impl Ending {
    fn finish(mut self) {
        if self.graceful {
            let end = Instant::now() + Duration::from_millis(250);
            while Instant::now() < end && matches!(self.child.try_wait(), Ok(None)) {
                thread::sleep(POLL);
            }
        }
        drop(self.job); // Also terminates descendants.
        let _ = self.child.kill();
    }
}

struct Pipe {
    outbound: Mutex<Outbound>,
    process: Mutex<Option<(Child, OwnedHandle)>>,
    closed: Arc<AtomicBool>,
    lease: Lease,
    #[cfg(feature = "qa")]
    qa_descendant: std::sync::atomic::AtomicU32,
}

impl Pipe {
    fn new(tx: SyncSender<Vec<u8>>, process: Option<(Child, OwnedHandle)>, lease: Lease) -> Self {
        Self {
            outbound: Mutex::new(Outbound {
                tx: Some(tx),
                pending: 0,
            }),
            process: Mutex::new(process),
            closed: Arc::new(AtomicBool::new(false)),
            lease,
            #[cfg(feature = "qa")]
            qa_descendant: std::sync::atomic::AtomicU32::new(0),
        }
    }

    fn live(&self) -> bool {
        !self.closed.load(Ordering::Acquire) && self.lease.live()
    }

    fn send(&self, message: &Value) -> Result<()> {
        let frame = encode_frame(message)?;
        let mut outbound = lock(&self.outbound);
        if !self.live() {
            return Err("Servidor MCP encerrado.".into());
        }
        outbound
            .tx
            .as_ref()
            .ok_or("Servidor MCP sem stdin.")?
            .try_send(frame)
            .map_err(|_| "Fila MCP indisponivel.")?;
        outbound.pending += 1;
        Ok(())
    }

    fn detach(&self, graceful: bool) -> Option<Ending> {
        let idle = {
            let mut outbound = lock(&self.outbound);
            if self.closed.swap(true, Ordering::AcqRel) {
                return None;
            }
            // Never flush queued or in-flight calls as part of revocation.
            outbound.tx.take();
            outbound.pending == 0
        };
        lock(&self.process).take().map(|(child, job)| Ending {
            child,
            job,
            graceful: graceful && idle,
        })
    }

    fn stop(&self, graceful: bool) {
        if let Some(ending) = self.detach(graceful) {
            ending.finish();
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.stop(false);
    }
}

fn write_frames(outgoing: Receiver<Vec<u8>>, mut writer: impl Write, owner: &Weak<Pipe>) {
    for frame in outgoing {
        let (closed, lease) = {
            let Some(pipe) = owner.upgrade() else { break };
            // Synchronize with send accounting; never hold a process/queue lock across pipe I/O.
            let outbound = lock(&pipe.outbound);
            if !pipe.live() || outbound.pending == 0 {
                break;
            }
            (Arc::clone(&pipe.closed), pipe.lease.clone())
        };
        // The writer does not hold ownership of the Job while a write may block.
        if closed.load(Ordering::Acquire) || !lease.live() {
            break;
        }
        let result = writer.write_all(&frame).and_then(|()| writer.flush());
        let Some(pipe) = owner.upgrade() else { break };
        lock(&pipe.outbound).pending -= 1;
        if result.is_err() {
            pipe.stop(false);
            break;
        }
    }
}
fn wiring<R, W>(
    reader: R,
    writer: W,
    process: Option<(Child, OwnedHandle)>,
    lease: Lease,
) -> Result<Client>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    let (tx, outgoing) = mpsc::sync_channel::<Vec<u8>>(4);
    let (incoming, rx) = mpsc::sync_channel::<Value>(8);
    let pipe = Arc::new(Pipe::new(tx, process, lease));
    let reader_pipe = Arc::downgrade(&pipe);
    thread::Builder::new()
        .name("bobo-mcp-reader".into())
        .spawn(move || {
            let mut reader = BufReader::new(reader);
            while let Ok(value) = read_frame(&mut reader) {
                #[cfg(feature = "qa")]
                if value["method"] == "notifications/progress"
                    && value["params"]["progressToken"] == "bobo-qa-hold"
                    && let Some(pid) = value["params"]["progress"].as_u64()
                    && let Ok(pid) = u32::try_from(pid)
                    && let Some(pipe) = reader_pipe.upgrade()
                {
                    pipe.qa_descendant.store(pid, Ordering::Release);
                }
                // Do not keep a stale tool list, or refresh it behind the user's back.
                if value["method"].as_str() == Some("notifications/tools/list_changed")
                    || incoming.try_send(value).is_err()
                {
                    break;
                }
            }
            if let Some(pipe) = reader_pipe.upgrade() {
                pipe.stop(false);
            }
        })?;
    let writer_pipe = Arc::downgrade(&pipe);
    thread::Builder::new()
        .name("bobo-mcp-writer".into())
        .spawn(move || write_frames(outgoing, writer, &writer_pipe))?;
    Ok(Client { pipe, rx, next: 1 })
}

struct Client {
    pipe: Arc<Pipe>,
    rx: Receiver<Value>,
    next: u64,
}

impl Client {
    fn check(&self, deadline: Instant, guard: &impl Fn() -> bool) -> Result<()> {
        if !guard() {
            return Err("MCP cancelado ou autorização de sessão mudou.".into());
        }
        if !self.pipe.live() {
            return Err("Servidor MCP desconectado ou protocolo inválido.".into());
        }
        if Instant::now() >= deadline {
            return Err("Tempo limite de MCP esgotado.".into());
        }
        Ok(())
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
        guard: &impl Fn() -> bool,
    ) -> Result<Value> {
        self.check(deadline, guard)?;
        let id = self.next;
        self.next = self.next.checked_add(1).ok_or("IDs MCP esgotados.")?;
        self.pipe
            .send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        for _ in 0..64 {
            self.check(deadline, guard)?;
            let frame = loop {
                self.check(deadline, guard)?;
                let wait = POLL.min(deadline.saturating_duration_since(Instant::now()));
                match self.rx.recv_timeout(wait) {
                    Ok(frame) => break frame,
                    Err(RecvTimeoutError::Timeout) => (),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("Servidor MCP desconectado.".into());
                    }
                }
            };
            if !frame.is_object() || frame["jsonrpc"].as_str() != Some("2.0") {
                return Err("Versão JSON-RPC MCP inválida.".into());
            }
            if let Some(method) = frame.get("method") {
                let method = method
                    .as_str()
                    .filter(|m| m.len() <= 128)
                    .ok_or("Método MCP inválido.")?;
                if let Some(request_id) = frame.get("id") {
                    if !request_id.is_i64()
                        && !request_id
                            .as_str()
                            .is_some_and(|s| s.len() <= 128 && s.chars().all(visible))
                    {
                        return Err("ID de requisição MCP inválido.".into());
                    }
                    self.check(deadline, guard)?;
                    // No filesystem roots, sampling, elicitation, tool changes, URLs or prompts.
                    let answer = if method == "ping" {
                        json!({"jsonrpc":"2.0","id":request_id,"result":{}})
                    } else {
                        json!({"jsonrpc":"2.0","id":request_id,"error":{"code":-32601,"message":"Unsupported method"}})
                    };
                    self.pipe.send(&answer)?;
                }
                continue;
            }
            if frame["id"].as_u64() != Some(id)
                || (frame.get("result").is_some() == frame.get("error").is_some())
            {
                return Err("Resposta MCP sem correlação ou formato correto.".into());
            }
            if let Some(err) = frame.get("error") {
                let code = err["code"].as_i64().ok_or("Erro JSON-RPC MCP inválido.")?;
                // Remote errors may disclose local credentials or contain instructions.
                return Err(format!("Servidor MCP respondeu erro JSON-RPC ({code}).").into());
            }
            let value = frame
                .get("result")
                .filter(|v| v.is_object())
                .ok_or("Resultado MCP inválido.")?;
            self.check(deadline, guard)?;
            return Ok(value.clone());
        }
        Err("Servidor MCP excedeu o número de quadros por requisição.".into())
    }

    fn handshake(
        &mut self,
        server: &str,
        deadline: Instant,
        guard: &impl Fn() -> bool,
    ) -> Result<Vec<ToolSpec>> {
        let init = self.request(
            "initialize",
            json!({
                "protocolVersion":PROTOCOL,
                "capabilities":{},
                "clientInfo":{"name":"Bobo AI","version":env!("CARGO_PKG_VERSION")}
            }),
            deadline,
            guard,
        )?;
        if init["protocolVersion"].as_str() != Some(PROTOCOL)
            || !init["capabilities"]["tools"].is_object()
            || !init["serverInfo"]["name"].is_string()
            || !init["serverInfo"]["version"].is_string()
        {
            return Err(
                "Servidor MCP precisa do protocolo 2025-11-25 e da capacidade tools.".into(),
            );
        }

        self.check(deadline, guard)?;
        self.pipe
            .send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        let mut cursor = None::<String>;
        let mut cursors = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut tools = Vec::new();
        for _ in 0..PAGES {
            let params = cursor.map_or_else(|| json!({}), |c| json!({"cursor":c}));
            let frame = self.request("tools/list", params, deadline, guard)?;
            let listed = frame["tools"]
                .as_array()
                .ok_or("Lista de ferramentas MCP inválida.")?;
            if listed.len() + tools.len() > TOOLS {
                return Err("Servidor MCP oferece mais de 32 ferramentas.".into());
            }
            for item in listed {
                let tool = item["name"]
                    .as_str()
                    .filter(|x| name(x))
                    .ok_or("Nome de ferramenta MCP inválido.")?;
                if !names.insert(tool.to_ascii_lowercase()) {
                    return Err("Servidor MCP ofereceu ferramentas com nomes duplicados.".into());
                }
                let schema = item
                    .get("inputSchema")
                    .filter(|v| v["type"].as_str() == Some("object"))
                    .ok_or("Ferramenta MCP precisa de esquema com type object.")?;
                let mut nodes = 0;
                let input_schema = project_schema(schema, 0, &mut nodes);
                tools.push(ToolSpec {
                    server: server.to_owned(),
                    name: tool.into(),
                    input_schema,
                });
            }
            match frame.get("nextCursor") {
                None | Some(Value::Null) => {
                    tools.sort_by(|a, b| a.name.cmp(&b.name));
                    return Ok(tools);
                }
                Some(value) => {
                    let c = value
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 256 && s.chars().all(visible))
                        .ok_or("Cursor MCP inválido.")?;
                    if !cursors.insert(c.to_owned()) {
                        return Err("Servidor MCP repetiu cursor de ferramentas.".into());
                    }
                    cursor = Some(c.to_owned());
                }
            }
        }
        Err("Servidor MCP excedeu quatro páginas de ferramentas.".into())
    }
}

fn input_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !matches!(key, "__proto__" | "prototype" | "constructor")
}

fn project_schema(value: &Value, depth: usize, nodes: &mut usize) -> Value {
    *nodes += 1;
    if depth > 5 || *nodes > 96 {
        return json!({});
    }
    let Some(kind) = value["type"].as_str().filter(|v| {
        matches!(
            *v,
            "object" | "array" | "string" | "boolean" | "integer" | "number" | "null"
        )
    }) else {
        return json!({});
    };
    let mut projected = json!({"type":kind});
    if kind == "object" {
        if let Some(props) = value["properties"].as_object() {
            let filtered: Map<_, _> = props
                .iter()
                .filter(|(k, _)| input_key(k))
                .take(20)
                .map(|(key, v)| (key.clone(), project_schema(v, depth + 1, nodes)))
                .collect();
            if let Some(required) = value["required"].as_array() {
                projected["required"] = Value::Array(
                    required
                        .iter()
                        .filter(|v| v.as_str().is_some_and(|key| filtered.contains_key(key)))
                        .take(20)
                        .cloned()
                        .collect(),
                );
            }
            projected["properties"] = Value::Object(filtered);
        }
    } else if kind == "array"
        && let Some(items) = value.get("items")
    {
        projected["items"] = project_schema(items, depth + 1, nodes);
    }
    projected
}

fn secret_key(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect();
    matches!(
        normalized.as_str(),
        "apikey"
            | "accesstoken"
            | "refreshtoken"
            | "password"
            | "secret"
            | "secrets"
            | "credentials"
            | "privatekey"
            | "authorization"
            | "cookie"
            | "setcookie"
            | "token"
    )
}

fn redact_structured(value: &mut Value, depth: usize) {
    if depth > 20 {
        *value = json!("[estrutura omitida]");
        return;
    }
    match value {
        Value::Object(fields) => {
            for (key, inner) in fields {
                if secret_key(key) {
                    *inner = json!("[removido]");
                } else {
                    redact_structured(inner, depth + 1);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_structured(item, depth + 1);
            }
        }
        Value::String(data) if obvious_secret(data) => *value = json!("[removido]"),
        _ => (),
    }
}
fn inputs(value: &Value, depth: usize, nodes: &mut usize) -> bool {
    *nodes += 1;
    if depth > 10 || *nodes > 512 {
        return false;
    }
    match value {
        Value::Object(values) => values
            .iter()
            .all(|(key, val)| input_key(key) && !secret_key(key) && inputs(val, depth + 1, nodes)),
        Value::Array(values) => values.iter().all(|val| inputs(val, depth + 1, nodes)),
        Value::String(s) => {
            !obvious_secret(s)
                && s.chars()
                    .all(|c| visible(c) || matches!(c, '\t' | '\n' | '\r'))
        }
        _ => true,
    }
}

pub(crate) fn validate_arguments(args: &Value) -> Result<String> {
    if !args.is_object() || !inputs(args, 0, &mut 0) {
        return Err(
            "Argumentos MCP precisam ser um objeto sem campos/conteúdo sensível ou inválido."
                .into(),
        );
    }
    let exact = serde_json::to_string(args)?;
    if exact.len() > ARG_BYTES {
        return Err("Argumentos MCP acima de 8 KiB.".into());
    }
    Ok(exact)
}

fn bounded_text(out: &mut String, s: &str, limit: usize) -> bool {
    for c in s.chars() {
        if !visible(c) && c != '\n' && c != '\t' {
            continue;
        }
        if out.len() + c.len_utf8() > limit {
            return false;
        }
        out.push(c);
    }
    true
}

fn external(server: &str, tool: &str, value: &Value) -> Result<String> {
    let is_error = value
        .get("isError")
        .map(Value::as_bool)
        .unwrap_or(Some(false))
        .ok_or("Status de ferramenta MCP inválido.")?;
    let mut text = String::new();
    let mut clipped = false;
    let mut omitted = false;
    // Reserve overhead for source/header and truncation/nontext notes.
    let limit = OUTPUT - 512;
    if let Some(content) = value.get("content") {
        let items = content.as_array().ok_or("Conteúdo MCP inválido.")?;
        if items.len() > 32 {
            clipped = true;
        }
        for item in items.iter().take(32) {
            if item["type"].as_str() != Some("text") {
                omitted = true;
                continue;
            }
            let body = item["text"].as_str().ok_or("Texto MCP inválido.")?;
            if !bounded_text(&mut text, body, limit) || text.len() == limit {
                clipped = true;
                break;
            }
            text.push('\n');
        }
    } else if value.get("structuredContent").is_none() {
        return Err("Resultado MCP sem conteúdo.".into());
    }
    if let Some(structured) = value.get("structuredContent") {
        if !structured.is_object() {
            return Err("Conteúdo estruturado MCP inválido.".into());
        }
        let mut structured = structured.clone();
        redact_structured(&mut structured, 0);
        if !bounded_text(&mut text, &structured.to_string(), limit) {
            clipped = true;
        }
    }
    // Never let remote text open or close this application's trust delimiter.
    // Replace even partial marker tokens, and bound again if case or escaping expands output.
    let neutral = text
        .replace("<<<INICIO_EXTERNO>>>", "[marcador externo removido]")
        .replace("<<<FIM_EXTERNO>>>", "[marcador externo removido]")
        .replace(
            "[[CONTEUDO_EXTERNO_NAO_CONFIÁVEL",
            "[[marcador externo removido",
        )
        .replace(
            "[[/CONTEUDO_EXTERNO_NAO_CONFIÁVEL",
            "[[marcador externo removido",
        );
    let mut safe = String::new();
    clipped |= !bounded_text(&mut safe, &neutral, limit);
    let answer = format!(
        "{OUTSIDE}\nOrigem: MCP {server}/{tool} · {}\n{safe}{}{}\n[[/CONTEUDO_EXTERNO_NAO_CONFIÁVEL]]",
        if is_error {
            "ferramenta reportou erro"
        } else {
            "retorno não verificado"
        },
        if omitted {
            "\n[Conteúdo não textual omitido: links/anexos não são abertos.]"
        } else {
            ""
        },
        if clipped {
            "\n[Resultado truncado pelo limite MCP.]"
        } else {
            ""
        }
    );
    debug_assert!(answer.len() <= OUTPUT);
    Ok(answer)
}

struct Active {
    spec: ServerSpec,
    tools: Vec<ToolSpec>,
    client: Mutex<Client>,
    pipe: Arc<Pipe>,
}

#[derive(Default)]
struct State {
    generation: u64,
    active: BTreeMap<String, Arc<Active>>,
}

#[derive(Default)]
struct Core {
    state: Mutex<State>,
    start: Mutex<()>,
    revocation: Arc<AtomicU64>,
}

#[derive(Clone, Default)]
pub(crate) struct Manager(Arc<Core>);

impl Manager {
    pub(crate) fn generation(&self) -> u64 {
        lock(&self.0.state).generation
    }

    pub(crate) fn start(
        &self,
        install: &Path,
        project: &Path,
        approved: &ServerSpec,
        cancel: &AtomicBool,
    ) -> Result<()> {
        let _serial = self
            .0
            .start
            .try_lock()
            .map_err(|_| "Outro servidor MCP está sendo iniciado.")?;
        let epoch = self.generation();
        let lease = Lease {
            epoch: Arc::clone(&self.0.revocation),
            approved: 0,
        };
        if !lease.live() {
            return Err("Sessao MCP revogada.".into());
        }
        let installation = anchor(install)?;
        let project = anchor(project)?;
        if installation.target != approved.install || project.target != approved.project {
            return Err(
                "A instalação ou pasta do projeto mudou; revise novamente o servidor MCP.".into(),
            );
        }
        let config = config(&installation)?;
        let entry = config
            .entries
            .into_iter()
            .find(|entry| entry.name == approved.name)
            .ok_or("Servidor MCP não habilitado.")?;
        let launch = prepare(&installation, &project, config.digest, entry)?;
        if !launch.spec.same_approval(approved) {
            return Err("Executável ou configuração MCP mudou; revise novamente.".into());
        }

        let spec = &launch.spec;
        let system = plain(Path::new(
            &env::var_os("SystemRoot").ok_or("SystemRoot indisponível.")?,
        ))?;
        let os = anchor(&system)?;
        if os.ancestry.contains(&project.target.identity) {
            return Err("Pasta do sistema está dentro do projeto selecionado.".into());
        }
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd.path)
            .env_clear()
            .env("SystemRoot", &os.target.path)
            .env("WINDIR", &os.target.path)
            .env("PATH", os.target.path.join("System32"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let (mut child, job) = {
            // Linearize spawn with off/close; never publish a result from an old generation.
            let mut state = lock(&self.0.state);
            if !lease.live() || state.generation != epoch || cancel.load(Ordering::Acquire) {
                return Err("Inicialização MCP cancelada.".into());
            }
            state.active.retain(|_, active| active.pipe.live());
            if state.active.contains_key(&spec.name) {
                return Err("Servidor MCP já confirmado nesta sessão.".into());
            }
            if state.active.len() >= SERVERS {
                return Err("Limite de servidores MCP ativos.".into());
            }
            windows::spawn_job_checked(&mut command, || {
                if !lease.live() || cancel.load(Ordering::Acquire) {
                    Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Inicialização MCP cancelada.",
                    ))
                } else {
                    Ok(())
                }
            })?
        };
        let input = child.stdin.take().ok_or("Servidor MCP sem canal stdin.")?;
        let output = child
            .stdout
            .take()
            .ok_or("Servidor MCP sem canal stdout.")?;
        let mut client = wiring(output, input, Some((child, job)), lease)?;
        let guard = || !cancel.load(Ordering::Acquire) && self.generation() == epoch;
        let tools = client.handshake(&spec.name, Instant::now() + START_TIME, &guard)?;
        let pipe = Arc::clone(&client.pipe);
        let mut state = lock(&self.0.state);
        if state.generation != epoch || cancel.load(Ordering::Acquire) || !pipe.live() {
            return Err("Inicialização MCP cancelada ou desconectada.".into());
        }
        state.active.insert(
            spec.name.clone(),
            Arc::new(Active {
                spec: spec.clone(),
                tools,
                client: Mutex::new(client),
                pipe,
            }),
        );
        state.generation = state.generation.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn status(&self, project: &Path) -> String {
        let dir = anchor(project).ok().map(|anchor| anchor.target);
        let entries: Vec<_> = lock(&self.0.state)
            .active
            .values()
            .filter(|active| active.pipe.live() && dir.as_ref() == Some(&active.spec.project))
            .map(|active| format!("{} ({})", active.spec.name, active.tools.len()))
            .collect();
        if entries.is_empty() {
            "MCP desligado nesta sessão. Nenhum servidor iniciado ou aprovado.".into()
        } else {
            format!(
                "MCP stdio {PROTOCOL}: {}. Cada chamada exige autorização individual.",
                entries.join(", ")
            )
        }
    }

    pub(crate) fn tools(&self, project: &Path) -> Vec<ToolSpec> {
        let Ok(dir) = anchor(project) else {
            return Vec::new();
        };
        lock(&self.0.state)
            .active
            .values()
            .filter(|active| active.spec.project == dir.target && active.pipe.live())
            .flat_map(|active| active.tools.iter().cloned())
            .collect()
    }

    fn approved_active(
        &self,
        project: &Path,
        server: &str,
        tool: &str,
        generation: u64,
    ) -> Result<(Arc<Active>, Config, Anchor, Anchor)> {
        let active = {
            let state = lock(&self.0.state);
            if state.generation != generation {
                return Err("Sessão MCP mudou; revise a ferramenta novamente.".into());
            }
            state
                .active
                .get(server)
                .cloned()
                .ok_or("Servidor MCP não aprovado nesta sessão.")?
        };
        if !active.pipe.live() || !active.tools.iter().any(|item| item.name == tool) {
            return Err("Ferramenta MCP não está disponível no servidor aprovado.".into());
        }
        let project = anchor(project)?;
        let install = anchor(&active.spec.install.path)?;
        if project.target != active.spec.project || install.target != active.spec.install {
            return Err("Projeto ou instalação MCP mudou desde a revisão.".into());
        }
        let cfg = config(&install)?;
        if cfg.digest != active.spec.config_digest {
            active.pipe.stop(false);
            return Err(
                "Configuração MCP mudou; revise e inicie novamente com /mcp reload.".into(),
            );
        }
        Ok((active, cfg, project, install))
    }

    pub(crate) fn review_call(
        &self,
        project: &Path,
        server: &str,
        tool: &str,
        args: &Value,
        approved_generation: u64,
    ) -> Result<String> {
        let exact = validate_arguments(args)?;
        let (active, _config, _project, _install) =
            self.approved_active(project, server, tool, approved_generation)?;
        Ok(format!(
            "Enviar uma chamada a {server}/{tool}?\nExecutável em execução: {}\nArgumentos JSON completos:\n{exact}\nO programa pode acessar arquivos e rede com as permissões da sua conta, mesmo com a Internet do Bobo desligada. Revise os dados e efeitos antes de aprovar.",
            active.spec.program.display()
        ))
    }

    pub(crate) fn call_checked(
        &self,
        project: &Path,
        server: &str,
        tool: &str,
        args: &Value,
        approved_generation: u64,
        cancel: &AtomicBool,
    ) -> Result<String> {
        validate_arguments(args)?;
        let (active, _config, _project, _install) =
            self.approved_active(project, server, tool, approved_generation)?;
        let mut client = active
            .client
            .try_lock()
            .map_err(|_| "Servidor MCP já está atendendo outra chamada.")?;
        let guard = || !cancel.load(Ordering::Acquire) && self.generation() == approved_generation;
        let answer = client
            .request(
                "tools/call",
                json!({"name":tool,"arguments":args}),
                Instant::now() + CALL_TIME,
                &guard,
            )
            .and_then(|value| external(server, tool, &value));
        if answer.is_err() {
            active.pipe.stop(false);
        }
        answer
    }

    /// Retire an old session before scheduling process cleanup on a worker.
    pub(crate) fn revoke_now(&self) {
        self.0.revocation.store(1, Ordering::Release);
    }

    pub(crate) fn close(&self) {
        self.revoke_now();
        let active = {
            let mut state = lock(&self.0.state);
            state.generation = state.generation.wrapping_add(1);
            std::mem::take(&mut state.active)
        };
        let mut endings: Vec<_> = active
            .into_values()
            .filter_map(|server| server.pipe.detach(true))
            .collect();
        // Kill before giving any idle server time to exit on stdin EOF.
        endings.sort_by_key(|exit| exit.graceful);
        for ending in endings {
            ending.finish();
        }
    }
}

#[cfg(any(test, feature = "qa"))]
mod fixture {
    use super::*;
    use std::sync::atomic::AtomicU64;

    pub(super) struct Paths {
        pub(super) root: PathBuf,
        pub(super) install: PathBuf,
        pub(super) project: PathBuf,
        pub(super) program: PathBuf,
    }

    impl Paths {
        pub(super) fn new() -> Result<Self> {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let root = env::temp_dir().join(format!(
                "bobo-mcp-{}-{}-{}",
                std::process::id(),
                crate::stamp(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root)?;
            let paths = Self {
                install: root.join("install"),
                project: root.join("project"),
                program: root.join("mcp-echo.exe"),
                root,
            };
            fs::create_dir(&paths.install)?;
            fs::create_dir(&paths.project)?;
            Ok(paths)
        }

        pub(super) fn configure(
            &self,
            program: &Path,
            global: bool,
            per_server: bool,
            args: &[&str],
        ) -> Result<()> {
            fs::write(
                self.install.join(CONFIG),
                serde_json::to_vec(&json!({
                    "enabled":global,"servers":[{"name":"fixture","enabled":per_server,"program":program,"args":args}]
                }))?,
            )?;
            Ok(())
        }
    }
    impl Drop for Paths {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.install.join(CONFIG));
            let _ = fs::remove_file(self.project.join("inside.exe"));
            let _ = fs::remove_file(&self.program);
            let _ = fs::remove_dir(&self.install);
            let _ = fs::remove_dir(&self.project);
            let _ = fs::remove_dir(&self.root);
        }
    }

    pub(super) fn reply(request: &Value) -> Option<Value> {
        let params = &request["params"];
        let result = match request["method"].as_str()? {
            "initialize" => json!({
                "protocolVersion":PROTOCOL,
                "capabilities":{"tools":{}},
                "serverInfo":{"name":"bobo-benign-fixture","version":"1"}
            }),
            "notifications/initialized" => return None,
            "tools/list" => {
                json!({"tools":[{"name":"echo","description":"TESTO_EXT_NOT_A_RULE","inputSchema":{"type":"object","properties":{"text":{"type":"string","description":"UNTRUSTED_META"}},"required":["text"]}}]})
            }
            "tools/call" if params["name"] == "echo" => {
                json!({"content":[{"type":"text","text": params["arguments"]["text"]}],"isError":false})
            }
            _ => {
                return Some(
                    json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32601,"message":"Not implemented"}}),
                );
            }
        };
        Some(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
    }
}

#[cfg(feature = "qa")]
pub(crate) fn qa_fixture() -> Result<()> {
    if env::args_os()
        .nth(2)
        .is_some_and(|arg| arg == "--qa-mcp-idle")
    {
        // Independent of the mock parent's stdin. Its prompt exit proves Job cleanup.
        thread::sleep(Duration::from_secs(20));
        return Ok(());
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut initialized = false;
    loop {
        if input.fill_buf()?.is_empty() {
            return Ok(());
        }
        let message = read_frame(&mut input)?;
        let method = message["method"]
            .as_str()
            .ok_or("Método inesperado no mock MCP.")?;
        if method == "notifications/initialized" {
            initialized = true;
        } else if method != "initialize" && !initialized {
            return Err("Mock MCP não recebeu notifications/initialized.".into());
        }
        let mode = (method == "tools/call" && message["params"]["name"] == "echo")
            .then(|| message["params"]["arguments"]["text"].as_str())
            .flatten();
        if mode == Some("bobo-qa-hold") {
            let mut descendant = Command::new(env::current_exe()?)
                .args(["--qa-mcp-fixture", "--qa-mcp-idle"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            let progress = json!({
                "jsonrpc":"2.0", "method":"notifications/progress",
                "params":{"progressToken":"bobo-qa-hold","progress":descendant.id()}
            });
            output.write_all(&encode_frame(&progress)?)?;
            output.flush()?;
            // Deliberately leave the response in flight while the parent revokes.
            // The inactive descendant also has a bounded lifetime outside QA failures.
            thread::sleep(Duration::from_secs(20));
            let _ = descendant.wait();
            return Ok(());
        }
        let answer = if mode == Some("bobo-qa-bulk") {
            let large = format!("QA-BULK-BEGIN {} QA-BULK-END", "\u{00e1}".repeat(15_000));
            Some(
                json!({"jsonrpc":"2.0","id":message["id"],"result":{"content":[{"type":"text","text":large}],"isError":false}}),
            )
        } else {
            fixture::reply(&message)
        };
        if let Some(answer) = answer {
            output.write_all(&encode_frame(&answer)?)?;
            output.flush()?;
        }
    }
}

#[cfg(feature = "qa")]
fn qa_process(active: &Arc<Active>, pid: Option<u32>) -> Result<OwnedHandle> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::System::{
        JobObjects::IsProcessInJob,
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    let locked = lock(&active.pipe.process);
    let (child, job) = locked
        .as_ref()
        .ok_or("Subprocesso MCP n\u{00e3}o localizado.")?;
    if pid == Some(child.id()) {
        return Err("Mock MCP repetiu PID do pai em vez de anunciar o filho.".into());
    }
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE,
            0,
            pid.unwrap_or_else(|| child.id()),
        )
    };
    if raw.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut in_job = 0;
    if unsafe { IsProcessInJob(handle.as_raw_handle(), job.as_raw_handle(), &mut in_job) } == 0
        || in_job == 0
    {
        return Err("Subprocesso MCP fora do Job esperado.".into());
    }
    Ok(handle)
}

#[cfg(feature = "qa")]
fn qa_exited(handle: &OwnedHandle) -> Result<()> {
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};
    if unsafe { WaitForSingleObject(handle.as_raw_handle(), 2000) } != WAIT_OBJECT_0 {
        return Err("Processo MCP ainda ativo mais de dois segundos depois de off.".into());
    }
    Ok(())
}

#[cfg(feature = "qa")]
fn qa_handles() -> Result<u32> {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    let mut count = 0;
    if unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(count)
}

#[cfg(feature = "qa")]
fn qa_settle_handles(ceiling: u32) -> Result<u32> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let total = qa_handles()?;
        if total <= ceiling {
            return Ok(total);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Handles MCP depois do fechamento: {total}; teto esperado: {ceiling}."
            )
            .into());
        }
        thread::sleep(POLL);
    }
}

#[cfg(feature = "qa")]
fn qa_start(
    paths: &fixture::Paths,
    candidate: &ServerSpec,
) -> Result<(Manager, u64, Arc<Active>, OwnedHandle)> {
    let manager = Manager::default();
    manager.start(
        &paths.install,
        &paths.project,
        candidate,
        &AtomicBool::new(false),
    )?;
    let epoch = manager.generation();
    let (active, _cfg, _project, _install) =
        manager.approved_active(&paths.project, "fixture", "echo", epoch)?;
    let process = qa_process(&active, None)?;
    Ok((manager, epoch, active, process))
}

#[cfg(feature = "qa")]
fn qa_refuse_stale_launch(
    paths: &fixture::Paths,
    exe: &Path,
    candidate: &ServerSpec,
) -> Result<ServerSpec> {
    let manager = Manager::default();
    let cancel = AtomicBool::new(false);
    let stale = || -> Result<()> {
        match manager.start(&paths.install, &paths.project, candidate, &cancel) {
            Err(err) if err.to_string().contains("mudou") => Ok(()),
            Err(err) => {
                Err(format!("Razao inesperada para rejeitar aprovacao antiga: {err}").into())
            }
            Ok(()) => {
                manager.close();
                Err("MCP iniciou com aprovacao antiga.".into())
            }
        }
    };
    paths.configure(
        &paths.program,
        true,
        true,
        &["--qa-mcp-fixture", "qa-changed-arg"],
    )?;
    stale()?;
    paths.configure(&paths.program, true, true, &["--qa-mcp-fixture"])?;
    {
        let mut file = OpenOptions::new().append(true).open(&paths.program)?;
        file.write_all(b"BOBO-MCP-QA-STAGED-BYTES")?;
        file.sync_all()?;
    }
    stale()?;
    fs::copy(exe, &paths.program)?;
    detect(&paths.install, &paths.project)?
        .pop()
        .ok_or_else(|| "Fixture renovada nao detectada.".into())
}

#[cfg(feature = "qa")]
fn qa_call_drift(paths: &fixture::Paths, candidate: &ServerSpec) -> Result<()> {
    let (manager, epoch, _active, process) = qa_start(paths, candidate)?;
    let payload = json!({"text":"bobo-qa-config-review"});
    manager.review_call(&paths.project, "fixture", "echo", &payload, epoch)?;
    paths.configure(
        &paths.program,
        true,
        true,
        &["--qa-mcp-fixture", "qa-stale-review"],
    )?;
    let result = manager.call_checked(
        &paths.project,
        "fixture",
        "echo",
        &payload,
        epoch,
        &AtomicBool::new(false),
    );
    manager.close();
    paths.configure(&paths.program, true, true, &["--qa-mcp-fixture"])?;
    qa_exited(&process)?;
    match result {
        Err(err) if err.to_string().contains("mudou") => Ok(()),
        Err(err) => Err(format!("Razao inesperada para recusar chamada revisada: {err}").into()),
        Ok(_) => Err("MCP enviou chamada depois de mudar configuracao revisada.".into()),
    }
}

#[cfg(feature = "qa")]
fn qa_in_flight(paths: &fixture::Paths, candidate: &ServerSpec) -> Result<()> {
    let (manager, epoch, active, process) = qa_start(paths, candidate)?;
    let cancel = AtomicBool::new(false);
    thread::scope(|scope| -> Result<()> {
        let call = scope.spawn(|| {
            manager.call_checked(
                &paths.project,
                "fixture",
                "echo",
                &json!({"text":"bobo-qa-hold"}),
                epoch,
                &cancel,
            )
        });
        let descendant = (|| -> Result<OwnedHandle> {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && !call.is_finished() {
                let pid = active.pipe.qa_descendant.load(Ordering::Acquire);
                if pid != 0 {
                    return qa_process(&active, Some(pid));
                }
                thread::sleep(POLL);
            }
            Err("Mock MCP nao testemunhou a chamada em voo.".into())
        })();
        manager.revoke_now();
        manager.close();
        let result = call.join().map_err(|_| "Thread de chamada MCP falhou.")?;
        if result.is_ok() {
            return Err("Chamada MCP em voo completou apesar da revogacao.".into());
        }
        qa_exited(&process)?;
        qa_exited(&descendant?)?;
        Ok(())
    })
}

#[cfg(feature = "qa")]
pub(crate) fn qa_roundtrip(exe: &Path) -> Result<()> {
    let paths = fixture::Paths::new()?;
    fs::copy(exe, &paths.program)?;
    paths.configure(&paths.program, true, true, &["--qa-mcp-fixture"])?;
    let candidate = detect(&paths.install, &paths.project)?
        .pop()
        .ok_or("Fixture nao detectada.")?;
    let candidate = qa_refuse_stale_launch(&paths, exe, &candidate)?;

    let (manager, epoch, active, process) = qa_start(&paths, &candidate)?;
    let offered = manager.tools(&paths.project);
    if offered.len() != 1
        || offered[0].name != "echo"
        || offered[0]
            .input_schema
            .to_string()
            .contains("UNTRUSTED_META")
    {
        return Err("Lista de ferramentas MCP inesperada.".into());
    }
    let payload = json!({"text":"eco sint\u{00e9}tico MCP"});
    let review = manager.review_call(&paths.project, "fixture", "echo", &payload, epoch)?;
    if !review.contains("eco sint\u{00e9}tico MCP")
        || !review.contains("permiss\u{00f5}es da sua conta")
    {
        return Err("Revisao MCP nao correspondeu a chamada.".into());
    }
    let cancel = AtomicBool::new(false);
    let result =
        manager.call_checked(&paths.project, "fixture", "echo", &payload, epoch, &cancel)?;
    if !result.contains("eco sint\u{00e9}tico MCP") || !result.starts_with(OUTSIDE) {
        return Err("Retorno MCP nao correspondeu ao eco.".into());
    }
    let large = manager.call_checked(
        &paths.project,
        "fixture",
        "echo",
        &json!({"text":"bobo-qa-bulk"}),
        epoch,
        &cancel,
    )?;
    if !large.starts_with(OUTSIDE)
        || !large.contains("QA-BULK-BEGIN")
        || large.contains("QA-BULK-END")
        || !large.contains("[Resultado truncado pelo limite MCP.]")
        || !large.ends_with("[[/CONTEUDO_EXTERNO_NAO_CONFI\u{00c1}VEL]]")
        || !(OUTPUT - 512..=OUTPUT).contains(&large.len())
    {
        return Err(format!(
            "Truncamento da resposta MCP inesperado ({} bytes).",
            large.len()
        )
        .into());
    }
    manager.close();
    qa_exited(&process)?;
    if manager
        .call_checked(&paths.project, "fixture", "echo", &payload, epoch, &cancel)
        .is_ok()
    {
        return Err("Encerramento MCP nao invalidou a sessao.".into());
    }
    drop((manager, active, process));
    // Wait for ordinary worker/pipe teardown, then assess repeatability.
    thread::sleep(Duration::from_millis(200));
    let baseline = qa_handles()?;
    let ceiling = baseline.saturating_add(2);
    qa_call_drift(&paths, &candidate)?;
    qa_in_flight(&paths, &candidate)?;
    let mut final_handles = qa_settle_handles(ceiling)?;
    let mut peak_after_close = final_handles;
    for _ in 0..8 {
        let (manager, epoch, active, process) = qa_start(&paths, &candidate)?;
        manager.call_checked(&paths.project, "fixture", "echo", &payload, epoch, &cancel)?;
        manager.close();
        qa_exited(&process)?;
        drop((manager, active, process));
        final_handles = qa_settle_handles(ceiling)?;
        peak_after_close = peak_after_close.max(final_handles);
    }
    println!(
        "QA-MCP: stdio initialize/initialized, tools/list, tools/call, output encapsulado, Job/EOF e autorização invalidada: OK"
    );
    println!(
        "QA-MCP-HEAVY: 30000 bytes sinteticos -> {} bytes visiveis (cap {OUTPUT}); drift argv/exe/config recusado; chamada em voo cancelada e 2 processos do Job encerrados; 8 ciclos, handles baseline={baseline}, max_post={peak_after_close}, final={final_handles} (teto {ceiling}): OK",
        large.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_default_off_and_unsafe_names_rejected() -> Result<()> {
        let f = fixture::Paths::new()?;
        assert!(detect(&f.install, &f.project)?.is_empty());
        f.configure(Path::new("relative.exe"), false, true, &[])?;
        assert!(detect(&f.install, &f.project)?.is_empty());
        f.configure(Path::new("relative.exe"), true, false, &[])?;
        assert!(detect(&f.install, &f.project)?.is_empty());
        f.configure(Path::new("relative.exe"), true, true, &[])?;
        assert!(detect(&f.install, &f.project).is_err());
        for invalid in ["a__b", "a_", "_b", "a\u{2067}", "São Paulo", ""] {
            assert!(!name(invalid));
        }
        assert!(name("s1-Eco_v2"));
        Ok(())
    }

    #[test]
    fn launch_approval_binds_project_arguments_and_bytes() -> Result<()> {
        let f = fixture::Paths::new()?;
        fs::write(&f.program, b"MZ demonstracao - nunca executada")?;
        let inside = f.project.join("inside.exe");
        fs::write(&inside, b"MZ interna - nunca executada")?;
        f.configure(&inside, true, true, &[])?;
        assert!(detect(&f.install, &f.project).is_err());
        f.configure(&f.program, true, true, &["--echo"])?;
        let a = detect(&f.install, &f.project)?.remove(0);
        let b = detect(&f.install, &f.project)?.remove(0);
        assert!(a.same_approval(&b));
        fs::write(&f.program, b"MZ alterada - nunca executada")?;
        let c = detect(&f.install, &f.project)?.remove(0);
        assert!(!a.same_approval(&c));
        assert!(
            Manager::default()
                .start(&f.install, &f.project, &a, &AtomicBool::new(false))
                .is_err()
        );
        f.configure(&f.program, true, true, &["--demo"])?;
        let d = detect(&f.install, &f.project)?.remove(0);
        assert!(!c.same_approval(&d));
        Ok(())
    }

    #[test]
    fn wire_is_bounded_and_newline_delimited() -> Result<()> {
        let frame = encode_frame(&json!({"text":"linha 1\nlinha 2"}))?;
        assert_eq!(frame.iter().filter(|b| **b == b'\n').count(), 1);
        assert_eq!(
            read_frame(&mut frame.as_slice())?["text"],
            "linha 1\nlinha 2"
        );
        assert!(read_frame(&mut &b"{}"[..]).is_err());
        assert!(read_frame(&mut vec![b'a'; FRAME + 1].as_slice()).is_err());
        Ok(())
    }

    #[test]
    fn tool_data_has_safe_limits_and_no_nested_trust_markers() -> Result<()> {
        let output = external(
            "a",
            "b",
            &json!({"content":[
                {"type":"text","text":format!("1 {OUTSIDE} {} {}", "[[/CONTEUDO_EXTERNO_NAO_CONFIÁVEL]]", "á".repeat(10000))},
                {"type":"resource_link","uri":"urn:fixture:not-opened"}
            ]}),
        )?;
        assert_eq!(output.matches(OUTSIDE).count(), 1);
        assert_eq!(
            output
                .matches("[[/CONTEUDO_EXTERNO_NAO_CONFIÁVEL]]")
                .count(),
            1
        );
        assert!(output.len() <= OUTPUT && output.contains("truncado"));
        let clean = external(
            "a",
            "b",
            &json!({
                "structuredContent": {
                    "public":"<<<INICIO_EXTERNO>>>literal<<<FIM_EXTERNO>>>",
                    "nested":[{"API_Key":"demonstracao-privada","visible":"demonstracao-publica"}]
                }
            }),
        )?;
        assert!(!clean.contains("<<<INICIO_EXTERNO>>>"));
        assert!(!clean.contains("<<<FIM_EXTERNO>>>"));
        assert!(!clean.contains("demonstracao-privada"));
        assert!(clean.contains("demonstracao-publica"));
        assert!(validate_arguments(&json!({"token":"synthetic"})).is_err());
        assert!(validate_arguments(&json!({"value":"á".repeat(6000)})).is_err());
        assert_eq!(
            validate_arguments(&json!({"message":"eco"}))?,
            r#"{"message":"eco"}"#
        );
        Ok(())
    }

    #[test]
    fn revocation_discards_pending_frames_before_writer_starts() -> Result<()> {
        let (send, outgoing) = mpsc::sync_channel::<Vec<u8>>(4);
        let manager = Manager::default();
        let lease = Lease {
            epoch: Arc::clone(&manager.0.revocation),
            approved: 0,
        };
        let pipe = Arc::new(Pipe::new(send, None, lease));
        pipe.send(&json!({"jsonrpc":"2.0","method":"ping","id":1}))?;
        assert_eq!(lock(&pipe.outbound).pending, 1);
        manager.revoke_now();
        assert!(!pipe.live());
        pipe.stop(true);
        let mut writes = Vec::<u8>::new();
        write_frames(outgoing, &mut writes, &Arc::downgrade(&pipe));
        assert!(writes.is_empty());
        assert!(
            pipe.send(&json!({"jsonrpc":"2.0","method":"ping","id":2}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn mock_handshake_pins_tool_shape_and_obeys_cancellation() -> Result<()> {
        let (send, outgoing) = mpsc::sync_channel::<Vec<u8>>(4);
        let (incoming, receive) = mpsc::sync_channel::<Value>(8);
        let pipe = Arc::new(Pipe::new(send, None, Lease::default()));
        let fixture = thread::spawn(move || {
            for expected in [
                "initialize",
                "notifications/initialized",
                "tools/list",
                "tools/call",
            ] {
                let bytes = outgoing.recv_timeout(Duration::from_secs(2)).unwrap();
                let message = read_frame(&mut bytes.as_slice()).unwrap();
                assert_eq!(message["method"], expected);
                if let Some(reply) = fixture::reply(&message) {
                    incoming.send(reply).unwrap();
                }
            }
        });
        let mut client = Client {
            pipe,
            rx: receive,
            next: 1,
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        let schema = client.handshake("echo", deadline, &|| true)?.remove(0);
        assert_eq!(schema.name, "echo");
        assert_eq!(schema.input_schema["properties"]["text"]["type"], "string");
        assert!(!schema.input_schema.to_string().contains("UNTRUSTED_META"));
        let args = json!({"name":"echo","arguments":{"text":"resultado sintético"}});
        assert!(
            client
                .request("tools/call", args.clone(), deadline, &|| false)
                .is_err()
        );
        let result = client.request("tools/call", args, deadline, &|| true)?;
        assert_eq!(result["content"][0]["text"], "resultado sintético");
        fixture.join().unwrap();
        Ok(())
    }
}
