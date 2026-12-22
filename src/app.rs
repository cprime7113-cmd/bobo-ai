#[cfg(feature = "qa")]
#[path = "sprint17_smoke.rs"]
mod sprint17_smoke;

mod local_preview;
use chat::InternetLevel;
use engine::Cmd;
use serde_json::Value;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type Tx = Sender<Event>;
include!("response_panels.rs");
enum Event {
    Cycle(String, String),
    Backup(String),
    Action(String),
    Health(Value),
    ProfileHealth(u64, Value),
    EngineProbe(u64, std::result::Result<Vec<String>, String>),
    McpReview(String, Sender<bool>),
    Done(std::result::Result<String, String>),
    Chunk(String),
    Info(String),
    Tool(String),
    Activity(activity::Update),
    OpenLocal(i32),
    LocalRevealDone(i32, bool),
    RefreshShell,
    ShellCommand(String),
    Metrics(perf::ResourceMetrics),
    Count(u64, String),
    ReplyTelemetry(history::TurnTelemetry, String),
    ResponseEvidence(Box<crate::response_metrics::ResponseEvidence>),
    B4Inspect(i32, i32),
    B4Verify(i32, i32),
    B4VerifyRun(i32, SharedString, i32),
    LocalDiff(String, Vec<history::DiffLine>, Sender<bool>),
    Review(String, Sender<bool>),
    KnowledgeReview(String, Sender<bool>),
    TaskUpdate(Box<task::Task>),
    TaskDone(std::result::Result<task::Outcome, String>),
    TaskCommandReview(String, Sender<bool>),
    LspApproval(String, Sender<bool>),
    XrayDone(u64, std::result::Result<XrayOutcome, String>),
    KnowledgeSummary(u64, String),
    SolutionDraft(knowledge::Draft),
    SkillDraft(String),
    WebReview(String, Vec<String>, Sender<bool>),
    WebSources(Vec<history::WebSource>),
    PublicArticles(Vec<research::ArticleCitation>),
    OpenSource(i32, i32),
    RefreshResearchPanel,
    OpenResearchSource(i32),
    Quit,
    Open(i32),
    Manage(i32),
    Copy(i32),
    CopyBlock(i32, i32),
    RestoreTurn(i32),
    Recent(i32),
    PickCommand(i32),
    DraftChanged,
    DropImage(PathBuf),
    Regenerate,
    EditLast,
}
struct McpStart {
    install: PathBuf,
    project: PathBuf,
    spec: mcp::ServerSpec,
}
#[derive(Default)]
struct TaskStart {
    resume: Option<task_store::SavedTask>,
    research: Option<(research::Plan, InternetLevel)>,
}
struct ResearchChoice {
    agent: bool,
    replacing: bool,
    project: PathBuf,
    prompt: String,
    plan: research::Plan,
    level: InternetLevel,
}
struct CheckpointReview {
    folder: PathBuf,
    conversation: PathBuf,
    turn: usize,
    id: String,
    plan: checkpoint::RestorePlan,
}
enum Review {
    Local(Sender<bool>),
    TaskResume(Box<TaskStart>),
    Research(Box<ResearchChoice>),
    TaskCommand(Sender<bool>),
    Mcp(Sender<bool>),
    McpStart(Box<McpStart>),
    Checkpoint(Box<CheckpointReview>),
    Web(Sender<bool>),
    Knowledge(Sender<bool>),
    Solution(knowledge::Draft),
    Skill {
        name: String,
        prepared: String,
    },
    Lsp(Sender<bool>),
    LspManual {
        root: PathBuf,
        spec: Box<lsp::ServerSpec>,
        restart: bool,
    },
}

enum XrayOutcome {
    Report(String),
    McpApproval(Box<McpStart>),
    RestoreComplete(String),
    Checkpoint(Box<CheckpointReview>),
    Approval {
        root: PathBuf,
        spec: Box<lsp::ServerSpec>,
        restart: bool,
    },
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum XrayKind {
    ReadOnly,
    StartLsp,
    StartMcp,
    Restore,
}
struct XrayTask {
    ticket: u64,
    page: i32,
    cancel: Arc<AtomicBool>,
    kind: XrayKind,
}

struct KnowledgePanel {
    page: i32,
    ticket: u64,
    prefix: String,
}

fn stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}
fn restore(a: &App) {
    #[cfg(feature = "qa")]
    if std::env::args().any(|x| x == "--smoke")
        && std::env::args()
            .any(|x| matches!(x.as_str(), "--auto-research" | "--chat-preview-qa"))
    {
        return; // The isolated action harness must never show a window.
    }
    let _ = a.show();
    a.window().set_minimized(false);
}
#[derive(Default)]
struct PersistedTurns<'a> {
    sources: &'a [Vec<history::WebSource>],
    telemetry: &'a [Option<history::TurnTelemetry>],
    checkpoints: &'a [Option<String>],
    chat_turns: &'a [bool],
    trails: &'a [activity::Trail],
    interrupted_trail: Option<&'a activity::Trail>,
}

fn checkpoint_id(value: &str) -> bool {
    value.len() == 56 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Default)]
struct Transcript {
    meta: history::Metadata,
    messages: Vec<String>,
    timestamps: Vec<Option<String>>,
    workspace_dir: Option<PathBuf>,
    tools: Vec<Vec<String>>,
    sources: Vec<Vec<history::WebSource>>,
    telemetry: Vec<Option<history::TurnTelemetry>>,
    checkpoints: Vec<Option<String>>,
    chat_turns: Vec<bool>,
    trails: Vec<activity::Trail>,
    interrupted_trail: activity::Trail,
    compact_pairs: usize,
}
impl Transcript {
    fn decode(v: Value) -> Result<Self> {
        let mut data = Self::default();
        let items = if v.is_array() {
            &v
        } else {
            data.meta = history::Metadata::parse(&v);
            data.workspace_dir = serde_json::from_value(v["workspace_dir"].clone())?;
            data.tools = serde_json::from_value::<Option<Vec<Vec<String>>>>(v["tools"].clone())?
                .unwrap_or_default();
            data.compact_pairs = v["compact_pairs"].as_u64().unwrap_or(0) as usize;
            &v["messages"]
        };
        for msg in items.as_array().ok_or("Histórico inválido")? {
            data.messages.push(
                msg.as_str()
                    .or_else(|| msg["content"].as_str())
                    .ok_or("Mensagem inválida")?
                    .to_owned(),
            );
            data.timestamps.push(
                msg["timestamp"]
                    .as_str()
                    .filter(|v| valid_time(v))
                    .map(str::to_owned),
            );
        }
        let n = data.messages.len() / 2;
        if data.messages.len() % 2 != 0 || data.tools.len() > n || data.compact_pairs > n {
            return Err("Histórico incompleto".into());
        }
        data.tools.resize_with(n, Vec::new);
        data.sources = history::decode_sources(&v, n);
        data.telemetry = history::decode_telemetry(&v, n);
        data.trails = history::decode_trails(&v, n);
        data.interrupted_trail = history::decode_trail(&v["latest_interrupted_trail"]);
        data.checkpoints = (0..n)
            .map(|i| {
                v["checkpoints"][i]
                    .as_str()
                    .filter(|id| checkpoint_id(id))
                    .map(str::to_owned)
            })
            .collect();
        data.chat_turns = (0..n).map(|i| v["chat_turns"][i] == true).collect();
        Ok(data)
    }
    fn missing(&self) -> bool {
        self.workspace_dir
            .as_ref()
            .is_some_and(|p| !p.is_absolute() || !p.is_dir())
    }
    fn encode(
        history: &[String],
        folder: &Path,
        tools: &[Vec<String>],
        times: &[Option<String>],
        compact_pairs: usize,
        meta: &history::Metadata,
        extras: PersistedTurns<'_>,
    ) -> Result<Vec<u8>> {
        let messages: Vec<_> = history
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut msg = serde_json::json!({"content":s});
                if let Some(Some(t)) = times.get(i) {
                    msg["timestamp"] = Value::String(t.clone());
                }
                msg
            })
            .collect();
        let mut transcript = serde_json::json!({
            "messages":messages,"workspace_dir":folder,"tools":tools,"compact_pairs":compact_pairs
        });
        let sources = history::encode_sources(extras.sources);
        if !sources.is_null() {
            transcript["sources"] = sources;
        }
        let telemetry = history::encode_telemetry(extras.telemetry);
        if !telemetry.is_null() {
            transcript["telemetry"] = telemetry;
        }
        let trails = history::encode_trails(extras.trails);
        if !trails.is_null() {
            transcript["trails"] = trails;
        }
        if let Some(trail) = extras.interrupted_trail.filter(|trail| trail.count() > 0) {
            transcript["latest_interrupted_trail"] = history::encode_trail(trail);
            if history.is_empty() {
                transcript["task_shell"] = true.into();
            }
        }
        if extras.checkpoints.iter().any(Option::is_some) {
            transcript["checkpoints"] = serde_json::json!(extras.checkpoints);
        }
        if extras.chat_turns.iter().any(|&chat| chat) {
            transcript["chat_turns"] = serde_json::json!(extras.chat_turns);
        }
        Ok(serde_json::to_vec(&meta.apply(transcript))?)
    }
}
fn valid_time(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && b[0..2].iter().chain(&b[3..]).all(u8::is_ascii_digit)
        && &b[0..2] <= b"23"
        && b[3] <= b'5'
}
#[derive(Debug, PartialEq)]
enum Slash<'a> {
    Copy,
    Compact,
    Status,
    Map(&'a str),
    Lsp(&'a str),
    Mcp(&'a str),
    Knowledge,
    SaveSolution,
    SaveSkill(&'a str),
    Init,
    Normal,
    Skill(&'a str),
}
fn slash(s: &str) -> Option<Slash<'_>> {
    let command = s.trim().strip_prefix('/')?;
    let (name, rest) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    match name {
        "mapa" | "map" => return Some(Slash::Map(rest.trim().trim_matches('"'))),
        "lsp" => return Some(Slash::Lsp(rest.trim())),
        "mcp" => return Some(Slash::Mcp(rest.trim())),
        "salvar-habilidade" => return Some(Slash::SaveSkill(rest.trim())),
        _ => {}
    }
    Some(match command {
        "copy" => Slash::Copy,
        "compact" => Slash::Compact,
        "status" => Slash::Status,
        "conhecimento" | "kb" => Slash::Knowledge,
        "salvar-solucao" => Slash::SaveSolution,
        "init" => Slash::Init,
        "normal" | "skill off" => Slash::Normal,
        name => Slash::Skill(name),
    })
}
struct PairData {
    text: [String; 2],
    timestamps: [Option<String>; 2],
    tools: Vec<String>,
    sources: Vec<history::WebSource>,
    articles: Vec<research::ArticleCitation>,
    telemetry: Option<history::TurnTelemetry>,
    reasoning: String,
    checkpoint: Option<String>,
    chat: bool,
    trail: activity::Trail,
}

#[derive(Clone)]
struct LiveEngine {
    epoch: u64,
    profile: engine::EngineProfile,
}
struct State {
    b4: B4Ui,
    root: PathBuf,
    memory_at_open: String,
    folder: PathBuf,
    paths: Vec<PathBuf>,
    meta: history::Metadata,
    catalog: Vec<history::Entry>,
    managing: Option<history::Entry>,
    filter: String,
    file: Option<PathBuf>,
    revision: Option<history::Revision>,
    history: Vec<String>,
    timestamps: Vec<Option<String>>,
    sent_at: String,
    missing: Option<PathBuf>,
    history_root_unbound: bool,
    compact_pairs: usize,
    session: chat::Session,
    image: Option<Arc<vision::Selected>>,
    image_region: usize,
    image_in_flight: bool,
    engine_ready: bool,
    engine_health: Arc<std::sync::Mutex<Option<LiveEngine>>>,
    engine_epoch: u64,
    engine_probe: u64,
    site: Option<local_preview::Site>,
    engine_folder_pick: Option<PathBuf>,
    worker: Option<mpsc::Receiver<Event>>,
    connection: chat::Connection,
    generation: u64,
    tools: Vec<Vec<String>>,
    pending_tools: Vec<String>,
    activities: app_activity::ActivityState,
    sources: Vec<Vec<history::WebSource>>,
    pending_sources: Vec<history::WebSource>,
    articles: Vec<Vec<research::ArticleCitation>>,
    pending_articles: Vec<research::ArticleCitation>,
    telemetry: Vec<Option<history::TurnTelemetry>>,
    reasoning: Vec<String>,
    checkpoints: Vec<Option<String>>,
    chat_turns: Vec<bool>,
    pending_telemetry: Option<history::TurnTelemetry>,
    pending_reasoning: String,
    pending_checkpoint: Option<checkpoint::Turn>,
    pending_chat: bool,
    replacing: bool,
    editing_last: bool,
    recent_paths: Vec<PathBuf>,
    suggestions: Vec<String>,
    prompt: String,
    tx: Tx,
    cmd: Sender<Cmd>,
    review: Option<Review>,
    xray: Option<XrayTask>,
    xray_ticket: u64,
    memory_budget: engine::memory_budget::Controller,
    knowledge_panel: Option<KnowledgePanel>,
    knowledge_job: Option<u64>,
    knowledge_ticket: u64,
    current_task: Option<task::Task>,
    task_running: bool,
    task_started: Option<(Instant, u64)>,
    solution_draft: Option<knowledge::Draft>,
    pending_solution: Option<knowledge::Draft>,
    skill_draft: Option<String>,
    pending_skill: Option<String>,
    cancel: Arc<AtomicBool>,
    exiting: bool,
    quit_pending: bool,
    testing: bool,
    step: i32,
}

struct SidebarProjectDisplay {
    name: String,
    hover_path: String,
}

// The genuine PathBuf remains in State. These conversions are for the UI only.
fn sidebar_project(path: &Path) -> SidebarProjectDisplay {
    use std::path::{Component, Prefix};

    let raw = path.to_string_lossy();
    let prefix = match path.components().next() {
        Some(Component::Prefix(prefix)) => Some(prefix.kind()),
        _ => None,
    };
    let plain = raw.strip_prefix(r"\\?\");
    let hover_path = match (prefix, plain) {
        (Some(Prefix::VerbatimDisk(_)), Some(path)) => path.to_owned(),
        (Some(Prefix::VerbatimUNC(..)), Some(path)) => {
            // Verbatim UNC carries an extra UNC\ segment. Show conventional UNC,
            // never a path that looks local or one that drops the server/share.
            format!(r"\\{}", path.strip_prefix(r"UNC\").unwrap_or(path))
        }
        _ => raw.into_owned(),
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .or_else(|| match prefix {
            Some(Prefix::Disk(disk) | Prefix::VerbatimDisk(disk)) => {
                Some(format!("{}:", char::from(disk)))
            }
            Some(Prefix::UNC(_, share) | Prefix::VerbatimUNC(_, share)) => {
                Some(share.to_string_lossy().into_owned())
            }
            _ => None,
        })
        .unwrap_or_else(|| {
            if path.as_os_str().is_empty() {
                String::new()
            } else {
                "Pasta vinculada".to_owned()
            }
        });

    SidebarProjectDisplay { name, hover_path }
}

fn set_project_display(a: &App, path: &Path) {
    a.set_project(path.to_string_lossy().as_ref().into());
    let display = sidebar_project(path);
    a.set_sidebar_project_name(display.name.into());
    a.set_sidebar_project_hover_path(display.hover_path.into());
}

#[cfg(all(test, windows))]
mod sidebar_project_tests {
    use super::*;

    #[test]
    fn sidebar_project_display_preserves_unicode_and_the_actual_binding() {
        let samples = [
            (
                r"\\?\C:\Trabalho\Raiz Secreta\Projeto São José 📁",
                "Projeto São José 📁",
                r"C:\Trabalho\Raiz Secreta\Projeto São José 📁",
            ),
            (
                r"\\?\UNC\servidor\compartilhamento\privado\Pasta 東京\",
                "Pasta 東京",
                r"\\servidor\compartilhamento\privado\Pasta 東京\",
            ),
            (
                r"\\servidor\Dados da equipe\",
                "Dados da equipe",
                r"\\servidor\Dados da equipe\",
            ),
            (
                r"\\?\UNC\servidor\Compartilhamento\",
                "Compartilhamento",
                r"\\servidor\Compartilhamento\",
            ),
            (r"\\?\D:\", "D:", r"D:\"),
            (r"D:\trabalho\Meu projeto", "Meu projeto", r"D:\trabalho\Meu projeto"),
            (r"\\?\Volume{c31}\", "Pasta vinculada", r"\\?\Volume{c31}\"),
            ("", "", ""),
        ];

        for (raw, name, tooltip) in samples {
            let path = PathBuf::from(raw);
            let view = sidebar_project(&path);
            assert_eq!(view.name.as_str(), name);
            assert_eq!(view.hover_path.as_str(), tooltip);
            assert_eq!(path.as_os_str(), std::ffi::OsStr::new(raw));
        }
    }
}

fn source_rows(items: &[history::WebSource]) -> ModelRc<SourceRow> {
    ModelRc::new(VecModel::from(
        items
            .iter()
            .map(|item| SourceRow {
                label: item.authority.as_str().into(),
                title: item.title.as_str().into(),
                domain: item.domain.as_str().into(),
                from_cache: item.from_cache,
            })
            .collect::<Vec<_>>(),
    ))
}
fn turn(i: usize, text: &str, time: Option<&str>, sources: &[history::WebSource]) -> Turn {
    let mine = i.is_multiple_of(2);
    let parts = history::blocks(text);
    let digest = if mine { String::new() } else { local_preview::summary(text, &parts) };
    Turn {
        has_html: !digest.is_empty() && (parts.iter().any(|b|b.code && b.language.eq_ignore_ascii_case("html")) || text.to_ascii_lowercase().contains("<html")),
        hostable: !digest.is_empty() && local_preview::html(text).is_some(),
        digest: digest.into(),
        revealed: false,
        mine,
        author: if mine { "Você" } else { "Gume" }.into(),
        timestamp: time.unwrap_or_default().into(),
        body: text.into(),
        sources: source_rows(sources),
        // History stores source links, but not verified article or summary metadata.
        articles: ModelRc::default(),
        metrics: "".into(),
        reasoning: "".into(),
        reasoning_label: "Raciocínio do modelo".into(),
        can_restore: false,
        activity: ModelRc::default(),
        activity_summary: "".into(),
        blocks: ModelRc::new(VecModel::from(
            parts.into_iter()
                .map(|part| MessageBlock {
                    code: part.code,
                    language: part.language.into(),
                    rich: ui_text::styled(&part.text, &[]),
                    text: part.text.into(),
                    runs: ModelRc::default(),
                })
                .collect::<Vec<_>>(),
        )),
    }
}
fn public_article_rows(
    turn_index: usize,
    sources: &[history::WebSource],
    receipts: &[research::ArticleCitation],
) -> ModelRc<ArticleCard> {
    // Resolve identity against the exact source list of this reply. Digest
    // page IDs are not visual source indices (uncited pages may precede it).
    let evidence: Vec<_> = receipts.iter().take(3).filter_map(|receipt| {
        let mut candidates = sources.iter().enumerate()
            .filter(|(_, source)| source.url == receipt.url);
        let (source, entry) = candidates.next()?;
        if candidates.next().is_some() || entry.from_cache {
            return None;
        }
        let link = article_cards::SourceLink { turn: turn_index, source };
        Some(article_cards::ArticleEvidence {
            link,
            opened_url: entry.url.as_str(),
            cited_url: Some(receipt.url.as_str()),
            kind: article_cards::PageKind::VerifiedArticle,
            title: receipt.title.as_str(),
            publisher: None,
            summary: None,
            from_cache: false,
        })
    }).collect();
    let rows: Vec<_> = article_cards::build_cards(&evidence).into_iter().filter_map(|card| {
        let source_index = i32::try_from(card.link.source).ok()?;
        Some(ArticleCard {
            title: card.title.into(),
            domain: format!("{} · Fonte citada", card.domain).into(),
            summary: "".into(),
            image: slint::Image::default(),
            has_image: false,
            source_index,
        })
    }).collect();
    ModelRc::new(VecModel::from(rows))
}

#[cfg(feature = "qa")]
fn chat_preview_article_rows(
    turn_index: usize,
    sources: &[history::WebSource],
    evidence: &[article_cards::ArticleEvidence<'_>],
    images: &[Option<slint::Image>],
) -> ModelRc<ArticleCard> {
    // QA supplies this evidence and local illustrations explicitly. Production
    // history never guesses article kind, excerpts, thumbnails, or destinations.
    let evidence: Vec<_> = evidence
        .iter()
        .take(24)
        .copied()
        .filter(|row| {
            row.link.turn == turn_index
                && sources.get(row.link.source).is_some_and(|source| {
                    source.url == row.opened_url && source.from_cache == row.from_cache
                })
        })
        .collect();
    let rows: Vec<_> = article_cards::build_cards(&evidence)
        .into_iter()
        .take(3)
        .filter_map(|card| {
            let source_index = i32::try_from(card.link.source).ok()?;
            let source = sources.get(card.link.source)?;
            if source.from_cache != card.from_cache {
                return None;
            }
            let image = images.get(card.link.source).and_then(Option::as_ref);
            let display_source = if card.publisher.eq_ignore_ascii_case(&card.domain) {
                card.domain
            } else {
                format!("{} · {}", card.publisher, card.domain)
            };
            Some(ArticleCard {
                title: card.title.into(),
                domain: display_source.into(),
                summary: card.summary.unwrap_or_default().into(),
                image: image.cloned().unwrap_or_default(),
                has_image: image.is_some(),
                source_index,
            })
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
}

impl State {
    fn refresh_conversation(&self, a: &App) {
        let title = self
            .meta
            .title
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                self.history
                    .first()
                    .and_then(|text| text.trim().lines().next())
            })
            .unwrap_or("Nova conversa");
        a.set_conversation_title(title.chars().take(100).collect::<String>().into());
        a.set_can_regenerate(self.can_replace_last(a));
    }

    fn refresh_recent(&mut self, a: &App) {
        let mut entries = self.catalog.iter().collect::<Vec<_>>();
        entries.sort_by(|x, y| {
            y.modified()
                .cmp(&x.modified())
                .then_with(|| x.file.cmp(&y.file))
        });
        let mut seen = std::collections::HashSet::new();
        let mut rows = Vec::new();
        self.recent_paths.clear();
        for entry in entries {
            let Some(folder) = entry.workspace().filter(|p| p.is_absolute() && p.is_dir()) else {
                continue;
            };
            let Ok(folder) = chat::safe(folder, ".") else {
                continue;
            };
            if !seen.insert(folder.to_string_lossy().to_lowercase()) {
                continue;
            }
            let name = folder
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Projeto");
            rows.push(QuickEntry {
                label: name.into(),
                detail: entry.label.as_str().into(),
                value: "".into(),
            });
            self.recent_paths.push(entry.file.clone());
            if rows.len() == 5 {
                break;
            }
        }
        a.set_recent_projects(ModelRc::new(VecModel::from(rows)));
    }

    fn refresh_commands(&mut self, a: &App) {
        self.suggestions.clear();
        let draft = a.get_draft();
        let Some(prefix) = draft
            .trim_start()
            .strip_prefix('/')
            .filter(|s| s.len() <= 64 && !s.chars().any(char::is_whitespace))
        else {
            a.set_slash_suggestions(ModelRc::default());
            if draft.trim().is_empty() {
                self.editing_last = false;
            }
            return;
        };
        let prefix = prefix.to_ascii_lowercase();
        let mut options = vec![
            ("mapa".to_owned(), "Estrutura do projeto", "/mapa"),
            ("lsp".to_owned(), "Servidor de linguagem", "/lsp"),
            ("mcp".to_owned(), "Servidores MCP locais", "/mcp status"),
            (
                "conhecimento".to_owned(),
                "Biblioteca local",
                "/conhecimento",
            ),
            ("loop".to_owned(), "Configurar Modo Loop", "/loop"),
            ("compact".to_owned(), "Compactar contexto", "/compact"),
            ("status".to_owned(), "Estado da sessão", "/status"),
            (
                "salvar-solucao".to_owned(),
                "Revisar solução validada",
                "/salvar-solucao",
            ),
            (
                "salvar-habilidade".to_owned(),
                "Revisar rascunho de habilidade",
                "/salvar-habilidade ",
            ),
            ("normal".to_owned(), "Desativar habilidade", "/normal"),
            ("copy".to_owned(), "Copiar última resposta", "/copy"),
            ("init".to_owned(), "Preparar instruções do projeto", "/init"),
            ("backup".to_owned(), "Criar backup do projeto", "/backup"),
        ];
        if let Ok(dir) = chat::safe(&self.root, "habilidades")
            && let Ok(files) = fs::read_dir(dir)
        {
            let mut skills = files
                .flatten()
                .take(512)
                .filter_map(|entry| {
                    let path = entry.path();
                    let name = path.file_stem()?.to_str()?;
                    if !path.extension()?.eq_ignore_ascii_case("md")
                        || name.is_empty()
                        || name.len() > 64
                        || !name.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')
                        })
                        || windows::regular(&path).is_err()
                    {
                        return None;
                    }
                    Some(name.to_owned())
                })
                .collect::<Vec<_>>();
            skills.sort_unstable();
            skills.dedup();
            for name in skills {
                if !options.iter().any(|(command, _, _)| command == &name) {
                    options.push((name, "Habilidade local", ""));
                }
            }
        }
        let mut rows = Vec::new();
        for (name, description, use_text) in options
            .into_iter()
            .filter(|(name, _, _)| name.starts_with(&prefix) && (a.get_agent() || name != "loop"))
            .take(7)
        {
            let label = format!("/{name}");
            let value = if use_text.is_empty() {
                label.clone()
            } else {
                use_text.into()
            };
            self.suggestions.push(value.clone());
            rows.push(QuickEntry {
                label: label.into(),
                detail: description.into(),
                value: value.into(),
            });
        }
        a.set_slash_suggestions(ModelRc::new(VecModel::from(rows)));
    }

    fn can_replace_last(&self, a: &App) -> bool {
        !a.get_busy()
            && a.get_page() == 0
            && !a.get_agent()
            && self.history.len() >= 2
            && self.image.is_none()
            && self.last_user().is_none_or(|s|!s.starts_with(vision::RECEIPT))
            && self.chat_turns.last() == Some(&true)
            && self.compact_pairs < self.history.len() / 2
    }

    fn last_user(&self) -> Option<&str> {
        self.history
            .len()
            .checked_sub(2)
            .and_then(|i| self.history.get(i))
            .map(String::as_str)
    }

    fn regenerate(&mut self, a: &App) -> Result<()> {
        if self.can_replace_last(a) {
            if !a.get_draft().trim().is_empty() {
                return Err("Seu rascunho foi mantido. Esvazie o campo antes de regenerar.".into());
            }
            if let Some(original) = self.last_user().map(str::to_owned) {
                self.start_turn(a, original, true)?;
            }
        }
        Ok(())
    }

    fn edit_last(&mut self, a: &App) -> Result<()> {
        if self.can_replace_last(a) {
            if !a.get_draft().trim().is_empty() && !self.editing_last {
                return Err(
                    "Seu rascunho foi mantido. Esvazie o campo antes de editar a última mensagem."
                        .into(),
                );
            }
            if let Some(original) = self.last_user() {
                a.set_draft(original.into());
                self.editing_last = true;
                a.set_note("Edite e envie para substituir apenas o último par do Chat. Nenhum arquivo será restaurado.".into());
            }
        }
        Ok(())
    }

    fn reserve_transcript(&mut self) {
        if self.file.is_none() {
            self.file = Some(
                self.root
                    .join("historico")
                    .join(format!("{}.json", stamp())),
            );
        }
    }

    fn conversation_key(&self) -> Option<String> {
        self.file
            .as_ref()?
            .file_stem()?
            .to_str()
            .map(checkpoint::conversation_key)
    }

    fn task_model_text(value: &str, limit: usize) -> String {
        task_store::redact_text(value).chars().take(limit).collect()
    }

    fn task_visible(&self, a: &App) -> bool {
        self.current_task.is_some() && a.get_page() == 0
    }

    fn task_portuguese_number(value: usize) -> String {
        let digits = value.to_string();
        let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
        for (i, ch) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                grouped.push('.');
            }
            grouped.push(ch);
        }
        grouped
    }

    fn research_balance_text(t: &task::Task, active: bool) -> String {
        let Some(b) = &t.research_balance else {
            return String::new();
        };
        let closed = matches!(
            t.phase,
            task::Phase::Consolidating | task::Phase::Synthesizing
        ) || matches!(
            t.research_stage,
            task::ResearchStage::Consolidation
                | task::ResearchStage::Synthesis
                | task::ResearchStage::Finished
        );
        let label = if closed || active {
            "Saldo útil"
        } else {
            "Último saldo"
        };
        let remaining = |value| if closed { 0 } else { value };
        format!(
            "{label}: {}/{} buscas · {}/{} leituras · ~{}/{} tokens de conteúdo",
            remaining(b.searches_remaining),
            b.max_searches,
            remaining(b.reads_remaining),
            b.max_reads,
            Self::task_portuguese_number(remaining(b.content_tokens_remaining)),
            Self::task_portuguese_number(b.max_content_tokens),
        )
    }

    fn refresh_task_view(&mut self, a: &App) {
        a.set_task_preview_available(self.current_task.as_ref().and_then(creation::preview_index).is_some());
        let Some(t) = &self.current_task else {
            a.set_task_present(false);
            a.set_task_resumable(false);
            a.set_task_research_consolidating(false);
            a.set_task_research_balance("".into());
            a.set_task_summary("".into());
            self.link_task_summary(a, "", &[]);
            return;
        };
        a.set_task_present(true);
        a.set_supervised_task(t.project_supervision.is_some());
        a.set_project_next(Self::task_model_text(&t.next_step, 350).into());
        a.set_used_steps((t.usage.steps as f32 / t.budget.max_steps.max(1) as f32).min(1.0));
        a.set_project_usage(format!("Etapa {}/{} · {} tokens",t.usage.steps,t.budget.max_steps,t.usage.tokens).into());
        let files = match t.artifacts.len() {
            0 => "Nenhum arquivo".to_string(),
            1 => "1 arquivo".to_string(),
            n => format!("{n} arquivos"),
        };
        let status = match &t.verification {
            Some(v) if v.passed => "Verificação registrada",
            Some(_) => "Verificação não confirmada",
            None => "Validação pendente",
        };
        a.set_project_evidence(format!("{files} · {status}").into());
        a.set_task_research_consolidating(t.phase == task::Phase::Consolidating);
        if t.phase == task::Phase::Synthesizing {
            a.set_task_research_active(false);
        }
        a.set_task_research_balance(
            Self::research_balance_text(t, a.get_task_research_active()).into(),
        );
        a.set_task_objective(Self::task_model_text(&t.objective, 180).into());
        let phase_label = match t.phase {
                task::Phase::Paused => "Pausado",
                task::Phase::Consolidating => "Consolidando fontes",
                task::Phase::Synthesizing => "Preparando a síntese",
                _ => t.phase.label(),
        };
        a.set_task_phase(if t.project_supervision.is_some() {
            format!("Projeto Autônomo · {phase_label}").into()
        } else {
            phase_label.into()
        });
        a.set_task_mood(
            match t.phase {
                task::Phase::Completed => "complete",
                task::Phase::Failed => "failure",
                task::Phase::Paused | task::Phase::AwaitingInput | task::Phase::Interrupted => {
                    "paused"
                }
                _ => "live",
            }
            .into(),
        );
        a.set_task_activity(
            match t.phase {
                task::Phase::Consolidating => {
                    "Sem novas consultas. Registrando evidências para a síntese.".into()
                }
                task::Phase::Synthesizing => {
                    "Consulta encerrada. Preparando a resposta com as fontes lidas.".into()
                }
                _ => Self::task_model_text(&t.activity, 168),
            }
            .into(),
        );
        a.set_task_budget(
            format!(
                "Etapa {}/{} · {} tokens / {} · {} buscas · teto {} s",
                t.usage.steps,
                t.budget.max_steps,
                t.usage.tokens,
                t.budget.max_tokens,
                t.usage.searches,
                t.budget.max_seconds,
            )
            .into(),
        );
        let verdict = t.verification.as_ref().map_or("Verificação pendente", |v| {
            if v.passed {
                "Verificação registrada"
            } else {
                "Verificação não confirmada"
            }
        });
        let mut summary = format!("{} arquivo(s)", t.artifacts.len());
        let mut artifact_links = Vec::new();
        for (i, artifact) in t.artifacts.iter().take(3).enumerate() {
            summary.push_str(if i == 0 { ": " } else { ", " });
            artifact_links.push((summary.len(), artifact.path.clone()));
            summary.push_str(&artifact.path);
        }
        summary.push_str(&format!(
            " · {verdict} · {} fonte(s) lida(s)",
            t.evidence.len()
        ));
        a.set_task_resumable(
            !self.task_running
                && matches!(
                    t.phase,
                    task::Phase::Paused | task::Phase::Interrupted | task::Phase::AwaitingInput
                )
                && self.missing.is_none(),
        );
        self.refresh_task_clock(a);
        if a.get_task_summary().as_str() != summary {
            a.set_task_summary(summary.as_str().into());
            self.link_task_summary(a, &summary, &artifact_links);
        }
    }

    fn refresh_task_clock(&self, a: &App) {
        let Some(t) = &self.current_task else {
            return;
        };
        let ms =
            self.task_started
                .as_ref()
                .map_or(t.usage.elapsed_ms, |(since, prior)| {
                    t.usage.elapsed_ms.max(prior.saturating_add(
                        since.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
                    ))
                });
        let seconds = ms / 1000;
        let label = format!("{:02}:{:02}", seconds / 60, seconds % 60);
        if a.get_task_elapsed().as_str() != label {
            a.set_task_elapsed(label.into());
        }
    }

    fn source_date(epoch_seconds: u64) -> String {
        // Date only, UTC; accept dates within a bounded calendar range.
        let Ok(days) = i64::try_from(epoch_seconds / 86_400) else {
            return "não informada".into();
        };
        if days > 2_932_896 {
            return "não informada".into();
        }
        let z = days + 719_468;
        let era = z / 146_097;
        let day_of_era = z - era * 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let ordinal = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let march_month = (5 * ordinal + 2) / 153;
        let day = ordinal - (153 * march_month + 2) / 5 + 1;
        let month = if march_month < 10 {
            march_month + 3
        } else {
            march_month - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        format!("{day:02}/{month:02}/{year} UTC")
    }

    fn project_checklist(items: &[String]) -> String {
        if items.is_empty() {
            return "O Supervisor ainda não registrou critérios.\n\n".into();
        }
        let mut lines = String::from("Critérios do Supervisor · plano para conferência\n");
        for (i, item) in items.iter().take(8).enumerate() {
            let clean = Self::task_model_text(item, 341);
            let text = clean.split_whitespace().collect::<Vec<_>>().join(" ");
            let preview: String = text.chars().take(340).collect();
            let suffix = if clean.chars().count() > 340 { "…" } else { "" };
            lines.push_str(&format!("{}. {preview}{suffix}\n", i + 1));
        }
        lines.push('\n');
        lines
    }

    fn show_task_details(&mut self, a: &App) {
        if !self.task_visible(a) {
            return;
        }
        let Some(t) = &self.current_task else {
            return;
        };
        let mut detail = format!(
            "{} · {}\n\nObjetivo: {}\nPróximo passo: {}\n{}\n\n",
            t.phase.label(),
            a.get_task_elapsed(),
            Self::task_model_text(&t.objective, 750),
            Self::task_model_text(&t.next_step, 600),
            a.get_task_budget(),
        );
        if let Some(state) = &t.project_supervision {
            detail = format!(
                "{} · {}\n\n{}\n\n{}\n{}\n\n{}",
                a.get_task_phase(), a.get_task_elapsed(),
                Self::task_model_text(&t.objective, 750),
                a.get_project_usage(), a.get_project_evidence(),
                Self::project_checklist(&state.requirements),
            );
            if !t.next_step.trim().is_empty() {
                detail.push_str(&format!("Próximo passo\n{}\n\n", Self::task_model_text(&t.next_step, 600)));
            }
        }
        if let Some(b) = &t.research_balance {
            detail.push_str(&format!(
                "Orçamento aprovado: {} buscas, {} leituras e ~{} tokens de conteúdo.\nUso registrado: {} buscas, {} leituras e ~{} tokens de conteúdo.\n{}\n\n",
                b.max_searches, b.max_reads, Self::task_portuguese_number(b.max_content_tokens),
                b.searches_used, b.reads_used, Self::task_portuguese_number(b.content_tokens_used),
                Self::research_balance_text(t, a.get_task_research_active()),
            ));
        }
        for (label, items) in [
            ("Hipóteses", &t.contract.assumptions),
            ("Entregáveis", &t.contract.deliverables),
            ("Restrições", &t.contract.constraints),
            ("Critérios", &t.contract.acceptance),
        ] {
            if !items.is_empty() {
                detail.push_str(&format!("{label}:\n"));
                for item in items.iter().take(10) {
                    detail.push_str(&format!("• {}\n", Self::task_model_text(item, 340)));
                }
                detail.push('\n');
            }
        }
        let mut artifact_links = Vec::new();
        if !t.artifacts.is_empty() {
            detail.push_str("Artefatos publicados:\n");
            for item in t.artifacts.iter().take(24) {
                let label = Self::task_model_text(&item.path, 280);
                if label == item.path {
                    artifact_links.push((detail.len() + "• ".len(), item.path.clone()));
                }
                detail.push_str(&format!("• {label} · {} bytes\n", item.bytes));
            }
            detail.push('\n');
        }
        if let Some(verification) = &t.verification {
            detail.push_str(if verification.passed {
                "Verificação registrada:\n"
            } else {
                "Verificação não confirmada:\n"
            });
            for check in verification.checks.iter().take(8) {
                detail.push_str(&format!("• {}\n", Self::task_model_text(check, 340)));
            }
            for limit in verification.limitations.iter().take(8) {
                detail.push_str(&format!("Limite: {}\n", Self::task_model_text(limit, 340)));
            }
            detail.push('\n');
        }
        if t.project_supervision.is_none() || !t.evidence.is_empty() {
            detail.push_str("Fontes abertas · não são confirmação automática\n");
        }
        for source in t.evidence.iter().take(24) {
            if let Some(url) = source["url"]
                .as_str()
                .filter(|url| windows::public_url(url))
            {
                let title = source["title"].as_str().unwrap_or("Fonte lida");
                let domain = source["domain"].as_str().unwrap_or("origem não informada");
                let date = source["date"].as_str().unwrap_or("publicação sem data");
                let fetched = source["fetched_at"]
                    .as_u64()
                    .map_or_else(|| "não informada".into(), Self::source_date);
                let note = source["snippet"].as_str().unwrap_or("");
                let caveat = match (source["conflict"] == true, source["expired"] == true) {
                    (true, true) => " · conflito · data vencida",
                    (true, false) => " · conflito entre fontes",
                    (false, true) => " · data vencida",
                    _ => "",
                };
                detail.push_str(&format!(
                    "\n• {} · {} · {}{caveat}\nColeta: {fetched}\n{}\n{}\n",
                    Self::task_model_text(title, 160),
                    Self::task_model_text(domain, 90),
                    Self::task_model_text(date, 32),
                    Self::task_model_text(url, 700),
                    Self::task_model_text(note, 330),
                ));
            }
        }
        self.link_task_details(a, &detail, &artifact_links);
        a.set_status_text(detail.into());
        a.set_overview_title("Atividade da tarefa".into());
        a.set_page(13);
    }

    fn load_task_view(&mut self, a: &App) -> Result<()> {
        let found = self
            .conversation_key()
            .map_or(Ok(None), |key| task_store::load_latest(&self.root, &key))?;
        self.current_task = found
            .map(|task| task_store::recover(&self.root, task))
            .transpose()?
            .map(|saved| saved.task);
        self.refresh_task_view(a);
        self.tick_activity(a);
        Ok(())
    }

    fn begin_task_record(&mut self, a: &App, prompt: &str) -> Result<task::Task> {
        let existing = self.file.is_some();
        self.reserve_transcript();
        let conversation = self
            .conversation_key()
            .ok_or("Não foi possível vincular a tarefa à conversa.")?;
        let project = chat::safe(&self.folder, ".")?;
        let mut task = task::Task::new(
            format!("{:032}", stamp()),
            conversation,
            project.clone(),
            Self::task_model_text(prompt, 12_000),
            task::Budget::default(),
        )?;
        if a.get_project_mode() {
            task.project_supervision = Some(crate::project_supervisor::State::default());
        }
        let history = self.file.clone().ok_or("Conversa local indisponível.")?;
        if self.revision.is_none() {
            let label = task
                .objective
                .lines()
                .next()
                .unwrap_or("Tarefa local")
                .chars()
                .take(65)
                .collect::<String>();
            let data = serde_json::to_vec(&serde_json::json!({
                "messages": [], "workspace_dir": project, "title": label, "task_shell": true,
            }))?;
            match history::save(&self.root, &history, None, &data) {
                Ok(revision) => self.revision = Some(revision),
                Err(error) => {
                    if !existing {
                        self.file = None;
                    }
                    return Err(error);
                }
            }
        }
        task_store::register(&self.root, &task, &history)?;
        self.list(a)?;
        Ok(task)
    }

    fn resumed_research_budget(t: &task::Task) -> String {
        let Some(b) = &t.research_balance else {
            return "Saldo anterior indisponível: sem novas consultas. Nenhuma cota é restaurada."
                .into();
        };
        let prior_limits = format!(
            "Tetos originais: {} buscas, {} leituras e ~{} tokens de conteúdo.",
            b.max_searches,
            b.max_reads,
            Self::task_portuguese_number(b.max_content_tokens),
        );
        if t.research_stage == task::ResearchStage::Consolidation
            || b.searches_remaining == 0
            || b.reads_remaining == 0
            || b.content_tokens_remaining == 0
        {
            return format!(
                "Sem novos GETs: só notas e organização das fontes já abertas. {prior_limits}"
            );
        }
        format!(
            "Saldo remanescente registrado: até {} buscas, {} leituras e ~{} tokens de conteúdo, antes da conferência. O perfil atual pode reduzi-lo; não repõe a cota. {prior_limits}",
            b.searches_remaining,
            b.reads_remaining,
            Self::task_portuguese_number(b.content_tokens_remaining),
        )
    }

    fn review_resume(&mut self, a: &App) -> Result<()> {
        if a.get_busy() || a.get_page() != 0 || !a.get_online() || self.missing.is_some() {
            return Err("Para retomar, vincule a pasta original e ligue o motor local.".into());
        }
        let conversation = self
            .conversation_key()
            .ok_or("Abra a conversa original da tarefa.")?;
        let saved = task_store::load_latest(&self.root, &conversation)?
            .ok_or("Não há registro de tarefa neste histórico.")?;
        let saved = task_store::recover(&self.root, saved)?;
        if !matches!(
            saved.task.phase,
            task::Phase::Paused | task::Phase::Interrupted | task::Phase::AwaitingInput
        ) {
            return Err("Esta tarefa não está pausada nem interrompida.".into());
        }
        let text = format!(
            "Objetivo: {}\nPróximo passo: {}\n\nPasta vinculada: {}\nEtapas já usadas: {} · Artefatos registrados: {}\n\nO estado será conferido antes da inferência. A retomada usa Agente e não recupera autorizações anteriores. Escritas, comandos, servidor e rede continuam sujeitos às revisões da sessão.",
            Self::task_model_text(&saved.task.objective, 600),
            Self::task_model_text(&saved.task.next_step, 500),
            saved.task.project.display(),
            saved.task.usage.steps,
            saved.task.artifacts.len(),
        );
        if saved.task.project_supervision.is_some() {
            let preview = format!("{text}\n\nO Projeto Autônomo retoma sem pesquisa na Internet.");
            self.present_review(a, Review::TaskResume(Box::new(TaskStart {
                resume: Some(saved),
                research: None,
            })), preview);
            return Ok(());
        }
        let research_finished = saved.task.has_finished_research();
        let was_closed_public = saved.task.research_record.as_ref().is_some_and(|r|
            r["current_turn"]["plan"]["closed_public_queries"] == true);
        let mut request = TaskStart {
            resume: Some(saved),
            research: None,
        };
        let mut preview = text;
        let auto_resume = self.session.auto_research() && was_closed_public;
        let level = if auto_resume { InternetLevel::Fast } else { self.session.internet_level() };
        if research_finished {
            preview.push_str("\n\nA pesquisa já foi fechada. A síntese usará o registro local sem novas consultas.");
        } else if auto_resume || (a.get_task_research_armed() && level != InternetLevel::Off && !was_closed_public) {
            let t = &request
                .resume
                .as_ref()
                .ok_or("Registro de retomada ausente.")?
                .task;
            let objective = t.objective.as_str();
            let plan = if auto_resume {
                crate::auto_policy::suggest(objective).ok_or("Não foi possível reconstruir um plano público seguro. Retome sem rede.")?
            } else { research::Plan::new(objective, task::is_creative_research(objective))? };
            let previous_research = t.research_pending
                || t.research_record.is_some()
                || t.research_balance.is_some()
                || t.research_stage != task::ResearchStage::None;
            let research_preview = if previous_research {
                plan.preview_resume(&Self::resumed_research_budget(t))
            } else {
                plan.preview(level)
            };
            preview = format!("{research_preview}\n\n{text}", text = preview);
            request.research = Some((plan, level));
        } else if request
            .resume
            .as_ref()
            .is_some_and(|saved| saved.task.research_pending)
        {
            preview.push_str("\n\nPesquisa pendente. Esta revisão não autoriza consultas. Para retomar a pesquisa, volte e marque Pesquisa autônoma.");
        }
        self.present_review(a, Review::TaskResume(Box::new(request)), preview);
        Ok(())
    }

    fn finish_task_turn(
        &mut self,
        a: &App,
        result: std::result::Result<task::Outcome, String>,
    ) -> Result<()> {
        if !self.task_running {
            return Ok(());
        }
        self.task_running = false;
        self.task_started = None;
        self.activity_stopped();
        self.session.web.clear();
        a.set_task_research_active(false);
        let canceled = self.cancel.load(Ordering::Acquire);
        let elapsed = a.get_task_elapsed();
        match result {
            Ok(task::Outcome::Complete(answer))
                if !canceled
                    && self
                        .current_task
                        .as_ref()
                        .is_some_and(|t| t.phase == task::Phase::Completed) =>
            {
                self.refresh_task_view(a);
                return self.on(a, Event::Done(Ok(answer)));
            }
            value => {
                self.session.web.panel_finished(None);
                if a.get_research_panel_open(){self.refresh_research_panel(a);a.set_research_panel_active(false);}
                self.worker = None;
                self.connection.stop();
                self.generation = self.generation.wrapping_add(1);
                self.pending_tools.clear();
                self.pending_sources.clear();
                self.pending_articles.clear();
                self.pending_reasoning.clear();
                self.pending_telemetry = None;
                self.pending_checkpoint = None;
                a.set_busy(false);
                a.set_working(false);
                a.set_cycle("".into());
                let msg = if canceled {
                    if let Some(task) = &mut self.current_task
                        && !matches!(task.phase, task::Phase::Completed | task::Phase::Failed)
                    {
                        task.phase = task::Phase::Interrupted;
                    }
                    "Interrompido. Ações já registradas foram mantidas; retomar exige nova confirmação.".to_owned()
                } else {
                    match value {
                        Ok(task::Outcome::Paused(note) | task::Outcome::Awaiting(note)) => note,
                        Ok(task::Outcome::Complete(_)) => "A conclusão não tinha evento de verificação; a resposta não foi gravada.".into(),
                        Err(error) => {
                            if let Some(task) = &mut self.current_task
                                && matches!(task.phase, task::Phase::Understanding | task::Phase::Planned | task::Phase::Researching | task::Phase::Consolidating | task::Phase::Synthesizing | task::Phase::Executing | task::Phase::Verifying)
                            {
                                task.phase = task::Phase::Interrupted;
                            }
                            format!("Tarefa interrompida: {error}")
                        }
                    }
                };
                a.set_note(Self::task_model_text(&msg, 460).into());
                self.display(a, None);
                self.refresh_task_view(a);
                if self.current_task.is_none() {
                    a.set_task_elapsed(elapsed);
                }
                if self.exiting {
                    self.command(a, Cmd::Quit, "Encerrando o servidor.");
                }
            }
        }
        Ok(())
    }

    fn start_turn(&mut self, a: &App, prompt: String, replacing: bool) -> Result<()> {
        self.start_turn_scoped(a, prompt, replacing, TaskStart::default())
    }

    fn start_turn_scoped(
        &mut self,
        a: &App,
        prompt: String,
        replacing: bool,
        request: TaskStart,
    ) -> Result<()> {
        self.start_turn_input(a,prompt,replacing,request,None)
    }
    fn start_turn_input(&mut self,a:&App,prompt:String,replacing:bool,mut request:TaskStart,image:Option<Arc<vision::Selected>>) -> Result<()> {
        let project_mode = request.resume.as_ref().map_or_else(
            || a.get_project_mode(),
            |saved| saved.task.project_supervision.is_some(),
        );
        if project_mode && request.research.is_some() {
            return Err("O Projeto Autônomo não usa pesquisa na Internet. Envie o objetivo novamente sem o plano de pesquisa.".into());
        }
        if project_mode && image.is_some() {
            return Err("Projeto Autônomo não aceita imagens. Remova o anexo ou mude para Só Chat para usá-lo.".into());
        }
        if image.is_some() && (replacing || a.get_agent() || !self.session.engine.is_basalt() || !a.get_vision_ready()) {
            return Err("Use o Chat com o motor Basalt local e visão ativada.".into());
        }
        if !a.get_online() {
            return Err(if self.session.engine.is_basalt() {
                "Basalt offline."
            } else {
                "Motor local offline."
            }
            .into());
        }
        if prompt.trim().is_empty() || a.get_busy() || a.get_page() != 0 {
            return Ok(());
        }
        if replacing && !self.can_replace_last(a) {
            return Err("Só é possível substituir a última troca de mensagens do Chat.".into());
        }
        let accepted = Instant::now();
        let agent = a.get_agent();
        let cycles = if agent && a.get_looping() {
            Some(chat::cycles(
                a.get_cycles()
                    .trim()
                    .parse()
                    .map_err(|_| "Informe de 1 a 10 ciclos.")?,
            )?)
        } else {
            None
        };
        let auto = !project_mode && self.session.auto_research();
        let level = if project_mode { InternetLevel::Off } else if auto { InternetLevel::Fast } else { self.session.internet_level() };
        let catalog = auto && self.session.catalog_research();
        let mut auto_proposal = if auto && !task::local_audit(&prompt) && image.is_none() && cycles.is_none()
            && !self.session.plan && request.research.is_none() && request.resume.is_none()
            && (!agent || self.missing.is_none()) {
            if catalog { crate::auto_policy::catalog_plan(&prompt) }
            else { crate::auto_policy::suggest(&prompt) }
        } else { None };
        // Only a fresh Send from the explicitly selected public catalog mode can
        // skip scope review. Durable-task recovery, arbitrary topics and model
        // replies do not enter this branch.
        if catalog && let Some(plan) = auto_proposal.take() {
            request.research = Some((plan, level));
        }
        // Resolve only local implementation intent after web decisions. Never
        // pass old conversation text to the automatic public query planner.
        let prompt = if agent && !replacing && !self.session.plan && !self.history_root_unbound
            && self.missing.is_none() && request.resume.is_none() && request.research.is_none()
            && !a.get_task_research_armed() && cycles.is_none() && self.file.is_some()
        {
            task::site_followup(&prompt, &self.history)
                .map(|goal| format!("{goal}\n\nConfirmação do usuário: {prompt}")).unwrap_or(prompt)
        } else { prompt };
        let intent = task::intent(&prompt);
        let durable = agent
            && !self.session.plan
            && self.missing.is_none()
            && cycles.is_none()
            && (project_mode || task::local_audit(&prompt) || intent != task::Intent::Answer
                || request.resume.is_some()
                || request.research.is_some()
                || a.get_task_research_armed() || auto_proposal.is_some());
        let manual_proposal = !project_mode && !auto && durable && request.resume.is_none()
            && request.research.is_none() && a.get_task_research_armed() && level != InternetLevel::Off;
        if let Some(plan) = if manual_proposal {
            Some(research::Plan::new(&prompt, task::is_creative_research(&prompt))?)
        } else { auto_proposal } {
            let preview = plan.preview(level);
            self.present_review(
                a,
                Review::Research(Box::new(ResearchChoice {
                    agent, replacing,
                    project: self.folder.clone(),
                    prompt,
                    plan,
                    level,
                })),
                preview,
            );
            return Ok(());
        }
        let TaskStart { resume, research } = request;
        let web_turn = web::Turn::new(self.root.clone());
        #[cfg(feature = "qa")]
        if self.testing && catalog { web_turn.deny_fixture_public_network(); }
        web_turn.set_research_level(if auto && research.is_none() { InternetLevel::Off } else { level });
        let auto_chat = !agent && research.as_ref().is_some_and(|(plan,_)| plan.public_queries().is_some());
        let authorized = research.is_some();
        if let Some((plan, grant_level)) = research {
            if (!durable && !auto_chat) || grant_level != level || level == InternetLevel::Off || (auto != plan.public_queries().is_some()) {
                return Err("O modo de Internet mudou; revise novamente a pesquisa.".into());
            }
            if catalog { web_turn.activate_catalog(plan, grant_level)?; }
            else { web_turn.activate(plan, grant_level)?; }
        }
        let durable_task = if durable {
            Some(match &resume {
                Some(saved) => saved.task.clone(),
                None => self.begin_task_record(a, &prompt)?,
            })
        } else {
            None
        };
        let verifier = a.get_verifier().to_string();
        if cycles.is_some() {
            a.set_cycle("Loop · Backup…".into());
            a.set_snapshot_path("".into());
        }
        let root = self.root.clone();
        let checkpoint = if agent && !self.session.plan && self.missing.is_none() {
            self.reserve_transcript();
            let key = self
                .conversation_key()
                .ok_or("Não foi possível reservar a conversa para os checkpoints.")?;
            Some(checkpoint::Turn::new(&root, &self.folder, &key)?)
        } else {
            None
        };
        let mut history = self.prompt_history();
        if replacing {
            history.truncate(history.len().saturating_sub(2));
        }
        self.sent_at = windows::local_time();
        self.connection = Default::default();
        self.prompt = durable_task
            .as_ref()
            .map_or_else(|| prompt.clone(), |task| task.objective.clone());
        self.cancel = Arc::new(AtomicBool::new(false));
        self.replacing = replacing;
        self.editing_last = false;
        let image_region=self.image_region;
        self.image_in_flight = image.is_some();
        if image.is_some(){self.prompt=format!("{} {}\n{}",vision::RECEIPT,vision::REGIONS[image_region],prompt); self.clear_image(a);}
        self.pending_chat = !agent;
        self.pending_checkpoint = checkpoint.clone();
        self.pending_tools.clear();
        self.pending_sources.clear();
        self.pending_articles.clear();
        self.pending_telemetry = None;
        self.pending_reasoning.clear();
        self.pending_solution = None;
        self.pending_skill = None;
        a.set_busy(true);
        a.set_working(true);
        a.set_draft("".into());
        self.task_running = durable_task.is_some();
        self.begin_activity(
            agent,
            durable_task
                .as_ref()
                .map_or_else(activity::Trail::default, |task| task.trail.clone()),
        );
        if let Some(t) = &durable_task {
            self.task_started = Some((Instant::now(), t.usage.elapsed_ms));
            self.current_task = Some(t.clone());
        }
        a.set_task_research_active(authorized);
        self.refresh_task_view(a);
        a.set_conversation_view(0);
        let tools = crate::response_metrics::mode();
        // Compound jobs may run multiple generations and transform the returned text.
        // Do not label an inner call as their final response or infer a finish reason.
        let direct = !agent && !auto_chat && image.is_none() && durable_task.is_none() && cycles.is_none();
        self.b4.pending = if direct && (tools.inspector || tools.verifier) {
            self.b4.next_turn = self.b4.next_turn.wrapping_add(1);
            Some(B4Turn::accepted(self.b4.next_turn, accepted))
        } else { None };
        self.display(a, Some("…"));
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        let profile = a.get_profile().to_string();
        let effort = a.get_effort().to_string();
        self.session.web = web_turn;
        self.refresh_research_panel(a);
        let mut session = self.session.clone();
        session.checkpoint = checkpoint;
        let task = chat::Chat {
            session,
            connection: self.connection.clone(),
            detached: self.missing.is_some(),
            tx: tx.clone(),
            folder: self.folder.clone(),
            cancel: self.cancel.clone(),
        };
        thread::spawn(move || {
            if let Some(record) = durable_task {
                let task_state = resume.as_ref().map_or_else(
                    || Ok(record.clone()),
                    |saved| {
                        task_store::resume(
                            &root,
                            saved,
                            &record.conversation,
                            &task.folder,
                            &task.cancel,
                        )
                    },
                );
                let result = task_state
                    .and_then(|record| {
                        if record.project_supervision.is_some() {
                            task.run_project_task(&history, &root, (&profile, &effort), record)
                        } else {
                            task.run_task(&history, &root, (&profile, &effort), record)
                        }
                    })
                    .map_err(|err| err.to_string());
                let _ = tx.send(Event::TaskDone(result));
                return;
            }
            let result = if auto_chat {
                task.run_public_chat(&history, &prompt, &root, (&profile, &effort))
            } else if let Some(img)=image {task.run_image(&img,&prompt,&effort,image_region)} else if let Some(n) = cycles {
                task.continuous(history, &prompt, &root, (&profile, &effort), &verifier, n)
            } else {
                task.run(&history, &prompt, agent, &root, (&profile, &effort), false)
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(Event::Done(result));
        });
        Ok(())
    }

    fn push_pair(&mut self, pair: PairData) {
        self.history.extend(pair.text);
        self.timestamps.extend(pair.timestamps);
        self.tools.push(pair.tools);
        self.sources.push(pair.sources);
        self.articles.push(pair.articles);
        self.telemetry.push(pair.telemetry);
        self.reasoning.push(pair.reasoning);
        self.checkpoints.push(pair.checkpoint);
        self.chat_turns.push(pair.chat);
        self.activities.history.push(pair.trail);
    }

    fn pop_pair(&mut self) -> PairData {
        let answer = self.history.pop().unwrap_or_default();
        let prompt = self.history.pop().unwrap_or_default();
        let end = self.timestamps.pop().flatten();
        let beg = self.timestamps.pop().flatten();
        PairData {
            text: [prompt, answer],
            timestamps: [beg, end],
            tools: self.tools.pop().unwrap_or_default(),
            sources: self.sources.pop().unwrap_or_default(),
            articles: self.articles.pop().unwrap_or_default(),
            telemetry: self.telemetry.pop().flatten(),
            reasoning: self.reasoning.pop().unwrap_or_default(),
            checkpoint: self.checkpoints.pop().flatten(),
            chat: self.chat_turns.pop().unwrap_or_default(),
            trail: self.activities.history.pop().unwrap_or_default(),
        }
    }

    fn commit_reply(&mut self, a: &App, answer: String) -> Result<bool> {
        let replacing = std::mem::take(&mut self.replacing);
        let final_index = if replacing { self.history.len().saturating_sub(1) } else { self.history.len() + 1 };
        let mut metrics = self.b4.pending.take();
        let had_first = metrics.as_ref().is_some_and(|turn| turn.first_applied.is_some());
        // The last model row is the only previous snapshot; do not retain a second copy.
        let final_changed = metrics.is_some() && crate::response_metrics::mode().inspector && !answer.trim().is_empty() && (!had_first || a.get_turns()
            .row_data(final_index).is_none_or(|old| old.body.as_str() != answer));
        let rollback = replacing.then(|| self.pop_pair());
        let checkpoint = self.pending_checkpoint.take().and_then(|turn| turn.id());
        let new = PairData {
            text: [self.prompt.clone(), answer],
            timestamps: [Some(self.sent_at.clone()), Some(windows::local_time())],
            tools: std::mem::take(&mut self.pending_tools),
            sources: std::mem::take(&mut self.pending_sources),
            articles: std::mem::take(&mut self.pending_articles),
            telemetry: self.pending_telemetry.take(),
            reasoning: std::mem::take(&mut self.pending_reasoning),
            checkpoint,
            chat: self.pending_chat,
            trail: std::mem::take(&mut self.activities.pending),
        };
        self.push_pair(new);
        if !self.testing {
            self.reserve_transcript();
            if let Err(e) = self.save_history() {
                if let Some(original) = rollback {
                    self.pop_pair();
                    self.push_pair(original);
                }
                self.display(a, None);
                return Err(e);
            }
        }
        self.display(a, None);
        if let Some(mut turn) = metrics.take() {
            let ended = Instant::now();
            if final_changed { turn.applied(ended); }
            self.b4.insert(B4Reply { conversation: self.b4_conversation(), row: final_index, turn, ended, stopped: false });
        } else if replacing {
            let key = self.b4_conversation();
            self.b4.replies.retain(|r| r.row != final_index || r.conversation != key);
        }
        if !self.testing {
            self.list(a)?;
        }
        Ok(replacing)
    }

    fn remember_interrupted_write(&mut self, a: &App, status: &str) -> Result<bool> {
        if self
            .pending_checkpoint
            .as_ref()
            .and_then(checkpoint::Turn::id)
            .is_none()
        {
            self.pending_checkpoint = None;
            self.editing_last = std::mem::take(&mut self.replacing)
                && self.last_user() != Some(self.prompt.as_str());
            self.pending_telemetry = None;
            self.pending_reasoning.clear();
            return Ok(false);
        }
        self.pending_reasoning.clear();
        self.pending_telemetry = None;
        self.commit_reply(a, format!("{status} Algumas edições ou gravações já tinham sido concluídas. Você pode revisar o checkpoint deste turno."))?;
        Ok(true)
    }

    fn restore_turn(&mut self, a: &App, row: i32) -> Result<()> {
        if a.get_busy() || a.get_page() != 0 || self.missing.is_some() || row <= 0 || row % 2 != 1 {
            return Ok(());
        }
        let turn = row as usize / 2;
        let Some(id) = self.checkpoints.get(turn).and_then(|entry| entry.clone()) else {
            return Ok(());
        };
        let Some(conversation) = self.file.clone() else {
            return Ok(());
        };
        let key = self
            .conversation_key()
            .ok_or("Conversa sem chave de checkpoint.")?;
        let folder = self.folder.clone();
        let root = self.root.clone();
        self.start_xray(
            a,
            9,
            "Preparando a prévia de restauração…",
            XrayKind::ReadOnly,
            move |cancel| {
                if cancel.load(Ordering::Acquire) {
                    return Err("Prévia cancelada.".into());
                }
                let plan = checkpoint::preview(&root, &folder, &key, &id)?;
                Ok(XrayOutcome::Checkpoint(Box::new(CheckpointReview {
                    folder,
                    conversation,
                    turn,
                    id,
                    plan,
                })))
            },
        )?;
        a.set_overview_title("Checkpoint · Prévia".into());
        Ok(())
    }

    fn checkpoint_matches(&self, review: &CheckpointReview) -> bool {
        self.missing.is_none()
            && self.folder == review.folder
            && self.file.as_ref() == Some(&review.conversation)
            && self.checkpoints.get(review.turn).and_then(Option::as_ref) == Some(&review.id)
    }
    fn prompt_history(&self) -> Vec<String> {
        let mut h = self.history.clone();
        for (answer, tools) in h.iter_mut().skip(1).step_by(2).zip(&self.tools) {
            for t in tools {
                answer.push_str(&format!("\nFerramenta: {t}"))
            }
        }
        crate::long::apply_manual(h, self.compact_pairs)
    }
    fn save_history(&mut self) -> Result<()> {
        if let Some(path) = &self.file {
            let data = Transcript::encode(
                &self.history,
                self.missing.as_ref().unwrap_or(&self.folder),
                &self.tools,
                &self.timestamps,
                self.compact_pairs,
                &self.meta,
                PersistedTurns {
                    sources: &self.sources,
                    telemetry: &self.telemetry,
                    checkpoints: &self.checkpoints,
                    chat_turns: &self.chat_turns,
                    trails: &self.activities.history,
                    interrupted_trail: Some(&self.activities.interrupted),
                },
            )?;
            let old_revision = self.revision;
            let new_revision = history::save(&self.root, path, old_revision, &data)?;
            self.b4.rebind(path, old_revision, new_revision);
            self.revision = Some(new_revision);
        }
        Ok(())
    }
    fn list(&mut self, a: &App) -> Result<()> {
        self.catalog = history::list(&self.root)?;
        self.filter_rows(a);
        self.refresh_recent(a);
        self.refresh_conversation(a);
        Ok(())
    }
    fn filter_rows(&mut self, a: &App) {
        self.filter = a.get_filter().to_string();
        self.paths.clear();
        let mut titles = vec![];
        let mut pins = vec![];
        a.set_active(-1);
        for row in self.catalog.iter().filter(|row| row.matches(&self.filter)) {
            if Some(&row.file) == self.file.as_ref() {
                a.set_active(titles.len() as i32)
            }
            titles.push(SharedString::from(row.label.as_str()));
            pins.push(row.meta.pinned);
            self.paths.push(row.file.clone());
        }
        a.set_titles(ModelRc::new(VecModel::from(titles)));
        a.set_pins(ModelRc::new(VecModel::from(pins)));
    }
    fn manage(&mut self, a: &App, op: &str) -> Result<()> {
        let Some(entry) = self.managing.clone() else {
            return Ok(());
        };
        let current = self.file.as_ref() == Some(&entry.file);
        if current
            && Some(entry.revision) != self.revision
            && matches!(op, "pin" | "save-name" | "confirm-delete")
        {
            return Err(
                "A conversa foi alterada fora do aplicativo. Reabra a conversa antes de alterá-la."
                    .into(),
            );
        }
        match (a.get_page(), op) {
            (4, "rename") => {
                a.set_page(5);
                a.invoke_focus_title();
                return Ok(());
            }
            (4, "delete") => {
                a.set_page(6);
                return Ok(());
            }
            (4, "pin") | (5, "save-name") => {
                let mut meta = entry.meta.clone();
                if op == "pin" {
                    meta.pinned = !meta.pinned
                } else {
                    let title = a
                        .get_edited_title()
                        .trim()
                        .chars()
                        .take(160)
                        .collect::<String>();
                    meta.title = (!title.is_empty()).then_some(title);
                }
                let revision = history::update(&self.root, &entry, &meta)?;
                if current {
                    self.revision = Some(revision);
                    self.meta = meta
                }
            }
            (6, "confirm-delete") => {
                history::remove(&self.root, &entry, true)?;
                if current {
                    self.managing = None;
                    a.set_page(0);
                    return self.change(a, None);
                }
            }
            (_, "reject") => {}
            _ => return Ok(()),
        }
        self.managing = None;
        a.set_page(0);
        self.list(a)
    }
    fn display(&mut self, a: &App, partial: Option<&str>) {
        self.b4.view_epoch = self.b4.view_epoch.wrapping_add(1);
        a.set_b4_view_epoch(self.b4.view_epoch);
        let key = self.b4_conversation();
        a.set_b4_interrupted(self.b4.last_interrupt.as_ref().is_some_and(|r| r.conversation == key));
        let history_len = if self.replacing && partial.is_some() {
            self.history.len().saturating_sub(2)
        } else {
            self.history.len()
        };
        let mut t: Vec<Turn> = self.history[..history_len]
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let sources = if i.is_multiple_of(2) {
                    &[][..]
                } else {
                    self.sources
                        .get(i / 2)
                        .map(Vec::as_slice)
                        .unwrap_or_default()
                };
                let mut row = turn(
                    i,
                    x,
                    self.timestamps.get(i).and_then(|t| t.as_deref()),
                    sources,
                );
                if !row.mine {
                    let n = i / 2;
                    if let Some(cards) = self.articles.get(n) {
                        row.articles = public_article_rows(i, sources, cards);
                    }
                    if let Some(Some(telemetry)) = self.telemetry.get(n) {
                        row.metrics = telemetry.label(sources.len()).into();
                        if let Some(ms) = telemetry.reasoning_ms.filter(|&ms| ms > 0) {
                            row.reasoning_label = format!("Pensou por {:.1} s", ms as f64 / 1000.0)
                                .replace('.', ",")
                                .into();
                        }
                    } else if !sources.is_empty() {
                        row.metrics = format!("{} fonte(s)", sources.len()).into();
                    }
                    if let Some(reasoning) = self.reasoning.get(n) {
                        row.reasoning = reasoning.as_str().into();
                    }
                    row.can_restore = self.missing.is_none()
                        && self.checkpoints.get(n).is_some_and(Option::is_some);
                }
                row
            })
            .collect();
        self.link_history(&mut t);
        if let Some(part) = partial {
            t.push(turn(0, &self.prompt, Some(&self.sent_at), &[]));
            let mut reply = turn(1, part, None, &[]);
            if matches!(part.trim(), "" | "…" | "...") {
                reply.body = "".into();
                reply.blocks = ModelRc::default();
            }
            t.push(reply)
        }
        a.set_turns(ModelRc::new(VecModel::from(t)));
        a.set_can_copy_last(self.history.len() >= 2 && self.history.len().is_multiple_of(2));
        self.refresh_conversation(a);
        if partial.is_none() {
            self.refresh_shell_view(a);
        }
        if a.get_conversation_view() == 0 {
            Self::scroll_down(a);
        }
    }
    fn scroll_down(a: &App) {
        let weak = a.as_weak();
        slint::Timer::single_shot(Duration::from_millis(30), move || {
            if let Some(a) = weak.upgrade() {
                a.invoke_down()
            }
        });
    }
    fn usable_basalt(path: &Path) -> bool {
        windows::regular(&path.join("bin/basalt.exe"))
            .and_then(|f| f.metadata())
            .is_ok_and(|meta| meta.len() > 0)
            && windows::regular(&engine::config(path)).is_ok()
    }
    fn refresh_engine_ui(&self, a: &App) {
        let profile = &self.session.engine;
        // Keep the server alias for API calls. Display only the configured file stem.
        let model = (self.engine_ready && profile.is_basalt()).then(|| {
            use std::io::Read;
            let mut data = String::new();
            windows::regular(&engine::config(profile.managed_root(&self.root))).ok()?
                .take(256 * 1024).read_to_string(&mut data).ok()?;
            let cfg: Value = serde_json::from_str(data.trim_start_matches('\u{feff}')).ok()?;
            let selected = cfg["models"].as_array()?.iter()
                .find(|item| item["alias"].as_str() == Some(profile.model()))?;
            let label = Path::new(selected["model"].as_str()?).file_stem()?.to_str()?;
            (!label.is_empty() && !label.chars().any(char::is_control)).then(||label.to_owned())
        }).flatten();
        a.set_active_model(if self.engine_ready {
            model.as_deref().unwrap_or_else(||profile.model()).into()
        } else {"Sem modelo".into()});
        a.set_engine_ready(self.engine_ready);
        a.set_engine_managed(self.engine_ready && profile.is_basalt());
        a.set_engine_name(
            if self.engine_ready {
                profile.kind().label()
            } else {
                "Sem motor"
            }
            .into(),
        );
    }
    fn open_engine(&mut self, a: &App, onboarding: bool) {
        let profile = &self.session.engine;
        a.set_engine_kind(profile.kind().index());
            a.set_found_models(ModelRc::default());
            a.set_selecting_model(false);
        a.set_engine_endpoint(profile.endpoint().into());
        a.set_engine_model(profile.model().into());
        a.set_engine_folder("".into());
        self.engine_folder_pick = if profile.is_basalt() {
            let base = profile.managed_root(&self.root);
            Self::usable_basalt(base).then(|| base.to_owned())
        } else {
            None
        };
        if let Some(base) = &self.engine_folder_pick {
            a.set_engine_folder(base.to_string_lossy().as_ref().into());
        }
        a.set_engine_onboarding(onboarding);
        a.set_engine_feedback(
            if onboarding {
                "Basalt não encontrado. Escolha uma instalação existente ou um servidor no seu PC."
            } else {
                "Selecione um motor. Testar não salva a configuração."
            }
            .into(),
        );
        a.set_engine_testing(false);
        a.set_page(11);
    }
    fn selected_engine(&self, a: &App) -> Result<engine::EngineProfile> {
        let kind = engine::EngineKind::from_index(a.get_engine_kind());
        let endpoint = a.get_engine_endpoint();
        let model = a.get_engine_model();
        let is_basalt = kind == engine::EngineKind::Basalt;
        let profile = engine::EngineProfile::new(
            kind,
            (!is_basalt && !endpoint.trim().is_empty()).then_some(endpoint.as_str()),
            (!is_basalt && !model.trim().is_empty()).then_some(model.as_str()),
            None,
        )?;
        if profile.is_basalt() {
            let folder = self
                .engine_folder_pick
                .as_ref()
                .ok_or("Escolha a pasta de uma instalação existente do Basalt.")?;
            if !Self::usable_basalt(folder) {
                return Err(
                    "A pasta não contém o executável e a configuração válidos do Basalt.".into(),
                );
            }
            return profile.with_basalt_root(folder);
        }
        Ok(profile)
    }
    fn engine_action(&mut self, a: &App, op: &str) -> Result<()> {
        if matches!(op, "reject" | "engine-skip") {
            self.engine_probe = self.engine_probe.wrapping_add(1);
            a.set_engine_testing(false);
            a.set_page(0);
            if !self.engine_ready {
                a.set_note(
                    "Você pode selecionar um motor no menu lateral. Nenhum servidor foi iniciado."
                        .into(),
                );
            }
            return Ok(());
        }
        if a.get_engine_testing() {
            return Ok(());
        }
        let selected = match op {
            "engine-basalt" => Some(0),
            "engine-llama" => Some(1),
            "engine-ollama" => Some(2),
            "engine-lmstudio" => Some(3),
            "engine-custom" => Some(4),
            _ => None,
        };
        if let Some(index) = selected {
            if a.get_engine_kind() != index {
                let kind = engine::EngineKind::from_index(index);
                a.set_engine_kind(index);
            a.set_found_models(ModelRc::default());
            a.set_selecting_model(false);
                a.set_engine_endpoint(kind.default_endpoint().into());
                a.set_engine_model("".into());
                a.set_engine_feedback(
                    "Configuração em edição. Teste a conexão antes de salvar, se desejar.".into(),
                );
            }
            return Ok(());
        }
        if op == "engine-folder" {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                if !Self::usable_basalt(&folder) {
                    a.set_engine_feedback("Esta pasta não contém bin/basalt.exe e a configuração do Basalt. Escolha outra pasta ou outro motor.".into());
                    return Ok(());
                }
                let folder = folder.canonicalize()?;
                a.set_engine_folder(folder.to_string_lossy().as_ref().into());
                self.engine_folder_pick = Some(folder);
                a.set_engine_feedback("Instalação encontrada. Testar consulta o serviço existente; não liga o Basalt.".into());
            }
            return Ok(());
        }
        if !matches!(op, "engine-test" | "engine-save") {
            return Ok(());
        }
        let profile = match self.selected_engine(a) {
            Ok(profile) => profile,
            Err(error) => {
                a.set_engine_feedback(error.to_string().into());
                return Ok(());
            }
        };
        if op == "engine-test" {
            a.set_found_models(ModelRc::default());
            a.set_selecting_model(false);
            self.engine_probe = self.engine_probe.wrapping_add(1);
            let ticket = self.engine_probe;
            a.set_engine_testing(true);
            a.set_engine_feedback("Testando conexão com o serviço local…".into());
            let tx = self.tx.clone();
            if let Err(err) = thread::Builder::new()
                .name("engine-probe".into())
                .spawn(move || {
                    let result = if profile.is_basalt() {
                        profile.health().and_then(|_| profile.models())
                    } else {
                        profile.models()
                    }
                    .map_err(|e| e.to_string());
                    let _ = tx.send(Event::EngineProbe(ticket, result));
                })
            {
                a.set_engine_testing(false);
                a.set_engine_feedback(format!("Não foi possível iniciar o teste: {err}").into());
            }
            return Ok(());
        }
        if let Err(error) = profile.save(&self.root) {
            a.set_engine_feedback(format!("A configuração anterior foi mantida: {error}").into());
            return Ok(());
        }
        let was_managed = self.engine_ready && self.session.engine.is_basalt();
        self.engine_ready = true;
        self.clear_image(a);
        a.set_vision_ready(false);
        self.engine_epoch = self.engine_epoch.wrapping_add(1);
        self.session.engine = profile.clone();
        if let Ok(mut snapshot) = self.engine_health.lock() {
            *snapshot = Some(LiveEngine {
                epoch: self.engine_epoch,
                profile: profile.clone(),
            });
        }
        self.generation = self.generation.wrapping_add(1);
        a.set_online(false);
        a.set_loaded(false);
        self.refresh_engine_ui(a);
        a.set_model_starting(false);
        a.set_status("Verificando motor".into());
        a.set_page(0);
        if profile.is_basalt() {
            self.command(
                a,
                Cmd::SetRoot(profile.managed_root(&self.root).to_owned()),
                "Motor salvo. Use Ligar Basalt para iniciar, se estiver desligado.",
            );
        } else if was_managed {
            self.command(
                a,
                Cmd::Detach,
                "Motor externo salvo. O Gume não inicia nem controla esse serviço.",
            );
        } else {
            a.set_note("Motor salvo. Inicie seu servidor local, se estiver desligado.".into());
        }
        self.refresh_conversation(a);
        Ok(())
    }
    fn apply_engine_health(a: &App, health: &Value) {
        a.set_online(!health.is_null());
        a.set_vision_ready(health["service"]=="basalt" && health["images"]==true);
        a.set_loaded(health["loaded"] == true);
        a.set_model_starting(
            health["loading"] == true
                || matches!(health["status"].as_str(), Some("starting" | "loading")),
        );
        a.set_status(if health.is_null() {
            "Motor offline".into()
        } else {
            engine::label(health).into()
        });
    }
    fn mcp_writable(&self, a: &App) -> bool {
        self.xray_available(a) && !self.session.plan
    }
    fn mcp_report(install: &Path, project: &Path, manager: &mcp::Manager) -> Result<String> {
        let state = manager.status(project);
        let known = mcp::detect(install, project)?;
        if known.is_empty() {
            return Ok(format!(
                "{state}\n\nNenhum servidor habilitado em mcp_servers.json. Ausente ou desativado é o padrão. Nada inicia automaticamente."
            ));
        }
        let names = known
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        Ok(format!(
            "{state}\n\nHabilitados na configuração: {names}\nUse /mcp reload <nome> para revisar e iniciar um servidor na pasta atual."
        ))
    }
    fn mcp_command(&mut self, a: &App, argument: &str) -> Result<()> {
        let (op, name) = argument
            .split_once(char::is_whitespace)
            .unwrap_or((argument, ""));
        let name = name.trim();
        if !matches!(op, "" | "status" | "reload" | "off") || (!name.is_empty() && op != "reload") {
            return Err("Use /mcp status, /mcp reload [nome] ou /mcp off.".into());
        }
        if !self.xray_available(a) {
            if op == "reload" {
                return Err(
                    "Use Agente com um projeto vinculado para revisar um servidor MCP.".into(),
                );
            }
            a.set_draft("".into());
            a.set_overview_title("".into());
            a.set_status_text("MCP desligado neste modo. Servidores só podem ser usados no Agente com projeto vinculado.".into());
            a.set_page(12);
            return Ok(());
        }
        let install = self.root.clone();
        let project = self.folder.clone();
        match op {
            "reload" => {
                if !self.mcp_writable(a) {
                    return Err(
                        "Desative Plano antes de revisar a ativação de um servidor MCP.".into(),
                    );
                }
                let old = name.is_empty().then(|| self.session.take_mcp());
                let name = name.to_owned();
                self.start_xray(a, 12, "Recarregando configuração local do MCP…", XrayKind::ReadOnly, move |cancel| {
                    if let Some(old) = old { old.close(); }
                    if cancel.load(Ordering::Acquire) {
                        return Err("Revisão do servidor cancelada.".into());
                    }
                    let mut found = mcp::detect(&install, &project)?;
                    let chosen = if name.is_empty() {
                        if found.len() == 1 { found.pop() } else { None }
                    } else {
                        found.iter().position(|spec| spec.name == name).map(|i| found.remove(i))
                    };
                    if let Some(spec) = chosen {
                        return Ok(XrayOutcome::McpApproval(Box::new(McpStart { install, project, spec })));
                    }
                    if found.is_empty() {
                        return Ok(XrayOutcome::Report("MCP desligado: nenhum servidor habilitado. Configure mcp_servers.json antes de recarregar.".into()));
                    }
                    let choices = found.iter().map(|spec| spec.name.as_str()).collect::<Vec<_>>().join(", ");
                    Ok(XrayOutcome::Report(format!("Nenhum processo iniciado.\n\nServidores habilitados: {choices}\nUse /mcp reload <nome> e revise a autorização individual.")))
                })
            }
            "off" => {
                let old = self.session.take_mcp();
                self.start_xray(
                    a,
                    12,
                    "Encerrando servidores MCP desta conversa…",
                    XrayKind::ReadOnly,
                    move |_| {
                        old.close();
                        Ok(XrayOutcome::Report(
                            "MCP desligado. Nenhum servidor permanecerá autorizado nesta conversa."
                                .into(),
                        ))
                    },
                )
            }
            _ => {
                let manager = self.session.mcp.clone();
                self.start_xray(
                    a,
                    12,
                    "Consultando a configuração MCP…",
                    XrayKind::ReadOnly,
                    move |_| {
                        Self::mcp_report(&install, &project, &manager).map(XrayOutcome::Report)
                    },
                )
            }
        }
    }
    fn xray_available(&self, a: &App) -> bool {
        a.get_agent() && self.missing.is_none()
    }
    fn xray_status(
        project: Option<(&repomap::Cache, &lsp::Manager, &mcp::Manager, &Path)>,
    ) -> String {
        if let Some((map, server, mcp, root)) = project {
            format!(
                "\n\nRepo Map\n{}\nLSP\n{}\nMCP\n{}",
                map.status(),
                server.status(root),
                mcp.status(root),
            )
        } else {
            "\n\nRepo Map, LSP e MCP: disponíveis em Agente com projeto vinculado.".into()
        }
    }
    fn start_xray<F>(
        &mut self,
        a: &App,
        page: i32,
        label: &str,
        kind: XrayKind,
        work: F,
    ) -> Result<()>
    where
        F: FnOnce(&AtomicBool) -> Result<XrayOutcome> + Send + 'static,
    {
        if self.restore_running() {
            return Err("Aguarde a confirmação da restauração em andamento.".into());
        }
        self.xray_ticket = self.xray_ticket.wrapping_add(1);
        let ticket = self.xray_ticket;
        let cancel = Arc::new(AtomicBool::new(false));
        self.xray = Some(XrayTask {
            ticket,
            page,
            cancel: cancel.clone(),
            kind,
        });
        a.set_draft("".into());
        if kind == XrayKind::Restore {
            a.set_busy(true);
            a.set_overview_title("Checkpoint · Restauração".into());
        } else {
            a.set_overview_title("".into());
        }
        a.set_status_text(label.into());
        a.set_page(page);
        a.set_xray_working(true);
        let run = move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&cancel)))
                .map_err(|_| {
                    "O worker foi interrompido sem confirmar o estado final dos arquivos."
                        .to_owned()
                })
                .and_then(|result| result.map_err(|e| e.to_string()))
        };
        if self.testing {
            self.finish_xray(a, ticket, run());
            return Ok(());
        }
        let tx = self.tx.clone();
        if let Err(e) = thread::Builder::new()
            .name("local-xray".into())
            .spawn(move || {
                let result = run();
                let _ = tx.send(Event::XrayDone(ticket, result));
            })
        {
            self.finish_xray(a, ticket, Err(e.to_string()));
        }
        Ok(())
    }
    fn restore_running(&self) -> bool {
        self.xray
            .as_ref()
            .is_some_and(|task| task.kind == XrayKind::Restore)
    }
    fn cancel_xray(&mut self, a: &App) {
        if let Some(task) = self
            .xray
            .as_ref()
            .filter(|task| task.kind == XrayKind::Restore)
        {
            // A mutating task owns the ticket, modal and busy lock until it reports
            // the actual result. Cancel may race commit or initiate rollback.
            task.cancel.store(true, Ordering::Release);
            a.set_busy(true);
            a.set_xray_working(true);
            a.set_status_text("Cancelamento solicitado. Aguarde a confirmação: a restauração pode já ter sido concluída ou estar revertendo alterações. O aplicativo não fechará antes do resultado.".into());
            return;
        }
        if let Some(task) = self.xray.take() {
            task.cancel.store(true, Ordering::Release);
            if task.kind == XrayKind::StartLsp {
                self.session.shutdown_lsp();
            } else if task.kind == XrayKind::StartMcp {
                self.session.shutdown_mcp();
            }
        }
        a.set_xray_working(false);
    }
    fn finish_xray(
        &mut self,
        a: &App,
        ticket: u64,
        outcome: std::result::Result<XrayOutcome, String>,
    ) {
        let Some(task) = self.xray.take_if(|running| running.ticket == ticket) else {
            return;
        };
        a.set_xray_working(false);
        if task.kind == XrayKind::Restore {
            a.set_busy(false);
            a.set_page(task.page);
            a.set_overview_title("Checkpoint · Resultado".into());
            let text = match outcome {
                Ok(XrayOutcome::RestoreComplete(text)) if task.cancel.load(Ordering::Acquire) => {
                    format!("A restauração foi concluída apesar do pedido de cancelamento.\n\n{text}")
                }
                Ok(XrayOutcome::RestoreComplete(text)) => text,
                Err(text) => text,
                Ok(_) => "Restauração sem confirmação do estado final. Confira os arquivos antes de continuar.".into(),
            };
            a.set_status_text(text.into());
            return;
        }
        if a.get_page() != task.page || task.cancel.load(Ordering::Acquire) || self.exiting {
            return;
        }
        match outcome {
            Ok(XrayOutcome::Report(text) | XrayOutcome::RestoreComplete(text)) => {
                a.set_status_text(text.into())
            }
            Ok(XrayOutcome::McpApproval(pending)) => {
                if self.mcp_writable(a)
                    && self.folder == pending.project
                    && self.root == pending.install
                    && self.review.is_none()
                {
                    let text = pending.spec.launch_description();
                    self.present_review(a, Review::McpStart(pending), text);
                }
            }
            Ok(XrayOutcome::Checkpoint(pending)) => {
                if self.checkpoint_matches(&pending) && self.review.is_none() {
                    let text = pending.plan.text().to_owned();
                    self.present_review(a, Review::Checkpoint(pending), text);
                }
            }
            Ok(XrayOutcome::Approval {
                root,
                spec,
                restart,
            }) => {
                if self.xray_available(a) && self.folder == root {
                    let text = chat::lsp_approval_text(&spec, &root);
                    self.present_review(
                        a,
                        Review::LspManual {
                            root,
                            spec,
                            restart,
                        },
                        text,
                    );
                }
            }
            Err(e) => a.set_status_text(format!("Operação local indisponível: {e}").into()),
        }
    }
    fn open_map(&mut self, a: &App, subfolder: &str) -> Result<()> {
        if !self.xray_available(a) {
            return Err("Use /mapa no modo Agente com um projeto vinculado.".into());
        }
        let root = self.folder.clone();
        let map = self.session.repomap.clone();
        let path = if subfolder.is_empty() { "." } else { subfolder }.to_owned();
        self.start_xray(
            a,
            9,
            "Indexando estruturas do projeto…",
            XrayKind::ReadOnly,
            move |cancel| {
                let report = map.map(&root, &path, None, 8_000, cancel)?;
                Ok(XrayOutcome::Report(format!(
                    "{} arquivo(s) • {} símbolo(s) • {} ms\n\n{}",
                    report.files, report.symbols, report.elapsed_ms, report.text
                )))
            },
        )
    }
    fn lsp_status_report(root: &Path, manager: &lsp::Manager, testing: bool) -> String {
        let status = manager.status(root);
        if testing {
            return format!(
                "{status}\n\nServidores: detecção externa desativada na fixture de QA."
            );
        }
        let found = lsp::detect(root);
        if found.is_empty() {
            return format!("{status}\n\nServidores detectados para este projeto: nenhum.");
        }
        let servers = found
            .iter()
            .map(|spec| format!("• {} · {}", spec.name, spec.program.display()))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{status}\n\nServidores detectados para este projeto:\n{servers}")
    }
    fn lsp_command(&mut self, a: &App, sub: &str) -> Result<()> {
        if !matches!(sub, "" | "status" | "on" | "off" | "restart") {
            return Err("Use /lsp [status|on|off|restart].".into());
        }
        if !self.xray_available(a) {
            return Err("Use /lsp no modo Agente com um projeto vinculado.".into());
        }
        let root = self.folder.clone();
        let testing = self.testing;
        match sub {
            "on" | "restart" => {
                let manager = self.session.lsp.clone();
                let restart = sub == "restart";
                self.start_xray(a, 10, "Procurando servidor de linguagem…", XrayKind::ReadOnly, move |cancel| {
                    if cancel.load(Ordering::Acquire) {
                        return Err("Detecção cancelada.".into());
                    }
                    if !restart && manager.active(&root) {
                        return Ok(XrayOutcome::Report(Self::lsp_status_report(&root, &manager, testing)));
                    }
                    #[cfg(feature = "qa")]
                    let spec = if testing {
                        Some(lsp::ServerSpec::demo(&root))
                    } else {
                        lsp::detect(&root).into_iter().next()
                    };
                    #[cfg(not(feature = "qa"))]
                    let spec = lsp::detect(&root).into_iter().next();
                    match spec {
                        Some(spec) => Ok(XrayOutcome::Approval { root, spec: Box::new(spec), restart }),
                        None => Ok(XrayOutcome::Report("Indisponível: nenhum servidor compatível encontrado fora do projeto.".into())),
                    }
                })
            }
            "off" => {
                let manager = self.session.take_lsp();
                self.start_xray(
                    a,
                    10,
                    "Desligando servidor de linguagem…",
                    XrayKind::ReadOnly,
                    move |_| {
                        manager.close();
                        Ok(XrayOutcome::Report(
                            "Desligado. O servidor de linguagem foi encerrado.".into(),
                        ))
                    },
                )
            }
            _ => {
                let manager = self.session.lsp.clone();
                self.start_xray(
                    a,
                    10,
                    "Consultando estado do servidor de linguagem…",
                    XrayKind::ReadOnly,
                    move |_| {
                        Ok(XrayOutcome::Report(Self::lsp_status_report(
                            &root, &manager, testing,
                        )))
                    },
                )
            }
        }
    }
    fn start_confirmed_lsp(
        &mut self,
        a: &App,
        root: PathBuf,
        spec: lsp::ServerSpec,
        restart: bool,
    ) -> Result<()> {
        let old = restart.then(|| self.session.take_lsp());
        let manager = self.session.lsp.clone();
        self.start_xray(
            a,
            10,
            "Iniciando servidor de linguagem autorizado…",
            XrayKind::StartLsp,
            move |cancel| {
                if let Some(old) = old {
                    old.close();
                }
                if cancel.load(Ordering::Acquire) {
                    return Err("Inicialização cancelada.".into());
                }
                manager.start(&root, &spec, cancel)?;
                Ok(XrayOutcome::Report(Self::lsp_status_report(
                    &root, &manager, false,
                )))
            },
        )
    }
    fn knowledge_writable(&self, a: &App) -> bool {
        a.get_agent() && !self.session.plan && self.missing.is_none()
    }
    fn knowledge_summary(root: &Path) -> String {
        let summary =
            knowledge::inventory(root).unwrap_or_else(|e| format!("Inventário indisponível: {e}"));
        let folder = root.join("conhecimento");
        let path = folder.to_string_lossy();
        if summary.contains(path.as_ref()) {
            summary
        } else {
            format!("Pasta: {path}\n{summary}")
        }
    }
    fn show_knowledge(&mut self, a: &App, page: i32, prefix: String) {
        // Explicit slash commands consume their draft. Opening the Library
        // from a button uses the view directly and leaves that draft alone.
        a.set_draft("".into());
        self.open_knowledge_view(a, page, prefix);
    }

    fn open_knowledge_view(&mut self, a: &App, page: i32, prefix: String) {
        a.set_page(page);
        if self.testing {
            let tail = if page == 7 {
                Self::xray_status(self.xray_available(a).then_some((
                    &self.session.repomap,
                    &self.session.lsp,
                    &self.session.mcp,
                    self.folder.as_path(),
                )))
            } else {
                String::new()
            };
            a.set_status_text(
                format!("{prefix}{}{tail}", Self::knowledge_summary(&self.root)).into(),
            );
            return;
        }
        a.set_status_text(format!("{prefix}Carregando inventário local…").into());
        self.knowledge_ticket = self.knowledge_ticket.wrapping_add(1);
        self.knowledge_panel = Some(KnowledgePanel {
            page,
            ticket: self.knowledge_ticket,
            prefix,
        });
        self.start_knowledge_read(a);
    }
    fn start_knowledge_read(&mut self, a: &App) {
        let Some(panel) = &self.knowledge_panel else {
            return;
        };
        if self.knowledge_job.is_some() || a.get_page() != panel.page || self.exiting {
            return;
        }
        let ticket = panel.ticket;
        let status = panel.page == 7;
        let project = (status && self.xray_available(a)).then(|| {
            (
                self.session.repomap.clone(),
                self.session.lsp.clone(),
                self.session.mcp.clone(),
                self.folder.clone(),
            )
        });
        let root = self.root.clone();
        let tx = self.tx.clone();
        match thread::Builder::new()
            .name("knowledge-inventory".into())
            .spawn(move || {
                let mut text = Self::knowledge_summary(&root);
                if status {
                    text.push_str(&Self::xray_status(project.as_ref().map(
                        |(map, server, mcp, folder)| (map, server, mcp, folder.as_path()),
                    )));
                }
                let _ = tx.send(Event::KnowledgeSummary(ticket, text));
            }) {
            Ok(_) => self.knowledge_job = Some(ticket),
            Err(e) => {
                a.set_status_text(format!("{}Inventário indisponível: {e}", panel.prefix).into());
                self.knowledge_panel = None;
            }
        }
    }
    fn finish_knowledge_read(&mut self, a: &App, ticket: u64, text: &str) {
        if self.knowledge_job != Some(ticket) {
            return;
        }
        self.knowledge_job = None;
        if let Some(panel) = self.knowledge_panel.take_if(|p| p.ticket == ticket)
            && a.get_page() == panel.page
        {
            a.set_status_text(format!("{}{text}", panel.prefix).into());
        }
        // At most one scan runs; if the user reopened the panel, load that view now.
        self.start_knowledge_read(a);
    }
    fn present_review(&mut self, a: &App, review: Review, text: String) {
        a.set_search_review(matches!(&review, Review::Web(_)));
        a.set_checkpoint_review(matches!(&review, Review::Checkpoint(_)));
        a.set_mcp_review(matches!(&review, Review::Mcp(_) | Review::McpStart(_)));
        a.set_mcp_launch(matches!(&review, Review::McpStart(_)));
        a.set_research_review(matches!(&review, Review::Research(_)));
        a.set_task_resume_review(matches!(&review, Review::TaskResume(_)));
        a.set_task_command_review(matches!(&review, Review::TaskCommand(_)));
        a.set_review_diff(ModelRc::default());
        a.set_knowledge_review(matches!(
            &review,
            Review::Knowledge(_) | Review::Solution(_)
        ));
        a.set_solution_review(matches!(&review, Review::Solution(_)));
        a.set_skill_review(matches!(&review, Review::Skill { .. }));
        a.set_lsp_review(matches!(&review, Review::Lsp(_) | Review::LspManual { .. }));
        self.review = Some(review);
        a.set_review(text.into());
        a.set_page(2);
        restore(a);
    }
    fn clear_review(a: &App) {
        a.set_page(0);
        a.set_review("".into());
        a.set_search_review(false);
        a.set_knowledge_review(false);
        a.set_solution_review(false);
        a.set_skill_review(false);
        a.set_lsp_review(false);
        a.set_checkpoint_review(false);
        a.set_mcp_review(false);
        a.set_mcp_launch(false);
        a.set_research_review(false);
        a.set_task_resume_review(false);
        a.set_task_command_review(false);
        a.set_review_diff(ModelRc::default());
    }
    fn can_review_task_command(&self, a: &App) -> bool {
        let executing = if self.task_running {
            self.current_task.as_ref().is_some_and(|work| {
                matches!(work.phase, task::Phase::Executing | task::Phase::Verifying)
            })
        } else {
            a.get_looping()
        };
        executing
            && a.get_working()
            && a.get_agent()
            && !self.session.plan
            && self.missing.is_none()
            && !self.session.web.is_autonomous()
    }

    fn review_action(&mut self, a: &App, op: &str) -> Result<()> {
        // This gate is based on the Rust review type, not on view state.
        let allowed = match &self.review {
            Some(Review::Local(_)) => matches!(op, "accept" | "reject" | "all"),
            Some(Review::Web(_)) => matches!(op, "accept" | "reject" | "batch"),
            Some(
                Review::Knowledge(_)
                | Review::Solution(_)
                | Review::Skill { .. }
                | Review::Lsp(_)
                | Review::LspManual { .. }
                | Review::Checkpoint(_)
                | Review::Mcp(_)
                | Review::McpStart(_)
                | Review::Research(_)
                | Review::TaskResume(_)
                | Review::TaskCommand(_),
            ) => matches!(op, "accept" | "reject"),
            None => false,
        };
        if !allowed {
            return Ok(());
        }
        if op == "batch" {
            if !self.session.online() {
                return Ok(());
            }
            let selected = a.get_picked();
            let urls = a
                .get_web_urls()
                .iter()
                .enumerate()
                .filter(|(i, _)| selected.row_data(*i) == Some(true))
                .map(|(_, u)| u.to_string())
                .collect::<Vec<_>>();
            if !self.session.web.grant(urls) {
                return Ok(());
            }
        }
        let approved = op != "reject";
        let review = self.review.take();
        Self::clear_review(a);
        match review {
            Some(Review::Local(reply)) => {
                if op == "all" {
                    self.session.set(true);
                    a.set_auto_approve(true);
                }
                let _ = reply.send(approved);
            }
            Some(Review::Web(reply)) => {
                let _ = reply.send(approved && self.session.online());
            }
            Some(Review::TaskCommand(reply)) => {
                let allowed = self.can_review_task_command(a);
                let _ = reply.send(approved && allowed);
            }
            Some(Review::Research(choice)) => {
                if approved
                    && !a.get_busy()
                    && a.get_agent() == choice.agent
                    && !self.session.plan
                    && self.folder == choice.project
                    && if choice.plan.public_queries().is_some() { self.session.auto_research() } else { !self.session.auto_research() && self.session.internet_level() == choice.level }
                {
                    let ResearchChoice {
                        prompt,
                        plan,
                        level, replacing,
                        ..
                    } = *choice;
                    self.start_turn_scoped(
                        a,
                        prompt,
                        replacing,
                        TaskStart {
                            resume: None,
                            research: Some((plan, level)),
                        },
                    )?;
                } else {
                    a.set_note("Pesquisa não autorizada. Nenhuma consulta foi enviada.".into());
                }
            }
            Some(Review::TaskResume(request)) => {
                if approved && !a.get_busy() && self.missing.is_none() {
                    let Some(saved) = request.resume.as_ref() else {
                        return Ok(());
                    };
                    let prompt = saved.task.objective.clone();
                    self.reset_controls(a);
                    a.set_agent(true);
                    a.set_project_mode(saved.task.project_supervision.is_some());
                    if let Some((plan, level)) = &request.research {
                        if plan.public_queries().is_some() {
                            self.session.select_auto_research();
                            a.set_internet_level(3);
                        } else {
                            self.session.set_internet(*level);
                            a.set_internet_level(level.index());
                        }
                    }
                    self.start_turn_scoped(a, prompt, false, *request)?;
                } else {
                    a.set_note("Retomada não autorizada. Nenhuma operação foi repetida.".into());
                }
            }
            Some(Review::Mcp(reply)) => {
                let _ = reply.send(approved && self.mcp_writable(a) && a.get_working());
            }
            Some(Review::McpStart(review)) => {
                if approved
                    && !self.testing
                    && self.mcp_writable(a)
                    && !a.get_busy()
                    && self.folder == review.project
                    && self.root == review.install
                {
                    let manager = self.session.mcp.clone();
                    self.start_xray(
                        a,
                        12,
                        "Iniciando servidor MCP aprovado…",
                        XrayKind::StartMcp,
                        move |cancel| {
                            manager.start(
                                &review.install,
                                &review.project,
                                &review.spec,
                                cancel,
                            )?;
                            Self::mcp_report(&review.install, &review.project, &manager)
                                .map(XrayOutcome::Report)
                        },
                    )?;
                } else {
                    a.set_note("Servidor MCP não iniciado.".into());
                }
            }
            Some(Review::Checkpoint(review)) => {
                if approved && !a.get_busy() && self.checkpoint_matches(&review) {
                    self.session.shutdown_lsp();
                    self.session.repomap = Default::default();
                    self.start_xray(
                        a,
                        9,
                        "Restaurando somente os arquivos aprovados…",
                        XrayKind::Restore,
                        move |cancel| {
                            checkpoint::restore(&review.plan, cancel)
                                .map(XrayOutcome::RestoreComplete)
                        },
                    )?;
                } else {
                    a.set_note("Restauração cancelada. Nenhum arquivo foi alterado.".into());
                }
            }
            Some(Review::Knowledge(reply)) => {
                let _ = reply.send(approved && self.knowledge_writable(a));
            }
            Some(Review::Lsp(reply)) => {
                let _ = reply.send(approved && self.xray_available(a) && a.get_working());
            }
            Some(Review::LspManual {
                root,
                spec,
                restart,
            }) => {
                if approved
                    && !self.testing
                    && self.xray_available(a)
                    && !a.get_busy()
                    && self.folder == root
                {
                    self.start_confirmed_lsp(a, root, *spec, restart)?;
                } else {
                    a.set_note(
                        "Ativação do LSP não autorizada. O estado anterior foi mantido.".into(),
                    );
                }
            }
            Some(Review::Skill { name, prepared }) => {
                if approved && self.knowledge_writable(a) && !a.get_busy() {
                    // The exact sanitized preview is saved. Failed or rejected writes keep the draft.
                    let saved = skills::save(&self.root, &name, &prepared)?;
                    self.skill_draft = None;
                    a.set_note(saved.into());
                } else {
                    a.set_note("Gravação recusada. Rascunho de habilidade mantido.".into());
                }
            }
            Some(Review::Solution(prepared)) => {
                if approved && self.knowledge_writable(a) && !a.get_busy() {
                    // Keep the original draft on disk errors; consume it only once saved.
                    let saved = knowledge::save(&self.root, &prepared)?;
                    self.solution_draft = None;
                    a.set_note(saved.into());
                } else {
                    a.set_note("Gravação recusada. Rascunho mantido nesta conversa.".into());
                }
            }
            None => {}
        }
        Ok(())
    }
    fn recover_turn_draft(&mut self,a:&App)->bool {
        let visual=std::mem::take(&mut self.image_in_flight);
        let draft=if visual {self.prompt.split_once('\n').map(|(_,question)|question).unwrap_or_default()}else{self.prompt.as_str()};
        if a.get_draft().is_empty(){a.set_draft(draft.into());}
        visual
    }
    fn clear_image(&mut self,a:&App){self.image=None; self.image_region=0; a.set_image_region(vision::REGIONS[0].into()); a.set_image_preview(slint::Image::default()); a.set_image_attached(false);}
    fn attach_selected(&mut self,a:&App,path:&Path)->Result<()>{
        if a.get_busy() || a.get_agent() || !self.session.engine.is_basalt() || self.editing_last {return Err("Use uma nova mensagem no Chat com o Basalt local.".into());}
        if !a.get_vision_ready(){return Err("O Basalt local está desligado ou iniciou sem visão.".into());}
        let selected=vision::Selected::open(path)?;
        a.set_image_preview(selected.preview()?);
        self.image=Some(Arc::new(selected));
        self.image_region=0; a.set_image_region(vision::REGIONS[0].into()); a.set_image_attached(true); a.set_note("".into()); Ok(())
    }
    fn reset_controls(&mut self, a: &App) {
        self.session.web.clear_panel();
        a.set_research_panel_open(false);self.refresh_research_panel(a);
        self.clear_image(a);
        self.cancel_xray(a);
        let keep_auto=self.session.auto_research() && !self.session.catalog_research();
        self.session.reset();
        if keep_auto { self.session.select_auto_research(); }
        a.set_task_research_active(false);
        a.set_task_research_armed(false);
        a.set_plan(false);
        a.set_looping(false);
        a.set_project_mode(false);
        a.set_verifier("".into());
        a.set_cycles("5".into());
        a.set_cycle("".into());
        a.set_snapshot_path("".into());
        a.set_skill("".into());
        a.set_auto_approve(false);
        a.set_internet_level(if keep_auto {3} else {0});
        self.review.take();
        Self::clear_review(a);
    }
    fn change(&mut self, a: &App, path: Option<PathBuf>) -> Result<()> {
        if a.get_busy() || a.get_page() != 0 {
            return Ok(());
        }
        let (mut data, revision) = match &path {
            Some(p) => {
                let (v, revision) = history::load(&self.root, p)?;
                (Transcript::decode(v)?, Some(revision))
            }
            None => (Transcript::default(), None),
        };
        if path.is_some()
            && data
                .workspace_dir
                .as_deref()
                .is_none_or(|folder| folder != self.folder.as_path())
            && !self.folder_change_allowed(a)
        {
            Self::folder_change_note(a);
            return Ok(());
        }
        self.b4.pending = None;
        self.b4.transient = self.b4.transient.wrapping_add(1);
        self.revision = revision;
        a.set_trajectory_groups(ModelRc::default());
        a.set_stat_metrics(ModelRc::default());
        a.set_conversation_view(0);
        a.set_trajectory_filter(0);
        a.set_trajectory_page(0);
        self.history_root_unbound = path.is_some() && data.workspace_dir.is_none();
        self.reset_activity();
        self.activities.history = std::mem::take(&mut data.trails);
        self.activities.interrupted = std::mem::take(&mut data.interrupted_trail);
        a.set_task_summary("".into());
        self.meta = std::mem::take(&mut data.meta);
        self.reset_controls(a);
        self.solution_draft = None;
        self.pending_solution = None;
        self.skill_draft = None;
        self.pending_skill = None;
        self.current_task = None;
        self.task_running = false;
        self.task_started = None;
        a.set_task_research_armed(false);
        a.set_task_research_active(false);
        self.pending_tools.clear();
        self.pending_sources.clear();
        self.pending_articles.clear();
        self.pending_telemetry = None;
        self.pending_reasoning.clear();
        self.pending_checkpoint = None;
        self.replacing = false;
        self.editing_last = false;
        self.prompt.clear();
        self.managing = None;
        self.generation += 1;
        self.missing = None;
        let mut notice = String::new();
        a.set_missing(data.missing());
        if a.get_missing() {
            self.missing = data.workspace_dir.take();
            a.set_agent(false);
            notice = format!(
                "Pasta original não encontrada: {}. Conversa em Só chat.",
                self.missing.as_ref().unwrap().display()
            );
        } else if let Some(folder) = data.workspace_dir {
            if folder != self.folder {
                notice = format!("Pasta restaurada: {}", folder.display());
                self.folder = folder;
                set_project_display(a, &self.folder);
            }
        } else if path.is_some() {
            notice = format!(
                "Conversa antiga sem vínculo. Confira a pasta: {}",
                self.folder.display()
            );
        }
        self.timestamps = data.timestamps;
        self.compact_pairs = data.compact_pairs;
        self.tools = data.tools;
        self.sources = data.sources;
        // No card receipts are saved or inferred from legacy transcripts.
        self.articles = vec![Vec::new(); data.messages.len() / 2];
        self.telemetry = data.telemetry;
        self.checkpoints = data.checkpoints;
        self.chat_turns = data.chat_turns;
        self.reasoning = vec![String::new(); data.messages.len() / 2];
        self.history = data.messages;
        self.file = path;
        a.set_note(notice.into());
        a.set_draft("".into());
        self.display(a, None);
        if let Err(error) = self.load_task_view(a) {
            self.refresh_task_view(a);
            a.set_note(format!("Registro da tarefa indisponível: {error}").into());
        }
        self.list(a)
    }
    fn command(&mut self, a: &App, cmd: Cmd, note: &str) {
        self.quit_pending = matches!(cmd, Cmd::Quit);
        if self.cmd.send(cmd).is_err() {
            a.set_busy(false);
            a.set_note("O serviço do Basalt foi encerrado. Reabra o aplicativo.".into());
            if self.quit_pending {
                let _ = self.tx.send(Event::Quit);
            }
            return;
        }
        a.set_busy(true);
        a.set_note(note.into());
    }
    fn refresh_research_panel(&self,a:&App) {
        let visible=a.get_page()==0 && a.get_research_panel_open();
        self.session.web.watch_panel(visible);
        a.set_research_panel_active(visible && a.get_working() && self.session.online() && self.session.web.panel_processing());
        if !visible {a.set_research_steps(ModelRc::default());return}
        let rows=self.session.web.panel_rows().into_iter().map(|r|ResearchStep{
            title:r.title.into(),detail:r.detail.into(),source_index:if self.session.online() || self.session.auto_research(){r.source_index}else{-1}
        }).collect::<Vec<_>>();
        a.set_research_steps(ModelRc::new(VecModel::from(rows)));
    }
    fn research_link(&self,index:i32)->Option<String> {
        if !self.session.web.panel_is_watched() || (!self.session.auto_research() && !self.session.online()) {return None}
        self.session.web.panel_url(index)
    }
    fn folder_change_allowed(&self, a: &App) -> bool {
        a.get_draft().is_empty() && self.image.is_none()
    }

    fn folder_change_note(a: &App) {
        a.set_note(
            "O rascunho ou anexo continua nesta conversa. Copie ou limpe o texto e remova o anexo, se houver, antes de trocar de pasta."
                .into(),
        );
    }

    fn apply_folder_choice(&mut self, a: &App, chosen: Option<PathBuf>) -> Result<()> {
        let Some(folder) = chosen else {
            return Ok(());
        };
        if a.get_busy() || a.get_page() != 0 {
            return Ok(());
        }
        if !self.folder_change_allowed(a) {
            Self::folder_change_note(a);
            return Ok(());
        }
        self.folder = folder;
        set_project_display(a, &self.folder);
        self.change(a, None)?;
        a.set_agent(true);
        if a.get_note().is_empty() {
            let notice: SharedString =
                "Pasta vinculada, sem autorizar alterações. Auto local desligado. Volte em Ajustes → Só Chat."
                    .into();
            a.set_folder_link_note(notice.clone());
            a.set_note(notice);
        }
        Ok(())
    }

    fn action(&mut self, a: &App, op: &str) -> Result<()> {
        if a.get_page()==0 && matches!(op,"research-panel-toggle"|"research-panel-close"){
            a.set_research_panel_open(op=="research-panel-toggle" && !a.get_research_panel_open());
            self.refresh_research_panel(a);
            return Ok(());
        }
        if a.get_page()==0 {
            if op=="task-preview" && !a.get_busy() && self.site.is_none() {
                let t = self.current_task.as_ref().ok_or("Tarefa indisponível.")?;
                let page = creation::preview_page(t, &self.folder)?;
                let site = local_preview::Site::start(page)?;
                a.set_site_url(site.url().into());
                self.site = Some(site);
                a.set_note("Prévia do arquivo verificada neste PC. Encerre a prévia para desligar.".into());
                return Ok(())
            }
            if op=="local-site-stop" {
                self.site=None;
                a.set_site_url("".into());
                a.set_note("Hospedagem local encerrada.".into());
                return Ok(())
            }
            if op=="local-site-open" || op=="local-site-copy" {
                if let Some(site)=&self.site {
                    if op=="local-site-open" {site.open()?;} else {
                        site.verify()?;
                        clipboard_win::set_clipboard_string(&site.url()).map_err(|_|"Não foi possível copiar o endereço.")?;
                        a.set_note("Endereço local copiado.".into());
                    }
                }
                return Ok(())
            }
            if let Some((cmd,index))=op.split_once(':')
                && matches!(cmd,"code-view"|"local-host"|"site-draft")
                && let Ok(i)=index.parse::<usize>() {
                let turns=a.get_turns();
                if let Some(mut row)=turns.row_data(i)
                    && !row.mine && !row.digest.is_empty() && !a.get_busy() && i<self.history.len() && self.history[i]==row.body.as_str() {
                    match cmd {
                        "code-view"=>{row.revealed = !row.revealed; turns.set_row_data(i,row);}
                        "local-host" if self.site.is_none() && row.hostable=>{
                            let page=local_preview::html(&self.history[i]).ok_or("HTML incompleto.")?;
                            let site=local_preview::Site::start(page)?;
                            a.set_site_url(site.url().into());
                            self.site=Some(site);
                            a.set_note("Prévia verificada em memória. Encerre a prévia ou feche o Gume para desligar.".into());
                        }
                        "site-draft" if !a.get_agent() && a.get_draft().is_empty() && !a.get_image_attached() && i>0=>{
                            let task=task::bounded_text(&self.history[i-1],800);
                            a.set_draft(format!("Refaça o site em um único bloco HTML completo com CSS e JavaScript embutidos para a prévia local do Gume. Pedido original: {task}").into());
                        }
                        _=>()
                    }
                }
                return Ok(())
            }
        }
        if op == "restore" {
            restore(a);
            return Ok(());
        }
        if matches!(op, "power" | "start" | "off" | "free" | "logs")
            && (!self.engine_ready || !self.session.engine.is_basalt())
        {
            if a.get_page() == 0 && !a.get_busy() {
                a.set_note(
                    "Este motor não é gerenciado pelo Gume. Use Motor local para configurar."
                        .into(),
                );
            }
            return Ok(());
        }
        if self.restore_running() {
            if matches!(op, "exit" | "stop" | "reject") {
                self.cancel_xray(a);
            }
            return Ok(());
        }
        if op == "exit" {
            if self.exiting {
                return Ok(());
            }
            self.exiting = true;
            self.memory_budget.reset(a);
            if a.get_working() {
                return self.action(a, "stop");
            }
            self.cancel_xray(a);
            self.session.shutdown_lsp();
            self.session.shutdown_mcp();
            if !a.get_busy() {
                self.command(a, Cmd::Quit, "Encerrando o servidor…")
            }
            return Ok(());
        }
        if op == "stop" && a.get_working() {
            if let Some(turn) = self.b4.pending.take() {
                self.b4.last_interrupt = Some(B4Reply {
                    conversation: self.b4_conversation(), row: 0, turn,
                    ended: Instant::now(), stopped: true,
                });
            }
            self.session.web.clear();
            a.set_task_research_active(false);
            self.cancel.store(true, Ordering::Release);
            self.session.shutdown_lsp();
            self.session.shutdown_mcp();
            self.connection.stop();
            self.review.take();
            self.pending_solution = None;
            self.pending_skill = None;
            self.generation += 1;
            Self::clear_review(a);
            a.set_cycle("".into());
            a.set_note("Interrompendo…".into());
            return Ok(());
        }
        if op == "b4-close" && matches!(a.get_page(), B4_INSPECTOR_PAGE | B4_VERIFIER_PAGE) {
            self.b4.verify_target = None;
            a.set_b4_verify_input("".into());
            a.set_b4_verify_result("".into());
            a.set_page(0);
            a.invoke_qa_focus_prompt();
            return Ok(());
        }
        if self.exiting || a.get_working() && self.cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        // This route has no model tool, slash-command or saved-transcript equivalent.
        if op == "settings-hub" && a.get_page()==0 {
            a.set_page(31);
            return Ok(());
        }
        if a.get_page()==31 {
            match op {
                "settings-public-toggle" if self.session.catalog_research() => {
                    self.session.set_internet(InternetLevel::Off);
                    a.set_internet_level(0);
                    a.set_task_research_armed(false);
                    a.set_task_research_active(false);
                    self.generation += 1;
                    self.refresh_research_panel(a);
                    a.set_note("Pesquisa automática desligada. Novos acessos foram bloqueados.".into());
                }
                "settings-public-toggle" if !a.get_busy() && !a.get_project_mode() => {
                    self.session.select_catalog_research();
                    a.set_internet_level(4);
                    a.set_task_research_armed(false);
                    a.set_note("Pesquisa pública automática ativa nesta conversa.".into());
                }
                "settings-engine" if !a.get_busy() => { a.set_page(0); return self.action(a,"settings"); }
                "settings-perf" if !a.get_busy() && self.missing.is_none() => { a.set_page(0); return self.action(a,"perf"); }
                "reject" | "settings-close" => {a.set_page(0);}
                _ => {}
            }
            return Ok(());
        }
        if op == "internet-auto" && a.get_page() == 0 && !a.get_busy() {
            self.session.select_auto_research();
            a.set_internet_level(3);
            a.set_task_research_armed(false);
            a.set_note("Web Auto: sugere consultas públicas quando necessário. Você vê os termos antes do primeiro acesso.".into());
            return Ok(());
        }
        if let Some(level) = match op {
            "internet-off" => Some(InternetLevel::Off),
            "internet-fast" | "internet" => Some(InternetLevel::Fast),
            "internet-deep" => Some(InternetLevel::Deep),
            _ => None,
        } && (a.get_page() == 0
            || (level == InternetLevel::Off && a.get_page() == 2 && (a.get_search_review() || a.get_research_review())))
        {
            if a.get_busy() && level != InternetLevel::Off {
                return Ok(());
            }
            self.session.set_internet(level);
            a.set_internet_level(level.index());
            if a.get_research_panel_open(){self.refresh_research_panel(a);}
            if level == InternetLevel::Off {
                a.set_task_research_armed(false);
                a.set_task_research_active(false);
            }
            self.generation += 1;
            if level == InternetLevel::Off && a.get_page() == 2 && (a.get_search_review() || a.get_research_review()) {
                if let Some(Review::Web(reply)) = self.review.take() {
                    let _ = reply.send(false);
                }
                Self::clear_review(a);
            }
            a.set_note(
                match level {
                    InternetLevel::Off => "Internet desligada.",
                    InternetLevel::Fast => {
                        "Pesquisa rápida: até 2 leituras. Cada consulta pede revisão."
                    }
                    InternetLevel::Deep => {
                        "Pesquisa aprofundada: até 5 leituras. Cada consulta pede revisão."
                    }
                }
                .into(),
            );
            return Ok(());
        }
        if op == "auto" && a.get_agent() && !a.get_missing() && a.get_page() == 0 {
            self.session.set(!self.session.enabled());
            a.set_auto_approve(self.session.enabled());
            if self.session.enabled() {
                a.set_note(
                    "Aprovação automática ativa para arquivos e PowerShell nesta conversa.".into(),
                )
            } else {
                a.set_note("Aprovação manual restaurada.".into())
            }
            return Ok(());
        }
        if a.get_page() == 2 {
            return self.review_action(a, op);
        }
        if a.get_page() == 13 && op == "reject" {
            a.set_page(0);
            a.set_overview_title("".into());
            return Ok(());
        }
        if a.get_busy() {
            return Ok(());
        }
        if a.get_page() == 11 {
            return self.engine_action(a, op);
        }
        if matches!(a.get_page(), 7..=10 | 12 | 13) {
            if op == "reject" {
                self.knowledge_panel = None;
                self.cancel_xray(a);
                a.set_page(0);
                a.set_status_text("".into());
            }
            return Ok(());
        }
        if a.get_page() >= 4 {
            if let Err(e) = self.manage(a, op) {
                self.managing = None;
                a.set_page(0);
                self.list(a)?;
                return Err(e);
            }
            return Ok(());
        }
        if op == "destination" && a.get_page() == 3 {
            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                a.set_backup_dir(p.to_string_lossy().as_ref().into())
            }
            return Ok(());
        }
        if a.get_page() == 3 && op == "accept" {
            a.set_note("".into())
        }
        if op == "perf" || a.get_page() == 3 {
            return perf::action(self, a, op);
        }
        if a.get_page() == 1 {
            match op {
                "memory-check" if self.engine_ready && self.session.engine.is_basalt() => {
                    self.memory_budget.start(a, self.session.engine.managed_root(&self.root).to_owned());
                    return Ok(());
                }
                "memory-reset" => { self.memory_budget.reset(a); return Ok(()); }
                "accept" if a.get_budget_busy() => return Ok(()),
                "accept" | "reject" => self.memory_budget.reset(a),
                _ => return Ok(()),
            }
        }
        a.set_note("".into());
        match op {
            "task-details" => self.show_task_details(a),
            "task-resume" => self.review_resume(a)?,
            "research-toggle" => {
                if a.get_agent()
                    && !self.session.plan
                    && !a.get_looping()
                    && self.session.internet_level() != InternetLevel::Off
                {
                    a.set_task_research_armed(!a.get_task_research_armed());
                    a.set_note(
                        if a.get_task_research_armed() {
                            "A pesquisa autônoma será revisada antes de qualquer consulta."
                        } else {
                            "Pesquisa autônoma desmarcada. Revisões por URL continuam."
                        }
                        .into(),
                    );
                }
            }
            "engine-settings" => self.open_engine(a, !self.engine_ready),
            "command-project" if !a.get_agent() && !a.get_draft().trim().is_empty()
                && self.image.is_none() && !self.editing_last && !a.get_draft().trim_start().starts_with('/') => {
                a.set_project_offer(true);
            }
            "command-project" => self.action(a, "folder")?,
            "command-web" => {
                self.action(a, "chat-mode")?;
                self.action(a, "internet-deep")?;
                a.set_note("Pesquisa aprofundada pronta. Envie sua pergunta; cada consulta externa ainda pede aprovação.".into());
            }
            "command-library" => self.open_knowledge_view(a, 8, String::new()),
            "command-loop" => {
                if self.missing.is_some() {
                    return Err("Abra um projeto antes de configurar o Loop.".into());
                }
                self.action(a, "agent-mode")?;
                if !a.get_looping() {
                    self.action(a, "loop")?;
                }
                a.set_note("Loop pronto para configurar. Informe objetivo, ciclos e verificador. Nada foi executado.".into());
            }
            "effort-next" => {
                let next = match a.get_effort().as_str() {
                    "none" => "low",
                    "low" => "medium",
                    "medium" => "high",
                    "high" => "xhigh",
                    _ => "none",
                };
                a.set_effort(next.into());
                self.generation += 1;
            }
            "chat-mode" | "agent-mode" => {
                let agent = op == "agent-mode";
                if agent != a.get_agent() && (!agent || !a.get_missing()) {
                    self.reset_controls(a);
                    self.generation += 1;
                    a.set_agent(agent);
                    self.editing_last = false;
                    self.refresh_conversation(a);
                }
            }
            "backup" => {
                if self.missing.is_some() {
                    return Err("Projeto ausente".into());
                }
                let dest = backup::destination(&self.root)?;
                let folder = self.folder.clone();
                let (tx, rx) = mpsc::channel();
                self.worker = Some(rx);
                self.cancel = Default::default();
                let stop = self.cancel.clone();
                self.prompt.clear();
                a.set_busy(true);
                a.set_working(true);
                a.set_note("Criando backup…".into());
                thread::spawn(move || {
                    let result = backup::snapshot(&folder, &dest, &stop)
                        .unwrap_or_else(|e| format!("Falha no backup · {e}"));
                    let _ = tx.send(Event::Backup(result));
                });
            }
            "plan" | "loop" | "project-mode" => {
                if !a.get_agent() || a.get_missing() {
                    return Err("Ative Agente e escolha um projeto".into());
                }
                self.session.set(false);
                a.set_auto_approve(false);
                a.set_snapshot_path("".into());
                a.set_cycle("".into());
                let plan = op == "plan" && !self.session.plan;
                let looping = op == "loop" && !a.get_looping();
                let project_mode = op == "project-mode" && !a.get_project_mode();
                self.session.plan = plan;
                a.set_plan(plan);
                a.set_looping(looping);
                a.set_project_mode(project_mode);
                self.generation += 1;
            }
            "new" | "clear-conversation" => {
                a.set_filter("".into());
                self.change(a, None)?
            }
            "compact" => {
                let next = long::manual(&self.prompt_history(), self.compact_pairs)?;
                let old = std::mem::replace(&mut self.compact_pairs, next);
                if let Err(e) = self.save_history() {
                    self.compact_pairs = old;
                    return Err(e);
                }
                self.generation += 1;
                self.list(a)?;
                a.set_note("Contexto compactado. Mensagens originais preservadas.".into());
            }
            "folder" => {
                if !self.folder_change_allowed(a) {
                    Self::folder_change_note(a);
                    return Ok(());
                }
                let chosen = rfd::FileDialog::new()
                    .set_title("Escolha a pasta em que o Agente vai trabalhar")
                    .set_directory(&self.folder)
                    .pick_folder();
                self.apply_folder_choice(a, chosen)?;
            }
            "logs" => {
                std::process::Command::new("notepad.exe")
                    .arg(
                        self.session
                            .engine
                            .managed_root(&self.root)
                            .join("painel/basalt.log"),
                    )
                    .spawn()?;
            }
            "power" => {
                if !self.engine_ready || !self.session.engine.is_basalt() {
                    self.open_engine(a, !self.engine_ready);
                    return Ok(());
                }
                if a.get_online() {
                    self.action(a, "off")?
                } else {
                    self.action(a, "start")?
                }
            }
            "off" => self.command(a, Cmd::Stop, "Encerrando Basalt…"),
            "start" => self.command(a, Cmd::Start, "Verificando o servidor local…"),
            "free" => self.command(a, Cmd::Free, "Liberando a memória da GPU…"),
            "settings" => {
                if !self.engine_ready || !self.session.engine.is_basalt() {
                    self.open_engine(a, !self.engine_ready);
                    return Ok(());
                }
                let v = engine::read(&engine::config(
                    self.session.engine.managed_root(&self.root),
                ))?;
                let m = &v["models"][0];
                a.set_ctx(m["max-context"].to_string().into());
                a.set_kv(m["kv"].as_str().unwrap_or("int8").into());
                a.set_minutes(
                    (m["idle-unload"].as_u64().unwrap_or(0) / 60)
                        .to_string()
                        .into(),
                );
                a.set_lazy(v["server"]["lazy"] == true);
                self.memory_budget.reset(a);
                a.set_page(1);
            }
            "reject" => a.set_page(0),
            "accept" if a.get_page() == 1 => {
                let Ok(n) = a.get_minutes().trim().parse::<u64>() else {
                    a.set_page(0);
                    return Err("Informe os minutos em números inteiros.".into());
                };
                a.set_page(0);
                self.command(
                    a,
                    Cmd::Save(
                        a.get_ctx().parse()?,
                        a.get_kv().to_string(),
                        n,
                        a.get_lazy(),
                    ),
                    "Validando e reiniciando o Basalt…",
                );
            }
            "image-region" if a.get_page()==0 && self.image.is_some() => {
                self.image_region=(self.image_region+1)%vision::REGIONS.len();
                a.set_image_region(vision::REGIONS[self.image_region].into());
            }
            "attach-image" if a.get_page()==0 => {
                if self.image.is_some(){self.clear_image(a);a.set_note("Imagem removida.".into());}
                else {
                    if a.get_agent() || !self.session.engine.is_basalt(){return Err("Anexos visuais requerem o modo Chat e o Basalt local.".into());}
                    if !a.get_vision_ready(){return Err("O Basalt local está desligado ou iniciou sem visão. Ligue o motor com visão ativada.".into());}
                    if let Some(path)=rfd::FileDialog::new().set_title("Escolha uma imagem para o Basalt local").add_filter("Imagem (PNG ou JPEG)",&["png","jpg","jpeg"]).pick_file(){
                        self.attach_selected(a,&path)?;
                    }
                }
            }
            "dismiss-project" => a.set_project_offer(false),
            "project-draft" if a.get_project_offer() && !a.get_agent() && a.get_page()==0
                && self.image.is_none() && !self.editing_last && !a.get_draft().trim().is_empty() => {
                // Only this explicit action transfers the typed text to a new conversation.
                // The ordinary folder picker retains its draft guard.
                let draft=a.get_draft();
                let Some(folder)=rfd::FileDialog::new()
                    .set_title("Escolha o projeto para o rascunho. Nenhuma tarefa será iniciada.")
                    .set_directory(&self.folder).pick_folder() else {return Ok(())};
                if a.get_draft()!=draft || a.get_busy() || a.get_page()!=0 || self.image.is_some() {
                    return Ok(());
                }
                a.set_draft("".into());
                let result=self.apply_folder_choice(a, Some(folder));
                a.set_draft(draft);
                result?;
                a.set_project_offer(false);
                a.set_note("Rascunho no Agente. Confira a pasta e envie para começar.".into());
                a.invoke_qa_focus_prompt();
            }
            "send" | "chat-only" => {
                if op=="chat-only" && (!a.get_project_offer() || a.get_agent()) {return Ok(());}
                let mut prompt = a.get_draft().trim().to_string();
                if let Some(image)=self.image.clone(){
                    if prompt.is_empty(){prompt=vision::DEFAULT_PROMPT.into();}
                    return self.start_turn_input(a,prompt,false,TaskStart::default(),Some(image));
                }
                if self.editing_last {
                    return self.start_turn(a, prompt, true);
                }
                if op=="send" && !a.get_agent() && task::needs_project(&prompt) {
                    a.set_project_offer(true);
                    return Ok(());
                }
                a.set_project_offer(false);
                if matches!(prompt.as_str(), "/backup" | "/loop") {
                    let op = prompt[1..].to_string();
                    self.action(a, &op)?;
                    a.set_draft("".into());
                    return Ok(());
                }
                if let Some(cmd) = slash(&prompt) {
                    match cmd {
                        Slash::Init => {
                            if self.session.plan {
                                return Err("Desative Plano para criar AGENTS.md".into());
                            }
                            if !a.get_agent() || a.get_missing() {
                                return Err("Ative o Modo Agente e selecione uma pasta.".into());
                            }
                            prompt="Inspecione a estrutura e documentação da pasta atual usando apenas ferramentas locais de leitura. Proponha um AGENTS.md curto com estrutura, comandos de build, testes e regras confirmadas. Se já existir, revise e proponha ajustes sem sobrescrever. Se ausente, use write_file para criar apenas AGENTS.md, respeitando as aprovações. Não execute comandos.".into();
                        }
                        Slash::Compact => {
                            self.action(a, "compact")?;
                            a.set_draft("".into());
                            return Ok(());
                        }
                        Slash::Copy => {
                            let text = self
                                .history
                                .last()
                                .ok_or("Ainda não há resposta para copiar.")?;
                            clipboard_win::set_clipboard_string(text)
                                .map_err(|_| "Falha ao copiar")?;
                            a.set_note("Última resposta copiada.".into());
                            a.set_draft("".into());
                            return Ok(());
                        }
                        Slash::Map(subfolder) => return self.open_map(a, subfolder),
                        Slash::Lsp(sub) => return self.lsp_command(a, sub),
                        Slash::Mcp(sub) => return self.mcp_command(a, sub),
                        Slash::Knowledge => {
                            self.show_knowledge(a, 8, String::new());
                            return Ok(());
                        }
                        Slash::SaveSolution => {
                            if !self.knowledge_writable(a) {
                                return Err("Use o modo Agente com Plano desligado para gravar na biblioteca.".into());
                            }
                            let Some(draft) = self.solution_draft.as_ref() else {
                                a.set_draft("".into());
                                a.set_note("Nenhum rascunho pendente nesta conversa. O Loop o cria ao corrigir uma falha e passar no verificador.".into());
                                return Ok(());
                            };
                            let prepared = knowledge::prepare(draft.clone())?;
                            let review = chat::knowledge_review_text(&prepared, false);
                            a.set_draft("".into());
                            self.present_review(a, Review::Solution(prepared), review);
                            return Ok(());
                        }
                        Slash::SaveSkill(name) => {
                            if !self.knowledge_writable(a) {
                                return Err(
                                    "Use /salvar-habilidade no modo Agente, com Plano desligado."
                                        .into(),
                                );
                            }
                            if name.is_empty() {
                                return Err("Informe um nome: /salvar-habilidade <nome>.".into());
                            }
                            let Some(draft) = self.skill_draft.as_ref() else {
                                a.set_draft("".into());
                                a.set_note(
                                    "Nenhum rascunho de habilidade pendente nesta conversa.".into(),
                                );
                                return Ok(());
                            };
                            let prepared = skills::prepare(&self.root, name, draft)?;
                            let review = format!(
                                "Nome: {name}\nDestino: habilidades\\{name}.md\nOrigem: rascunho do Loop após verificação local.\n\n{prepared}"
                            );
                            a.set_draft("".into());
                            self.present_review(
                                a,
                                Review::Skill {
                                    name: name.to_owned(),
                                    prepared,
                                },
                                review,
                            );
                            return Ok(());
                        }
                        Slash::Status => {
                            let agent = a.get_agent();
                            let project = self.missing.as_ref().unwrap_or(&self.folder);
                            let status = format!(
                                "Motor: {} · {}\nModelo: {}\nModo: {}\nProjeto: {}\nInternet: {} · Autoaprovar: {}\nHabilidade: {}",
                                a.get_engine_name(),
                                a.get_status(),
                                if !self.engine_ready || self.session.engine.model().is_empty() {
                                    "não selecionado"
                                } else {
                                    self.session.engine.model()
                                },
                                if agent && self.session.plan {
                                    "Agente · Plano ON"
                                } else if agent && a.get_looping() {
                                    "Agente · Plano OFF · Loop ON"
                                } else if agent {
                                    "Agente · Plano OFF"
                                } else {
                                    "Só chat"
                                },
                                project.display(),
                                self.session.internet_level().label(),
                                if agent && self.session.enabled() {
                                    "ON"
                                } else {
                                    "OFF"
                                },
                                self.session
                                    .skill
                                    .as_ref()
                                    .map_or("normal", |v| v.0.as_str())
                            );
                            self.show_knowledge(
                                a,
                                7,
                                format!(
                                    "{status}\nRascunho de habilidade: {}\n\nBiblioteca de conhecimento\n",
                                    if self.skill_draft.is_some() {
                                        "disponível · /salvar-habilidade <nome>"
                                    } else {
                                        "nenhum"
                                    }
                                ),
                            );
                            return Ok(());
                        }
                        Slash::Normal | Slash::Skill(_) => {
                            self.session.skill = if let Slash::Skill(name) = cmd {
                                Some(context::skill(&self.root, name)?)
                            } else {
                                None
                            };
                            a.set_skill(
                                self.session
                                    .skill
                                    .as_ref()
                                    .map_or("", |v| v.0.as_str())
                                    .into(),
                            );
                            self.generation += 1;
                            a.set_draft("".into());
                            return Ok(());
                        }
                    }
                }
                self.start_turn(a, prompt, false)?;
            }
            _ => {}
        }
        Ok(())
    }
    fn on(&mut self, a: &App, e: Event) -> Result<()> {
        let e = match e {
            Event::TaskDone(result) => return self.finish_task_turn(a, result),
            e => e,
        };
        if self.restore_running()
            && !matches!(
                &e,
                Event::Action(_)
                    | Event::Quit
                    | Event::XrayDone(..)
                    | Event::Health(_)
                    | Event::Metrics(_)
            )
        {
            return Ok(());
        }
        if a.get_working() && self.cancel.load(Ordering::Acquire) {
            match e {
                Event::Done(_) | Event::Backup(_) => {
                    self.session.web.panel_finished(None);
                    if a.get_research_panel_open(){self.refresh_research_panel(a);a.set_research_panel_active(false);}
                    self.worker = None;
                    self.pending_solution = None;
                    self.pending_skill = None;
                    a.set_busy(false);
                    a.set_working(false);
                    self.activity_stopped();
                    let visual=self.recover_turn_draft(a);
                    let checkpoint_kept =
                        self.remember_interrupted_write(a, "Turno interrompido.")?;
                    if !checkpoint_kept {
                        self.retain_interrupted_activity(a)?;
                    }
                    self.pending_tools.clear();
                    self.pending_sources.clear();
                    self.pending_articles.clear();
                    self.display(a, None);
                    a.set_note(
                        if visual {
                            "Análise interrompida. Reanexe a imagem se quiser tentar de novo."
                        } else if checkpoint_kept {
                            "Interrompido. Alterações já concluídas têm checkpoint para revisão."
                        } else {
                            "Interrompido. Ações já concluídas foram mantidas."
                        }
                        .into(),
                    );
                    if self.exiting {
                        self.command(a, Cmd::Quit, "Encerrando o servidor…")
                    }
                    return Ok(());
                }
                Event::Action(_)
                | Event::Health(_)
                | Event::ProfileHealth(..)
                | Event::Metrics(_)
                | Event::KnowledgeSummary(..)
                | Event::TaskUpdate(_)
                | Event::Activity(_)
                | Event::LocalRevealDone(..)
                | Event::XrayDone(..) => {}
                _ => return Ok(()),
            }
        }
        match e {
            Event::Cycle(t, path) => {
                a.set_cycle(t.into());
                a.set_snapshot_path(path.into())
            }
            Event::Backup(msg) => {
                self.worker = None;
                a.set_busy(false);
                a.set_working(false);
                a.set_note(msg.into())
            }
            Event::Action(op) => self.action(a, &op)?,
            Event::Manage(i) => {
                if !a.get_busy()
                    && a.get_page() == 0
                    && let Some(path) = self.paths.get(i as usize)
                    && let Some(row) = self.catalog.iter().find(|e| &e.file == path)
                {
                    self.managing = Some(row.clone());
                    a.set_selected_title(row.label.as_str().into());
                    a.set_edited_title(row.label.as_str().into());
                    a.set_selected_pin(row.meta.pinned);
                    a.set_page(4);
                }
            }
            Event::Open(i) => {
                if let Some(p) = self.paths.get(i as usize) {
                    self.change(a, Some(p.clone()))?
                }
            }
            Event::Copy(i) => {
                if let Some(t) = a.get_turns().row_data(i as usize) {
                    clipboard_win::set_clipboard_string(t.body.as_str())
                        .map_err(|_| "Não foi possível copiar")?;
                    a.set_note("Texto copiado.".into())
                }
            }
            Event::CopyBlock(row, index) => {
                if row >= 0
                    && index >= 0
                    && let Some(block) = a
                        .get_turns()
                        .row_data(row as usize)
                        .and_then(|turn| turn.blocks.row_data(index as usize))
                    && block.code
                {
                    clipboard_win::set_clipboard_string(block.text.as_str())
                        .map_err(|_| "Não foi possível copiar o bloco")?;
                    a.set_note("Bloco de código copiado.".into());
                }
            }
            Event::RestoreTurn(row) => self.restore_turn(a, row)?,
            Event::Recent(row) => {
                if row >= 0
                    && let Some(path) = self.recent_paths.get(row as usize).cloned()
                {
                    self.change(a, Some(path))?;
                }
            }
            Event::PickCommand(row) => {
                if !a.get_busy()
                    && a.get_page() == 0
                    && row >= 0
                    && let Some(command) = self.suggestions.get(row as usize)
                {
                    a.set_draft(command.as_str().into());
                }
            }
            Event::DraftChanged => self.refresh_commands(a),
            Event::Regenerate => self.regenerate(a)?,
            Event::EditLast => self.edit_last(a)?,
            Event::B4Inspect(row, epoch) => self.b4_inspect(a, row, epoch),
            Event::B4Verify(row, epoch) => self.b4_open_verifier(a, row, epoch),
            Event::B4VerifyRun(rule, input, serial) => self.b4_run_verifier(a, rule, input.as_str(), serial),
            Event::ResponseEvidence(evidence) => {
                if a.get_working()
                    && !self.cancel.load(Ordering::Acquire)
                    && let Some(turn) = self.b4.pending.as_mut()
                    && evidence.timeline.turn_started >= turn.accepted && turn.evidence.is_none()
                {
                    turn.evidence = Some(evidence);
                }
            }
            Event::ReplyTelemetry(telemetry, reasoning) => {
                if a.get_working() && !self.prompt.is_empty() {
                    self.pending_telemetry = Some(telemetry);
                    self.pending_reasoning = reasoning.chars().take(4_000).collect();
                }
            }
            Event::Count(_, _) => {}
            Event::Metrics(sample) => {
                a.set_ram_summary(sample.ram.into());
                a.set_vram_summary(sample.vram.into());
                a.set_metrics(sample.summary.into());
            }
            Event::KnowledgeSummary(ticket, text) => self.finish_knowledge_read(a, ticket, &text),
            Event::XrayDone(ticket, outcome) => self.finish_xray(a, ticket, outcome),
            Event::Tool(t) => self.pending_tools.push(t),
            Event::Activity(update) => {
                if a.get_working() {
                    self.activity_update(update);
                }
            }
            Event::OpenLocal(id) => self.open_local(a, id),
            Event::LocalRevealDone(id, revealed) => self.local_reveal_done(a, id, revealed),
            Event::RefreshShell => self.refresh_shell_view(a),
            Event::ShellCommand(name) => self.shell_command(a, &name)?,
            Event::RefreshResearchPanel => { if a.get_research_panel_open(){self.refresh_research_panel(a);} }
            Event::OpenResearchSource(i) => {
                if a.get_page() == 0
                    && a.get_research_panel_open()
                    && let Some(url) = self.research_link(i)
                    && !self.testing
                {
                    windows::open_public_url(&url)?;
                }
            }
            Event::WebSources(sources) => {
                if a.get_research_panel_open(){self.refresh_research_panel(a);}
                if a.get_working() {
                    history::merge_sources(&mut self.pending_sources, sources);
                }
            }
            Event::PublicArticles(receipts) => {
                // The validated public reply publishes receipts on the same
                // worker channel immediately before Done, never for Agent.
                if a.get_working() && self.pending_chat && !self.cancel.load(Ordering::Acquire) {
                    self.pending_articles = receipts;
                }
            }
            Event::OpenSource(turn, index) => {
                if a.get_page() == 0
                    && turn >= 0
                    && turn % 2 == 1
                    && index >= 0
                    && let Some(source) = self
                        .sources
                        .get(turn as usize / 2)
                        .and_then(|sources| sources.get(index as usize))
                {
                    windows::open_public_url(&source.url)?;
                }
            }
            Event::DropImage(path) => {
                if a.get_page()==0 && a.get_conversation_view()==0 && !a.get_busy() && !a.get_agent() && a.get_vision_ready() && self.image.is_none() && !self.editing_last { self.attach_selected(a,&path)?; }
            }
            Event::Info(msg) => a.set_note(msg.into()),
            Event::Health(h) => {
                if self.engine_ready && self.session.engine.is_basalt() {
                    self.activity_health(&h);
                    Self::apply_engine_health(a, &h);
                    if a.get_page()==1 && (a.get_loaded() || a.get_model_starting()) { self.memory_budget.reset(a); }
                }
            }
            Event::ProfileHealth(epoch, health) => {
                if self.engine_ready && epoch == self.engine_epoch {
                    self.activity_health(&health);
                    Self::apply_engine_health(a, &health);
                    if a.get_page()==1 && (a.get_loaded() || a.get_model_starting()) { self.memory_budget.reset(a); }
                }
            }
            Event::EngineProbe(ticket, result) => {
                if ticket == self.engine_probe && a.get_page() == 11 {
                    a.set_engine_testing(false);
                    match result {
                        Ok(models) if models.is_empty() => {
                            a.set_engine_feedback(
                                "Serviço respondeu, mas não anunciou modelos em /v1/models.".into(),
                            );
                        }
                        Ok(models) => {
                            let count = models.len();
                            if a.get_engine_kind() != 0 {
                                let chosen = a.get_engine_model();
                                let known = models.iter().any(|id| id == chosen.as_str());
                                a.set_found_endpoint(a.get_engine_endpoint());
                                a.set_found_models(ModelRc::new(VecModel::from(
                                    models.iter().map(|m| SharedString::from(m.as_str())).collect::<Vec<_>>(),
                                )));
                                if count == 1 && chosen.trim().is_empty() {
                                    a.set_engine_model(models[0].as_str().into());
                                } else if count > 1 || !known {
                                    a.set_selecting_model(true);
                                }
                            }
                            a.set_engine_feedback(format!("Conexão confirmada · {count} modelo(s) disponíveis. Confira a seleção antes de salvar.").into());
                        }
                        Err(error) => {
                            a.set_engine_feedback(format!("Conexão não confirmada: {error}").into())
                        }
                    }
                }
            }
            Event::WebReview(s, urls, answer) => {
                if self.testing || !self.session.online() || self.review.is_some() {
                    let _ = answer.send(false);
                    return Ok(());
                }
                a.set_picked(ModelRc::new(VecModel::from(vec![false; urls.len()])));
                a.set_web_urls(ModelRc::new(VecModel::from(
                    urls.into_iter().map(SharedString::from).collect::<Vec<_>>(),
                )));
                self.present_review(a, Review::Web(answer), s);
            }
            Event::LocalDiff(text, rows, answer) => {
                if self.testing || self.review.is_some() || !a.get_working() || !a.get_agent() {
                    let _ = answer.send(false);
                    return Ok(());
                }
                if self.session.enabled() {
                    let _ = answer.send(true);
                    return Ok(());
                }
                self.present_review(a, Review::Local(answer), text);
                a.set_review_diff(ModelRc::new(VecModel::from(
                    rows.into_iter()
                        .map(|row| DiffRow {
                            kind: row.kind.into(),
                            text: row.text.into(),
                        })
                        .collect::<Vec<_>>(),
                )));
            }
            Event::Review(s, answer) => {
                if self.testing || self.review.is_some() {
                    let _ = answer.send(false);
                    return Ok(());
                }
                if self.session.enabled() {
                    let _ = answer.send(true);
                    return Ok(());
                }
                self.present_review(a, Review::Local(answer), s);
            }
            Event::TaskUpdate(task) => {
                if self.task_running
                    && self
                        .current_task
                        .as_ref()
                        .is_some_and(|current| current.id == task.id)
                {
                    self.record_task_activity(&task.trail);
                    self.current_task = Some(*task);
                    self.refresh_task_view(a);
                }
            }
            Event::TaskCommandReview(text, reply) => {
                if self.can_review_task_command(a) && self.review.is_none() {
                    self.present_review(a, Review::TaskCommand(reply), text);
                } else {
                    let _ = reply.send(false);
                }
            }
            Event::TaskDone(_) => unreachable!("processada antes da triagem"),
            Event::McpReview(text, answer) => {
                if !self.mcp_writable(a) || !a.get_working() || self.review.is_some() {
                    let _ = answer.send(false);
                    return Ok(());
                }
                self.present_review(a, Review::Mcp(answer), text);
            }
            Event::LspApproval(text, answer) => {
                if !self.xray_available(a) || !a.get_working() || self.review.is_some() {
                    let _ = answer.send(false);
                    return Ok(());
                }
                self.present_review(a, Review::Lsp(answer), text);
            }
            Event::KnowledgeReview(text, answer) => {
                if !self.knowledge_writable(a) || !a.get_working() || self.review.is_some() {
                    let _ = answer.send(false);
                    return Ok(());
                }
                // A knowledge note always requires individual consent, even with Auto local on.
                self.present_review(a, Review::Knowledge(answer), text);
            }
            Event::SkillDraft(draft) => {
                if self.knowledge_writable(a)
                    && a.get_working()
                    && a.get_looping()
                    && !draft.trim().is_empty()
                    && draft.len() <= 16_000
                    && draft.chars().count() <= 4_000
                {
                    self.pending_skill = Some(draft);
                }
            }
            Event::SolutionDraft(draft) => {
                if self.knowledge_writable(a) && a.get_working() && a.get_looping() {
                    self.pending_solution = Some(draft);
                }
            }
            Event::Chunk(s) => {
                // Streaming changes only the last response, even in a large thread.
                let turns = a.get_turns();
                let index = if self.replacing {
                    self.history.len().saturating_sub(1)
                } else {
                    self.history.len() + 1
                };
                if turns.row_count() == index + 1 {
                    let advances = crate::response_metrics::mode().inspector && self.b4.pending.is_some() && !s.trim().is_empty() && turns.row_data(index)
                        .is_some_and(|old| old.body.as_str() != s);
                    turns.set_row_data(index, turn(index, &s, None, &[]));
                    if advances && let Some(turn) = self.b4.pending.as_mut() {
                        turn.applied(Instant::now());
                    }
                    if a.get_conversation_view() == 0 {
                        Self::scroll_down(a);
                    }
                }
            }
            Event::Quit => {
                if self.restore_running() {
                    self.cancel_xray(a);
                    return Ok(());
                }
                if !self.exiting {
                    self.cancel_xray(a);
                    self.session.shutdown_lsp();
                    self.session.shutdown_mcp();
                }
                windows::untray();
                slint::quit_event_loop()?;
            }
            Event::Done(res) => {
                self.session.web.panel_finished(res.as_ref().ok().map(String::as_str));
                if a.get_research_panel_open(){self.refresh_research_panel(a);a.set_research_panel_active(false);}
                let solution = self.pending_solution.take();
                let skill = self.pending_skill.take();
                self.session.web.clear();
                if self.quit_pending {
                    self.quit_pending = false;
                    self.exiting = false;
                    a.set_busy(false);
                    if !self.testing {
                        restore(a)
                    }
                    return Err(res
                        .err()
                        .unwrap_or_else(|| "Não foi possível encerrar o servidor.".to_owned())
                        .into());
                }
                if self.exiting {
                    self.command(a, Cmd::Quit, "Encerrando o servidor…");
                    return Ok(());
                }
                a.set_cycle("".into());
                let chat = a.get_working();
                if chat {
                    self.activity_stopped();
                    self.worker = None;
                    self.connection.stop();
                    self.generation += 1;
                }
                if !chat {
                    perf::init(&self.root, a);
                }
                a.set_busy(false);
                a.set_working(false);
                a.set_note("".into());
                if self.testing {
                    trace(&format!(
                        "{} {:?}",
                        a.get_status(),
                        res.as_ref().map(|s| s.chars().take(80).collect::<String>())
                    ));
                }
                if let Err(e) = res {
                    self.b4.pending = None;
                    self.pending_articles.clear();
                    if chat {
                        let visual=self.recover_turn_draft(a);
                        let checkpoint_kept =
                            self.remember_interrupted_write(a, "Turno concluído com erro.")?;
                        if !checkpoint_kept {
                            self.retain_interrupted_activity(a)?;
                        }
                        self.display(a, None);
                        if visual {return Err(format!("{e} Reanexe a imagem para tentar de novo.").into());}
                        if checkpoint_kept {
                            a.set_note(
                                format!("{e} · Há um checkpoint das alterações já feitas.").into(),
                            );
                            return Ok(());
                        }
                    }
                    return Err(e.into());
                }
                if chat {
                    let found_solution = solution.is_some();
                    let found_skill = skill.is_some();
                    if found_solution {
                        self.solution_draft = solution;
                    }
                    if found_skill {
                        self.skill_draft = skill;
                    }
                    match (found_solution, found_skill) {
                        (true, true) => a.set_note("Solução e habilidade disponíveis. Use /salvar-solucao ou /salvar-habilidade <nome> para revisar.".into()),
                        (true, false) => a.set_note("Solução validada disponível. Use /salvar-solucao para revisar.".into()),
                        (false, true) => a.set_note("Rascunho de habilidade disponível. Use /salvar-habilidade <nome> para revisar.".into()),
                        (false, false) => {}
                    }
                    let visual=std::mem::take(&mut self.image_in_flight);
                    let reply = res.unwrap();
                    // A confident local reply is not a reason to browse. Only a clear
                    // uncertainty signal and a safely mapped public topic can propose
                    // one reviewed retry. Keep the first reply if the user refuses.
                    let retry_plan = if !visual && self.pending_chat && !self.replacing
                        && self.session.auto_research() && !self.session.catalog_research()
                        && self.session.web.research_snapshot()["plan"].is_null() {
                        crate::auto_policy::after_uncertain(&self.prompt, &reply)
                    } else { None };
                    let replacing = self.commit_reply(a, reply)?;
                    if let Some(plan) = retry_plan && self.can_replace_last(a) {
                        let preview=format!("A resposta local sinalizou dúvida. Você pode mantê-la ou conferir as fontes.\n\n{}", plan.preview(InternetLevel::Fast));
                        self.present_review(a, Review::Research(Box::new(ResearchChoice {
                            agent:false, replacing:true, project:self.folder.clone(), prompt:self.prompt.clone(),
                            plan, level:InternetLevel::Fast
                        })), preview);
                    }
                    if !self.testing && !replacing && !visual {
                        let added = if self.missing.is_none() {
                            context::learn(&self.root, &self.folder, &self.prompt)?
                        } else {
                            0
                        };
                        if added > 0 && !found_solution && !found_skill {
                            a.set_note(
                                format!(
                                    "Memória atualizada · {added} nova(s) nota(s) em Desempenho"
                                )
                                .into(),
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
fn trace(s: &str) {
    use std::io::Write;
    if let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("rust-test.log")
    {
        let _ = writeln!(f, "{s}");
    }
}
fn snapshot(a: &App, name: &str) -> Result<()> {
    snapshot_size(a, name).map(|_| ())
}

fn snapshot_size(a: &App, name: &str) -> Result<(u32, u32)> {
    let im = a.window().take_snapshot()?;
    let dimensions = (im.width(), im.height());
    let mut enc = png::Encoder::new(fs::File::create(name)?, dimensions.0, dimensions.1);
    enc.set_color(png::ColorType::Rgba);
    let mut w = enc.write_header()?;
    w.write_image_data(im.as_bytes())?;
    Ok(dimensions)
}
#[cfg(feature = "qa")]
fn sprint9_smoke(a: &App, mut state: State) -> Result<()> {
    use std::{cell::RefCell, rc::Rc};
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    a.window().set_size(slint::LogicalSize::new(760., 575.));
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(180),
        move || {
            let Some(a) = weak.upgrade() else { return };
            let result = (|| -> Result<()> {
                match state.step {
                    0 => {
                        a.set_agent(false);
                        assert_eq!(a.get_internet_level(), 3);
                        assert!(state.session.auto_research() && !state.session.online());
                        state.action(&a, "internet-off")?;
                        assert_eq!(a.get_internet_level(), 0);
                        state.action(&a, "internet-fast")?;
                        assert_eq!(state.session.internet_level(), InternetLevel::Fast);
                    }
                    1 => {
                        snapshot(&a, "s9-chat.png")?;
                        state.action(&a, "agent-mode")?;
                        assert_eq!(a.get_internet_level(), 0);
                        state.action(&a, "internet-deep")?;
                        assert!(a.get_agent());
                        assert_eq!(a.get_internet_level(), 2);
                    }
                    2 => {
                        snapshot(&a, "s9-agent.png")?;
                        state.action(&a, "new")?;
                        assert_eq!(a.get_internet_level(), 0);
                        let stub = state.root.join("historico").join("s9-legacy.json");
                        fs::write(&stub, br#"["Pergunta antiga","Resposta antiga"]"#)?;
                        state.action(&a, "internet-fast")?;
                        state.change(&a, Some(stub))?;
                        assert_eq!(a.get_internet_level(), 0);
                        assert_eq!(state.sources, vec![Vec::<history::WebSource>::new()]);
                        a.set_agent(false);
                        state.history = vec![
                            "Qual é a documentação de Option?".into(),
                            "A documentação abaixo descreve as opções Some e None.".into(),
                        ];
                        state.sources = vec![vec![history::WebSource {
                            url: "https://doc.rust-lang.org/1.85.0/std/option/enum.Option.html"
                                .into(),
                            title: "Option: documentação Rust 1.85.0".into(),
                            domain: "doc.rust-lang.org".into(),
                            authority: "oficial".into(),
                            from_cache: true,
                            fetched_at: None,
                        }]];
                        state.display(&a, None);
                        let row = a.get_turns().row_data(1).ok_or("Sem resposta")?;
                        let source = row.sources.row_data(0).ok_or("Sem fonte")?;
                        assert_eq!(source.label.as_str(), "oficial");
                        assert!(source.from_cache);
                    }
                    3 => {
                        snapshot(&a, "s9-sources.png")?;
                        fs::write("s9-smoke.ok", "Sprint 9: Chat / Agente / fontes / reset")?;
                        slint::quit_event_loop()?;
                    }
                    _ => {}
                }
                Ok(())
            })();
            if let Err(e) = result {
                *failed.borrow_mut() = Some(e.to_string());
                let _ = slint::quit_event_loop();
            }
            state.step += 1;
        },
    );
    a.run()?;
    if let Some(message) = failure.borrow_mut().take() {
        return Err(message.into());
    }
    if !Path::new("s9-smoke.ok").is_file() {
        return Err("QA não concluiu.".into());
    }
    Ok(())
}
#[cfg(feature = "qa")]
fn sprint10_smoke(a: &App, mut state: State) -> Result<()> {
    use std::{cell::RefCell, rc::Rc};
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    let mut verdict = None;
    let mut original_inventory = String::new();
    let draft = knowledge::Draft {
        title: "QA: corrigir E0382 no Loop".into(),
        category: "Solucoes-validadas".into(),
        content: "O verificador local de teste registrou E0382 após consumir um valor. A fixture mudou a chamada para usar uma referência; o verificador retornou código 0.".into(),
        source: "Verificador local do Loop (QA)".into(),
        version: Some("1.0.0".into()),
        project: Some("Gume-QA".into()),
        ttl_days: 30,
        tags: vec!["rust".into(), "loop".into()],
        validated_local: true,
    };
    a.window().set_size(slint::LogicalSize::new(760., 575.));
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(180),
        move || {
            let Some(a) = weak.upgrade() else { return };
            let result = (|| -> Result<()> {
                let send = |state: &mut State, command: &str| {
                    a.set_draft(command.into());
                    state.action(&a, "send")
                };
                match state.step {
                    0 => {
                        a.set_agent(false);
                        assert!(!a.get_online());
                        original_inventory = knowledge::inventory(&state.root)?;
                        send(&mut state, "/kb")?;
                        assert_eq!(a.get_page(), 8);
                        assert!(a.get_status_text().contains("conhecimento"));
                    }
                    1 => {
                        snapshot(&a, "s10-library.png")?;
                        state.action(&a, "reject")?;
                        send(&mut state, "/status")?;
                        assert_eq!(a.get_page(), 7);
                        assert!(a.get_status_text().contains("Biblioteca de conhecimento"));
                    }
                    2 => {
                        snapshot(&a, "s10-status.png")?;
                        state.action(&a, "reject")?;
                        state.action(&a, "agent-mode")?;
                        state.action(&a, "loop")?;
                        state.prompt = "Exemplo sintético de correção no Loop".into();
                        a.set_busy(true);
                        a.set_working(true);
                        state.on(&a, Event::SolutionDraft(draft.clone()))?;
                        assert!(state.solution_draft.is_none());
                        state.on(
                            &a,
                            Event::Done(Ok("Verificador sintético: código 0.".into())),
                        )?;
                        assert!(state.solution_draft.is_some());
                        send(&mut state, "/salvar-solucao")?;
                        assert!(a.get_knowledge_review() && a.get_solution_review());
                        assert!(a.get_review().contains("Verificador local do Loop (QA)"));
                    }
                    3 => {
                        snapshot(&a, "s10-solution.png")?;
                        state.action(&a, "all")?;
                        state.action(&a, "batch")?;
                        assert_eq!(a.get_page(), 2);
                        assert_eq!(knowledge::inventory(&state.root)?, original_inventory);
                        state.action(&a, "reject")?;
                        assert!(state.solution_draft.is_some());
                        assert_eq!(knowledge::inventory(&state.root)?, original_inventory);
                        send(&mut state, "/salvar-solucao")?;
                        state.action(&a, "accept")?;
                        assert!(state.solution_draft.is_none());
                        assert_ne!(knowledge::inventory(&state.root)?, original_inventory);

                        let preview = knowledge::prepare(knowledge::Draft {
                            title: "QA: sugestão da comunidade".into(),
                            source: "Leitura técnica (QA)".into(),
                            validated_local: false,
                            category: "Rust".into(),
                            ..draft.clone()
                        })?;
                        let (tx, rx) = mpsc::channel();
                        state.session.set(true);
                        a.set_auto_approve(true);
                        a.set_busy(true);
                        a.set_working(true);
                        state.on(
                            &a,
                            Event::KnowledgeReview(chat::knowledge_review_text(&preview, true), tx),
                        )?;
                        assert!(a.get_knowledge_review() && !a.get_solution_review());
                        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
                        verdict = Some(rx);
                    }
                    4 => {
                        snapshot(&a, "s10-knowledge-save.png")?;
                        let rx = verdict.take().ok_or("QA sem canal de revisão")?;
                        state.action(&a, "all")?;
                        state.action(&a, "batch")?;
                        assert_eq!(a.get_page(), 2);
                        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
                        state.action(&a, "reject")?;
                        assert!(!rx.try_recv()?);
                        state.on(&a, Event::SolutionDraft(draft.clone()))?;
                        state.on(&a, Event::Done(Ok("Novo rascunho sintético".into())))?;
                        assert!(state.solution_draft.is_some());
                        state.action(&a, "plan")?;
                        assert!(send(&mut state, "/salvar-solucao").is_err());
                        state.action(&a, "chat-mode")?;
                        assert!(send(&mut state, "/salvar-solucao").is_err());
                        state.action(&a, "new")?;
                        assert!(state.solution_draft.is_none());
                        fs::write(
                            "s10-smoke.ok",
                            "Sprint 10: inventário / status / Loop / revisão individual",
                        )?;
                        slint::quit_event_loop()?;
                    }
                    _ => {}
                }
                Ok(())
            })();
            if let Err(e) = result {
                *failed.borrow_mut() = Some(e.to_string());
                let _ = slint::quit_event_loop();
            }
            state.step += 1;
        },
    );
    a.run()?;
    if let Some(message) = failure.borrow_mut().take() {
        return Err(message.into());
    }
    if !Path::new("s10-smoke.ok").is_file() {
        return Err("QA da biblioteca não concluiu.".into());
    }
    Ok(())
}

#[cfg(feature = "qa")]
fn sprint11_smoke(a: &App, mut state: State) -> Result<()> {
    use std::{cell::RefCell, rc::Rc};
    fs::write(
        state.folder.join("fixture.rs"),
        "pub struct Fixture;\npub fn summarize() -> &'static str { \"qa\" }\n",
    )?;
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    a.window().set_size(slint::LogicalSize::new(760., 575.));
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(180),
        move || {
            let Some(a) = weak.upgrade() else { return };
            let result = (|| -> Result<()> {
                let send = |state: &mut State, command: &str| {
                    a.set_draft(command.into());
                    state.action(&a, "send")
                };
                match state.step {
                    0 => {
                        assert!(!a.get_online());
                        assert!(send(&mut state, "/mapa").is_err());
                        state.action(&a, "agent-mode")?;
                        send(&mut state, "/mapa")?;
                        assert_eq!(a.get_page(), 9);
                        assert!(
                            a.get_status_text().contains("symbol")
                                || a.get_status_text().contains("símbolo")
                        );
                        assert!(a.get_status_text().contains("summarize"));
                    }
                    1 => {
                        snapshot(&a, "s11-map.png")?;
                        state.action(&a, "reject")?;
                        send(&mut state, "/lsp status")?;
                        assert_eq!(a.get_page(), 10);
                        assert!(a.get_status_text().contains("fixture de QA"));
                    }
                    2 => {
                        snapshot(&a, "s11-lsp.png")?;
                        state.action(&a, "reject")?;
                        send(&mut state, "/status")?;
                        assert_eq!(a.get_page(), 7);
                        assert!(a.get_status_text().contains("Repo Map"));
                        assert!(a.get_status_text().contains("LSP"));
                    }
                    3 => {
                        snapshot(&a, "s11-status.png")?;
                        state.action(&a, "reject")?;
                        state.session.set(true);
                        a.set_auto_approve(true);
                        send(&mut state, "/lsp on")?;
                        assert_eq!(a.get_page(), 2);
                        assert!(a.get_lsp_review());
                        assert!(a.get_review().contains("rust-analyzer.exe"));
                    }
                    4 => {
                        snapshot(&a, "s11-approval.png")?;
                        state.action(&a, "all")?;
                        state.action(&a, "batch")?;
                        assert_eq!(a.get_page(), 2);
                        state.action(&a, "reject")?;
                        assert!(!state.session.lsp.active(&state.folder));
                        let (tx, rx) = mpsc::channel();
                        a.set_busy(true);
                        a.set_working(true);
                        state.on(
                            &a,
                            Event::LspApproval(
                                "Revisão sintética da ferramenta de linguagem.".into(),
                                tx,
                            ),
                        )?;
                        assert!(a.get_lsp_review());
                        state.action(&a, "all")?;
                        state.action(&a, "batch")?;
                        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
                        state.action(&a, "reject")?;
                        assert!(!rx.try_recv()?);
                        fs::write(
                            "s11-smoke.ok",
                            "Sprint 11: mapa / LSP / status / confirmação individual sem processo",
                        )?;
                        slint::quit_event_loop()?;
                    }
                    _ => {}
                }
                Ok(())
            })();
            if let Err(e) = result {
                *failed.borrow_mut() = Some(e.to_string());
                let _ = slint::quit_event_loop();
            }
            state.step += 1;
        },
    );
    a.run()?;
    if let Some(message) = failure.borrow_mut().take() {
        return Err(message.into());
    }
    if !Path::new("s11-smoke.ok").is_file() {
        return Err("QA de Repo Map e LSP não concluiu.".into());
    }
    Ok(())
}

#[cfg(feature = "qa")]
fn sprint12_smoke(a: &App, mut state: State) -> Result<()> {
    use std::{cell::RefCell, rc::Rc};
    const SAMPLE: &str = "# Revisar antes de gravar\n\n1. Reproduza a falha com o verificador.\n2. Faça uma alteração pequena.\n3. Rode o mesmo verificador novamente.";
    const SAVE: &str = "/salvar-habilidade qa-revisao-loop";
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    a.window().set_size(slint::LogicalSize::new(760., 575.));
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(180),
        move || {
            let Some(a) = weak.upgrade() else { return };
            let result = (|| -> Result<()> {
                let send = |state: &mut State, command: &str| {
                    a.set_draft(command.into());
                    state.action(&a, "send")
                };
                let fixture_turn = |state: &mut State, markdown: &str| -> Result<()> {
                    a.set_busy(true);
                    a.set_working(true);
                    state.prompt = "Exemplo sintético de habilidade reutilizável".into();
                    state.on(&a, Event::SkillDraft(markdown.to_owned()))
                };
                let path = state.root.join("habilidades/qa-revisao-loop.md");
                match state.step {
                    0 => {
                        assert!(!a.get_online());
                        assert!(send(&mut state, SAVE).is_err());
                        state.action(&a, "agent-mode")?;
                        state.action(&a, "loop")?;
                        fixture_turn(&mut state, SAMPLE)?;
                        assert!(state.skill_draft.is_none());
                        assert!(
                            state
                                .on(&a, Event::Done(Err("verificador sintético falhou".into())))
                                .is_err()
                        );
                        assert!(state.skill_draft.is_none() && state.pending_skill.is_none());
                        fixture_turn(&mut state, SAMPLE)?;
                        assert!(state.skill_draft.is_none());
                        state.on(
                            &a,
                            Event::Done(Ok("Verificador de QA retornou código 0.".into())),
                        )?;
                        assert!(state.skill_draft.is_some());
                        send(&mut state, "/status")?;
                        assert_eq!(a.get_page(), 7);
                        assert!(
                            a.get_status_text()
                                .contains("Rascunho de habilidade: disponível")
                        );
                    }
                    1 => {
                        snapshot(&a, "s12-status.png")?;
                        state.action(&a, "reject")?;
                        state.session.set(true);
                        a.set_auto_approve(true);
                        send(&mut state, SAVE)?;
                        assert_eq!(a.get_page(), 2);
                        assert!(a.get_skill_review());
                        assert!(a.get_review().contains("Revisar antes de gravar"));
                        assert!(!path.exists());
                    }
                    2 => {
                        snapshot(&a, "s12-skill.png")?;
                        state.action(&a, "all")?;
                        state.action(&a, "batch")?;
                        assert_eq!(a.get_page(), 2);
                        assert!(!path.exists());
                        state.action(&a, "reject")?;
                        assert!(state.skill_draft.is_some());
                        assert!(!path.exists());
                        send(&mut state, SAVE)?;
                        state.action(&a, "accept")?;
                        let saved = fs::read_to_string(&path)?;
                        assert!(saved.contains("Revisar antes de gravar"));
                        assert!(state.skill_draft.is_none());

                        fixture_turn(&mut state, "# Outra habilidade\n\nUma revisão diferente.")?;
                        state.on(
                            &a,
                            Event::Done(Ok("Nova habilidade sintética disponível.".into())),
                        )?;
                        if send(&mut state, SAVE).is_ok() {
                            assert_eq!(a.get_page(), 2);
                            assert!(state.action(&a, "accept").is_err());
                        }
                        assert_eq!(fs::read_to_string(&path)?, saved);
                        assert!(state.skill_draft.is_some());
                        state.action(&a, "plan")?;
                        assert!(send(&mut state, SAVE).is_err());
                        state.action(&a, "new")?;
                        assert!(state.skill_draft.is_none());
                        send(&mut state, SAVE)?;
                        assert!(a.get_note().contains("Nenhum rascunho de habilidade"));
                    }
                    3 => {
                        snapshot(&a, "s12-empty.png")?;
                        fs::write(
                            "s12-smoke.ok",
                            "Sprint 12: status / aprovação / colisão / conversa limpa",
                        )?;
                        slint::quit_event_loop()?;
                    }
                    _ => {}
                }
                Ok(())
            })();
            if let Err(e) = result {
                *failed.borrow_mut() = Some(e.to_string());
                let _ = slint::quit_event_loop();
            }
            state.step += 1;
        },
    );
    a.run()?;
    if let Some(message) = failure.borrow_mut().take() {
        return Err(message.into());
    }
    if !Path::new("s12-smoke.ok").is_file() {
        return Err("QA de habilidades não concluiu.".into());
    }
    Ok(())
}

#[cfg(feature = "qa")]
fn sprint13_smoke(a: &App, mut state: State) -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::{cell::RefCell, rc::Rc};
    const BEFORE: &str = "fn taxa() -> u32 {\n    10\n}\n";
    const AFTER: &str = "fn taxa() -> u32 {\n    12\n}\n";
    let workspace = state.root.join("projetos/atlas-local");
    let sample = state.root.join("projetos/catalogo-demo");
    fs::create_dir_all(&workspace)?;
    fs::create_dir_all(&sample)?;
    let conversation = state.root.join("historico/qa-atlas.json");
    for (file, folder, label) in [
        (conversation.clone(), &workspace, "Revisão da taxa no Atlas"),
        (
            state.root.join("historico/qa-catalogo.json"),
            &sample,
            "Documentação do catálogo",
        ),
    ] {
        let data = serde_json::to_vec(&serde_json::json!({
            "workspace_dir": folder, "messages": [label, "Resposta sintética da fixture."]
        }))?;
        history::save(&state.root, &file, None, &data)?;
    }
    state.list(a)?;
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    a.window().set_size(slint::LogicalSize::new(760., 575.));
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(240), move || {
        let Some(a) = weak.upgrade() else { return };
        let result = (|| -> Result<()> {
            let show_diff = |state: &mut State| -> Result<()> {
                let sample = history::diff(BEFORE, AFTER, 1);
                let (reply, _approval) = mpsc::channel();
                state.testing = false;
                a.set_agent(true);
                a.set_busy(true);
                a.set_working(true);
                let result = state.on(&a, Event::LocalDiff(
                    "Editar taxas.rs · linha 1\n\nANTES\n10\n\nDEPOIS\n12".into(), sample.rows, reply
                ));
                state.testing = true;
                a.set_busy(false);
                a.set_working(false);
                result?;
                assert_eq!(a.get_page(), 2);
                assert!(a.get_review_diff().row_count() >= 3);
                Ok(())
            };
            match state.step {
                0 => {
                    assert!(!a.get_online() && a.get_recent_projects().row_count() == 2);
                    snapshot(&a, "s13-home-small.png")?;
                    // Cards prepare modes only. No model, tool execution or WebReview is started.
                    state.action(&a, "command-web")?;
                    assert!(!a.get_agent() && a.get_internet_level() == 2 && !a.get_busy());
                    state.action(&a, "command-loop")?;
                    assert!(a.get_agent() && a.get_looping() && !a.get_busy());
                    state.action(&a, "chat-mode")?;
                    state.change(&a, Some(conversation.clone()))?;
                    state.history.clear();
                    state.timestamps.clear();
                    state.tools.clear();
                    state.sources.clear();
    state.articles.clear();
                    state.telemetry.clear();
                    state.reasoning.clear();
                    state.checkpoints.clear();
                    state.chat_turns.clear();
                    let key = state.conversation_key().ok_or("Fixture sem chave de checkpoint")?;
                    let turn = checkpoint::Turn::new(&state.root, &workspace, &key)?;
                    let path = workspace.join("taxas.rs");
                    fs::write(&path, BEFORE)?;
                    turn.apply("taxas.rs", Some(Sha256::digest(BEFORE).into()), AFTER.as_bytes(), || {
                        fs::write(&path, AFTER)?;
                        Ok(())
                    })?;
                    state.push_pair(PairData {
                        text: ["Atualize a taxa da fixture para 12.".into(), "Alterei somente o retorno de taxa().".into()],
                        timestamps: [Some("02:10".into()), Some("02:10".into())],
                        tools: vec!["edit_file: sucesso".into()], sources: vec![], articles: vec![],
                        telemetry: None, reasoning: String::new(), checkpoint: turn.id(), chat: false, trail: Default::default(),
                    });
                    a.set_busy(true);
                    a.set_working(true);
                    state.pending_chat = true;
                    state.prompt = "Como fica esse código?".into();
                    state.on(&a, Event::ReplyTelemetry(history::TurnTelemetry {
                        tokens: 96, elapsed_ms: 2400, generation_ms: 2000, estimated: false, reasoning_ms: Some(600),
                    }, "Conferi a função e separei o exemplo do restante da resposta.".into()))?;
                    state.on(&a, Event::Done(Ok(
                        "A função retorna a taxa atual.\n\n\x60\x60\x60rust\nfn taxa() -> u32 {\n    12\n}\n\x60\x60\x60\n\nO retorno é um inteiro sem sinal.".into()
                    )))?;
                    assert!(a.get_can_regenerate());
                    assert!(a.get_turns().row_data(3).unwrap().blocks.iter().any(|block| block.code));
                }
                1 => {
                    snapshot(&a, "s13-chat-small.png")?;
                    state.on(&a, Event::EditLast)?;
                    assert_eq!(a.get_draft(), "Como fica esse código?");
                    assert!(state.editing_last);
                    a.set_draft("/".into());
                    state.editing_last = false;
                    state.on(&a, Event::DraftChanged)?;
                    assert!(a.get_slash_suggestions().row_count() > 3);
                }
                2 => {
                    snapshot(&a, "s13-autocomplete-small.png")?;
                    a.set_draft("".into());
                    state.on(&a, Event::DraftChanged)?;
                    show_diff(&mut state)?;
                }
                3 => {
                    snapshot(&a, "s13-diff-small.png")?;
                    state.action(&a, "reject")?;
                    state.on(&a, Event::RestoreTurn(1))?;
                    assert!(a.get_checkpoint_review() && a.get_review().contains("taxas.rs"));
                }
                4 => {
                    snapshot(&a, "s13-restore-small.png")?;
                    state.action(&a, "all")?;
                    assert!(a.get_checkpoint_review(), "Checkpoint deve recusar aprovação geral.");
                    state.action(&a, "reject")?;
                    assert_eq!(fs::read_to_string(workspace.join("taxas.rs"))?, AFTER);
                    for outcome in [
                        Ok(XrayOutcome::RestoreComplete("Sucesso confirmado pelo worker.".into())),
                        Err("Rollback parcial informado pelo worker.".into()),
                    ] {
                        let expected = if outcome.is_ok() { "Sucesso confirmado" } else { "Rollback parcial" };
                        state.xray_ticket += 1;
                        let ticket = state.xray_ticket;
                        let cancel = Arc::new(AtomicBool::new(false));
                        state.xray = Some(XrayTask { ticket, page: 9, cancel: cancel.clone(), kind: XrayKind::Restore });
                        a.set_page(9);
                        a.set_busy(true);
                        a.set_xray_working(true);
                        state.action(&a, "reject")?;
                        state.action(&a, "exit")?;
                        state.action(&a, "new")?;
                        state.on(&a, Event::Quit)?;
                        assert!(cancel.load(Ordering::Acquire) && !state.exiting);
                        assert_eq!(state.file.as_ref(), Some(&conversation));
                        assert!(a.get_page() == 9 && a.get_busy() && a.get_xray_working());
                        state.on(&a, Event::XrayDone(ticket - 1, Err("evento antigo".into())))?;
                        assert!(state.restore_running() && a.get_busy());
                        state.on(&a, Event::XrayDone(ticket, outcome))?;
                        assert!(!state.restore_running() && !a.get_busy());
                        assert_eq!(a.get_page(), 9);
                        assert!(a.get_status_text().contains(expected));
                        state.action(&a, "reject")?;
                    }
                    a.set_agent(false);
                    a.set_turns(ModelRc::default());
                    a.set_conversation_title("Nova conversa".into());
                    a.set_can_regenerate(false);
                    a.window().set_size(slint::LogicalSize::new(1280., 800.));
                }
                5 => {
                    snapshot(&a, "s13-home-wide.png")?;
                    state.display(&a, None);
                }
                6 => {
                    snapshot(&a, "s13-chat-wide.png")?;
                    show_diff(&mut state)?;
                }
                7 => {
                    snapshot(&a, "s13-diff-wide.png")?;
                    state.action(&a, "reject")?;
                    fs::write("s13-smoke.ok", "Sprint 13: hub, autocomplete, telemetria, blocos, diff e restauração revisável.")?;
                    slint::quit_event_loop()?;
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = result {
            *failed.borrow_mut() = Some(e.to_string());
            let _ = slint::quit_event_loop();
        }
        state.step += 1;
    });
    a.run()?;
    if let Some(e) = failure.borrow_mut().take() {
        return Err(e.into());
    }
    if !Path::new("s13-smoke.ok").is_file() {
        return Err("Smoke visual Sprint 13 não concluiu.".into());
    }
    Ok(())
}

#[cfg(feature = "qa")]
fn sprint15_smoke(a: &App, mut state: State) -> Result<()> {
    use std::{cell::RefCell, rc::Rc};
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    let mut mcp_vote = None;
    a.window().set_size(slint::LogicalSize::new(760., 575.));
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(180),
        move || {
            let Some(a) = weak.upgrade() else { return };
            let result = (|| -> Result<()> {
                match state.step {
                    0 => {
                        assert_eq!(a.get_page(), 11);
                        assert!(a.get_engine_onboarding());
                        assert!(!a.get_engine_ready() && !a.get_online());
                        assert!(!state.root.join("bin/basalt.exe").exists());
                        snapshot(&a, "s15-onboarding.png")?;
                        state.action(&a, "engine-ollama")?;
                        assert!(a.get_engine_endpoint().contains(":11434/"));
                        state.action(&a, "engine-lmstudio")?;
                        assert!(a.get_engine_endpoint().contains(":1234/"));
                        state.action(&a, "engine-custom")?;
                        a.set_engine_endpoint("http://127.0.0.1:18080/v1".into());
                        a.set_engine_model("qa-modelo-local".into());
                        a.set_engine_feedback("Prévia da configuração local. O QA visual não chama um servidor.".into());
                    }
                    1 => {
                        snapshot(&a, "s15-engine.png")?;
                        state.action(&a, "engine-save")?;
                        assert!(a.get_engine_ready() && !a.get_engine_managed() && !a.get_online());
                        assert_eq!(a.get_page(), 0);
                        assert_eq!(
                            engine::EngineProfile::load(&state.root)?.model(),
                            "qa-modelo-local"
                        );
                        a.set_count("~126 tokens · estimativa local".into());
                    }
                    2 => {
                        snapshot(&a, "s15-home.png")?;
                        state.action(&a, "agent-mode")?;
                        a.set_draft("/mcp status".into());
                        state.action(&a, "send")?;
                        assert_eq!(a.get_page(), 12);
                        assert!(a.get_status_text().contains("Nenhum servidor habilitado"));
                    }
                    3 => {
                        snapshot(&a, "s15-mcp.png")?;
                        state.action(&a, "reject")?;
                        state.session.set(true);
                        a.set_auto_approve(true);
                        a.set_busy(true);
                        a.set_working(true);
                        let (reply, rx) = mpsc::channel();
                        state.on(&a, Event::McpReview(
                            "Chamada demonstrativa; nenhum servidor será iniciado.\nServidor: ajuda-local\nFerramenta: consultar_resumo\nArgumentos: {\"nome\":\"fixture\"}".into(), reply
                        ))?;
                        assert!(a.get_mcp_review() && !a.get_mcp_launch());
                        state.action(&a, "all")?;
                        state.action(&a, "batch")?;
                        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
                        mcp_vote = Some(rx);
                    }
                    4 => {
                        snapshot(&a, "s15-approval.png")?;
                        state.action(&a, "reject")?;
                        assert!(!mcp_vote.take().ok_or("Revisão MCP sem canal.")?.try_recv()?);
                        assert!(!state.root.join("mcp_servers.json").exists());
                        fs::write("s15-smoke.ok", "Sprint 15: portabilidade / configuração / home / MCP desligado / revisão específica")?;
                        slint::quit_event_loop()?;
                    }
                    _ => {}
                }
                Ok(())
            })();
            if let Err(error) = result {
                *failed.borrow_mut() = Some(error.to_string());
                let _ = slint::quit_event_loop();
            }
            state.step += 1;
        },
    );
    a.run()?;
    if let Some(message) = failure.borrow_mut().take() {
        return Err(message.into());
    }
    if !Path::new("s15-smoke.ok").is_file() {
        return Err("QA visual do motor e MCP não concluiu.".into());
    }
    Ok(())
}

#[cfg(feature = "qa")]
fn polish_action_regression(a: &App, state: &mut State) -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{Ipv4Addr, TcpListener},
    };
    fn finish_turn(a: &App, state: &mut State) -> Result<()> {
        while a.get_working() {
            let event = state
                .worker
                .as_ref()
                .ok_or("Turno de QA sem worker.")?
                .recv_timeout(Duration::from_secs(18))?;
            state.on(a, event)?;
        }
        Ok(())
    }
    const ORIGINAL: &str = "resposta original do Chat";
    const EDIT: &str = "pergunta corrigida da fixture";
    const BEFORE: &str = "arquivo antes\n";
    const AFTER: &str = "arquivo depois\n";
    const DRIFT_LONG: &str = "mudança local posterior fora do checkpoint\n";
    const DRIFT_SAME_SIZE: &str = "Arquivo depois\n";
    let project = state.root.join("projetos/fluxos-qa");
    fs::create_dir_all(&project)?;
    a.set_page(0);
    a.set_agent(false);
    a.set_draft("".into());
    state.folder = project.clone();
    set_project_display(a, &project);
    state.file = Some(state.root.join("historico/polish-flows.json"));
    let file = state
        .file
        .clone()
        .ok_or("Fixture sem caminho de histórico.")?;
    let key = state
        .conversation_key()
        .ok_or("Fixture sem chave de checkpoint.")?;
    let checkpoint = checkpoint::Turn::new(&state.root, &project, &key)?;
    let target = project.join("checkpoint.txt");
    fs::write(&target, BEFORE)?;
    checkpoint.apply(
        "checkpoint.txt",
        Some(Sha256::digest(BEFORE).into()),
        AFTER.as_bytes(),
        || {
            fs::write(&target, AFTER)?;
            Ok(())
        },
    )?;
    let id = checkpoint
        .id()
        .ok_or("Checkpoint de fixture não foi criado.")?;
    state.push_pair(PairData {
        text: [
            "mude somente o arquivo da fixture".into(),
            "par anterior com checkpoint".into(),
        ],
        timestamps: [Some("12:30".into()), Some("12:30".into())],
        tools: vec!["edit_file: sucesso".into()],
        sources: vec![],
        articles: vec![],
        telemetry: None,
        reasoning: String::new(),
        checkpoint: Some(id.clone()),
        chat: false,
        trail: Default::default(),
    });
    state.push_pair(PairData {
        text: ["pergunta anterior da fixture".into(), ORIGINAL.into()],
        timestamps: [Some("12:31".into()), Some("12:31".into())],
        tools: vec![],
        sources: vec![],
        articles: vec![],
        telemetry: None,
        reasoning: String::new(),
        checkpoint: None,
        chat: true,
        trail: Default::default(),
    });
    state.save_history()?;
    let original_bytes = fs::read(&file)?;
    let prior_pair = state.history[..2].to_vec();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    state.session.engine = engine::EngineProfile::new(
        engine::EngineKind::Custom,
        Some(&format!("http://127.0.0.1:{port}/v1")),
        Some("polish-fixture"),
        Some(4096),
    )?;
    state.engine_ready = true;
    state.refresh_engine_ui(a);
    a.set_online(true);
    let (stop_ready, ready) = mpsc::channel();
    let (release_reply, release) = mpsc::channel();
    let server = thread::spawn(move || -> Result<()> {
        for step in 0..4 {
            let deadline = Instant::now() + Duration::from_secs(15);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            socket.set_nonblocking(false)?;
            socket.set_read_timeout(Some(Duration::from_secs(6)))?;
            let mut input = BufReader::new(&mut socket);
            let mut line = String::new();
            input.read_line(&mut line)?;
            assert_eq!(line.trim(), "POST /v1/chat/completions HTTP/1.1");
            let mut size = 0;
            loop {
                line.clear();
                if input.read_line(&mut line)? == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some((key, value)) = line.split_once(':')
                    && key.eq_ignore_ascii_case("content-length")
                {
                    size = value.trim().parse::<usize>()?;
                }
            }
            let mut request = vec![0; size];
            input.read_exact(&mut request)?;
            drop(input);
            let data: Value = serde_json::from_slice(&request)?;
            assert_eq!(data["model"], "polish-fixture");
            assert!(data.get("tools").is_none());
            let messages = data["messages"].as_array().ok_or("Mock sem mensagens.")?;
            assert_eq!(
                messages.last().ok_or("Mock sem pergunta.")?["content"],
                EDIT
            );
            assert!(messages.iter().any(|part| {
                part["content"]
                    .as_str()
                    .is_some_and(|text| text.contains("par anterior com checkpoint"))
            }));
            assert!(!messages.iter().any(|part| {
                part["content"].as_str().is_some_and(|text| {
                    text.contains(ORIGINAL)
                        || text.contains("resposta editada")
                        || text.contains("resposta regenerada")
                })
            }));
            if step == 0 {
                write!(
                    socket,
                    "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )?;
            } else if step < 3 {
                let text = if step == 1 {
                    "resposta editada"
                } else {
                    "resposta regenerada"
                };
                let frame = serde_json::json!({"choices":[{"delta":{"content":text},"finish_reason":"stop"}]});
                let wire = format!("data: {frame}\n\ndata: [DONE]\n\n");
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{wire}",
                    wire.len()
                )?;
            } else {
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
                )?;
                stop_ready
                    .send(())
                    .map_err(|_| "Fixture visual cancelada.")?;
                release.recv_timeout(Duration::from_secs(12))?;
            }
        }
        Ok(())
    });

    state.testing = false; // Exercise transactional writes, only in the disposable QA root.
    state.display(a, None);
    assert!(a.get_can_regenerate());
    a.set_draft("rascunho anterior mantido".into());
    assert!(state.on(a, Event::Regenerate).is_err());
    assert_eq!(a.get_draft(), "rascunho anterior mantido");
    a.set_draft("".into());
    state.on(a, Event::EditLast)?;
    assert_eq!(a.get_draft(), "pergunta anterior da fixture");
    a.set_draft(EDIT.into());
    state.action(a, "send")?;
    let failed = finish_turn(a, state).expect_err("A primeira geração usa HTTP 503");
    assert!(failed.to_string().contains("HTTP 503"));
    assert_eq!(a.get_draft(), EDIT);
    assert!(state.editing_last);
    assert_eq!(state.history[3], ORIGINAL);
    assert_eq!(fs::read(&file)?, original_bytes);
    state.action(a, "send")?;
    finish_turn(a, state)?;
    assert_eq!(
        state.history,
        [
            prior_pair.clone(),
            vec![EDIT.into(), "resposta editada".into()]
        ]
        .concat()
    );
    assert_eq!(state.checkpoints, [Some(id.clone()), None]);
    state.on(a, Event::Regenerate)?;
    finish_turn(a, state)?;
    assert_eq!(
        state.history,
        [prior_pair, vec![EDIT.into(), "resposta regenerada".into()]].concat()
    );
    let before_stop = fs::read(&file)?;
    let persisted = Transcript::decode(serde_json::from_slice(&before_stop)?)?;
    assert_eq!(persisted.checkpoints, [Some(id), None]);
    assert_eq!(persisted.chat_turns, [false, true]);
    state.on(a, Event::Regenerate)?;
    ready.recv_timeout(Duration::from_secs(10))?;
    state.action(a, "stop")?;
    finish_turn(a, state)?;
    let _ = release_reply.send(());
    server.join().unwrap()?;
    assert!(
        state.cancel.load(Ordering::Acquire),
        "Stop preserva o cancelamento do turno encerrado"
    );
    assert_eq!(state.history[3], "resposta regenerada");
    assert_eq!(a.get_draft(), EDIT);
    assert_eq!(fs::read(&file)?, before_stop);
    assert_eq!(fs::read_to_string(&target)?, AFTER);

    state.testing = true; // Execute restore inline for deterministic GUI checks; same backend.
    a.set_draft("".into());
    state.on(a, Event::RestoreTurn(1))?;
    assert!(a.get_checkpoint_review() && a.get_review().contains("checkpoint.txt"));
    state.action(a, "all")?;
    state.action(a, "batch")?;
    assert!(a.get_checkpoint_review());
    assert_eq!(fs::read_to_string(&target)?, AFTER);
    assert_eq!(AFTER.len(), DRIFT_SAME_SIZE.len());
    assert_ne!(AFTER, DRIFT_SAME_SIZE);
    assert!(DRIFT_LONG.len() > AFTER.len());
    for (changed, refused) in [
        (DRIFT_LONG, "Arquivo acima do limite do checkpoint."),
        (
            DRIFT_SAME_SIZE,
            "Arquivo alterado fora da cadeia: checkpoint.txt. Nada foi restaurado.",
        ),
    ] {
        assert!(a.get_checkpoint_review());
        fs::write(&target, changed)?;
        state.action(a, "accept")?;
        assert_eq!(a.get_status_text(), refused);
        assert_eq!(fs::read_to_string(&target)?, changed);
        assert_eq!(fs::read(&file)?, before_stop, "recusa mantém o histórico");
        state.action(a, "reject")?;
        fs::write(&target, AFTER)?;
        state.on(a, Event::RestoreTurn(1))?;
    }
    assert!(a.get_checkpoint_review());
    state.action(a, "accept")?;
    assert_eq!(fs::read_to_string(&target)?, BEFORE);
    assert_eq!(
        fs::read(&file)?,
        before_stop,
        "restaurar arquivos não edita o histórico"
    );
    state.action(a, "reject")?;

    let legacy = state.root.join("historico/polish-legacy.json");
    history::save(
        &state.root,
        &legacy,
        None,
        br#"["Pergunta antiga","Resposta antiga"]"#,
    )?;
    state.change(a, Some(legacy))?;
    assert!(!a.get_can_regenerate());
    state.on(a, Event::EditLast)?;
    state.on(a, Event::Regenerate)?;
    assert!(!a.get_working() && a.get_draft().is_empty());

    state.action(a, "agent-mode")?;
    const SKILL: &str = "# Conferir inferência local\n\nAnote a medição em uma janela separada. Compare as medições feitas no mesmo cenário.";
    state.skill_draft = Some(SKILL.into());
    a.set_draft("/salvar-habilidade inferencia-local".into());
    let skill_path = state.root.join("habilidades/inferencia-local.md");
    assert!(!skill_path.exists());
    state.action(a, "send")?;
    assert!(a.get_skill_review() && a.get_review().contains("Conferir inferência local"));
    state.action(a, "reject")?;
    assert!(!skill_path.exists());
    state.change(a, None)?;
    state.session.engine = Default::default();
    state.refresh_engine_ui(a);
    a.set_online(false);
    fs::write(
        "polish-actions.ok",
        "Editar, regenerar, HTTP 503, Stop, histórico antigo, checkpoint com divergência e com aceite válido, preview de habilidade recusado.",
    )?;
    Ok(())
}

#[cfg(feature = "qa")]
struct PolishMenuRecord {
    path: PathBuf,
    title: String,
    bytes: Vec<u8>,
}

#[cfg(feature = "qa")]
impl PolishMenuRecord {
    fn create(root: &Path, project: &Path, mode: &str, suffix: &str) -> Result<Self> {
        let path = root
            .join("historico")
            .join(format!("qa-menu-{mode}-{suffix}.json"));
        let title = format!(
            "QA-menu-{mode}-{suffix} · {}",
            "WWW Revisão longa ".repeat(7).trim_end()
        );
        let bytes = serde_json::to_vec(&serde_json::json!({
            "workspace_dir": project,
            "title": title,
            "messages": ["Pergunta sintética de QA", "Resposta sintética de QA"],
        }))?;
        history::save(root, &path, None, &bytes)?;
        Ok(Self { path, title, bytes })
    }

    fn filter_in_sidebar(&self, a: &App, state: &mut State) -> Result<()> {
        a.set_filter(self.title.as_str().into());
        state.filter_rows(a);
        if a.get_titles().row_count() != 1
            || a.get_titles()
                .row_data(0)
                .as_ref()
                .map(SharedString::as_str)
                != Some(self.title.as_str())
            || state.paths.len() != 1
            || state.paths.first() != Some(&self.path)
        {
            return Err("Filtro da fixture não exibiu a conversa exata.".into());
        }
        Ok(())
    }

    fn verify_unchanged(&self) -> Result<()> {
        if fs::read(&self.path)? != self.bytes {
            return Err("A conversa de fixture que deveria ser preservada mudou.".into());
        }
        Ok(())
    }

    fn click_options(
        &self,
        a: &App,
        state: &mut State,
        events: &mpsc::Receiver<Event>,
    ) -> Result<Value> {
        use slint::platform::{PointerEventButton, WindowEvent};
        if a.get_page() != 0 || a.get_busy() || state.managing.is_some() {
            return Err("Sidebar de fixture indisponível para clicar.".into());
        }
        let fits = a.get_qa_history_menu_fits() && a.invoke_qa_sidebar_menu_fits(0);
        let x = a.get_qa_history_menu_center_x();
        let y = a.get_qa_history_menu_center_y();
        let viewport = a.get_qa_history_viewport_width();
        let logical_height = a.window().size().height as f32 / a.window().scale_factor();
        if !fits || !(0.0 < x && x < viewport && 0.0 < y && y < logical_height) {
            return Err(format!("Menu longo fora da área clicável: posição=({x}, {y}), viewport={viewport}, janela={logical_height}, fit={fits}.").into());
        }
        let position = slint::LogicalPosition::new(x, y);
        a.window().dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        a.window().dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
        let event = events.try_recv().map_err(|e| {
            format!("O clique real no menu em ({x}, {y}) não disparou callback: {e}.")
        })?;
        if !matches!(&event, Event::Manage(0)) {
            return Err("O clique no menu não enviou o índice esperado (0 após filtro).".into());
        }
        state.on(a, event)?;
        if a.get_qa_history_dialog_title() != "Opções da conversa" {
            return Err(format!(
                "Título incorreto no painel de opções: {}.",
                a.get_qa_history_dialog_title()
            )
            .into());
        }
        if a.get_page() != 4
            || a.get_selected_title() != self.title.as_str()
            || state.managing.as_ref().map(|entry| &entry.file) != Some(&self.path)
            || !matches!(events.try_recv(), Err(mpsc::TryRecvError::Empty))
        {
            return Err(
                "O clique real não abriu Opções da conversa para a identidade de fixture.".into(),
            );
        }
        Ok(
            serde_json::json!({"x":x, "y":y, "viewport_width": viewport, "title_chars": self.title.chars().count()}),
        )
    }
}

#[cfg(feature = "qa")]
fn polish_menu_action(
    a: &App,
    state: &mut State,
    events: &mpsc::Receiver<Event>,
    action: &str,
) -> Result<()> {
    a.invoke_action(action.into());
    let event = events
        .try_recv()
        .map_err(|e| format!("Callback de ação {action} não chegou: {e}."))?;
    if !matches!(&event, Event::Action(value) if value == action) {
        return Err(format!("Ação de menu inesperada; esperava {action}.").into());
    }
    state.on(a, event)
}

#[cfg(feature = "qa")]
fn sprint16_smoke(a: &App, mut state: State) -> Result<()> {
    use std::{cell::RefCell, rc::Rc};
    const MODES: [&str; 4] = ["default", "small", "wide", "full"];
    const STAGES: usize = 10;
    let workspace = state.root.join("projetos/cafeteria-qa");
    fs::create_dir_all(&workspace)?;
    let workspace = workspace.canonicalize()?;
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    let mut report = serde_json::json!({});
    let mut tick = 0;
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(290), move || {
        let Some(a) = weak.upgrade() else { return };
        let step = tick;
        tick += 1;
        let result = (|| -> Result<()> {
            let nth = step / STAGES;
            let Some(&mode) = MODES.get(nth) else { return Ok(()); };
            let stage = step % STAGES;
            let capture = |phase: &str| snapshot_size(&a, &format!("s16-{mode}-{phase}.png"));
            let update = |state: &mut State, phase, activity: &str| -> Result<()> {
                let t = state.current_task.as_mut().ok_or("Tarefa ausente na fixture.")?;
                t.phase = phase;
                t.activity = activity.into();
                task_store::save(&state.root, t)?;
                state.refresh_task_view(&a);
                Ok(())
            };
            match stage {
                0 => {
                    if nth == 1 {
                        a.window().set_size(slint::LogicalSize::new(760.,575.));
                    } else if nth == 2 {
                        a.window().set_size(slint::LogicalSize::new(1280.,800.));
                    } else if nth == 3 {
                        a.window().set_fullscreen(true);
                    }
                    a.set_page(0);
                    a.set_agent(true);
                    a.set_online(true);
                    a.set_status("Motor local · fixture de QA sem inferência".into());
                    a.set_conversation_title("Projeto cafeteria · demonstração".into());
                    a.set_note("".into());
                    state.folder = workspace.clone();
                    state.file = None;
                    state.revision = None;
                    state.missing = None;
                    state.current_task = Some(state.begin_task_record(
                        &a,
                        "Pesquise referências atuais e proponha um site original para uma pequena cafeteria.",
                    )?);
                    let t = state.current_task.as_mut().ok_or("Falha ao registrar tarefa.")?;
                    t.usage.steps = 18;
                    t.usage.tokens = 3260;
                    t.usage.elapsed_ms = 93_000;
                    t.next_step = "Conferir evidências e comparar os critérios do projeto.".into();
                    a.set_busy(true);
                    a.set_working(true);
                    update(&mut state, task::Phase::Executing, "Comparando critérios e organizando os entregáveis.")?;
                }
                1 => {
                    if !a.get_task_present() || a.get_task_resumable() || a.get_task_elapsed() != "01:33"
                        || !a.get_task_budget().contains("Etapa 18/") || !a.get_working()
                    {
                        return Err(format!("Painel em execução inválido em {mode}.").into());
                    }
                    let (width,height) = capture("running")?;
                    if nth == 3 && !a.window().is_fullscreen() {
                        return Err("O modo fullscreen nativo não foi iniciado.".into());
                    }
                    report[mode] = serde_json::json!({"width":width,"height":height,"native_fullscreen":nth==3,"checks":{"running":true}});
                    a.set_busy(false);
                    a.set_working(false);
                    update(&mut state, task::Phase::Paused, "Tempo do segmento usado. O progresso foi preservado.")?;
                }
                2 => {
                    if !a.get_task_resumable() || a.get_task_mood() != "paused" {
                        return Err(format!("Painel pausado inválido em {mode}.").into());
                    }
                    a.invoke_qa_focus_task();
                }
                3 => {
                    if !a.get_qa_task_focus() {
                        return Err(format!("O botão Retomar não recebeu foco em {mode}.").into());
                    }
                    capture("paused")?;
                    report[mode]["checks"]["paused"] = true.into();
                    report[mode]["checks"]["focus"] = true.into();
                    update(&mut state, task::Phase::Executing, "O aplicativo fechou enquanto a tarefa estava em curso.")?;
                    state.current_task = None;
                    state.load_task_view(&a)?;
                }
                4 => {
                    if state.current_task.as_ref().map(|t| t.phase) != Some(task::Phase::Interrupted)
                        || !a.get_task_resumable() || !a.get_task_budget().contains("Etapa 18/")
                    {
                        return Err(format!("Recuperação de tarefa interrompida falhou em {mode}.").into());
                    }
                    capture("interrupted")?;
                    report[mode]["checks"]["interrupted"] = true.into();
                    let t = state.current_task.as_mut().ok_or("Tarefa recuperada ausente.")?;
                    for i in 1..=8 {
                        t.evidence.push(serde_json::json!({
                            "url":format!("https://example.org/evidencia/{i}"),
                            "title":format!("Referência sintética {i} · catálogo visual de cafeterias"),
                            "domain":"example.org",
                            "date":"2026-12-17",
                            "fetched_at":1797465600_u64,
                            "snippet":"Amostra local sem acesso à rede. Identidade, menu e legibilidade precisam de confirmação.",
                            "conflict":i==1,"expired":i==2,
                        }));
                    }
                    task_store::save(&state.root,t)?;
                    state.refresh_task_view(&a);
                    state.show_task_details(&a);
                }
                5 => {
                    if a.get_page()!=13 || !a.get_status_text().contains("conflito entre fontes")
                        || !a.get_status_text().contains("data vencida")
                    {
                        return Err(format!("Painel de evidência inválido em {mode}.").into());
                    }
                    a.invoke_qa_scroll_task();
                }
                6 => {
                    if !a.get_qa_task_scroll() {
                        return Err(format!("O painel de evidência não rolou em {mode}.").into());
                    }
                    capture("sources")?;
                    report[mode]["checks"]["sources"] = true.into();
                    report[mode]["checks"]["scroll"] = true.into();
                    a.set_page(0);
                    update(&mut state, task::Phase::Failed, "A verificação não foi concluída. Consulte a atividade.")?;
                }
                7 => {
                    if a.get_task_mood() != "failure" || a.get_task_resumable() {
                        return Err(format!("Painel de falha inválido em {mode}.").into());
                    }
                    capture("error")?;
                    report[mode]["checks"]["error"] = true.into();
                    update(&mut state, task::Phase::Interrupted, "Retomada aguarda revisão individual.")?;
                    state.review_resume(&a)?;
                    if a.get_page()!=2 || !a.get_task_resume_review() || state.session.web.is_autonomous() {
                        return Err(format!("Revisão fresca de retomada inválida em {mode}.").into());
                    }
                    // Em QA verificamos a fronteira do registro, não chamamos o
                    // acionador que iniciaria inferência ou comunicação real.
                    let Some(Review::TaskResume(request)) = state.review.take() else {
                        return Err("Revisão de retomada fora da fila individual.".into());
                    };
                    let saved = request.resume.as_ref().ok_or("Estado recuperado ausente da revisão.")?;
                    let record = task_store::resume(
                        &state.root,saved,&saved.task.conversation,&workspace,&AtomicBool::new(false),
                    )?;
                    if record.usage.steps!=18 || record.evidence.len()!=8 || request.research.is_some() {
                        return Err("A retomada da fixture perdeu o ledger ou herdou permissões.".into());
                    }
                    state.current_task = Some(record);
                    a.set_page(0);
                    a.set_task_resume_review(false);
                    a.set_busy(true);
                    a.set_working(true);
                    update(&mut state, task::Phase::Verifying, "Retomada: verificando dados já coletados e critérios.")?;
                }
                8 => {
                    if !a.get_working() || !a.get_task_activity().contains("Retomada")
                        || !a.get_task_budget().contains("Etapa 18/")
                    {
                        return Err(format!("Painel de retomada inválido em {mode}.").into());
                    }
                    capture("resumed")?;
                    report[mode]["checks"]["resumed"] = true.into();
                    let t = state.current_task.as_mut().ok_or("Tarefa ausente na consolidação.")?;
                    t.research_balance = Some(task::ResearchBalance {
                        searches_remaining:0, reads_remaining:0, content_tokens_remaining:0,
                        max_searches:12, max_reads:10, max_content_tokens:28_000,
                        searches_used:11, reads_used:9, content_tokens_used:21_474,
                    });
                    a.set_task_research_active(true);
                    update(&mut state, task::Phase::Consolidating, "Consolidação de QA sem rede.")?;
                }
                9 => {
                    let balance = a.get_task_research_balance();
                    if !a.get_working() || a.get_task_resumable()
                        || !a.get_task_research_consolidating() || a.get_task_mood()!="live"
                        || a.get_task_phase()!="Consolidando fontes"
                        || !a.get_task_activity().contains("Sem novas consultas")
                        || balance.as_str()!="Saldo útil: 0/12 buscas · 0/10 leituras · ~0/28.000 tokens de conteúdo"
                        || !a.get_qa_task_research_balance_fit()
                    {
                        return Err(format!("Consolidação ativa ou saldo legível inválido em {mode}: {balance}.").into());
                    }
                    capture("consolidating")?;
                    report[mode]["checks"]["consolidating"] = true.into();
                    report[mode]["checks"]["research_balance"] = true.into();
                    report[mode]["research_balance"] = balance.as_str().into();
                    if nth == 3 {
                        fs::write("s16-manifest.json",serde_json::to_vec_pretty(&report)?)?;
                        fs::write("s16-smoke.ok", "Sprint 16: tarefa persistida, recuperação, foco, evidência rolável, retomada individual e consolidação ativa com saldo integral.")?;
                        slint::quit_event_loop()?;
                    }
                    a.set_busy(false);
                    a.set_working(false);
                    a.set_task_research_active(false);
                }
                _ => unreachable!(),
            }
            Ok(())
        })();
        if let Err(error) = result {
            *failed.borrow_mut() = Some(error.to_string());
            let _ = slint::quit_event_loop();
        }
    });
    a.run()?;
    if let Some(error) = failure.borrow_mut().take() {
        return Err(error.into());
    }
    if !Path::new("s16-smoke.ok").is_file() {
        return Err("O gate visual da Sprint 16 não concluiu.".into());
    }
    Ok(())
}

#[cfg(feature = "qa")]
fn polish_startup_metrics(
    a: &App,
    mode: &str,
    metrics_unchanged: impl Fn() -> Result<bool>,
    snapshot: impl FnOnce() -> Result<()>,
) -> Result<[f64; 3]> {
    fn luminance(color: slint::Color) -> f64 {
        let linear = |value: u8| {
            let v = f64::from(value) / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.red())
            + 0.7152 * linear(color.green())
            + 0.0722 * linear(color.blue())
    }

    let colors = || [a.get_qa_context_ink(), a.get_qa_ram_ink(), a.get_qa_vram_ink()];
    let regular = colors();
    State::apply_engine_health(a, &serde_json::json!({"status":"starting"}));
    let quiet = colors();
    let contrast = std::array::from_fn(|i| {
        let surface = if i == 0 {
            a.get_qa_context_surface()
        } else {
            a.get_qa_system_surface()
        };
        (luminance(quiet[i]) + 0.05) / (luminance(surface) + 0.05)
    });
    if !a.get_model_starting()
        || !metrics_unchanged()?
        || (0..3).any(|i| luminance(quiet[i]) >= luminance(regular[i]) || contrast[i] < 4.5)
    {
        return Err(format!(
            "Telemetria mudou de valor/geometria ou perdeu contraste ao iniciar em {mode}."
        ).into());
    }
    snapshot()?;

    State::apply_engine_health(a, &serde_json::json!({"loading":true}));
    if !a.get_model_starting() || colors() != quiet || !metrics_unchanged()? {
        return Err(format!("A telemetria não refletiu a saúde de carregamento em {mode}.").into());
    }
    for health in [
        Value::Null,
        serde_json::json!({"loaded":true}),
        serde_json::json!({"status":"idle"}),
    ] {
        State::apply_engine_health(a, &health);
        if a.get_model_starting() || colors() != regular || !metrics_unchanged()? {
            return Err(format!(
                "Telemetria continuou suavizada ou mudou valores fora da inicialização em {mode}."
            ).into());
        }
    }
    Ok(contrast)
}

#[cfg(feature = "qa")]
fn center_box(a: &App, part: i32) -> Result<[f32; 4]> {
    a.invoke_qa_center_box(part).iter().collect::<Vec<_>>().try_into()
        .map_err(|_| format!("A caixa {part} não apresentou quatro medidas.").into())
}

#[cfg(feature = "qa")]
fn polish_first_prompt(a: &App, state: &mut State, events: &mpsc::Receiver<Event>) -> Result<Value> {
    use std::{io::{BufRead, BufReader, Read, Write}, net::{Ipv4Addr, TcpListener}};
    const PROMPT: &str = "Primeira mensagem da fixture visual";
    const REPLY: &str = "Resposta isolada do teste de layout.";
    if !a.get_qa_home_screen() || !a.get_qa_composer_docked() || a.get_turns().row_count() != 0 {
        return Err("O primeiro envio exige chat vazio com compositor no rodapé.".into());
    }
    state.action(a, "chat-mode")?;
    state.action(a, "internet-off")?;
    let before = center_box(a, 1)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let server = thread::spawn(move || -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut socket = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                    thread::sleep(Duration::from_millis(10)),
                Err(e) => return Err(e.into()),
            }
        };
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut input = BufReader::new(&mut socket);
        let mut line = String::new();
        input.read_line(&mut line)?;
        if line.trim() != "POST /v1/chat/completions HTTP/1.1" {
            return Err("O primeiro envio não chegou ao endpoint sintético.".into());
        }
        let mut size = 0;
        loop {
            line.clear();
            if input.read_line(&mut line)? == 0 || line.trim().is_empty() {
                break;
            }
            if let Some((key, value)) = line.split_once(':')
                && key.eq_ignore_ascii_case("content-length") {
                size = value.trim().parse::<usize>()?;
            }
        }
        if size == 0 || size > 64 * 1024 {
            return Err("Tamanho inesperado do primeiro pedido sintético.".into());
        }
        let mut bytes = vec![0; size];
        input.read_exact(&mut bytes)?;
        drop(input);
        let request: Value = serde_json::from_slice(&bytes)?;
        let last = request["messages"].as_array().and_then(|messages| messages.last());
        if last.is_none_or(|last| last["content"] != PROMPT) || request.get("tools").is_some() {
            return Err("O prompt sintético mudou ou expôs ferramentas no Chat.".into());
        }
        let frame = serde_json::json!({"choices":[{"delta":{"content":REPLY},"finish_reason":"stop"}]});
        let body = format!("data: {frame}\n\ndata: [DONE]\n\n");
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())?;
        Ok(())
    });
    let previous = state.session.engine.clone();
    state.session.engine = engine::EngineProfile::new(
        engine::EngineKind::Custom, Some(&format!("http://127.0.0.1:{port}/v1")),
        Some("polish-first-prompt"), Some(4096),
    )?;
    a.set_online(true);
    a.set_draft(PROMPT.into());
    a.invoke_qa_focus_prompt();
    if !a.get_qa_prompt_focused() || !a.get_qa_home_screen() || !a.get_qa_composer_docked() {
        return Err("O foco ou a posição mudou antes de enviar.".into());
    }
    let enter: SharedString = char::from(slint::platform::Key::Return).to_string().into();
    a.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: enter.clone() });
    a.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: enter });
    let event = events.try_recv().map_err(|e| format!("Enter não disparou o envio: {e}."))?;
    if !matches!(&event, Event::Action(action) if action == "send") {
        return Err("Enter disparou uma ação inesperada.".into());
    }
    state.on(a, event)?;
    let during = center_box(a, 1)?;
    let area = center_box(a, 0)?;
    if !a.get_working() || a.get_turns().row_count() == 0 || !a.get_qa_prompt_focused()
        || a.get_qa_home_screen() || !a.get_qa_composer_docked()
        || ((during[1] + during[3]) - (before[1] + before[3])).abs() > 3.
        || (during[0] - before[0]).abs() > 0.75 || (during[2] - before[2]).abs() > 0.75
        || area[1] + area[3] - (during[1] + during[3]) > 30.
        || center_box(a, 3)?[3] != 0.
    {
        return Err(format!(
            "Primeiro envio não preservou o prompt no rodapé com foco: {before:?} -> {during:?}; área={area:?}; Trabalho={}, tela vazia={}, foco={}, mensagens={}, ações_h={}.",
            a.get_working(), a.get_qa_home_screen(), a.get_qa_prompt_focused(),
            a.get_turns().row_count(), center_box(a, 3)?[3],
        ).into());
    }
    while a.get_working() {
        let event = state.worker.as_ref().ok_or("Envio sintético sem worker.")?
            .recv_timeout(Duration::from_secs(8))?;
        state.on(a, event)?;
    }
    server.join().map_err(|_| "Servidor sintético encerrou com panic.")??;
    state.session.engine = previous;
    let after = center_box(a, 1)?;
    let user_turns = a.get_turns().iter().filter(|row| row.mine && row.body == PROMPT).count();
    if user_turns != 1 {
        return Err(format!("Primeiro Enter gerou {user_turns} mensagens do usuário.").into());
    }

    if a.get_qa_home_screen() || !a.get_qa_composer_docked() || !a.get_qa_prompt_focused() || !a.get_draft().is_empty()
        || a.get_turns().row_count()!=2 || a.get_turns().row_data(1).is_none_or(|row| row.body != REPLY)
        || (after[1] - during[1]).abs() > 1.5 || !a.invoke_qa_grid_aligned()
    {
        return Err(format!("Compositor não conservou posição/foco após a primeira resposta: {during:?} -> {after:?}.").into());
    }
    let probe: SharedString = "q".into();
    a.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: probe.clone() });
    a.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: probe });
    if a.get_draft() != "q" || !a.get_qa_prompt_focused() {
        return Err("A próxima tecla não chegou ao mesmo campo sem novo clique.".into());
    }
    a.set_draft("".into());
    Ok(serde_json::json!({"empty":before,"working":during,"answered":after,"focus_preserved":true,"next_key":true,"user_turns":user_turns}))
}

#[cfg(feature = "qa")]
fn polish_smoke(a: &App, mut state: State) -> Result<()> {
    use std::{cell::RefCell, rc::Rc};
    const MODES: [&str; 4] = ["default", "small", "wide", "full"];
    const PHASES: usize = 12;
    const PROJECT_FILE: &str = "Projeto de fixture permanece intacto.\n";
    polish_action_regression(a, &mut state)?;
    let workspace = state.root.join("projetos/atlas-qa");
    fs::create_dir_all(&workspace)?;
    let project_file = workspace.join("projeto-intacto.txt");
    fs::write(&project_file, PROJECT_FILE)?;
    let recent = state.root.join("historico/polish-visual.json");
    let entry = serde_json::json!({
        "workspace_dir": workspace,
        "messages": ["Projeto de demonstração de uma interface local", "Exemplo da fixture visual."]
    });
    history::save(&state.root, &recent, None, &serde_json::to_vec(&entry)?)?;
    state.list(a)?;
    state.engine_ready = true;
    state.refresh_engine_ui(a);
    a.set_page(0);
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    let mut report = serde_json::json!({});
    let mut context = context::Monitor::default();
    let mut diff_reply = None;
    let mut menu_records = None;
    let (menu_sender, menu_events) = mpsc::channel();
    let t = menu_sender.clone();
    a.on_manage(move |row| {
        let _ = t.send(Event::Manage(row));
    });
    let t = menu_sender.clone();
    a.on_open_index(move |row| {
        let _ = t.send(Event::Open(row));
    });
    a.on_action(move |action| {
        let _ = menu_sender.send(Event::Action(action.into()));
    });
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(260), move || {
        let Some(a) = weak.upgrade() else { return };
        let result = (|| -> Result<()> {
            let nth = state.step as usize / PHASES;
            let Some(&mode) = MODES.get(nth) else { return Ok(()); };
            let phase = state.step as usize % PHASES;
            if phase == 0 {
                a.set_page(0);
                a.set_overview_title("".into());
                state.change(&a, None)?;
                state.action(&a, "chat-mode")?;
                a.set_draft("".into());
                a.set_note("".into());
                State::apply_engine_health(&a, &serde_json::json!({"status":"idle"}));
                a.set_engine_name("Identificador deliberadamente comprido do motor local de demonstração".into());
                state.on(&a, Event::Metrics(perf::ResourceMetrics {
                    ram: "RAM 19,7/32G".into(), vram: "VRAM 9,3/12G".into(),
                    summary: "RAM 19,7/32G · VRAM 9,3/12G · GPU 97% · Última: 67,9 tok/s".into(),
                }))?;
                context.update(&a, 0, "600 131072 1024");
                if nth == 1 {
                    a.window().set_size(slint::LogicalSize::new(760., 575.));
                } else if nth == 2 {
                    a.window().set_size(slint::LogicalSize::new(1280., 800.));
                } else if nth == 3 {
                    a.window().set_fullscreen(true);
                }
                return Ok(());
            }
            let capture = |mode: &str, frame: &str| snapshot_size(&a, &format!("polish-{mode}-{frame}.png"));
            let measurements = |mode: &str| -> Result<Value> {
                if !a.invoke_qa_grid_aligned() || !a.invoke_qa_telemetry_fits() || !a.invoke_qa_composer_fits() {
                    return Err(format!("Geometria inválida em {mode}: eixo, telemetria ou barra inferior.").into());
                }
                let composer = center_box(&a, 1)?;
                let message_area = center_box(&a, 4)?;
                let bounds = center_box(&a, 0)?;
                if !a.get_qa_home_screen() || !a.get_qa_composer_docked()
                    || !(0. < composer[2] && composer[2] <= 780.5)
                    || (composer[0] - message_area[0]).abs() > 0.75
                    || (composer[2] - message_area[2]).abs() > 0.75
                {
                    return Err(format!("Eixos divergentes em {mode}: {composer:?}/{message_area:?}/{bounds:?}.").into());
                }
                let ram = a.get_qa_ram_text();
                let vram = a.get_qa_vram_text();
                let tokens = a.get_qa_tokens_text();
                if !a.get_qa_ram_fit() || !a.get_qa_vram_fit() || !a.get_qa_tokens_fit()
                    || [ram.as_str(), vram.as_str(), tokens.as_str()].iter().any(|text| text.contains("...") || text.contains('…'))
                    || ram.as_str() != "RAM 19,7/32G" || vram.as_str() != "VRAM 9,3/12G"
                    || !tokens.contains("600 / 131.072") || !tokens.contains("0,5%")
                {
                    return Err(format!("Slots ilegíveis em {mode}: RAM={ram}; VRAM={vram}; tokens={tokens}.").into());
                }
                Ok(serde_json::json!({
                    "work_area":bounds, "composer":composer, "messages":message_area,
                    "ram":ram.as_str(), "vram":vram.as_str(), "tokens":tokens.as_str(),
                }))
            };
            match phase {
                1 => {
                    if mode == "full" && !a.window().is_fullscreen() {
                        report[mode] = serde_json::json!({"skip_reason":"O backend não confirmou o fullscreen nativo."});
                        finish_polish_smoke(&report)?;
                        return Ok(());
                    }
                    let geometry = measurements(mode)?;
                    if !a.invoke_qa_prompt_action_matches("Enviar".into(), false, false) {
                        return Err(format!("Enviar não está neutro quando vazio ({mode}).").into());
                    }
                    a.set_draft(" \t\n\u{2003}".into());
                    if !a.invoke_qa_prompt_action_matches("Enviar".into(), false, false) {
                        return Err(format!("Enviar foi ativado só com espaços ({mode}).").into());
                    }
                    a.set_online(false);
                    a.set_draft("/status".into());
                    if !a.invoke_qa_prompt_action_matches("Enviar".into(), true, true) {
                        return Err(format!("Comando inicial offline foi desativado ({mode}).").into());
                    }
                    a.set_draft("".into());
                    a.set_busy(true);
                    a.set_working(true);
                    if !a.invoke_qa_prompt_action_matches("Parar".into(), true, false) {
                        return Err(format!("Parar depende do rascunho ({mode}).").into());
                    }
                    a.set_working(false);
                    a.set_busy(false);
                    a.set_online(true);
                    if a.get_qa_chat_heading_visible() || a.get_qa_system_open() {
                        return Err(format!("Cabeçalho vazio não foi recolhido em {mode}.").into());
                    }
                    let (w, h) = capture(mode, "home")?;
                    sprint17_smoke::dispatch_click(&a,a.invoke_qa_s18_x(15),a.invoke_qa_s18_y(15))?;
                    if !a.get_qa_system_open() || !a.get_qa_system_fits()
                        || a.get_qa_system_compact_enabled() || !a.get_qa_system_clear_enabled()
                    {
                        return Err(format!("Popover vazio fora da área útil ou ações em estados incorretos ({mode}).").into());
                    }
                    report[mode] = serde_json::json!({"width":w, "height":h, "geometry_home":geometry, "checks":{"home":true}});
                    let startup_contrast = polish_startup_metrics(&a, mode,
                        || Ok(geometry == measurements(mode)?),
                        || capture(mode, "home-starting").map(|_| ()),
                    )?;
                    report[mode]["startup_metric_contrast"] = serde_json::json!(startup_contrast);
                    report[mode]["checks"]["startup_telemetry"] = true.into();
                    sprint17_smoke::dispatch_click(&a,a.invoke_qa_s18_x(16),a.invoke_qa_s18_y(16))?;
                    if a.get_qa_system_open() || !a.get_qa_system_menu_focused() {
                        return Err(format!("Clique fora não dispensou telemetria em {mode}.").into());
                    }
                    if mode == "full" {
                        report[mode]["native_fullscreen"] = true.into();
                    }
                    state.action(&a, "command-loop")?;
                    state.action(&a, "internet-deep")?;
                    a.set_verifier("cargo test --offline --locked".into());
                    a.set_cycles("10".into());
                    a.set_note("".into());
                    a.set_draft("Objetivo de exemplo — nenhuma ação será executada.".into());
                }
                2 => {
                    if !a.get_agent() || !a.get_looping() || a.get_internet_level() != 2 || !a.get_qa_toolbar_valid() {
                        return Err(format!("Barra cheia fora do trilho em {mode}.").into());
                    }
                    if !a.invoke_qa_prompt_action_matches("Enviar".into(), true, true) {
                        return Err(format!("Enviar não acendeu com rascunho válido ({mode}).").into());
                    }
                    report[mode]["checks"]["prompt_action"] = true.into();
                    report[mode]["geometry_fullbar"] = measurements(mode)?;
                    capture(mode, "fullbar")?;
                    report[mode]["checks"]["fullbar"] = true.into();
                    report[mode]["geometry_first_prompt"] = polish_first_prompt(&a, &mut state, &menu_events)?;
                    report[mode]["checks"]["first-prompt"] = true.into();
                    capture(mode, "first-prompt")?;
                    let xy: Vec<_> = a.invoke_qa_sidebar_target(3).iter().collect();
                    sprint17_smoke::dispatch_click(&a, xy[0], xy[1])?;
                    let e = menu_events.try_recv()?;
                    if !matches!(&e, Event::Action(command) if command=="new") {
                        return Err("Nova conversa não emitiu a ação esperada.".into());
                    }
                    state.on(&a, e)?;
                    if !a.get_qa_home_screen() || !a.get_qa_composer_docked()
                        || a.get_turns().row_count()!=0 || !a.invoke_qa_grid_aligned() {
                        return Err("Nova conversa não restaurou a tela vazia com compositor no rodapé.".into());
                    }
                    report[mode]["checks"]["new_keeps_composer_docked"] = true.into();

                    let sample = history::diff(
                        "fn mensagem() -> &str {\n    \"anterior\"\n}\n",
                        "fn mensagem() -> &str {\n    \"revisada\"\n}\n",
                        1,
                    );
                    let (answer, rx) = mpsc::channel();
                    // Like start_turn, give this new synthetic turn its own token.
                    // The stopped loopback turn's token must remain cancelled.
                    state.action(&a,"agent-mode")?;
                    state.cancel = Default::default();
                    state.testing = false;
                    a.set_busy(true);
                    a.set_working(true);
                    let event = state.on(&a, Event::LocalDiff(
                        "Revisão individual · alteração sintética da fixture".into(), sample.rows, answer,
                    ));
                    state.testing = true;
                    a.set_busy(false);
                    a.set_working(false);
                    event?;
                    diff_reply = Some(rx);
                }
                3 => {
                    let approval = diff_reply.take().ok_or("Canal da revisão de diff indisponível.")?;
                    let pending = approval.try_recv();
                    let diff = a.get_review_diff();
                    let removed = diff.iter().any(|row| row.kind == "remove" && row.text.contains("anterior"));
                    let added = diff.iter().any(|row| row.kind == "add" && row.text.contains("revisada"));
                    let local = matches!(&state.review, Some(Review::Local(_)));
                    if a.get_page() != 2 || !local || pending != Err(mpsc::TryRecvError::Empty) || !removed || !added {
                        return Err(format!(
                            "Diff inválido em {mode}: página={}, local={local}, decisão={pending:?}, linhas={}, removida={removed}, adicionada={added}.",
                            a.get_page(), diff.row_count(),
                        ).into());
                    }
                    capture(mode, "diff")?;
                    state.action(&a, "reject")?;
                    if approval.try_recv() != Ok(false) || state.review.is_some() || a.get_page() != 0 {
                        return Err(format!("A recusa individual do diff não encerrou a revisão em {mode}.").into());
                    }
                    report[mode]["checks"]["diff"] = true.into();
                    a.set_page(9);
                    a.set_overview_title("Aviso e erro · detalhes da operação local".into());
                    a.set_status_text(concat!(
                        "ATENÇÃO: nenhuma mudança foi aplicada nesta demonstração.\n",
                        "ERRO: resposta sintética com detalhes longos. Leia tudo antes de decidir.\n\n",
                        "Os detalhes permanecem acessíveis pela rolagem, sem esconder o botão Fechar.\n"
                    ).repeat(9).into());
                }
                4 => {
                    if a.get_page() != 9 || a.get_status_text().lines().count() < 12
                        || !a.get_status_text().contains("ERRO:")
                    {
                        return Err(format!("Fixture de aviso/erro inválida em {mode}.").into());
                    }
                    capture(mode, "warning")?;
                    report[mode]["checks"]["warning"] = true.into();
                    state.action(&a, "reject")?;
                    state.action(&a, "engine-settings")?;
                    a.set_engine_feedback(
                        "Demonstração de aviso: confirme o endereço local e selecione um modelo. Nenhuma conexão é aberta nesta captura.".into()
                    );
                }
                5 => {
                    if a.get_page() != 11 || a.get_engine_feedback().is_empty() {
                        return Err(format!("Painel Motor local não abriu em {mode}.").into());
                    }
                    capture(mode, "engine")?;
                    report[mode]["checks"]["engine"] = true.into();
                    state.action(&a, "reject")?;
                }
                6 => {
                    a.set_overview_title("Aviso de um painel anterior da fixture".into());
                    let target = PolishMenuRecord::create(&state.root, &workspace, mode, "excluir")?;
                    let neighbor = PolishMenuRecord::create(&state.root, &workspace, mode, "preservar")?;
                    state.list(&a)?;
                    target.filter_in_sidebar(&a, &mut state)?;
                    menu_records = Some((target, neighbor));
                }
                7 => {
                    let (target, _) = menu_records.as_ref().ok_or("Conversa alvo da fixture ausente.")?;
                    capture(mode, "sidebar-long")?;
                    report[mode]["geometry_sidebar_menu"] = target.click_options(&a, &mut state, &menu_events)?;
                }
                8 => {
                    let (target, neighbor) = menu_records.as_ref().ok_or("Registros da fixture ausentes.")?;
                    capture(mode, "manage-long")?;
                    polish_menu_action(&a, &mut state, &menu_events, "delete")?;
                    if a.get_qa_history_dialog_title() != "Apagar conversa?" {
                        return Err(format!("Título incorreto na confirmação: {}.", a.get_qa_history_dialog_title()).into());
                    }
                    if a.get_page() != 6 || a.get_selected_title() != target.title.as_str() {
                        return Err("Apagar não abriu a confirmação para a mesma conversa de fixture.".into());
                    }
                    target.verify_unchanged()?;
                    neighbor.verify_unchanged()?;
                    // A mudança do filtro não pode fazer a confirmação apontar
                    // para o novo índice 0 da sidebar.
                    neighbor.filter_in_sidebar(&a, &mut state)?;
                    if state.managing.as_ref().map(|entry| &entry.file) != Some(&target.path)
                        || a.get_selected_title() != target.title.as_str()
                        || a.get_page() != 6
                    {
                        return Err("Trocar o filtro mudou o alvo da confirmação aberta.".into());
                    }
                }
                9 => {
                    let (target, neighbor) = menu_records.as_ref().ok_or("Registros da fixture ausentes.")?;
                    capture(mode, "delete-confirm")?;
                    polish_menu_action(&a, &mut state, &menu_events, "confirm-delete")?;
                    if a.get_page() != 0 || state.managing.is_some() || target.path.try_exists()? {
                        return Err("A confirmação não apagou exclusivamente a conversa selecionada.".into());
                    }
                    neighbor.verify_unchanged()?;
                    if fs::read_to_string(&project_file)? != PROJECT_FILE {
                        return Err("Apagar conversa alterou o arquivo do projeto de fixture.".into());
                    }
                    neighbor.filter_in_sidebar(&a, &mut state)?;
                }
                10 => {
                    let (_, neighbor) = menu_records.as_ref().ok_or("Conversa vizinha de fixture ausente.")?;
                    neighbor.click_options(&a, &mut state, &menu_events)?;
                    polish_menu_action(&a, &mut state, &menu_events, "delete")?;
                    if a.get_page() != 6 || a.get_selected_title() != neighbor.title.as_str() {
                        return Err("O menu não abriu a confirmação para a conversa vizinha.".into());
                    }
                    neighbor.verify_unchanged()?;
                }
                11 => {
                    let (target, neighbor) = menu_records.take().ok_or("Registros da fixture ausentes.")?;
                    polish_menu_action(&a, &mut state, &menu_events, "reject")?;
                    neighbor.verify_unchanged()?;
                    if a.get_page() != 0 || state.managing.is_some() || target.path.try_exists()?
                        || fs::read_to_string(&project_file)? != PROJECT_FILE
                    {
                        return Err("Recusar exclusão não manteve o estado esperado da fixture.".into());
                    }
                    a.set_filter("".into());
                    state.filter_rows(&a);
                    report[mode]["checks"]["sidebar_menu"] = true.into();
                    if mode == "full" {
                        finish_polish_smoke(&report)?;
                    }
                }
                _ => unreachable!(),
            }
            Ok(())
        })();
        if let Err(e) = result {
            *failed.borrow_mut() = Some(e.to_string());
            let _ = slint::quit_event_loop();
        }
        state.step += 1;
    });
    a.run()?;
    if let Some(error) = failure.borrow_mut().take() {
        return Err(error.into());
    }
    if !Path::new("polish-smoke.ok").is_file() {
        return Err("O gate visual do polimento não concluiu.".into());
    }
    Ok(())
}

#[cfg(feature = "qa")]
fn finish_polish_smoke(report: &Value) -> Result<()> {
    fs::write("polish-geometry.json", serde_json::to_vec_pretty(report)?)?;
    fs::write(
        "polish-smoke.ok",
        "Polimento: eixos, leitura integral, barra, diff, aviso, Motor local e menu de histórico longo.",
    )?;
    slint::quit_event_loop()?;
    Ok(())
}

#[cfg(feature="qa")]
fn vision_ui_probe(a:&App,mut state:State,args:&[String])->Result<()>{
    use std::time::Instant;
    let cwd=std::env::current_dir()?;
    let physical=args.iter().any(|x|x=="--vision-native-drop");
    let file=if physical{cwd.parent().ok_or("Fixture de origem inexistente.")?.join("Bobo-visao-imagem-de-teste").join("formas.png")}else{cwd.join("formas.png")};
    // Open through a normal DOS path, as returned by the native file picker.
    let port:u16=args.iter().find_map(|x| x.strip_prefix("--vision-port=")).ok_or("Porta QA necessária.")?.parse()?;
    if port<1024||port==8090 {return Err("A prova não pode usar a porta da instalação.".into());}
    let profile=engine::EngineProfile::vision_fixture(port);
    let health=profile.health()?;
    if health["model"]!="bobo-vision-qa" || health["images"]!=true {return Err("Não é a instância visual descartável.".into());}
    state.session.engine=profile;state.engine_ready=true; a.set_page(0); a.set_agent(false);State::apply_engine_health(a,&health);
    state.attach_selected(a,&file)?; state.action(a,"attach-image")?;
    if a.get_image_attached()||state.image.is_some(){return Err("Remover manteve o anexo.".into());}
    state.attach_selected(a,&file)?;state.action(a,"image-region")?;
    if a.get_image_region()!="Centro"{return Err("Não selecionou o centro.".into());}
    state.action(a,"new")?; if a.get_image_attached()||state.image.is_some(){return Err("Nova conversa manteve o anexo.".into());}
    a.window().set_size(slint::LogicalSize::new(1070.,740.));
    if physical {a.set_app_window_title("Gume - QA VISÃO (descartável)".into());}
    a.show()?;
    if physical {vision_drop_qa::position_on_right(a.window());}
    snapshot(a,"visao-sem-anexo.png")?;
    let visible=args.iter().any(|x|x=="--vision-show");
    let pane=center_box(a,1)?;
    let x=pane[0]+pane[2]/2.;let y=pane[1]+pane[3]/2.;
    if !a.invoke_vision_drop_hit(x,y) || a.invoke_vision_drop_hit(10.,10.) || a.invoke_vision_drop_hit(pane[0]+pane[2],y){return Err("A área de soltura deve corresponder apenas ao compositor.".into());}
    a.set_agent(true);if a.invoke_vision_drop_hit(x,y){return Err("Modo Agente não deve aceitar arquivo arrastado.".into());}a.set_agent(false);
    a.set_busy(true);if a.invoke_vision_drop_hit(x,y){return Err("Turno ocupado aceitou arrastar.".into());}a.set_busy(false);
    if visible && !physical {vision_drop_qa::show_for(Duration::from_secs(4))?;}
    let dropped=if physical {vision_drop_qa::wait(a,&file)?} else {Event::DropImage(file.clone())};
    state.on(a,dropped)?;
    if !a.get_image_attached()||a.get_turns().row_count()!=0||a.get_working()||state.worker.is_some(){return Err("Soltar deve anexar sem enviar.".into());}
    state.on(a,Event::DropImage(std::env::current_dir()?.join("ignored-second-image.png")))?;
    if !a.get_image_attached()||a.get_working(){return Err("O segundo evento de soltura alterou a mensagem.".into());}
    a.set_draft("Quais são as formas e as cores à esquerda e à direita? Responda em português em duas linhas, começando por ESQUERDA: e DIREITA:.".into());
    a.set_effort("low".into());if !a.get_vision_ready(){return Err("A saúde do motor não habilitou visão na UI.".into());}
    state.testing=false; // Persist the transcript, but only inside this disposable fixture.
    snapshot(a,"visao-anexada.png")?;
    if visible {vision_drop_qa::show_for(Duration::from_secs(6))?;}
    let (tx,rx)=mpsc::channel(); a.on_action(move |op|{let _=tx.send(op.to_string());});
    a.invoke_qa_focus_prompt();
    let key:SharedString=char::from(slint::platform::Key::Return).to_string().into();
    a.window().dispatch_event(slint::platform::WindowEvent::KeyPressed{text:key.clone()});
    a.window().dispatch_event(slint::platform::WindowEvent::KeyReleased{text:key});
    let op=rx.recv_timeout(Duration::from_secs(3))?;
    if op!="send"{return Err("Enter não disparou Enviar.".into());}
    let started=Instant::now();state.action(a,&op)?;
    while a.get_working(){
        let ev=state.worker.as_ref().ok_or("Sem worker de visão.")?.recv_timeout(Duration::from_secs(210))?;
        state.on(a,ev)?;
    }
    let reply=state.history.last().cloned().unwrap_or_default();
    let path=file.to_string_lossy();
    let normalized=reply.to_lowercase();
    let left=normalized.lines().find(|line|line.contains("esquerda")).unwrap_or_default();
    let right=normalized.lines().find(|line|line.contains("direita")).unwrap_or_default();
    let saved=fs::read_to_string(state.file.as_ref().ok_or("Conversa visual não foi salva.")?)?;
    let privacy_ok=!saved.contains("data:image/")&&!saved.contains("base64")&&!saved.contains("formas.png")&&!saved.contains(path.as_ref());
    let pass=state.history.len()==2 && left.contains("azul") && right.contains("vermelh")
        && (left.contains("círculo") || left.contains("circulo")) && right.contains("quadrad")
        && !a.get_image_attached() && state.image.is_none() && privacy_ok;
    let result=serde_json::json!({"pass":pass,"reply":reply,"n_messages":state.history.len(),"image_ephemeral":state.image.is_none(),"transcript_privacy":privacy_ok,"submit":"Enter","source":"synthetic","remove":true,"new_chat_clears":true,"region_ui":true,"drop_no_send":true,"drop_source":if physical{"winit-native"}else{"reducer-fixture"},"elapsed_seconds":started.elapsed().as_secs_f64(),"ui_note":a.get_note().to_string()});
    fs::write("result-vision.json",serde_json::to_vec_pretty(&result)?)?;
    snapshot(a,"visao-resposta.png")?;
    if visible {vision_drop_qa::show_for(Duration::from_secs(9))?;}
    if !pass{return Err(format!("A resposta do smoke não passou: {result}").into());}
    Ok(())
}

fn main() -> Result<()> {
    let exe = std::env::current_exe()?;
    let args: Vec<_> = std::env::args().collect();
    #[cfg(feature = "qa")]
    if args.get(1).is_some_and(|x| x == "--qa-mcp-fixture") {
        return mcp::qa_fixture();
    }
    #[cfg(feature = "qa")]
    if args.get(1).is_some_and(|x| x == "--qa-mcp-roundtrip") {
        return mcp::qa_roundtrip(&exe);
    }
    let sprint15_testing = cfg!(feature = "qa")
        && args.iter().any(|x| x == "--smoke")
        && args.iter().any(|x| x == "--sprint15");
    let polish_testing = cfg!(feature = "qa")
        && args.iter().any(|x| x == "--smoke")
        && args.iter().any(|x| x == "--polish");
    let chat_preview_requested = args.iter().any(|x| x == "--chat-preview-qa");
    if chat_preview_requested
        && (!polish_testing
            || args.len() != 4
            || args
                .iter()
                .skip(1)
                .any(|x| !matches!(x.as_str(), "--smoke" | "--polish" | "--chat-preview-qa")))
    {
        return Err("A prévia exige a fixture dedicada de QA: --smoke --polish --chat-preview-qa.".into());
    }
    let sprint16_testing = cfg!(feature = "qa")
        && args.iter().any(|x| x == "--smoke")
        && args.iter().any(|x| x == "--sprint16");
    let sprint17_explorer = cfg!(feature = "qa")
        && args.iter().any(|x| x == "--smoke")
        && args.iter().any(|x| x == "--sprint17-explorer");
    let sprint17_testing = sprint17_explorer
        || (cfg!(feature = "qa")
            && args.iter().any(|x| x == "--smoke")
            && args.iter().any(|x| x == "--sprint17"));
    let root = if sprint15_testing || polish_testing || sprint16_testing || sprint17_testing {
        let (prefix, sentinel) = if sprint17_testing {
            ("Bobo-S17-QA-", "s17-fixture.empty")
        } else if polish_testing {
            ("Bobo-Polish-QA-", "polish-fixture.empty")
        } else if sprint16_testing {
            ("Bobo-S16-QA-", "s16-fixture.empty")
        } else {
            ("Bobo-S15-QA-", "s15-fixture.empty")
        };
        let fixture = exe
            .parent()
            .and_then(Path::parent)
            .ok_or("Fixture inexistente.")?
            .canonicalize()?;
        let isolated = fixture
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with(prefix))
            && windows::regular(&fixture.join(sentinel))?.metadata()?.len() == 0
            && std::env::current_dir()?.canonicalize()? == fixture.join("captures")
            && !fixture.join("bin/basalt.exe").exists()
            && !engine::config(&fixture).exists();
        if !isolated {
            return Err("Este smoke exige fixture isolada sem Basalt.".into());
        }
        fixture
    } else {
        engine::app_root(&exe)?
    };
    if args.get(1).is_some_and(|x| x == "--signal") {
        std::process::exit(
            if windows::signal(args.get(2).ok_or("PID ausente")?.parse()?, &root) {
                0
            } else {
                2
            },
        )
    }
    let testing = cfg!(feature = "qa") && args.iter().any(|x| x == "--smoke");
    #[cfg(feature = "qa")]
    let sprint10_testing = testing && args.iter().any(|x| x == "--sprint10");
    #[cfg(feature = "qa")]
    let sprint11_testing = testing && args.iter().any(|x| x == "--sprint11");
    #[cfg(feature = "qa")]
    let sprint13_testing = testing && args.iter().any(|x| x == "--sprint13");
    #[cfg(feature = "qa")]
    if sprint13_testing {
        let canonical = root.canonicalize()?;
        let isolated = canonical
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("Bobo-S13-QA-"))
            && windows::regular(&root.join("bin/basalt.exe"))?
                .metadata()?
                .len()
                == 0
            && std::env::current_dir()?.canonicalize()? == canonical.join("captures");
        if !isolated {
            return Err("Smoke Sprint 13 exige fixture isolada de QA sem motor real.".into());
        }
    }
    #[cfg(feature = "qa")]
    let sprint12_testing = testing && args.iter().any(|x| x == "--sprint12");
    #[cfg(feature = "qa")]
    if sprint12_testing {
        let canonical = root.canonicalize()?;
        let isolated = canonical
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("Bobo-S12-QA-"))
            && windows::regular(&root.join("bin/basalt.exe"))?
                .metadata()?
                .len()
                == 0
            && std::env::current_dir()?.canonicalize()? == canonical.join("captures");
        if !isolated {
            return Err("Smoke Sprint 12 exige fixture isolada de QA sem motor real.".into());
        }
    }
    #[cfg(feature = "qa")]
    if sprint11_testing {
        let canonical = root.canonicalize()?;
        let isolated = canonical
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("Bobo-S11-QA-"))
            && windows::regular(&root.join("bin/basalt.exe"))?
                .metadata()?
                .len()
                == 0
            && std::env::current_dir()?.canonicalize()? == canonical.join("captures");
        if !isolated {
            return Err("Smoke Sprint 11 exige fixture isolada de QA sem motor real.".into());
        }
    }
    #[cfg(feature = "qa")]
    if sprint10_testing {
        let canonical = root.canonicalize()?;
        let isolated = canonical
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("Bobo-S10-QA-"))
            && windows::regular(&root.join("bin/basalt.exe"))?
                .metadata()?
                .len()
                == 0
            && std::env::current_dir()?.canonicalize()? == canonical.join("captures");
        if !isolated {
            return Err("Smoke Sprint 10 exige fixture isolada de QA sem motor real.".into());
        }
    }
    #[cfg(feature = "qa")]
    if testing && args.iter().any(|x| x == "--sprint9") {
        let isolated = root
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("Bobo-S9-QA-"))
            && fs::metadata(root.join("bin/basalt.exe"))?.len() == 0
            && std::env::current_dir()?.canonicalize()? == root.join("captures").canonicalize()?;
        if !isolated {
            return Err("Smoke Sprint 9 exige a instalação temporária do runner de QA.".into());
        }
    }
    if !testing && !windows::unique() {
        return Ok(());
    }
    if chat_preview_requested {
        #[cfg(feature = "qa")]
        chat_preview_qa::install_platform()?;
    } else {
        window_chrome::configure()?;
    }
    let a = App::new()?;
    a.set_brand_icon(window_chrome::brand_icon()?);
    a.on_prompt_has_text(|draft| !draft.trim().is_empty());
    let (tx, rx) = mpsc::channel();
    let (cmd, cmdrx) = mpsc::channel();
    let folder = root.join("projetos/painel-workspace");
    fs::create_dir_all(&folder)?;
    let (profile, profile_warning) = if chat_preview_requested {
        (engine::EngineProfile::default(), None)
    } else {
        match engine::EngineProfile::load(&root) {
            Ok(profile) => (profile, None),
            Err(error) => (engine::EngineProfile::default(), Some(error.to_string())),
        }
    };
    let engine_ready = !chat_preview_requested && profile_warning.is_none()
        && (!profile.is_basalt() || State::usable_basalt(profile.managed_root(&root)));
    let engine_health = Arc::new(std::sync::Mutex::new(engine_ready.then(|| LiveEngine {
        epoch: 0,
        profile: profile.clone(),
    })));
    let mut session = chat::Session::default();
    session.engine = profile;
    session.select_auto_research();
    a.set_internet_level(3);
    let mut state = State {
        b4: Default::default(),
        root: root.clone(),
        memory_at_open: String::new(),
        folder,
        paths: vec![],
        meta: Default::default(),
        catalog: vec![],
        managing: None,
        filter: String::new(),
        file: None,
        revision: None,
        history: vec![],
        timestamps: vec![],
        sent_at: String::new(),
        missing: None,
        history_root_unbound: false,
        compact_pairs: 0,
        session,
        image: None,
        image_region: 0,
        image_in_flight: false,
        engine_ready,
        engine_health: engine_health.clone(),
        engine_epoch: 0,
        engine_probe: 0,
        site: None,
        engine_folder_pick: None,
        worker: None,
        connection: Default::default(),
        generation: 0,
        tools: vec![],
        pending_tools: vec![],
        activities: Default::default(),
        sources: vec![],
        pending_sources: vec![],
        articles: vec![],
        pending_articles: vec![],
        telemetry: vec![],
        reasoning: vec![],
        checkpoints: vec![],
        chat_turns: vec![],
        pending_telemetry: None,
        pending_reasoning: String::new(),
        pending_checkpoint: None,
        pending_chat: false,
        replacing: false,
        editing_last: false,
        recent_paths: vec![],
        suggestions: vec![],
        prompt: String::new(),
        tx: tx.clone(),
        cmd,
        review: None,
        xray: None,
        xray_ticket: 0,
        memory_budget: Default::default(),
        knowledge_panel: None,
        knowledge_job: None,
        knowledge_ticket: 0,
        current_task: None,
        task_running: false,
        task_started: None,
        solution_draft: None,
        pending_solution: None,
        skill_draft: None,
        pending_skill: None,
        cancel: Default::default(),
        exiting: false,
        quit_pending: false,
        testing,
        step: 0,
    };
    #[cfg(feature = "qa")]
    if chat_preview_requested {
        return chat_preview_qa::run(&a, state);
    }
    set_project_display(&a, &state.folder);
    state.list(&a)?;
    if let Err(e) = context::init_skills(&root) {
        a.set_note(format!("Habilidades: {e}").into())
    }
    perf::init(&root, &a);
    state.refresh_engine_ui(&a);
    if !state.engine_ready && (!testing || sprint15_testing) {
        state.open_engine(&a, true);
        if let Some(warning) = profile_warning {
            a.set_engine_feedback(
                format!("Configuração anterior não pôde ser lida. {warning}").into(),
            );
        }
    }
    #[cfg(feature = "qa")]
    if sprint17_testing {
        return sprint17_smoke::run(&a, state, sprint17_explorer);
    }
    #[cfg(feature = "qa")]
    if sprint16_testing {
        return sprint16_smoke(&a, state);
    }
    #[cfg(feature = "qa")]
    if polish_testing && args.iter().any(|x|x=="--auto-research") {return auto_ui_qa::run(&a,state);}
    #[cfg(feature = "qa")]
    if polish_testing && args.iter().any(|x|x=="--vision-layout") {return vision_layout_qa::run(&a,state);}
    #[cfg(feature="qa")]
    if polish_testing && args.iter().any(|x|x=="--vision-probe") {return vision_ui_probe(&a,state,&args);}
    #[cfg(feature="qa")]
    if polish_testing {
        return polish_smoke(&a, state);
    }
    #[cfg(feature = "qa")]
    if sprint15_testing {
        return sprint15_smoke(&a, state);
    }
    #[cfg(feature = "qa")]
    if sprint13_testing {
        return sprint13_smoke(&a, state);
    }
    #[cfg(feature = "qa")]
    if sprint12_testing {
        return sprint12_smoke(&a, state);
    }
    #[cfg(feature = "qa")]
    if sprint11_testing {
        return sprint11_smoke(&a, state);
    }
    #[cfg(feature = "qa")]
    if sprint10_testing {
        return sprint10_smoke(&a, state);
    }
    #[cfg(feature = "qa")]
    if testing && args.iter().any(|x| x == "--sprint9") {
        return sprint9_smoke(&a, state);
    }
    let mon = tx.clone();
    let base = root.clone();
    thread::spawn(move || {
        loop {
            if mon.send(Event::Metrics(perf::metrics(&base))).is_err() {
                break;
            }
            thread::sleep(Duration::from_secs(3));
        }
    });
    let tray = (!testing).then(|| windows::tray(tx.clone()));
    let t = tx.clone();
    let worker_root = state.session.engine.managed_root(&root).to_path_buf();
    thread::spawn(move || engine::worker(worker_root, t, cmdrx));
    let t = tx.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(2));
            let saved = engine_health.lock().ok().and_then(|value| value.clone());
            if let Some(saved) = saved
                && t.send(Event::ProfileHealth(
                    saved.epoch,
                    saved.profile.health().unwrap_or_default(),
                ))
                .is_err()
            {
                break;
            }
        }
    });
    vision::connect_drop(&a,tx.clone());
    connect_b4_tools(&a, &tx);
    let t = tx.clone();
    a.on_action(move |s| {
        let _ = t.send(Event::Action(s.into()));
    });
    let t = tx.clone();
    a.on_manage(move |i| {
        let _ = t.send(Event::Manage(i));
    });
    let t = tx.clone();
    a.on_open_index(move |i| {
        let _ = t.send(Event::Open(i));
    });
    let t = tx.clone();
    a.on_copy(move |i| {
        let _ = t.send(Event::Copy(i));
    });
    let t = tx.clone();
    a.on_open_research_source(move |i| {let _=t.send(Event::OpenResearchSource(i));});
    let t=tx.clone();
    a.on_open_source(move |turn, index| {
        let _ = t.send(Event::OpenSource(turn, index));
    });
    app_activity::connect(&a, &tx);
    app_shell::connect(&a, &tx);
    let t = tx.clone();
    a.on_open_recent(move |i| {
        let _ = t.send(Event::Recent(i));
    });
    let t = tx.clone();
    a.on_pick_command(move |i| {
        let _ = t.send(Event::PickCommand(i));
    });
    let t = tx.clone();
    a.on_draft_changed(move || {
        let _ = t.send(Event::DraftChanged);
    });
    let t = tx.clone();
    a.on_copy_block(move |i, j| {
        let _ = t.send(Event::CopyBlock(i, j));
    });
    let t = tx.clone();
    a.on_restore_turn(move |i| {
        let _ = t.send(Event::RestoreTurn(i));
    });
    let t = tx.clone();
    a.on_regenerate(move || {
        let _ = t.send(Event::Regenerate);
    });
    let t = tx.clone();
    a.on_edit_last(move || {
        let _ = t.send(Event::EditLast);
    });
    a.window().on_close_requested(move || {
        let _ = tx.send(Event::Action("exit".into()));
        slint::CloseRequestResponse::KeepWindowShown
    });
    if state.engine_ready && state.session.engine.is_basalt() {
        state.command(&a, Cmd::Start, "Iniciando o Basalt…");
    }
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let mut monitor = context::Monitor::default();
    let mut last = Instant::now();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(60),
        move || {
            let Some(a) = weak.upgrade() else { return };
            while let Ok(e) = rx.try_recv() {
                if let Event::Count(k,v)=e { monitor.update(&a,k,&v); continue }
                if let Err(e) = state.on(&a, e) {
                    if testing {trace(&e.to_string());}
                    a.set_note(e.to_string().into());
                }
            }
            while let Some(event)=state.worker.as_ref().map(|r|r.try_recv()){
                let e=match event{
                    Ok(v)=>v,
                    Err(mpsc::TryRecvError::Empty)=>break,
                    Err(mpsc::TryRecvError::Disconnected)=>if state.task_running {
                        Event::TaskDone(Err("O worker não confirmou o resultado da tarefa.".into()))
                    } else { Event::Done(Err("Tarefa interrompida.".into())) }
                };
                if let Event::Count(k,v)=e{
                    if !state.cancel.load(Ordering::Acquire){monitor.update(&a,k,&v)}
                    continue
                }
                if let Err(e)=state.on(&a,e){if testing{trace(&e.to_string());}a.set_note(e.to_string().into())}
            }
            if a.get_filter().as_str()!=state.filter{state.filter_rows(&a)}
            monitor.tick(&a,&state);
            if state.task_running { state.refresh_task_clock(&a); }
            state.tick_activity(&a);
            if testing && !a.get_busy() && last.elapsed().as_millis() > 650 {
                let res = (|| -> Result<()> {
                    match state.step {
                        0 => {
                            a.set_titles(ModelRc::new(VecModel::from(vec![SharedString::from("Aplicativo de tarefas"),SharedString::from("Fundamentos de Rust")])));snapshot(&a, "welcome.png")?;
                            state.action(&a, "perf")?
                        }
                        1 => {
                            snapshot(&a, "settings.png")?;
                            state.action(&a, "reject")?;
                            a.window().set_size(slint::LogicalSize::new(760., 575.));
                        }
                        2 => {
                            snapshot(&a, "small.png")?;
 state.action(&a,"agent-mode")?;state.action(&a,"plan")?;assert!(state.session.plan);
 state.action(&a,"project-mode")?;assert!(a.get_project_mode()&&!state.session.plan&&!a.get_looping());
 state.action(&a,"loop")?;assert!(!a.get_project_mode()&&!state.session.plan&&a.get_looping());
 state.action(&a,"project-mode")?;assert!(a.get_project_mode()&&!state.session.plan&&!a.get_looping());
 state.action(&a,"plan")?;assert!(!a.get_project_mode()&&state.session.plan&&!a.get_looping());
 state.action(&a,"loop")?;assert!(!a.get_project_mode()&&!state.session.plan&&a.get_looping());
 state.action(&a,"auto")?;state.action(&a,"internet")?;a.set_verifier("cargo test".into());
 a.set_skill("habilidade-com-nome-longo".into());snapshot(&a,"loop-small.png")?;
 state.action(&a,"chat-mode")?;
 assert!(!a.get_looping()&&!a.get_plan()&&!a.get_auto_approve()&&a.get_internet_level() == 0&&a.get_skill().is_empty()&&a.get_verifier().is_empty());
                            a.set_draft("Responda apenas OK".into());
                            state.action(&a, "send")?
                        }
                        3 => {
                            snapshot(&a, "answer.png")?;
                            a.set_agent(true);state.folder=std::env::current_dir()?.join("agent-check");fs::create_dir_all(&state.folder)?;fs::write(state.folder.join("exemplo.txt"),"TULIPA-436")?;a.set_draft("Leia exemplo.txt usando read_file. Responda apenas com o valor contido nele. Não execute comandos.".into());state.action(&a,"send")?
                        }
                        4=>{
                            snapshot(&a,"agent.png")?;
                            state.review=Some(Review::Local(mpsc::channel().0));
                            a.set_review("Editar src/main.rs\n\nANTES\nversão anterior\n\nDEPOIS\nnova versão".into());
                            a.set_page(2);
                        },
                        5=>{
                            snapshot(&a,"review.png")?;
                            state.action(&a,"all")?;
                            assert!(state.session.enabled() && a.get_auto_approve());
                            state.action(&a,"internet")?;
                            assert!(state.session.online() && a.get_internet_level() != 0);
 let urls=vec!["https://docs.rs/serde/latest/serde/".to_string(),"https://doc.rust-lang.org/book/ch01-02-hello-world.html".to_string()];
 state.session.web.remember(urls.clone());
 state.testing=false;
 state.on(&a,Event::WebReview("Consulta externa · GET\nhttps://doc.rust-lang.org/rust-by-example/hello.html".into(),urls,mpsc::channel().0))?;
 state.testing=true;
 assert!(a.get_search_review()&&a.get_page()==2);
 a.get_picked().set_row_data(0,true);
                        },
                        6=>{
                            snapshot(&a,"web-review.png")?;
 state.action(&a,"batch")?;
 assert!(a.get_page()==0 && state.session.enabled());
 snapshot(&a,"automatic.png")?;
                            state.action(&a,"new")?;
                            assert!(!state.session.enabled() && !a.get_auto_approve());
                            assert!(!state.session.online() && a.get_internet_level() == 0);
                            let path=state.root.join("historico").join(format!("qa-missing-{}.json",stamp()));
                            fs::write(&path,serde_json::to_vec(&serde_json::json!({"workspace_dir":std::env::current_dir()?.join("pasta-removida"),"messages":["Antiga","Sem horário"]}))?)?;
                            state.change(&a,Some(path))?;
                            assert!(a.get_missing() && !a.get_agent() && state.history.len()==2);
                        },
                        7=>{
    snapshot(&a,"missing.png")?;
    state.action(&a,"new")?;
    let path=state.root.join("historico").join(format!("qa-s4-{}.json",stamp()));
    let mut file=fs::OpenOptions::new().create_new(true).write(true).open(&path)?;
    std::io::Write::write_all(&mut file,br#"["Revisar projeto","Resposta de teste"]"#)?;
    drop(file);
    state.change(&a,Some(path))?;
    a.set_agent(true);
    a.set_draft("/salty".into());state.action(&a,"send")?;
    state.on(&a,Event::Manage(a.get_active()))?;
    state.action(&a,"pin")?;
    assert!(state.meta.pinned);
},
8=>{snapshot(&a,"pinned.png")?;state.on(&a,Event::Manage(a.get_active()))?;},
9=>{snapshot(&a,"manage.png")?;state.action(&a,"rename")?;},
10=>{snapshot(&a,"rename.png")?;a.set_edited_title("Revisão de código".into());state.action(&a,"save-name")?;
    a.set_draft("/status".into());state.action(&a,"send")?;
},
11=>{snapshot(&a,"status.png")?;state.action(&a,"reject")?;
    state.on(&a,Event::Manage(a.get_active()))?;state.action(&a,"delete")?;
},
12=>{snapshot(&a,"delete.png")?;state.action(&a,"confirm-delete")?;
    assert!(state.file.is_none() && state.session.skill.is_none() && !state.session.online() && !state.session.enabled());
    // Ignore late events, including approvals, and unlock only after the worker ends.
    a.set_busy(true);a.set_working(true);state.cancel=Default::default();
    state.prompt="recover draft".to_owned();
    state.display(&a,Some("…"));
    state.on(&a,Event::Chunk("partial".to_owned()))?;
    assert_eq!(a.get_turns().row_data(1).unwrap().body,"partial");
    state.action(&a,"stop")?;
    state.on(&a,Event::Chunk("late".to_owned()))?;
    assert_eq!(a.get_turns().row_data(1).unwrap().body,"partial");
    state.on(&a,Event::Done(Ok("late".to_string())))?;
    assert!(a.get_turns().row_count()==0&&!a.get_busy()&&!a.get_working()&&a.get_draft()=="recover draft");
    state.quit_pending=true;state.exiting=true;a.set_busy(true);
    assert!(state.on(&a,Event::Done(Err("falha simulada".into()))).is_err());
    assert!(!state.exiting&&!state.quit_pending&&!a.get_busy());
    state.action(&a,"exit")?;
},

                        _=>{},
                    }
                    Ok(())
                })();
                if let Err(e) = res
                    && testing {trace(&e.to_string());}
                state.step += 1;
                last = Instant::now();
            }
        },
    );
    if !testing {
        initial_window_size::fit_initial_work_area(&a);
    }
    a.run()?;
    windows::untray();
    if let Some(tray) = tray {
        let _ = tray.join();
    }
    Ok(())
}

#[test]
fn slash_commands() {
    assert_eq!(slash("/copy"), Some(Slash::Copy));
    assert_eq!(slash("/compact"), Some(Slash::Compact));
    assert_eq!(slash("/status"), Some(Slash::Status));
    assert_eq!(slash("/mapa"), Some(Slash::Map("")));
    assert_eq!(
        slash("/map \"src/ui pages\""),
        Some(Slash::Map("src/ui pages"))
    );
    assert_eq!(slash("/lsp restart"), Some(Slash::Lsp("restart")));
    assert_eq!(slash("/conhecimento"), Some(Slash::Knowledge));
    assert_eq!(slash("/kb"), slash("/conhecimento"));
    assert_eq!(slash("/salvar-solucao"), Some(Slash::SaveSolution));
    assert_eq!(slash("/salvar-habilidade"), Some(Slash::SaveSkill("")));
    assert_eq!(
        slash("/salvar-habilidade revisar-rust"),
        Some(Slash::SaveSkill("revisar-rust"))
    );
    assert_eq!(slash("/init"), Some(Slash::Init));
    assert_eq!(slash("/salty"), Some(Slash::Skill("salty")));
    assert_eq!(slash("/skill off"), slash("/normal"));
    assert_eq!(slash("mensagem"), None);
}
#[test]
fn transcript_roundtrip() {
    let legacy = Transcript::decode(serde_json::json!(["a", "b"])).unwrap();
    assert!(legacy.workspace_dir.is_none());
    let dir = Path::new(r"D:\Projeto A");
    let tools = vec![vec!["edit_file: sucesso".to_owned()]];
    let raw = Transcript::encode(
        &legacy.messages,
        dir,
        &tools,
        &[None, Some("22:15".into())],
        0,
        &Default::default(),
        PersistedTurns::default(),
    )
    .unwrap();
    let current = Transcript::decode(serde_json::from_slice(&raw).unwrap()).unwrap();
    assert_eq!(current.workspace_dir.as_deref(), Some(dir));
    assert_eq!(current.messages, legacy.messages);
    assert_eq!(current.tools, tools);
    assert_eq!(current.timestamps, [None, Some("22:15".into())]);
    assert_eq!(legacy.timestamps, [None, None]);
    let old=Transcript::decode(serde_json::json!({"messages":["a","b"],"workspace_dir":std::env::temp_dir().join(format!("removed-{}",stamp()))})).unwrap();
    assert!(old.missing());
    assert_eq!(old.messages, legacy.messages);
    assert!(valid_time(&windows::local_time()));
    assert!(!valid_time("24:20"));
    assert!(Transcript::decode(serde_json::json!(["incompleto"])).is_err());
}


#[cfg(test)]
mod public_article_ui_projection {
    use super::*;

    fn source(url: &str, from_cache: bool) -> history::WebSource {
        history::WebSource {
            url: url.into(),
            title: "Título salvo sem prova própria".into(),
            domain: "example.org".into(),
            from_cache,
            authority: "fixture".into(),
            fetched_at: None,
        }
    }

    #[test]
    fn typed_article_resolves_exact_turn_source_without_image_or_legacy_reconstruction() {
        let url = "https://example.org/notas/horario";
        let receipt = research::ArticleCitation {
            url: url.into(),
            title: "Biblioteca amplia horário no sábado".into(),
        };
        let before = source("https://example.org/fonte-lida-nao-citada", false);
        let cited = source(url, false);
        let receipts = [receipt];
        let rows = public_article_rows(1, &[before.clone(), cited.clone()], &receipts);
        assert_eq!(rows.row_count(), 1);
        let card = rows.row_data(0).unwrap();
        assert_eq!(card.source_index, 1);
        assert_eq!(card.domain.as_str(), "example.org · Fonte citada");
        assert_eq!(card.title.as_str(), "Biblioteca amplia horário no sábado");
        assert!(card.summary.is_empty());
        assert!(!card.has_image);
        assert_eq!(public_article_rows(0, std::slice::from_ref(&cited), &receipts).row_count(), 0);
        assert_eq!(public_article_rows(3, &[before], &receipts).row_count(), 0);
        assert_eq!(public_article_rows(1, &[source(url, true)], &receipts).row_count(), 0);
        assert_eq!(public_article_rows(1, &[cited.clone(), cited.clone()], &receipts).row_count(), 0);
        assert_eq!(public_article_rows(1, &[cited], &[]).row_count(), 0);
    }
    #[cfg(feature = "qa")]
    #[test]
    #[ignore = "exclusive Slint software fixture; isolated runtime required"]
    fn text_only_article_paints_and_dispatches_exact_link_only_after_click() -> Result<()> {
        use slint::{LogicalPosition, LogicalSize, platform::{PointerEventButton, WindowEvent}};
        let approved = Path::new(&std::env::var_os("GUME_QA_CARDS_DIR").ok_or("GUME_QA_CARDS_DIR")?).canonicalize()?;
        if std::env::current_dir()?.canonicalize()? != approved {
            return Err("Use somente o runtime descartável da candidata.".into());
        }
        chat_preview_qa::install_platform()?;
        let a = App::new()?;
        let size = LogicalSize::new(1120.0, 740.0);
        a.window().set_size(size);
        a.window().dispatch_event(WindowEvent::Resized { size });
        a.set_busy(false);
        a.set_page(0);
        a.set_conversation_view(0);
        let article = "https://example.org/notas/horario";
        let disclaimer = "Demonstração sintética, sem abrir sites.";
        let sources = [source("https://example.org/nao-citada", false), source(article, false)];
        let receipt = research::ArticleCitation {
            url: article.into(),
            title: "Biblioteca amplia horário no sábado".into(),
        };
        let question = turn(0, "Quais são os horários da biblioteca?", None, &[]);
        let mut answer = turn(1, disclaimer, None, &sources);
        answer.articles = public_article_rows(1, &sources, &[receipt]);
        a.set_turns(ModelRc::new(VecModel::from(vec![question, answer])));
        let (obs, got) = std::sync::mpsc::channel();
        a.on_qa_preview_card(move |i, j, image, link| { let _ = obs.send((i, j, image, link)); });
        let (pos, hits) = std::sync::mpsc::channel();
        a.on_qa_preview_card_hit(move |i, j, x, y| { let _ = pos.send((i, j, x, y)); });
        let (open, opened) = std::sync::mpsc::channel();
        a.on_open_source(move |i, j| { let _ = open.send((i, j)); });
        slint::platform::update_timers_and_animations();
        let _ = a.window().take_snapshot()?;
        a.set_qa_s18_center_revision(17);
        slint::platform::update_timers_and_animations();
        let picture = a.window().take_snapshot()?;
        assert_eq!((picture.width(), picture.height()), (1120, 740));
        assert!(!a.window().is_visible());
        assert_eq!(got.try_iter().last(), Some((1, 0, false, true)));
        let (_, _, x, y) = hits.try_iter().find(|row| (row.0, row.1) == (1, 0))
            .ok_or("Card de texto não foi medido.")?;
        let point = LogicalPosition::new(x, y);
        assert!(opened.try_recv().is_err(), "Card opened a source without a click.");
        a.window().dispatch_event(WindowEvent::PointerMoved { position: point });
        a.window().dispatch_event(WindowEvent::PointerPressed { position: point, button: PointerEventButton::Left });
        a.window().dispatch_event(WindowEvent::PointerReleased { position: point, button: PointerEventButton::Left });
        assert_eq!(opened.try_recv()?, (1, 1));
        assert!(opened.try_recv().is_err());
        if std::env::current_dir()?.canonicalize()? == approved {
            let file = approved.join("cards-textuais-offscreen-r4.png");
            if file.exists() {
                return Err("Recuso sobrescrever a captura anterior.".into());
            }
            image::save_buffer(&file, picture.as_bytes(), picture.width(), picture.height(), image::ColorType::Rgba8)?;
        }
        Ok(())
    }
}


#[cfg(all(test, feature = "qa"))]
#[path = "article_stop_qa.rs"]
mod article_stop_qa;

#[test]
fn supervisor_checklist_is_a_plan_and_handles_empty_input() {
    assert!(State::project_checklist(&[]).contains("ainda não"));
    let text = State::project_checklist(&["Somar\n valores".into(), "é".repeat(350)]);
    assert!(text.contains("1. Somar valores\n2. "));
    assert!(text.contains("…"));
    assert!(!text.contains("aprovado"));
}

#[cfg(all(test,feature="qa"))]
#[test]
#[ignore="separate Slint software platform"]
fn b51_layout_matrix() -> Result<()> {
    use slint::{LogicalSize, platform::WindowEvent};
    chat_preview_qa::install_platform()?;
    let a=App::new()?;
    a.set_brand_icon(window_chrome::brand_icon()?);
    a.set_working(false);
    a.set_page(0);
    a.set_conversation_view(0);
    a.set_busy(false);
    a.set_note("".into());
    a.set_engine_kind(4);
    a.set_found_models(ModelRc::new(VecModel::from((0..64).map(|i|SharedString::from(format!("modelo-{i}-{}", "x".repeat(100)))).collect::<Vec<_>>())));
    a.show()?;
    for (w,h) in [(760,560),(800,600),(940,630),(1024,768),(1280,800),(1600,900),(1920,1080)] {
        let size=LogicalSize::new(w as f32,h as f32);
        a.window().set_size(size);
        a.window().dispatch_event(WindowEvent::Resized{size});
        for mode in 0..5 {
            a.set_page(if matches!(mode,2|3) {11} else {0});
            a.set_draft(if mode==4 {"cria um site e hospede localmente".into()} else {"".into()});
            slint::platform::update_timers_and_animations();
            a.set_project_offer(mode==4);
            if mode==4 {assert!(a.get_project_offer());}
            a.set_selecting_model(mode==3);
            a.set_task_present(mode==1);
            a.set_supervised_task(mode==1);
            a.set_task_resumable(mode==1);
            slint::platform::update_timers_and_animations();
            let frame=a.window().take_snapshot()?;
            assert_eq!((frame.width(),frame.height()),(w,h));
            let box_at=|n| a.invoke_qa_center_box(n).iter().collect::<Vec<f32>>();
            let input=box_at(1);
            assert!(input[0]>=0.0 && input[1]>=0.0 && input[0]+input[2]<=w as f32+1. && input[1]+input[3]<=h as f32+1.,"{w}x{h} {input:?}");
            if mode==4 {
                assert!(a.get_project_offer());
                assert_eq!(a.get_draft(),"cria um site e hospede localmente");
            }
            if mode==0 {
                let shortcuts=box_at(3);
                assert!(shortcuts[1]+shortcuts[3]<=input[1]+1.);
            }
        }
    }
    a.hide()?;
    Ok(())
}
