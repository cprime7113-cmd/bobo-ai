//! Explicitly reviewed, bounded Windows PowerShell jobs. A Job Object controls
//! lifetime; it does not isolate filesystem, credentials, networking, or other
//! capabilities of the user's process. Never exposed under a web-only grant.
use std::{
    collections::BTreeMap,
    fmt, fs,
    io::{self, Read},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
};

const SHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
const OUT_LIMIT: usize = 4 * 1024;
const MAX_RUNNING: usize = 2;
const MAX_RETAINED: usize = 20;
const TICK: Duration = Duration::from_millis(24);
const STOP_WAIT: Duration = Duration::from_secs(2);
const MAX_COMMAND: usize = 16 * 1024;

#[derive(Debug)]
pub(crate) enum ExecutorError {
    PolicyDenied,
    ApprovalDenied,
    Cancelled,
    Invalid(&'static str),
    NotFound,
    Capacity,
    Io(io::Error),
}

pub(crate) type ExecutorResult<T> = Result<T, ExecutorError>;

impl fmt::Display for ExecutorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PolicyDenied => f.write_str("A política deste turno não permite comandos."),
            Self::ApprovalDenied => f.write_str("Comando não aprovado."),
            Self::Cancelled => f.write_str("Comando cancelado."),
            Self::Invalid(message) => f.write_str(message),
            Self::NotFound => f.write_str("Job não encontrado neste turno."),
            Self::Capacity => f.write_str("Limite de jobs ativos; aguarde ou encerre um job."),
            Self::Io(error) => write!(f, "Falha local do executor: {error}"),
        }
    }
}

impl std::error::Error for ExecutorError {}
impl From<io::Error> for ExecutorError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Access {
    pub agent: bool,
    pub plan: bool,
    pub research_only: bool,
}
impl Access {
    fn require(self) -> ExecutorResult<()> {
        if self.agent && !self.plan && !self.research_only {
            Ok(())
        } else {
            Err(ExecutorError::PolicyDenied)
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum CommandKind {
    Quick,
    Build,
    Verify,
}
impl CommandKind {
    fn bounds(self) -> (u64, u64) {
        match self {
            Self::Quick => (45, 120),
            Self::Build => (180, 900),
            Self::Verify => (120, 900),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Quick => "rápida",
            Self::Build => "compilação",
            Self::Verify => "verificação",
        }
    }
}

pub(crate) struct CommandSpec {
    command: String,
    kind: CommandKind,
    timeout: Duration,
}
impl CommandSpec {
    pub(crate) fn new(
        command: &str,
        kind: CommandKind,
        timeout_seconds: Option<u64>,
    ) -> ExecutorResult<Self> {
        if command.trim().is_empty()
            || command.len() > MAX_COMMAND
            || command.chars().any(|c| (c.is_control() && !matches!(c, '\r'|'\n'|'\t'))
                || matches!(c, '\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{2069}'|'\u{feff}'))
        {
            return Err(ExecutorError::Invalid("Comando vazio, grande demais ou contém caracteres de controle não permitidos."));
        }
        let (default, max) = kind.bounds();
        let secs = timeout_seconds.unwrap_or(default);
        if !(1..=max).contains(&secs) {
            return Err(ExecutorError::Invalid(
                "Tempo limite fora da faixa deste tipo de comando.",
            ));
        }
        Ok(Self {
            command: command.into(),
            kind,
            timeout: Duration::from_secs(secs),
        })
    }
    fn review(&self, cwd: &Path) -> String {
        // Keep this exact command on the end; the executor never downloads or
        // rewrites it and never reuses a different action's grant.
        format!(
            "PowerShell — acesso ao computador e à rede; Job Object não é sandbox\nPasta inicial: {}\nOperação: {}; máximo: {} s\nExecutável: {SHELL}\nArgumentos fixos: -NoProfile -NonInteractive -Command\n\n{}",
            cwd.display(),
            self.kind.label(),
            self.timeout.as_secs(),
            self.command
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommandStatus {
    Running,
    Exited,
    TimedOut,
    Cancelled,
    Failed,
}
impl CommandStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CommandReport {
    pub id: u64,
    pub command: String,
    pub status: CommandStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub diagnostic: Option<String>,
}
impl CommandReport {
    pub(crate) fn json(&self) -> Value {
        json!({
            "id":self.id, "command":self.command, "status":self.status.as_str(),
            "exit_code":self.exit_code, "duration_ms":self.duration_ms,
            "stdout":self.stdout, "stderr":self.stderr, "truncated":self.truncated, "diagnostic":self.diagnostic
        })
    }
}

#[derive(Default)]
struct Output {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    truncated: bool,
}
type Outcome = (CommandStatus, Option<i32>, u64, Option<String>);

struct Shared {
    job: Mutex<Option<OwnedHandle>>,
    output: Mutex<Output>,
    result: Mutex<Option<Outcome>>,
    stop: AtomicBool,
    stop_io: AtomicBool,
}
impl Shared {
    fn close_job(&self) {
        drop(self.job.lock().unwrap_or_else(|e| e.into_inner()).take());
    }
}

struct JobCloseOnUnwind<'a>(&'a Shared);
impl Drop for JobCloseOnUnwind<'_> {
    fn drop(&mut self) {
        self.0.close_job();
    }
}

struct Slot {
    command: String,
    started: Instant,
    turn_cancel: Arc<AtomicBool>,
    shared: Arc<Shared>,
    worker: JoinHandle<()>,
}

#[derive(Default)]
pub(crate) struct Manager {
    next: u64,
    slots: BTreeMap<u64, Slot>,
}

impl Manager {
    pub(crate) fn start(
        &mut self,
        folder: &Path,
        spec: &CommandSpec,
        access: Access,
        turn_cancel: Arc<AtomicBool>,
        approve: impl FnOnce(&str) -> ExecutorResult<()>,
        revalidate: impl FnOnce() -> ExecutorResult<()>,
    ) -> ExecutorResult<u64> {
        access.require()?;
        check_stop(&turn_cancel)?;
        self.clear_finished();
        if self.slots.len() >= MAX_RETAINED
            || self
                .slots
                .values()
                .filter(|s| !s.worker.is_finished())
                .count()
                >= MAX_RUNNING
        {
            return Err(ExecutorError::Capacity);
        }
        let folder = AnchoredRoot::open(folder)?;
        let shell = fs::canonicalize(SHELL)?;
        let shell_guard = open_system_shell(&shell)?;
        let review = spec.review(&folder.path);
        approve(&review)?;
        check_stop(&turn_cancel)?;
        access.require()?;
        folder.recheck()?;

        let id = self.next.checked_add(1).ok_or(ExecutorError::Capacity)?;
        let started = Instant::now();
        let mut command = Command::new(shell);
        command
            .current_dir(&folder.path)
            .args(["-NoProfile", "-NonInteractive", "-Command", &spec.command])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut denial = None;
        let spawned = crate::windows::spawn_job_checked(&mut command, || {
            let check = (|| {
                check_stop(&turn_cancel)?;
                access.require()?;
                folder.recheck()?;
                revalidate()?;
                check_stop(&turn_cancel)
            })();
            if let Err(error) = check {
                denial = Some(error);
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Revisão revogada antes da partida.",
                ));
            }
            Ok(())
        });
        if let Some(error) = denial {
            return Err(error);
        }
        let (child, job) = spawned?;
        let shared = Arc::new(Shared {
            job: Mutex::new(Some(job)),
            output: Mutex::new(Output::default()),
            result: Mutex::new(None),
            stop: AtomicBool::new(false),
            stop_io: AtomicBool::new(false),
        });
        let had = Arc::clone(&shared);
        let cancelled = Arc::clone(&turn_cancel);
        let timeout = spec.timeout;
        let worker = match thread::Builder::new()
            .name("gume-job".into())
            .spawn(move || {
                let _guards = (folder, shell_guard, JobCloseOnUnwind(&had));
                drive(child, &had, &cancelled, started, timeout);
            }) {
            Ok(worker) => worker,
            Err(error) => {
                shared.close_job();
                return Err(error.into());
            }
        };
        self.next = id;
        self.slots.insert(
            id,
            Slot {
                command: spec.command.clone(),
                started,
                turn_cancel,
                shared,
                worker,
            },
        );
        Ok(id)
    }

    fn clear_finished(&mut self) {
        while self.slots.len() >= MAX_RETAINED {
            let old = self
                .slots
                .iter()
                .find(|(_, s)| s.worker.is_finished())
                .map(|(id, _)| *id);
            let Some(id) = old else { break };
            if let Some(slot) = self.slots.remove(&id) {
                let _ = slot.worker.join();
            }
        }
    }

    pub(crate) fn poll(&self, id: u64) -> ExecutorResult<CommandReport> {
        let slot = self.slots.get(&id).ok_or(ExecutorError::NotFound)?;
        let state = slot
            .shared
            .result
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let running = state.is_none() && !slot.worker.is_finished();
        let (status, exit_code, duration_ms, diagnostic) = match state {
            Some(state) => state,
            None if running => (CommandStatus::Running, None, elapsed(slot.started), None),
            None => (
                CommandStatus::Failed,
                None,
                elapsed(slot.started),
                Some("Monitor de processo interrompido.".into()),
            ),
        };
        if !running {
            slot.shared.close_job();
        }
        let out = slot.shared.output.lock().unwrap_or_else(|e| e.into_inner());
        Ok(CommandReport {
            id,
            command: slot.command.clone(),
            status,
            exit_code,
            duration_ms,
            stdout: decode(&out.stdout),
            stderr: decode(&out.stderr),
            truncated: out.truncated,
            diagnostic,
        })
    }

    pub(crate) fn stop(&self, id: u64) -> ExecutorResult<()> {
        let slot = self.slots.get(&id).ok_or(ExecutorError::NotFound)?;
        slot.shared.stop.store(true, Ordering::Release);
        slot.shared.close_job();
        Ok(())
    }

    pub(crate) fn wait(&self, id: u64) -> ExecutorResult<CommandReport> {
        loop {
            let report = self.poll(id)?;
            if report.status != CommandStatus::Running {
                return Ok(report);
            }
            let slot = &self.slots[&id];
            if slot.turn_cancel.load(Ordering::Acquire) {
                self.stop(id)?;
            }
            thread::sleep(TICK);
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        // Signal all before any waits; never kill anything other than our jobs.
        for slot in self.slots.values() {
            slot.shared.stop.store(true, Ordering::Release);
            slot.shared.close_job();
        }
    }
}

fn check_stop(cancel: &AtomicBool) -> ExecutorResult<()> {
    if cancel.load(Ordering::Acquire) {
        Err(ExecutorError::Cancelled)
    } else {
        Ok(())
    }
}

fn elapsed(started: Instant) -> u64 {
    started.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
}

fn decode(bytes: &[u8]) -> String {
    // Bound both the source bytes and the decoded UTF-8 representation.
    // Never put terminal escapes or bidi overrides in the activity panel.
    let mut out = String::new();
    for c in String::from_utf8_lossy(bytes).chars() {
        if c.is_control() && !matches!(c, '\r' | '\n' | '\t')
            || matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{2069}'|'\u{feff}')
        {
            continue;
        }
        if out.len() + c.len_utf8() > OUT_LIMIT {
            break;
        }
        out.push(c);
    }
    out
}

fn reader(
    pipe: impl Read + Send + 'static,
    shared: Arc<Shared>,
    is_stderr: bool,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("gume-job-pipe".into())
        .spawn(move || {
            let mut pipe = pipe;
            let mut buffer = [0u8; 8192];
            while !shared.stop_io.load(Ordering::Acquire) {
                let count = match pipe.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == io::ErrorKind::BrokenPipe => break,
                    Err(_) => {
                        shared
                            .output
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .truncated = true;
                        break;
                    }
                };
                let mut output = shared.output.lock().unwrap_or_else(|e| e.into_inner());
                let stream = if is_stderr {
                    &mut output.stderr
                } else {
                    &mut output.stdout
                };
                let keep = count.min(OUT_LIMIT.saturating_sub(stream.len()));
                stream.extend_from_slice(&buffer[..keep]);
                output.truncated |= keep < count;
            }
        })
}

fn drive(
    mut child: Child,
    shared: &Arc<Shared>,
    turn_cancel: &AtomicBool,
    started: Instant,
    timeout: Duration,
) {
    let workers = [
        child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("stdout ausente"))
            .and_then(|p| reader(p, shared.clone(), false)),
        child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("stderr ausente"))
            .and_then(|p| reader(p, shared.clone(), true)),
    ];
    let (mut status, mut code, mut diagnostic) = if workers.iter().any(Result::is_err) {
        (
            CommandStatus::Failed,
            None,
            Some("Não foi possível capturar todos os fluxos de saída.".into()),
        )
    } else {
        loop {
            if shared.stop.load(Ordering::Acquire) || turn_cancel.load(Ordering::Acquire) {
                break (CommandStatus::Cancelled, None, None);
            }
            if started.elapsed() >= timeout {
                break (CommandStatus::TimedOut, None, None);
            }
            match child.try_wait() {
                Ok(Some(exit)) => {
                    let reason = if shared.stop.load(Ordering::Acquire)
                        || turn_cancel.load(Ordering::Acquire)
                    {
                        CommandStatus::Cancelled
                    } else {
                        CommandStatus::Exited
                    };
                    break (reason, exit.code(), None);
                }
                Err(error) => {
                    break (
                        CommandStatus::Failed,
                        None,
                        Some(format!("Falha ao consultar o processo: {error}")),
                    );
                }
                Ok(None) => thread::sleep(TICK),
            }
        }
    };
    let duration = elapsed(started);
    shared.close_job(); // terminate descendants before waiting on inherited pipes
    let drain = Instant::now();
    while drain.elapsed() < STOP_WAIT
        && (code.is_none()
            || workers
                .iter()
                .filter_map(|r| r.as_ref().ok())
                .any(|r| !r.is_finished()))
    {
        if code.is_none() {
            match child.try_wait() {
                Ok(Some(exit)) => code = exit.code(),
                Err(_) => break,
                Ok(None) => {}
            }
        }
        thread::sleep(Duration::from_millis(8));
    }
    shared.stop_io.store(true, Ordering::Release);
    for worker in workers.into_iter().flatten() {
        if !worker.is_finished() {
            crate::windows::cancel_synchronous_io(&worker);
            shared
                .output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .truncated = true;
            if status == CommandStatus::Exited {
                status = CommandStatus::Failed;
                diagnostic = Some("Captura da saída não encerrou no prazo.".into());
            }
            continue;
        }
        if worker.join().is_err() {
            shared
                .output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .truncated = true;
        }
    }
    if code.is_none() && diagnostic.is_none() {
        diagnostic = Some("Não houve código de saída observável no prazo de encerramento.".into());
    }
    *shared.result.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((status, code, duration, diagnostic));
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    volume: u32,
    file_index: u64,
}

fn identity(file: &fs::File, directory: bool) -> io::Result<Identity> {
    checked_identity(file, directory, true)
}

fn checked_identity(file: &fs::File, directory: bool, single_link: bool) -> io::Result<Identity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (!directory && single_link && info.nNumberOfLinks != 1)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Arquivo ou pasta de projeto não regular.",
        ));
    }
    Ok(Identity {
        volume: info.dwVolumeSerialNumber,
        file_index: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
    })
}

fn open_system_shell(path: &Path) -> io::Result<fs::File> {
    // Windows services this exact System32 binary through WinSxS hardlinks.
    // Do not relax the single-link rule for any workspace input.
    if path != Path::new(r"\\?\C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "O caminho do PowerShell do sistema mudou.",
        ));
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    checked_identity(&file, false, false)?;
    Ok(file)
}

pub(crate) fn open_dir(path: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    identity(&file, true)?;
    Ok(file)
}

pub(crate) fn open_regular(path: &Path, read_only_lease: bool) -> io::Result<fs::File> {
    let state = fs::OpenOptions::new()
        .read(true)
        .share_mode(if read_only_lease {
            FILE_SHARE_READ
        } else {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    identity(&state, false)?;
    Ok(state)
}

pub(crate) struct AnchoredRoot {
    original: PathBuf,
    path: PathBuf,
    guards: Vec<fs::File>,
    id: Identity,
}
impl AnchoredRoot {
    pub(crate) fn open(original: &Path) -> ExecutorResult<Self> {
        if !original.is_absolute() {
            return Err(ExecutorError::Invalid(
                "Selecione uma pasta local do projeto.",
            ));
        }
        fn local_drive(path: &Path) -> ExecutorResult<()> {
            let drive = match path.components().next() {
                Some(Component::Prefix(prefix)) => match prefix.kind() {
                    Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
                    _ => {
                        return Err(ExecutorError::Invalid(
                            "Pasta de comando não pode usar caminho remoto.",
                        ));
                    }
                },
                _ => {
                    return Err(ExecutorError::Invalid(
                        "Selecione uma pasta local do projeto.",
                    ));
                }
            };
            let volume = [u16::from(drive), ':' as u16, 92, 0];
            // DRIVE_REMOVABLE (2), DRIVE_FIXED (3), DRIVE_RAMDISK (6).
            let kind =
                unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(volume.as_ptr()) };
            if !matches!(kind, 2 | 3 | 6)
                || !path.components().any(|c| matches!(c, Component::Normal(_)))
            {
                return Err(ExecutorError::Invalid(
                    "A pasta do projeto deve estar em unidade local, abaixo da raiz.",
                ));
            }
            Ok(())
        }
        local_drive(original)?;
        let mut guards = Vec::new();
        for ancestor in original.ancestors().collect::<Vec<_>>().into_iter().rev() {
            guards.push(open_dir(ancestor)?);
        }
        let path = original.canonicalize()?;
        local_drive(&path)?;
        let id = identity(
            guards
                .last()
                .ok_or(ExecutorError::Invalid("Raiz do projeto sem identidade."))?,
            true,
        )?;
        let result = Self {
            original: original.to_path_buf(),
            path,
            guards,
            id,
        };
        result.recheck()?;
        Ok(result)
    }

    pub(crate) fn scope(&self) -> (&Path, u32, u64) {
        (&self.path, self.id.volume, self.id.file_index)
    }

    pub(crate) fn recheck(&self) -> ExecutorResult<()> {
        let opened = open_dir(&self.original)?;
        if self.original.canonicalize()? != self.path
            || identity(&opened, true)? != self.id
            || identity(
                self.guards
                    .last()
                    .ok_or(ExecutorError::Invalid("Raiz do projeto sem identidade."))?,
                true,
            )? != self.id
        {
            return Err(ExecutorError::Invalid(
                "A identidade da pasta mudou durante a revisão.",
            ));
        }
        Ok(())
    }
}

const MAX_WALK: usize = 6000;
const MAX_TRACKED: usize = 384;
const MAX_FILE: u64 = 2 * 1024 * 1024;
const MAX_TOTAL: u64 = 64 * 1024 * 1024;
const MAX_DEPTH: usize = 14;
const MAX_SCAN: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Eq, PartialEq)]
struct Fingerprint {
    id: Identity,
    len: u64,
    hash: [u8; 32],
}

struct Inventory {
    entries: BTreeMap<String, Fingerprint>,
    visited: usize,
    bytes: u64,
    omitted: usize,
    began: Instant,
}

impl Inventory {
    fn build(root: &AnchoredRoot, cancel: &AtomicBool) -> ExecutorResult<Self> {
        let mut out = Self {
            entries: BTreeMap::new(),
            visited: 0,
            bytes: 0,
            omitted: 0,
            began: Instant::now(),
        };
        out.walk(&root.path, &root.path, 0, cancel)?;
        root.recheck()?;
        Ok(out)
    }

    fn limit(&self) -> bool {
        self.visited >= MAX_WALK || self.bytes >= MAX_TOTAL || self.began.elapsed() >= MAX_SCAN
    }

    fn walk(
        &mut self,
        root: &Path,
        dir: &Path,
        depth: usize,
        cancel: &AtomicBool,
    ) -> ExecutorResult<()> {
        check_stop(cancel)?;
        if depth > MAX_DEPTH || self.limit() {
            self.omitted += 1;
            return Ok(());
        }
        let Ok(_pin) = open_dir(dir) else {
            self.omitted += 1;
            return Ok(());
        };
        let Ok(list) = fs::read_dir(dir) else {
            self.omitted += 1;
            return Ok(());
        };
        for entry in list {
            check_stop(cancel)?;
            if self.limit() {
                self.omitted += 1;
                break;
            }
            self.visited += 1;
            let Ok(entry) = entry else {
                self.omitted += 1;
                continue;
            };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if crate::chat::sensitive(&path) || ignored(&name) {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                self.omitted += 1;
                continue;
            };
            if kind.is_symlink() {
                self.omitted += 1;
                continue;
            }
            if kind.is_dir() {
                self.walk(root, &path, depth + 1, cancel)?;
                continue;
            }
            if !kind.is_file() {
                self.omitted += 1;
                continue;
            }
            let Some(relative) = report_path(root, &path) else {
                self.omitted += 1;
                continue;
            };
            let candidate = validation_file(&relative);
            let rust = relative.to_ascii_lowercase().ends_with(".rs");
            if !candidate && !rust {
                continue;
            }
            if self.entries.len() >= MAX_TRACKED {
                self.omitted += 1;
                continue;
            }
            let max = MAX_FILE.min(MAX_TOTAL.saturating_sub(self.bytes));
            let Ok(mut file) = open_regular(&path, true) else {
                self.omitted += 1;
                continue;
            };
            let (fingerprint, inline_test) = match fingerprint(&mut file, max, cancel) {
                Ok(pair) => pair,
                Err(ExecutorError::Cancelled) => return Err(ExecutorError::Cancelled),
                Err(_) => {
                    self.omitted += 1;
                    continue;
                }
            };
            self.bytes += fingerprint.len;
            if candidate || inline_test {
                self.entries.insert(relative, fingerprint);
            }
        }
        Ok(())
    }
}

fn ignored(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".svn"
            | ".hg"
            | "target"
            | "node_modules"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".next"
            | "dist"
            | "coverage"
    )
}

fn report_path(root: &Path, path: &Path) -> Option<String> {
    let mut key = String::new();
    for component in path.strip_prefix(root).ok()?.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        let name = name.to_str()?;
        if name.chars().any(|c| {
            c.is_control() || matches!(c,':'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{2069}')
        }) {
            return None;
        }
        if !key.is_empty() {
            key.push('/');
        }
        key.push_str(name);
        if key.len() > 512 {
            return None;
        }
    }
    (!key.is_empty()).then_some(key)
}

fn validation_file(relative: &str) -> bool {
    let rel = relative.to_ascii_lowercase();
    let parts: Vec<_> = rel.split('/').collect();
    let file = parts.last().copied().unwrap_or_default();
    parts
        .iter()
        .take(parts.len().saturating_sub(1))
        .any(|part| {
            matches!(
                *part,
                "test"
                    | "tests"
                    | "__tests__"
                    | "__snapshots__"
                    | "spec"
                    | "specs"
                    | "e2e"
                    | "fixtures"
                    | "scripts"
                    | "tools"
                    | "workflows"
                    | ".cargo"
                    | "mocks"
            )
        })
        || matches!(
            file,
            "cargo.toml"
                | "cargo.lock"
                | "build.rs"
                | "package.json"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "pyproject.toml"
                | "pytest.ini"
                | "tox.ini"
                | "noxfile.py"
                | "requirements.txt"
                | "setup.cfg"
                | "setup.py"
                | "conftest.py"
                | ".coveragerc"
                | "go.mod"
                | "go.sum"
                | "pom.xml"
                | "gradle.properties"
                | "cmakelists.txt"
                | "makefile"
                | "justfile"
                | "rakefile"
                | "dockerfile"
                | "deno.json"
                | "bun.lock"
                | "bun.lockb"
                | "tsconfig.json"
                | "rust-toolchain"
                | "rust-toolchain.toml"
                | "global.json"
                | "directory.build.props"
                | "directory.build.targets"
        )
        || [
            ".ps1",
            ".psm1",
            ".cmd",
            ".bat",
            ".sh",
            ".snap",
            ".csproj",
            ".sln",
            ".gradle",
            ".gradle.kts",
            ".bats",
        ]
        .iter()
        .any(|s| file.ends_with(s))
        || [
            ".test.",
            ".spec.",
            "_test.",
            "_tests.",
            "coverage",
            "verifier",
            "verify.",
            "test_config",
            "playwright.config",
            "vitest.config",
            "jest.config",
            "cypress.config",
        ]
        .iter()
        .any(|s| file.contains(s))
        || file.starts_with("test_")
}

fn fingerprint(
    file: &mut fs::File,
    max: u64,
    cancel: &AtomicBool,
) -> ExecutorResult<(Fingerprint, bool)> {
    let meta = file.metadata()?;
    if max == 0 || meta.len() > max {
        return Err(ExecutorError::Invalid(
            "Insumo de verificação acima do limite.",
        ));
    }
    let mut count = 0;
    let mut buffer = [0u8; 8192];
    let mut sha = Sha256::new();
    let mut tail = Vec::with_capacity(32);
    let mut inline_test = false;
    let contains_markers = |raw: &[u8]| {
        [
            b"cfg(test".as_slice(),
            b"#[test",
            b"::test]",
            b"::test(",
            b"mod tests",
            b"#[rstest",
        ]
        .iter()
        .any(|marker| raw.windows(marker.len()).any(|window| window == *marker))
    };
    loop {
        check_stop(cancel)?;
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > max {
            return Err(ExecutorError::Invalid(
                "Insumo de verificação acima do limite.",
            ));
        }
        sha.update(&buffer[..n]);
        if !inline_test {
            inline_test = contains_markers(&buffer[..n]);
            if !inline_test && !tail.is_empty() {
                tail.extend_from_slice(&buffer[..n.min(32)]);
                inline_test = contains_markers(&tail);
            }
            tail.clear();
            tail.extend_from_slice(&buffer[n.saturating_sub(32)..n]);
        }
    }
    check_stop(cancel)?;
    if count != meta.len() {
        return Err(ExecutorError::Invalid(
            "Insumo de verificação mudou durante a leitura.",
        ));
    }
    Ok((
        Fingerprint {
            id: identity(file, false)?,
            len: count,
            hash: sha.finalize().into(),
        },
        inline_test,
    ))
}

/// Bounded fingerprint of common test/configuration inputs. No content or
/// credentials are retained. It is not a hermetic dependency graph of an
/// arbitrary PowerShell command.
pub(crate) struct VerifierSnapshot {
    root: PathBuf,
    identity: Identity,
    command: [u8; 32],
    inventory: Inventory,
}

#[derive(Clone, Debug)]
pub(crate) struct VerifierCheck {
    pub complete: bool,
    pub tracked: usize,
    pub changed: Vec<String>,
    pub omitted: usize,
}
impl VerifierCheck {
    pub(crate) fn trusted(&self) -> bool {
        self.complete && self.changed.is_empty()
    }
    pub(crate) fn json(&self) -> Value {
        json!({"complete":self.complete,"tracked":self.tracked,"changed":self.changed,"omitted":self.omitted,
            "trusted":self.trusted(),"scope":"insumos locais comuns de verificação, não dependências arbitrárias"})
    }
}

pub(crate) struct VerifierLease {
    _anchors: AnchoredRoot,
    _inputs: Vec<fs::File>,
    _directories: BTreeMap<PathBuf, fs::File>,
}

impl VerifierSnapshot {
    pub(crate) fn capture(
        root: &Path,
        exact_command: &str,
        cancel: &AtomicBool,
    ) -> ExecutorResult<Self> {
        check_stop(cancel)?;
        let root = AnchoredRoot::open(root)?;
        let inventory = Inventory::build(&root, cancel)?;
        Ok(Self {
            root: root.path.clone(),
            identity: root.id,
            command: Sha256::digest(exact_command.as_bytes()).into(),
            inventory,
        })
    }

    fn root(&self, root: &Path) -> ExecutorResult<AnchoredRoot> {
        let current = AnchoredRoot::open(root)?;
        if current.id != self.identity || current.path != self.root {
            return Err(ExecutorError::Invalid(
                "O comando de verificação está ligado a outra pasta de projeto.",
            ));
        }
        Ok(current)
    }

    pub(crate) fn compare(
        &self,
        root: &Path,
        exact_command: &str,
        cancel: &AtomicBool,
    ) -> ExecutorResult<VerifierCheck> {
        check_stop(cancel)?;
        let root = self.root(root)?;
        let now = Inventory::build(&root, cancel)?;
        let command_hash: [u8; 32] = Sha256::digest(exact_command.as_bytes()).into();
        let mut changed = Vec::new();
        if command_hash != self.command {
            changed.push("Comando de verificação".into());
        }
        for (path, expected) in &self.inventory.entries {
            if now.entries.get(path) != Some(expected) {
                changed.push(path.clone());
            }
        }
        for path in now.entries.keys() {
            if !self.inventory.entries.contains_key(path) {
                changed.push(path.clone());
            }
        }
        let clipped = changed.len().saturating_sub(32);
        changed.truncate(32);
        let omitted = self
            .inventory
            .omitted
            .saturating_add(now.omitted)
            .saturating_add(clipped);
        Ok(VerifierCheck {
            complete: omitted == 0,
            tracked: now.entries.len(),
            changed,
            omitted,
        })
    }

    /// Optional local read lease for tracked, unchanged inputs only. Use on a
    /// synchronous verification and then still compare again to catch additions.
    /// Does not run or freeze an arbitrary shell or its external dependencies.
    pub(crate) fn freeze(
        &self,
        root: &Path,
        exact_command: &str,
        cancel: &AtomicBool,
    ) -> ExecutorResult<VerifierLease> {
        if !self.compare(root, exact_command, cancel)?.trusted() {
            return Err(ExecutorError::Invalid(
                "Insumos de verificação alterados ou inventário parcial; não foram congelados.",
            ));
        }
        let root = self.root(root)?;
        let began = Instant::now();
        let mut dirs = BTreeMap::new();
        let mut inputs = Vec::new();
        for (relative, expected) in &self.inventory.entries {
            check_stop(cancel)?;
            if began.elapsed() >= MAX_SCAN {
                return Err(ExecutorError::Invalid(
                    "Congelamento dos insumos excedeu o prazo.",
                ));
            }
            let path = root.path.join(Path::new(relative));
            let mut parents = path
                .ancestors()
                .skip(1)
                .take_while(|p| *p != root.path)
                .collect::<Vec<_>>();
            for parent in parents.drain(..).rev() {
                if !dirs.contains_key(parent) {
                    dirs.insert(parent.to_owned(), open_dir(parent)?);
                }
            }
            let mut file = open_regular(&path, true)?;
            if fingerprint(&mut file, MAX_FILE, cancel)?.0 != *expected {
                return Err(ExecutorError::Invalid(
                    "Insumo de verificação mudou durante o congelamento.",
                ));
            }
            inputs.push(file);
        }
        root.recheck()?;
        check_stop(cancel)?;
        Ok(VerifierLease {
            _anchors: root,
            _inputs: inputs,
            _directories: dirs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    static NEXT: AtomicU64 = AtomicU64::new(1);
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "gume-executor-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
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

    const YES: Access = Access {
        agent: true,
        plan: false,
        research_only: false,
    };

    #[test]
    fn access_and_timing_are_fail_closed_before_approval() {
        let root = Temp::new();
        let mut jobs = Manager::default();
        let spec = CommandSpec::new("Write-Output 'fixture'", CommandKind::Quick, Some(3)).unwrap();
        for access in [
            Access {
                agent: false,
                ..YES
            },
            Access { plan: true, ..YES },
            Access {
                research_only: true,
                ..YES
            },
        ] {
            assert!(matches!(
                jobs.start(
                    &root.0,
                    &spec,
                    access,
                    Arc::default(),
                    |_| panic!("approver forbidden"),
                    || panic!("spawn forbidden")
                ),
                Err(ExecutorError::PolicyDenied)
            ));
        }
        assert!(CommandSpec::new("Write-Output 'fixture'", CommandKind::Quick, Some(0)).is_err());
        assert!(CommandSpec::new("Write-Output 'fixture'", CommandKind::Quick, Some(121)).is_err());
        assert!(CommandSpec::new("Write-Output 'fixture'", CommandKind::Build, Some(900)).is_ok());
        assert!(CommandSpec::new(" ", CommandKind::Verify, None).is_err());
        assert!(CommandSpec::new("line\u{202e}", CommandKind::Verify, None).is_err());
    }

    #[test]
    fn approval_and_pre_resume_revocation_are_distinct() {
        let root = Temp::new();
        let mut jobs = Manager::default();
        let fixture = "Set-Content -LiteralPath marker.txt -Value allowed";
        let spec = CommandSpec::new(fixture, CommandKind::Quick, Some(4)).unwrap();
        assert!(matches!(
            jobs.start(
                &root.0,
                &spec,
                YES,
                Arc::default(),
                |review| {
                    assert!(review.ends_with(fixture));
                    assert!(review.contains("não é sandbox"));
                    Err(ExecutorError::ApprovalDenied)
                },
                || Ok(())
            ),
            Err(ExecutorError::ApprovalDenied)
        ));
        assert!(matches!(
            jobs.start(
                &root.0,
                &spec,
                YES,
                Arc::default(),
                |_| Ok(()),
                || Err(ExecutorError::PolicyDenied)
            ),
            Err(ExecutorError::PolicyDenied)
        ));
        let cancelled = Arc::new(AtomicBool::new(false));
        assert!(matches!(
            jobs.start(
                &root.0,
                &spec,
                YES,
                cancelled.clone(),
                |_| {
                    cancelled.store(true, Ordering::Release);
                    Ok(())
                },
                || Ok(())
            ),
            Err(ExecutorError::Cancelled)
        ));
        assert!(!root.0.join("marker.txt").exists());
    }

    #[test]
    fn reports_nonzero_and_drains_bounded_streams() {
        let root = Temp::new();
        let mut jobs = Manager::default();
        let spec=CommandSpec::new("[Console]::Out.WriteLine('sa1da'); [Console]::Out.WriteLine('x'*24000); [Console]::Error.WriteLine('erro-fx'); exit 7",
            CommandKind::Build,Some(10)).unwrap();
        let id = jobs
            .start(&root.0, &spec, YES, Arc::default(), |_| Ok(()), || Ok(()))
            .unwrap();
        let result = jobs.wait(id).unwrap();
        assert_eq!(result.status, CommandStatus::Exited);
        assert_eq!(result.exit_code, Some(7));
        assert!(result.stdout.starts_with("sa1da"));
        assert!(result.stderr.contains("erro-fx"));
        assert!(result.truncated);
        assert!(result.stdout.len() <= OUT_LIMIT && result.stderr.len() <= OUT_LIMIT);
        assert_eq!(result.json()["exit_code"], 7);
        assert!(matches!(jobs.poll(23), Err(ExecutorError::NotFound)));
    }

    #[test]
    fn timeout_and_stop_preserve_status_and_close_owned_descendants() {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::Threading::{OpenProcess, WaitForSingleObject},
        };
        let root = Temp::new();
        let mut jobs = Manager::default();
        let waiting =
            CommandSpec::new("Start-Sleep -Seconds 20", CommandKind::Quick, Some(1)).unwrap();
        let id = jobs
            .start(
                &root.0,
                &waiting,
                YES,
                Arc::default(),
                |_| Ok(()),
                || Ok(()),
            )
            .unwrap();
        let timed = jobs.wait(id).unwrap();
        assert_eq!(timed.status, CommandStatus::TimedOut);
        assert!(timed.duration_ms >= 1_000 && timed.duration_ms < 5_000);
        assert!(timed.exit_code.is_some());

        let script = format!(
            "$p = Start-Process -FilePath '{}' -ArgumentList @('-NoProfile','-NonInteractive','-Command','Start-Sleep -Seconds 30') -PassThru; [Console]::Out.WriteLine($p.Id); Start-Sleep -Seconds 25",
            SHELL
        );
        let spec = CommandSpec::new(&script, CommandKind::Quick, Some(25)).unwrap();
        let id = jobs
            .start(&root.0, &spec, YES, Arc::default(), |_| Ok(()), || Ok(()))
            .unwrap();
        let start = Instant::now();
        let pid = loop {
            let current = jobs.poll(id).unwrap();
            assert_eq!(current.status, CommandStatus::Running, "{:?}", current);
            if let Ok(pid) = current.stdout.trim().parse::<u32>() {
                break pid;
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "Pendente sem filho: {:?}",
                current
            );
            thread::sleep(TICK);
        };
        // Acquire a synchronization-only handle while the fixture child is alive.
        let handle = unsafe { OpenProcess(0x00100000, 0, pid) }; // SYNCHRONIZE
        assert!(!handle.is_null());
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        jobs.stop(id).unwrap();
        assert_eq!(jobs.wait(id).unwrap().status, CommandStatus::Cancelled);
        assert_eq!(
            unsafe { WaitForSingleObject(handle.as_raw_handle(), 2000) },
            WAIT_OBJECT_0
        );
    }

    #[test]
    fn verifier_protects_baseline_but_does_not_freeze_implementation_or_read_secrets() {
        let root = Temp::new();
        fs::create_dir(root.0.join("src")).unwrap();
        fs::create_dir(root.0.join("tests")).unwrap();
        fs::write(root.0.join("Cargo.toml"), "[package]").unwrap();
        let test = root.0.join("tests/sanity.txt");
        fs::write(&test, "verify original").unwrap();
        let code = root.0.join("src/code.rs");
        fs::write(&code, "fn get()->u32{1}").unwrap();
        fs::write(root.0.join(".env"), "SYNTHETIC_NOT_A_SECRET=1").unwrap();
        let command = "cargo test --offline --locked";
        let cancel = AtomicBool::new(false);
        let base = VerifierSnapshot::capture(&root.0, command, &cancel).unwrap();
        assert_eq!(base.inventory.entries.len(), 2);
        fs::write(&code, "fn get()->u32{2}").unwrap();
        assert!(base.compare(&root.0, command, &cancel).unwrap().trusted());
        let lease = base.freeze(&root.0, command, &cancel).unwrap();
        assert!(
            fs::write(&test, "verify changed!").is_err(),
            "fixture verifier must be read-only under lease"
        );
        assert!(
            fs::write(&code, "fn get()->u32{3}").is_ok(),
            "implementation is outside this lease"
        );
        drop(lease);
        fs::write(&test, "verify changed!").unwrap();
        let check = base
            .compare(&root.0, "cargo test --offline", &cancel)
            .unwrap();
        assert!(check.complete);
        assert!(!check.trusted());
        assert!(check.changed.iter().any(|p| p == "tests/sanity.txt"));
        assert_eq!(check.json()["trusted"], false);
        assert!(base.freeze(&root.0, command, &cancel).is_err());
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            base.compare(&root.0, command, &cancel),
            Err(ExecutorError::Cancelled)
        ));
    }
}
