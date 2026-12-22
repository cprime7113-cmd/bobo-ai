use crate::{Event, Result, Tx};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
pub const URL: &str = "http://127.0.0.1:8090";
pub const HIDDEN: u32 = 0x08000000;

const PROFILE_FILE: &str = "perfil.json";
const MAX_PROFILE_BYTES: u64 = 64 * 1024;
const MAX_MODELS_BYTES: u64 = 128 * 1024;
const DEFAULT_CONTEXT: usize = 32_768;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum EngineKind {
    #[default]
    Basalt,
    LlamaCpp,
    Ollama,
    LmStudio,
    Custom,
}

impl EngineKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Basalt => "Basalt (Gerenciado)",
            Self::LlamaCpp => "llama.cpp server",
            Self::Ollama => "Ollama",
            Self::LmStudio => "LM Studio",
            Self::Custom => "OpenAI local personalizado",
        }
    }

    pub(crate) fn index(self) -> i32 {
        match self {
            Self::Basalt => 0,
            Self::LlamaCpp => 1,
            Self::Ollama => 2,
            Self::LmStudio => 3,
            Self::Custom => 4,
        }
    }

    pub(crate) fn from_index(index: i32) -> Self {
        match index {
            1 => Self::LlamaCpp,
            2 => Self::Ollama,
            3 => Self::LmStudio,
            4 => Self::Custom,
            _ => Self::Basalt,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Basalt => "basalt",
            Self::LlamaCpp => "llama_cpp",
            Self::Ollama => "ollama",
            Self::LmStudio => "lm_studio",
            Self::Custom => "custom_local",
        }
    }

    fn parse(id: &str) -> Option<Self> {
        (0..=4).map(Self::from_index).find(|kind| kind.id() == id)
    }

    pub(crate) fn default_endpoint(self) -> &'static str {
        match self {
            Self::Basalt => "http://127.0.0.1:8090/v1",
            Self::LlamaCpp => "http://127.0.0.1:8080/v1",
            Self::Ollama => "http://127.0.0.1:11434/v1",
            Self::LmStudio => "http://127.0.0.1:1234/v1",
            Self::Custom => "",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EngineProfile {
    kind: EngineKind,
    port: u16,
    endpoint: String,
    model: String,
    max_context: usize,
    basalt_root: Option<PathBuf>,
}

impl Default for EngineProfile {
    fn default() -> Self {
        Self {
            kind: EngineKind::Basalt,
            port: 8090,
            endpoint: EngineKind::Basalt.default_endpoint().into(),
            model: "unbound".into(),
            max_context: DEFAULT_CONTEXT,
            basalt_root: None,
        }
    }
}

fn local_endpoint(raw: &str) -> Option<u16> {
    if raw.len() > 100
        || raw
            .bytes()
            .any(|b| !b.is_ascii_graphic() || b"@%\\?#".contains(&b))
    {
        return None;
    }
    let raw = raw.strip_prefix("http://")?;
    let (authority, path) = raw.split_once('/').unwrap_or((raw, ""));
    if !matches!(path, "" | "v1" | "v1/") {
        return None;
    }
    let (host, port) = authority.split_once(':')?;
    if !matches!(host, "127.0.0.1" | "localhost")
        || port.is_empty()
        || port.len() > 5
        || !port.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    port.parse::<u16>().ok().filter(|&p| p > 0)
}

// An OpenAI-compatible service on loopback can still forward inference.
// Reject explicit Cloud identifiers, without treating every other name as proof of locality.
fn cloud_model(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    const MARKED_NAMESPACES: [&str; 7] = [
        "cloud/",
        "cloud:",
        "ollama-cloud/",
        "ollama-cloud:",
        "ollama-cloud-",
        "ollama.com/cloud/",
        "registry.ollama.ai/cloud/",
    ];
    if MARKED_NAMESPACES
        .iter()
        .any(|prefix| id.starts_with(prefix))
    {
        return true;
    }
    let leaf = id.rsplit('/').next().unwrap_or(&id);
    let (name, tag) = leaf.split_once(':').unwrap_or((leaf, ""));
    name.ends_with("-cloud")
        || tag == "cloud"
        || tag.ends_with("-cloud")
        || tag.starts_with("cloud-")
}

fn acceptable_model(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('/')
        && !matches!(s.as_bytes(), [letter, b':', b'/', ..] if letter.is_ascii_alphabetic())
        && !s.contains("://")
        && s.bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"._/-:+@".contains(&ch))
        && !crate::web_rank::sanitize_query(s).redacted
}

fn file_profile(path: &Path) -> Result<Option<Vec<u8>>> {
    use crate::windows::regular;
    let file = match regular(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_PROFILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PROFILE_BYTES {
        return Err("Perfil do Gume acima do limite de leitura.".into());
    }
    Ok(Some(bytes))
}

fn profile_object(bytes: Option<&[u8]>) -> Result<Value> {
    let Some(bytes) = bytes else {
        return Ok(json!({}));
    };
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| "Perfil do Gume invalido; corrija o JSON sem iniciar outro motor.")?;
    if !value.is_object() {
        return Err("Perfil do Gume precisa ser um objeto JSON.".into());
    }
    Ok(value)
}

fn managed_directory(root: &Path) -> Result<PathBuf> {
    let canonical = crate::chat::safe(root, ".")?;
    if !local_volume(&canonical) {
        return Err("Escolha uma pasta local que contenha a instalacao Basalt.".into());
    }
    for file in ["bin/basalt.exe", "unbound-basalt-1.4/basalt_IQ4_NL.json"] {
        crate::windows::regular(&crate::chat::safe(&canonical, file)?)?;
    }
    let panel = crate::chat::safe(&canonical, "painel")?;
    if !panel.is_dir() {
        return Err("A pasta selecionada nao contem o painel Basalt.".into());
    }
    Ok(canonical)
}

fn verify_managed_file(file: &fs::File) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if info.nNumberOfLinks != 1
        || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
    {
        return Err("A instalacao Basalt requer arquivos regulares sem vinculos.".into());
    }
    Ok(())
}

fn pin_managed_file(path: &Path) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    verify_managed_file(&file)?;
    Ok(file)
}

fn pin_managed_installation(root: &Path) -> Result<(PathBuf, Vec<fs::File>)> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let root = managed_directory(root)?;
    let mut leases = Vec::new();
    for part in [".", "bin", "unbound-basalt-1.4", "painel"] {
        let path = crate::chat::safe(&root, part)?;
        let dir = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let attrs = dir.metadata()?.file_attributes();
        if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 || attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("Pasta da instalacao Basalt invalida.".into());
        }
        leases.push(dir);
    }
    for name in ["bin/basalt.exe", "unbound-basalt-1.4/basalt_IQ4_NL.json"] {
        leases.push(pin_managed_file(&crate::chat::safe(&root, name)?)?);
    }
    Ok((root, leases))
}

fn managed_log(root: &Path) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let path = crate::chat::safe(root, "painel/basalt.log")?;
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    verify_managed_file(&file)?;
    Ok(file)
}

fn local_volume(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let volume = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // DRIVE_REMOVABLE or DRIVE_FIXED; reject UNC, network disks and aliases.
    matches!(
        unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(volume.as_ptr()) },
        2 | 3
    )
}

// Existing portable profiles and the cross-version Windows lock share this namespace.
pub(crate) const LEGACY_PROFILE: &str = "BoboAI";

fn portable_profile(data: &Path) -> Result<PathBuf> {
    let current = crate::chat::safe(data, "Gume")?;
    if current.try_exists()? {
        return Ok(current);
    }
    let legacy = crate::chat::safe(data, LEGACY_PROFILE)?;
    if legacy.try_exists()? { Ok(legacy) } else { Ok(current) }
}

#[test]
fn portable_profile_preserves_existing_data() {
    let base = std::env::temp_dir().join(format!("gume-profile-test-{}", crate::stamp()));
    fs::create_dir(&base).unwrap();
    let root = base.canonicalize().unwrap();
    let current = root.join("Gume");
    let legacy = root.join(LEGACY_PROFILE);
    assert_eq!(portable_profile(&root).unwrap(), current);
    fs::create_dir(&legacy).unwrap();
    assert_eq!(portable_profile(&root).unwrap(), legacy);
    fs::create_dir(&current).unwrap();
    assert_eq!(portable_profile(&root).unwrap(), current);
    fs::remove_dir(&legacy).unwrap();
    fs::remove_dir(&current).unwrap();
    fs::remove_dir(&root).unwrap();
}

pub(crate) fn app_root(exe: &Path) -> Result<PathBuf> {
    if let Ok(root) = installation(exe) {
        return Ok(root);
    }
    let data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or("LocalAppData indisponivel para a instalacao portatil.")?;
    let data = crate::chat::safe(&data, ".")?;
    if !local_volume(&data) {
        return Err("Os dados portateis do Gume precisam ficar em volume local.".into());
    }
    let root = portable_profile(&data)?;
    match fs::create_dir(&root) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err.into()),
    }
    let root = crate::chat::safe(&root, ".")?;
    if !root.is_dir() {
        return Err("A pasta de dados portateis do Gume esta indisponivel.".into());
    }
    Ok(root)
}

impl EngineProfile {
    pub(crate) fn new(
        kind: EngineKind,
        endpoint: Option<&str>,
        model: Option<&str>,
        max_context: Option<usize>,
    ) -> Result<Self> {
        if kind == EngineKind::Basalt {
            return Ok(Self::default());
        }
        let endpoint = endpoint
            .filter(|s| !s.is_empty())
            .unwrap_or(kind.default_endpoint());
        let port = local_endpoint(endpoint).ok_or(
            "Use http://127.0.0.1:porta/v1 ou http://localhost:porta/v1, sem credenciais, consulta ou fragmento.",
        )?;
        let model = model.unwrap_or_default();
        if cloud_model(model) {
            return Err("Modelos identificados como Cloud nao sao permitidos.".into());
        }
        if !model.is_empty() && !acceptable_model(model) {
            return Err("Identificador de modelo invalido. Escolha um modelo anunciado pelo servidor local.".into());
        }
        let max_context = max_context.unwrap_or(DEFAULT_CONTEXT);
        if !(1024..=262_144).contains(&max_context) {
            return Err("Contexto do motor local fora do intervalo de 1024 a 262144.".into());
        }
        Ok(Self {
            kind,
            port,
            endpoint: format!("http://127.0.0.1:{port}/v1"),
            model: model.to_owned(),
            max_context,
            basalt_root: None,
        })
    }

    pub(crate) fn load(root: &Path) -> Result<Self> {
        let path = crate::chat::safe(root, PROFILE_FILE)?;
        let bytes = file_profile(&path)?;
        let profile = profile_object(bytes.as_deref())?;
        let Some(engine) = profile.get("engine").filter(|v| !v.is_null()) else {
            return Ok(Self::default());
        };
        let kind = engine["kind"]
            .as_str()
            .and_then(EngineKind::parse)
            .ok_or("Tipo de motor local invalido no perfil.")?;
        let get_text = |key: &str| -> Result<Option<&str>> {
            match engine.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(value) => value
                    .as_str()
                    .map(Some)
                    .ok_or("Campo invalido no perfil do motor.".into()),
            }
        };
        let context = match engine.get("max_context") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("Contexto invalido no perfil do motor.")?,
            ),
        };
        let profile = Self::new(kind, get_text("endpoint")?, get_text("model")?, context)?;
        if let Some(path) = get_text("basalt_root")? {
            profile.with_basalt_root(Path::new(path))
        } else {
            Ok(profile)
        }
    }

    pub(crate) fn save(&self, root: &Path) -> Result<()> {
        if !self.is_basalt() && cloud_model(self.model()) {
            return Err("Modelos identificados como Cloud nao podem ser salvos.".into());
        }
        let path = crate::chat::safe(root, PROFILE_FILE)?;
        let before = file_profile(&path)?;
        let mut profile = profile_object(before.as_deref())?;
        let mut engine = json!({"kind": self.kind.id()});
        if self.is_basalt() {
            if let Some(root) = &self.basalt_root {
                engine["basalt_root"] = json!(managed_directory(root)?);
            }
        } else {
            engine["endpoint"] = json!(self.endpoint);
            engine["model"] = json!(self.model);
            engine["max_context"] = json!(self.max_context);
        }
        // Only fields produced by this profile are persisted. API keys, tokens
        // and arbitrary URL suffixes are not supported.
        profile["engine"] = engine;
        let after = serde_json::to_vec_pretty(&profile)?;
        if after.len() as u64 > MAX_PROFILE_BYTES {
            return Err("Perfil do Gume acima do limite de gravacao.".into());
        }
        atomic_checked(&path, &after, || {
            if crate::chat::safe(root, PROFILE_FILE)? != path || file_profile(&path)? != before {
                return Err("O perfil mudou durante a revisao; reabra as configuracoes.".into());
            }
            Ok(())
        })
    }

    pub(crate) fn with_basalt_root(mut self, path: &Path) -> Result<Self> {
        if !self.is_basalt() {
            return Err("Somente o Basalt Gerenciado aceita uma pasta de instalacao.".into());
        }
        self.basalt_root = Some(managed_directory(path)?);
        Ok(self)
    }

    pub(crate) fn basalt_root(&self) -> Option<&Path> {
        self.basalt_root.as_deref()
    }

    pub(crate) fn managed_root<'a>(&'a self, root: &'a Path) -> &'a Path {
        self.basalt_root().unwrap_or(root)
    }

    pub(crate) fn kind(&self) -> EngineKind {
        self.kind
    }

    pub(crate) fn is_basalt(&self) -> bool {
        self.kind == EngineKind::Basalt
    }

    pub(crate) fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub(crate) fn model(&self) -> &str {
        &self.model
    }

    pub(crate) fn configured_context(&self) -> usize {
        self.max_context
    }

    pub(crate) fn context(&self, root: &Path) -> Result<usize> {
        if !self.is_basalt() {
            return Ok(self.configured_context());
        }
        let cfg = read(&config(self.managed_root(root)))?;
        Ok(cfg["models"][0]["max-context"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(DEFAULT_CONTEXT))
    }

    pub(crate) fn http_target(&self) -> (std::net::SocketAddr, String, String) {
        let direct = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, self.port));
        (
            direct,
            format!("127.0.0.1:{}", self.port),
            "/v1/chat/completions".into(),
        )
    }

    #[cfg(feature = "qa")]
    pub(crate) fn vision_fixture(port: u16) -> Self {
        Self {
            port,
            model: "gume-vision-qa".into(),
            endpoint: format!("http://127.0.0.1:{port}/v1"),
            ..Default::default()
        }
    }
    pub(crate) fn health(&self) -> Result<Value> {
        #[cfg(feature = "qa")]
        if self.is_basalt() && self.port != 8090 && self.model == "gume-vision-qa" {
            let resp = api(4)
                .get(&format!("http://127.0.0.1:{}/health", self.port))
                .call()?;
            let status: Value = resp.into_json()?;
            if status["service"] != "basalt" || status["model"] != self.model {
                return Err("Instância de visão QA não confere.".into());
            }
            return Ok(status);
        }
        if self.is_basalt() {
            return health().ok_or_else(|| "Basalt offline.".into());
        }
        let models = self.models()?;
        Ok(json!({
            "service": "openai-compatible",
            "model": self.model(),
            "has_models": !models.is_empty(),
            "loaded": models.iter().any(|id| id == self.model()),
            "status": "ok"
        }))
    }

    pub(crate) fn models(&self) -> Result<Vec<String>> {
        if self.is_basalt() {
            return Ok(vec![self.model().to_owned()]);
        }
        // A canonical numeric loopback host avoids DNS; do not use a proxy
        // from the environment or follow redirects from the local service.
        let agent = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout_connect(Duration::from_secs(2))
            .timeout(Duration::from_secs(4))
            .build();
        let response = match agent.get(&format!("{}/models", self.endpoint())).call() {
            Ok(response) if response.status() == 200 => response,
            Ok(response) | Err(ureq::Error::Status(_, response)) => {
                return Err(format!(
                    "Motor local: /v1/models retornou HTTP {} (redirecionamentos nao permitidos).",
                    response.status()
                )
                .into());
            }
            Err(_) => return Err("Nao foi possivel consultar /v1/models no motor local.".into()),
        };
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(MAX_MODELS_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Nao foi possivel ler a lista local de modelos.")?;
        if bytes.len() as u64 > MAX_MODELS_BYTES {
            return Err("Lista local de modelos acima do limite.".into());
        }
        let data: Value = serde_json::from_slice(&bytes)
            .map_err(|_| "O motor local retornou uma lista de modelos invalida.")?;
        let list = data["data"]
            .as_array()
            .ok_or("O motor local nao retornou data[] em /v1/models.")?;
        let mut ids = Vec::new();
        for model in list.iter().take(512) {
            if let Some(id) = model["id"]
                .as_str()
                .filter(|id| acceptable_model(id) && !cloud_model(id))
                && !ids.iter().any(|known| known == id)
            {
                ids.push(id.to_owned());
                if ids.len() == 64 {
                    break;
                }
            }
        }
        Ok(ids)
    }
}

pub fn api(seconds: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .timeout_connect(Duration::from_secs(2))
        .timeout(Duration::from_secs(seconds))
        .build()
}
pub fn response(r: std::result::Result<ureq::Response, ureq::Error>) -> Result<ureq::Response> {
    match r {
        Ok(v) if (200..300).contains(&v.status()) => Ok(v),
        Ok(v) => Err(format!("Resposta HTTP inesperada do Basalt ({})", v.status()).into()),
        Err(ureq::Error::Status(_, v)) => Err(v.into_string()?.into()),
        Err(e) => Err(e.into()),
    }
}
pub fn health() -> Option<Value> {
    let r = api(4).get(&format!("{URL}/health")).call();
    let v: Value = match r {
        Ok(r) if r.status() == 200 => r.into_json().ok()?,
        Err(ureq::Error::Status(503, r)) => r.into_json().ok()?,
        _ => return None,
    };
    (v["service"] == "basalt" && (v["model"] == "unbound" || v["status"] == "starting"))
        .then_some(v)
}
pub fn label(v: &Value) -> String {
    if v.is_null() {
        "Offline".into()
    } else if v["service"] == "openai-compatible" {
        if v["loaded"] == true {
            "Conectado".into()
        } else if v["has_models"] == true {
            if v["model"] == "" {
                "Escolha o modelo".into()
            } else {
                "ID não listado".into()
            }
        } else {
            "Sem modelos".into()
        }
    } else if v["loading"] == true || v["status"] == "starting" {
        v["percent"]
            .as_i64()
            .map(|p| format!("Carregando · {p}%"))
            .unwrap_or("Carregando".into())
    } else if v["loaded"] == true {
        "Ativo".into()
    } else {
        "Em espera".into()
    }
}
pub fn free() -> Result<()> {
    if health().is_none() {
        return Err("Basalt offline".into());
    }
    unload(120)
}
fn unload(seconds: u64) -> Result<()> {
    response(
        api(seconds)
            .post(&format!("{URL}/v1/unload"))
            .send_json(json!({"model":"unbound"})),
    )?;
    Ok(())
}
pub fn installation(exe: &Path) -> Result<PathBuf> {
    // Only trust the installation containing this executable, never the process cwd.
    let dir = exe.parent().ok_or("Executável sem diretório")?;
    [dir.parent(), Some(dir)]
        .into_iter()
        .flatten()
        .find(|root| managed_directory(root).is_ok())
        .map(Path::to_owned)
        .ok_or_else(|| {
            "Instalação incompleta. Verifique painel, bin e unbound-basalt-1.4 junto ao aplicativo."
                .into()
        })
}
pub fn home(root: &Path) -> PathBuf {
    root.join("unbound-basalt-1.4")
}
pub fn config(root: &Path) -> PathBuf {
    home(root).join("basalt_IQ4_NL.json")
}
pub fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_str(
        fs::read_to_string(path)?.trim_start_matches('\u{feff}'),
    )?)
}
pub fn patch(cfg: &mut Value, ctx: u64, kv: &str, min: u64, lazy: bool) -> Result<()> {
    if ![8192, 16384, 32768, 65536, 98304, 131072].contains(&ctx)
        || !["nvfp4", "int8"].contains(&kv)
        || min > 100000
    {
        return Err("Revise o contexto, o cache e os minutos.".into());
    }
    // A malformed local config must never panic the server worker.
    if !cfg["server"].is_null() && !cfg["server"].is_object() {
        return Err("Seção server inválida na configuração do Basalt.".into());
    }
    let m = cfg
        .get_mut("models")
        .and_then(|models| models.get_mut(0))
        .and_then(Value::as_object_mut)
        .ok_or("Modelo ausente")?;
    m.insert("max-context".into(), json!(ctx));
    m.insert("kv".into(), json!(kv));
    if min == 0 {
        m.remove("idle-unload");
    } else {
        m.insert("idle-unload".into(), json!(min * 60));
    }
    cfg["server"]["lazy"] = json!(lazy);
    Ok(())
}
pub fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    atomic_checked(path, data, || Ok(()))
}
pub fn atomic_checked(path: &Path, data: &[u8], check: impl FnOnce() -> Result<()>) -> Result<()> {
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), crate::stamp()));
    let mut out = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)?;
    let result = (|| -> Result<()> {
        out.write_all(data)?;
        out.sync_all()?;
        drop(out);
        check()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
/// A candidate config belongs to only this save attempt. On refusal, timeout
/// or failed rename it must not linger or overwrite someone else's next.json.
struct Candidate(PathBuf);
impl Candidate {
    fn create(path: &Path, data: &[u8]) -> Result<Self> {
        let name = path.with_extension(format!(
            "{}.{}.next.json",
            std::process::id(),
            crate::stamp()
        ));
        let mut file = fs::File::create_new(&name)?;
        let candidate = Self(name);
        file.write_all(data)?;
        file.sync_all()?;
        Ok(candidate)
    }
}
impl Drop for Candidate {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn config_bytes(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    crate::windows::regular(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}
fn commit_config(path: &Path, expected: &[u8], data: &[u8]) -> Result<()> {
    atomic_checked(path, data, || {
        if config_bytes(path)? != expected {
            return Err("Configuração alterada em outro programa. Reabra as configurações.".into());
        }
        Ok(())
    })
}
pub struct Server {
    pub root: PathBuf,
    pub child: Option<Child>,
    job: Option<std::os::windows::io::OwnedHandle>,
}
impl Server {
    fn change_root(&mut self, root: &Path) -> Result<()> {
        let canonical = managed_directory(root)?;
        if self.root.canonicalize().ok().as_ref() != Some(&canonical) {
            self.shutdown()?;
            self.root = canonical;
        }
        Ok(())
    }
    fn command_at(root: &Path) -> Command {
        let mut c = Command::new(root.join("bin").join("basalt.exe"));
        c.current_dir(home(root))
            .creation_flags(HIDDEN)
            .stdin(Stdio::null());
        c
    }
    pub fn start(&mut self) -> Result<()> {
        self.start_server(true)
    }
    fn start_server(&mut self, reuse: bool) -> Result<()> {
        if health().is_some() {
            return if reuse {
                Ok(())
            } else {
                Err("Outro servidor já ocupa a porta 8090.".into())
            };
        }
        if let Some(c) = self.child.as_mut()
            && c.try_wait()?.is_none()
        {
            return Err("Servidor ainda está iniciando.".into());
        }
        let (root, leases) = pin_managed_installation(&self.root)?;
        let log = managed_log(&root)?;
        let (child, job) = crate::windows::spawn_job(
            Self::command_at(&root)
                .args(["serve", "--config", "basalt_IQ4_NL.json"])
                .stdout(log.try_clone()?)
                .stderr(log),
        )?;
        self.root = root;
        drop(leases);
        self.job = Some(job);
        self.child = Some(child);
        // Each health poll can take seconds. A poll count is not a time bound.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(120) {
            thread::sleep(Duration::from_millis(500));
            if self.child.as_mut().unwrap().try_wait()?.is_some() {
                self.child = None;
                self.job.take();
                return Err("Falha ao iniciar. Veja Logs do Basalt.".into());
            }
            if health().is_some_and(|v| v["status"] == "ok") {
                return Ok(());
            }
        }
        self.close_owned_job()?;
        Err("O Basalt não respondeu a tempo. A inicialização foi cancelada.".into())
    }
    fn close_owned_job(&mut self) -> Result<()> {
        let job = self.job.take().ok_or("Processo sem grupo próprio.")?;
        drop(job);
        if let Some(child) = self.child.as_mut() {
            child.wait()?;
        }
        self.child = None;
        Ok(())
    }
    fn shutdown(&mut self) -> Result<()> {
        match self.stop(true) {
            Err(_) if self.job.is_some() => self.close_owned_job(),
            result => result,
        }
    }
    pub fn stop(&mut self, exit: bool) -> Result<()> {
        if self
            .child
            .as_mut()
            .is_some_and(|c| c.try_wait().ok().flatten().is_some())
        {
            self.child = None;
            self.job.take();
        }
        let Some(c) = self.child.as_mut() else {
            return if exit || health().is_none() {
                Ok(())
            } else {
                Err("Servidor externo. Encerre-o no aplicativo que o iniciou.".into())
            };
        };
        if health().is_some_and(|v| v["loaded"] == true || v["loading"] == true) {
            if exit {
                let _ = unload(5);
            } else {
                unload(120)?;
            }
        }
        if c.try_wait()?.is_none() {
            #[cfg(test)]
            let helper = {
                self.root.join("painel/gume.exe")
            };
            #[cfg(not(test))]
            let helper = std::env::current_exe()?;
            let s = Command::new(helper)
                .args(["--signal", &c.id().to_string()])
                .creation_flags(HIDDEN)
                .status()?;
            if !s.success() {
                return Err(
                    format!("Não foi possível encerrar a sessão com segurança ({s}).").into(),
                );
            }
            for _ in 0..300 {
                if c.try_wait()?.is_some() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            if c.try_wait()?.is_none() {
                return Err("Aguarde o encerramento do Basalt.".into());
            }
        }
        self.child = None;
        self.job.take();
        Ok(())
    }
    fn validate_config(&self, candidate: &Path) -> Result<()> {
        let (root, _leases) = pin_managed_installation(&self.root)?;
        let name = candidate
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Nome de configuracao Basalt invalido.")?;
        let guarded = crate::chat::safe(&root, &format!("unbound-basalt-1.4/{name}"))?;
        if candidate.canonicalize()? != guarded {
            return Err("Apenas a configuracao da instalacao Basalt pode ser validada.".into());
        }
        let _candidate = pin_managed_file(&guarded)?;
        let (mut child, job) = crate::windows::spawn_job(
            Self::command_at(&root)
                .args(["config", "check"])
                .arg(&guarded)
                .stdout(Stdio::null())
                .stderr(Stdio::piped()),
        )?;
        let mut stream = child
            .stderr
            .take()
            .ok_or("Saída do verificador indisponível.")?;
        let errors = thread::spawn(move || {
            let mut bytes = Vec::new();
            stream.by_ref().take(16384).read_to_end(&mut bytes)?;
            std::io::copy(&mut stream, &mut std::io::sink())?;
            Ok::<_, std::io::Error>(bytes)
        });
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if start.elapsed() >= Duration::from_secs(30) {
                break None;
            }
            thread::sleep(Duration::from_millis(50));
        };
        drop(job);
        child.wait()?;
        let message = errors
            .join()
            .map_err(|_| "Erro ao ler a saída do verificador.")??;
        if !status
            .ok_or("Tempo excedido ao validar a configuração.")?
            .success()
        {
            return Err(format!(
                "Configuração recusada. {}",
                String::from_utf8_lossy(&message)
            )
            .into());
        }
        Ok(())
    }
    pub fn save(&mut self, values: (u64, String, u64, bool)) -> Result<()> {
        let path = crate::chat::safe(&self.root, "unbound-basalt-1.4/basalt_IQ4_NL.json")?;
        let original = config_bytes(&path)?;
        let mut cfg: Value = serde_json::from_slice(
            original
                .strip_prefix(&[0xef, 0xbb, 0xbf])
                .unwrap_or(&original),
        )?;
        let (ctx, kv, min, lazy) = values;
        patch(&mut cfg, ctx, &kv, min, lazy)?;
        let bytes = serde_json::to_vec_pretty(&cfg)?;
        let candidate = Candidate::create(&path, &bytes)?;
        self.validate_config(&candidate.0)?;
        if config_bytes(&candidate.0)? != bytes || config_bytes(&path)? != original {
            return Err(
                "Configuração alterada durante a validação. Reabra as configurações.".into(),
            );
        }
        drop(candidate);
        let was_running = self
            .child
            .as_mut()
            .map(Child::try_wait)
            .transpose()?
            .is_some_and(|v| v.is_none());
        self.stop(false)?;
        let backup = path.with_extension(format!("json.{}.bak", crate::stamp()));
        let install = (|| -> Result<()> {
            let mut file = fs::File::create_new(&backup)?;
            let result = file.write_all(&original).and_then(|_| file.sync_all());
            drop(file);
            if let Err(e) = result {
                let _ = fs::remove_file(&backup);
                return Err(e.into());
            }
            commit_config(&path, &original, &bytes)
        })();
        if let Err(e) = install {
            if was_running {
                self.start_server(false)?;
            }
            return Err(e);
        }
        if let Err(e) = self.start_server(false) {
            self.shutdown()?;
            commit_config(&path, &bytes, &original)?;
            if was_running {
                self.start_server(false).map_err(|cause|format!("Configuração revertida. Não foi possível reiniciar o servidor anterior ({cause})."))?;
            }
            return Err(format!("Configuração revertida. {e}").into());
        }
        Ok(())
    }
}
pub enum Cmd {
    Start,
    SetRoot(PathBuf),
    Detach,
    Stop,
    Free,
    Save(u64, String, u64, bool),
    Quit,
}
pub fn worker(root: PathBuf, tx: Tx, rx: std::sync::mpsc::Receiver<Cmd>) {
    let mut s = Server {
        root,
        job: None,
        child: None,
    };
    for cmd in rx {
        let quitting = matches!(cmd, Cmd::Quit);
        let reports_health = !matches!(cmd, Cmd::Detach | Cmd::SetRoot(_));
        let result = match cmd {
            Cmd::Start => s.start(),
            Cmd::SetRoot(root) => s.change_root(&root),
            Cmd::Detach => s.shutdown(),
            Cmd::Stop => s.stop(false),
            Cmd::Free => free(),
            Cmd::Save(c, k, m, l) => s.save((c, k, m, l)),
            Cmd::Quit => s.shutdown(),
        };
        if quitting && result.is_ok() {
            let _ = tx.send(Event::Quit);
            return;
        }
        if reports_health {
            let _ = tx.send(Event::Health(health().unwrap_or_default()));
        }
        let _ = tx.send(Event::Done(
            result.map(|_| String::new()).map_err(|e| e.to_string()),
        ));
    }
    let _ = s.shutdown();
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn universal_profiles_are_bounded_to_canonical_loopback() {
        let default = EngineProfile::default();
        assert!(default.is_basalt());
        assert_eq!(default.model(), "unbound");
        for (kind, port) in [
            (EngineKind::LlamaCpp, 8080),
            (EngineKind::Ollama, 11434),
            (EngineKind::LmStudio, 1234),
        ] {
            let preset = EngineProfile::new(kind, None, None, None).unwrap();
            assert_eq!(preset.kind(), kind);
            assert_eq!(preset.endpoint(), format!("http://127.0.0.1:{port}/v1"));
            let (socket, host, path) = preset.http_target();
            assert!(socket.ip().is_loopback());
            assert_eq!(socket.port(), port);
            assert_eq!(host, format!("127.0.0.1:{port}"));
            assert_eq!(path, "/v1/chat/completions");
        }
        let custom = EngineProfile::new(
            EngineKind::Custom,
            Some("http://localhost:8080/v1/"),
            Some("local-fixture:version"),
            Some(8192),
        )
        .unwrap();
        assert_eq!(custom.endpoint(), "http://127.0.0.1:8080/v1");
        assert_eq!(custom.configured_context(), 8192);
        for rejected in [
            "https://127.0.0.1:8080/v1",
            "http://example.test:8080/v1",
            "http://127.0.0.2:8080/v1",
            "http://localhost:8080/v1?a=x",
            "http://localhost:8080/v1#item",
            "http://user@localhost:8080/v1",
            "http://localhost:8080/custom",
            "http://localhost:0/v1",
        ] {
            assert!(EngineProfile::new(EngineKind::Custom, Some(rejected), None, None).is_err());
        }
    }

    #[test]
    fn external_profiles_reject_explicit_cloud_names() {
        for kind in [
            EngineKind::LlamaCpp,
            EngineKind::Ollama,
            EngineKind::LmStudio,
            EngineKind::Custom,
        ] {
            for id in [
                "model:CLOUD",
                "model:120b-cloud",
                "model-cloud:latest",
                "cloud/model",
                "ollama-cloud/model",
            ] {
                assert!(
                    EngineProfile::new(kind, Some("http://localhost:1234/v1"), Some(id), None)
                        .is_err()
                );
            }
            assert!(
                EngineProfile::new(
                    kind,
                    Some("http://localhost:1234/v1"),
                    Some("cloudmath:local"),
                    None
                )
                .is_ok()
            );
        }
        assert_eq!(EngineProfile::default().model(), "unbound");
    }
    #[test]
    fn engine_preferences_preserve_the_legacy_profile() {
        let root = std::env::temp_dir().join(format!("gume-engine-fixture-{}", crate::stamp()));
        fs::create_dir(&root).unwrap();
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root = Temp(root);
        let file = root.0.join(PROFILE_FILE);
        fs::write(
            &file,
            br#"{"profile":"Economico","effort":"low","automatic":true}"#,
        )
        .unwrap();
        assert!(EngineProfile::load(&root.0).unwrap().is_basalt());
        let p = EngineProfile::new(EngineKind::Ollama, None, Some("fixture"), Some(4096)).unwrap();
        p.save(&root.0).unwrap();
        assert_eq!(EngineProfile::load(&root.0).unwrap(), p);
        let actual = read(&file).unwrap();
        assert_eq!(actual["effort"], "low");
        assert_eq!(actual["automatic"], true);
        assert_eq!(actual["engine"]["kind"], "ollama");
        assert!(actual["engine"].get("api_key").is_none());
        let original = fs::read(&file).unwrap();
        let mut invalid = p.clone();
        invalid.model = "test-fixture:cloud".into();
        assert!(invalid.save(&root.0).is_err());
        assert_eq!(fs::read(&file).unwrap(), original);
        let mut marked = actual;
        marked["engine"]["model"] = json!("test-fixture:cloud");
        fs::write(&file, serde_json::to_vec(&marked).unwrap()).unwrap();
        assert!(EngineProfile::load(&root.0).is_err());
    }

    fn engine_mock(
        status: &'static str,
        extension: String,
        body: &'static str,
    ) -> (EngineProfile, std::thread::JoinHandle<Vec<String>>) {
        use std::io::BufRead;
        use std::net::{Ipv4Addr, TcpListener};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let server = listener.local_addr().unwrap();
        let profile = EngineProfile::new(
            EngineKind::Custom,
            Some(&format!("http://localhost:{}/v1", server.port())),
            None,
            None,
        )
        .unwrap();
        let worker = std::thread::spawn(move || {
            let (mut stream, peer) = listener.accept().unwrap();
            assert!(peer.ip().is_loopback());
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut buf = std::io::BufReader::new(&mut stream);
            let mut lines = Vec::new();
            loop {
                let mut line = String::new();
                if buf.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                lines.push(line.trim_end().into());
            }
            drop(buf);
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extension}\r\n{body}",
                body.len()
            ).unwrap();
            lines
        });
        (profile, worker)
    }

    #[test]
    fn openai_compatible_models_are_fetched_without_credentials() {
        let (profile, mock) = engine_mock(
            "200 OK",
            String::new(),
            r#"{"data":[{"id":"miner.local:latest"},{"id":"team/fixture-v2"},{"id":"team/fixture-v2"},{"id":"sk-test-fixture"},{"id":"gpt-oss:120b-cloud"},{"id":"demo-CLOUD:latest"},{"id":"ollama-cloud/demo"}]}"#,
        );
        assert_eq!(
            profile.models().unwrap(),
            ["miner.local:latest", "team/fixture-v2"]
        );
        let observed = mock.join().unwrap();
        assert_eq!(observed[0], "GET /v1/models HTTP/1.1");
        assert!(
            observed
                .iter()
                .any(|line| line.to_ascii_lowercase().starts_with("host: 127.0.0.1:"))
        );
        assert!(
            observed
                .iter()
                .all(|line| !line.to_ascii_lowercase().starts_with("authorization:"))
        );
    }

    #[test]
    fn compatible_health_requires_the_selected_id() {
        let list = r#"{"data":[{"id":"demo-v2"},{"id":"demo"}]}"#;
        for (body, id, expected, status) in [
            (list, "demo", true, "Conectado"),
            (list, "Demo", false, "ID não listado"),
            (list, "demo-v", false, "ID não listado"),
            (list, "", false, "Escolha o modelo"),
            (r#"{"data":[]}"#, "demo", false, "Sem modelos"),
        ] {
            let (mut profile, mock) = engine_mock("200 OK", String::new(), body);
            profile.model = id.to_owned();
            let health = profile.health().unwrap();
            assert_eq!(health["loaded"], expected);
            assert_eq!(label(&health), status);
            mock.join().unwrap();
        }
    }

    #[test]
    fn models_never_follow_redirect_or_expose_response_body() {
        use std::net::{Ipv4Addr, TcpListener};
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        target.set_nonblocking(true).unwrap();
        let addr = target.local_addr().unwrap();
        let (profile, mock) = engine_mock(
            "302 Found",
            format!("Location: http://{addr}/v1/models\r\n"),
            r#"{"error":"fixture-secret-not-for-display"}"#,
        );
        let err = profile.models().unwrap_err().to_string();
        assert!(err.contains("302"));
        assert!(!err.contains("fixture-secret-not-for-display"));
        assert_eq!(mock.join().unwrap()[0], "GET /v1/models HTTP/1.1");
        assert!(
            target
                .accept()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
        );
    }

    #[test]
    fn bad_settings_do_not_crash_or_partially_patch() {
        for mut v in [
            json!(null),
            json!([]),
            json!({}),
            json!({"models":{}}),
            json!({"models":[]}),
            json!({"models":[null]}),
            json!({"models":[{}],"server":"broken"}),
        ] {
            let old = v.clone();
            assert!(patch(&mut v, 32768, "nvfp4", 10, true).is_err());
            assert_eq!(v, old);
        }
    }
    #[test]
    fn config_candidate_cleanup_and_conflict() {
        let dir = std::env::temp_dir().join(format!("gume-candidate-{}", crate::stamp()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config.json");
        fs::write(&path, b"original").unwrap();
        let other = path.with_extension("next.json");
        fs::write(&other, b"preexisting").unwrap();
        let candidate = Candidate::create(&path, b"new").unwrap();
        let temp = candidate.0.clone();
        assert_eq!(config_bytes(&temp).unwrap(), b"new");
        drop(candidate);
        assert!(!temp.exists());
        assert_eq!(fs::read(&other).unwrap(), b"preexisting");
        fs::write(&path, b"modified").unwrap();
        assert!(commit_config(&path, b"original", b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"modified");
        commit_config(&path, b"modified", b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn local_api_does_not_accept_redirects() {
        assert!(response(Ok(ureq::Response::new(302, "Found", "").unwrap())).is_err());
        assert!(response(Ok(ureq::Response::new(204, "No Content", "").unwrap())).is_ok());
    }
    #[test]
    #[ignore = "Read-only config check using GUME_TEST_ROOT"]
    fn live_check_config() {
        let root = PathBuf::from(std::env::var_os("GUME_TEST_ROOT").unwrap());
        let server = Server {
            root,
            job: None,
            child: None,
        };
        server
            .validate_config(&config(&server.root).canonicalize().unwrap())
            .unwrap()
    }
    #[test]
    fn exit_without_owned_server_leaves_external_process_alone() {
        let mut app = Server {
            root: std::env::temp_dir(),
            job: None,
            child: None,
        };
        app.stop(true).unwrap();
        assert!(app.child.is_none());
    }
    #[test]
    #[ignore = "Requires an idle local installation, starts one lazy server"]
    fn shared_server_lifecycle() {
        let root = PathBuf::from(std::env::var_os("GUME_TEST_ROOT").unwrap());
        assert!(health().is_none());
        let mut owner = Server {
            root: root.clone(),
            job: None,
            child: None,
        };
        let mut client = Server {
            root,
            job: None,
            child: None,
        };
        owner.start().unwrap();
        let res = client.start().and_then(|_| client.stop(true));
        let alive =
            owner.child.as_mut().unwrap().try_wait().unwrap().is_none() && health().is_some();
        owner.stop(false).unwrap();
        assert!(res.is_ok() && alive && client.child.is_none());
    }
    #[test]
    fn refused_atomic_commit() {
        let dir = std::env::temp_dir().join(format!("gume-check-{}", crate::stamp()));
        fs::create_dir(&dir).unwrap();
        let p = dir.join("test");
        fs::write(&p, b"prior").unwrap();
        assert!(atomic_checked(&p, b"new", || Err("rejected".into())).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"prior");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn portable_layout() {
        let base = std::env::temp_dir().join(format!("gume-layout-{}", crate::stamp()));
        for d in ["painel", "bin", "unbound-basalt-1.4"] {
            fs::create_dir_all(base.join(d)).unwrap()
        }
        let exe = base.join("painel/gume.exe");
        assert!(installation(&exe).is_err());
        fs::write(base.join("bin/basalt.exe"), []).unwrap();
        fs::write(config(&base), "{}").unwrap();
        assert_eq!(installation(&exe).unwrap(), base);
        assert_eq!(installation(&base.join("gume.exe")).unwrap(), base);
        drop(pin_managed_installation(&base).unwrap());
        let alias = base.join("fixture-alias.exe");
        fs::hard_link(base.join("bin/basalt.exe"), &alias).unwrap();
        assert!(installation(&exe).is_err());
        assert!(pin_managed_installation(&base).is_err());
        fs::remove_file(alias).unwrap();
        fs::remove_file(config(&base)).unwrap();
        fs::remove_file(base.join("bin/basalt.exe")).unwrap();
        for d in ["painel", "bin", "unbound-basalt-1.4"] {
            fs::remove_dir(base.join(d)).unwrap()
        }
        fs::remove_dir(base).unwrap();
    }
    #[test]
    fn history_roundtrip() {
        let file = std::env::temp_dir().join(format!("gume-{}.json", crate::stamp()));
        for values in [
            vec!["Olá", "Tudo bem"],
            vec!["Olá", "Tudo bem", "2 + 3", "5"],
        ] {
            atomic(&file, &serde_json::to_vec(&values).unwrap()).unwrap();
            assert_eq!(read(&file).unwrap(), json!(values));
        }
        fs::remove_file(file).unwrap();
    }
    #[test]
    fn states() {
        assert_eq!(label(&json!(null)), "Offline");
        assert_eq!(label(&json!({"loaded":false})), "Em espera");
        assert_eq!(label(&json!({"loaded":true})), "Ativo");
        assert!(label(&json!({"loading":true})).starts_with("Carregando"))
    }
    #[test]
    fn settings() {
        let mut v = json!({"models":[{"alias":"unbound"}],"server":{"port":8090},"engine":{"x":3}});
        patch(&mut v, 32768, "nvfp4", 10, true).unwrap();
        assert_eq!(v["models"][0]["idle-unload"], 600);
        assert_eq!(v["engine"]["x"], 3);
        assert_eq!(v["server"]["port"], 8090);
        patch(&mut v, 8192, "int8", 0, false).unwrap();
        assert!(v["models"][0]["idle-unload"].is_null());
        assert!(patch(&mut v, 3, "int8", 1, true).is_err());
    }
}
