//! UI projection of bounded activity data and scoped local link tokens.
use super::{
    ActivityRow, App, Event, ModelRc, StatMetric, State, TextRun, TrajectoryGroup, Turn, Tx,
    VecModel,
};
use crate::{
    Result,
    activity::{Kind, Status, Trail, Update},
    explorer::{self, RevealToken},
    local_paths::{self, Scope},
    task::{self, Phase},
    ui_text,
};
use slint::Model;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_RESOLUTIONS: usize = 384;
const MAX_SAMPLED_BYTES: usize = 1_048_576;
// Slint's native styled hyperlink parser passes integral text through f32.
const MAX_EXACT_LINK_ID: i32 = 16_000_000;
const LIVE_BATCH: Duration = Duration::from_millis(125);

#[derive(Clone)]
struct LocalLink {
    raw: String,
    roots: Roots,
    file: Option<PathBuf>,
    folder: PathBuf,
    expected: RevealToken,
}

#[derive(Clone, Default, Eq, Hash, PartialEq)]
struct Roots {
    conversation: Option<PathBuf>,
    task: Option<PathBuf>,
}

impl Roots {
    fn scope(&self) -> Scope<'_> {
        Scope {
            conversation: self.conversation.as_deref(),
            task: self.task.as_deref(),
        }
    }

    fn with_task(&self, dir: Option<&str>) -> Self {
        let mut roots = self.clone();
        if let (Some(dir), Some(root)) = (dir.map(Path::new), &roots.conversation)
            && !dir.as_os_str().is_empty()
            && dir
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            // Only lexically construct the scoped query. The common resolver
            // checks both directories by pinned identity on every resolution.
            roots.task = Some(root.join(dir));
        }
        roots
    }
}

#[derive(Default)]
struct TokenGroup {
    links: BTreeMap<i32, LocalLink>,
    checked: HashMap<(String, Roots), i32>,
    sampled_bytes: usize,
}
impl TokenGroup {
    fn clear(&mut self) {
        self.links.clear();
        self.checked.clear();
        self.sampled_bytes = 0;
    }
}

struct Projection<'a> {
    next: &'a mut i32,
    group: &'a mut TokenGroup,
    file: Option<&'a Path>,
    folder: &'a Path,
}

impl Projection<'_> {
    fn id(&mut self, raw: &str, roots: &Roots) -> i32 {
        let key = (raw.to_owned(), roots.clone());
        if let Some(&id) = self.group.checked.get(&key) {
            return id;
        }
        if self.group.checked.len() >= MAX_RESOLUTIONS {
            return 0;
        }
        let Some(id) = self
            .next
            .checked_add(1)
            .filter(|id| *id <= MAX_EXACT_LINK_ID)
        else {
            return 0;
        };
        let Ok(valid) = local_paths::resolve(raw, roots.scope()) else {
            self.group.checked.insert(key, 0);
            return 0;
        };
        *self.next = id;
        self.group.checked.insert(key, id);
        self.group.links.insert(
            id,
            LocalLink {
                raw: raw.to_owned(),
                roots: roots.clone(),
                file: self.file.map(Path::to_owned),
                folder: self.folder.to_owned(),
                expected: RevealToken::from_resolved(&valid),
            },
        );
        id
    }

    fn runs(&mut self, text: &str, roots: &Roots) -> Vec<TextRun> {
        if self.group.sampled_bytes >= MAX_SAMPLED_BYTES {
            return vec![plain(text)];
        }
        self.group.sampled_bytes += text.len().min(16 * 1024);
        local_paths::segments(text)
            .into_iter()
            .map(|segment| TextRun {
                text: segment.text.into(),
                link_id: if segment.candidate {
                    self.id(segment.text, roots)
                } else {
                    0
                },
            })
            .collect()
    }

    fn known_path(&mut self, text: &str, path: &str, roots: &Roots) -> Vec<TextRun> {
        let Some((before, after)) = text.split_once(path) else {
            return vec![plain(text)];
        };
        let id = self.id(path, roots);
        if id == 0 {
            return vec![plain(text)];
        }
        vec![
            plain(before),
            TextRun {
                text: path.into(),
                link_id: id,
            },
            plain(after),
        ]
    }

    fn structured_runs(
        &mut self,
        text: &str,
        items: &[(usize, String)],
        roots: &Roots,
    ) -> Vec<TextRun> {
        let mut runs = Vec::new();
        let mut cursor = 0;
        for (offset, path) in items {
            let end = offset.saturating_add(path.len());
            if *offset >= cursor && text.get(*offset..end) == Some(path.as_str()) {
                runs.push(plain(&text[cursor..*offset]));
                runs.push(TextRun {
                    text: path.as_str().into(),
                    link_id: self.id(path, roots),
                });
                cursor = end;
            }
        }
        runs.push(plain(&text[cursor..]));
        runs
    }

    fn rows(&mut self, trail: &Trail, roots: &Roots) -> ModelRc<ActivityRow> {
        let mut rows = Vec::with_capacity(trail.entries.len() + 1);
        if trail.omitted > 0 {
            let label = format!("Mais {} ações anteriores agrupadas", trail.omitted);
            let runs = vec![plain(&label)];
            rows.push(ActivityRow {
                id: "earlier".into(),
                label: label.as_str().into(),
                detail: "".into(),
                status: "completed".into(),
                elapsed: "".into(),
                rich: ui_text::styled(&label, &runs),
                runs: ModelRc::new(VecModel::from(runs)),
            });
        }
        rows.extend(trail.entries.iter().map(|entry| {
            let label = if entry.target.is_empty() {
                entry.kind.verb().to_owned()
            } else {
                format!("{} {}", entry.kind.verb(), entry.target)
            };
            let runs = entry.path.as_deref().map_or_else(
                || vec![plain(&label)],
                |path| self.known_path(&label, path, roots),
            );
            ActivityRow {
                id: entry.id.to_string().into(),
                label: label.as_str().into(),
                detail: entry.detail.as_deref().unwrap_or_default().into(),
                status: entry.status.key().into(),
                elapsed: entry.duration_ms.map(duration).unwrap_or_default().into(),
                rich: ui_text::styled(&label, &runs),
                runs: ModelRc::new(VecModel::from(runs)),
            }
        }));
        ModelRc::new(VecModel::from(rows))
    }
}

fn plain(text: &str) -> TextRun {
    TextRun {
        text: text.into(),
        link_id: 0,
    }
}

fn duration(ms: u64) -> String {
    let secs = ms / 1_000;
    if secs >= 60 {
        format!("{} min {:02} s", secs / 60, secs % 60)
    } else if secs == 0 {
        "<1 s".into()
    } else {
        format!("{secs} s")
    }
}

fn summary(trail: &Trail, heading: &str) -> String {
    if trail.count() == 0 {
        return String::new();
    }
    format!(
        "{heading} · {} {} · {}",
        trail.count(),
        if trail.count() == 1 {
            "ação"
        } else {
            "ações"
        },
        duration(trail.elapsed())
    )
}

#[derive(Default)]
pub(super) struct ActivityState {
    pub(super) history: Vec<Trail>,
    pub(super) pending: Trail,
    pub(super) interrupted: Trail,
    wait: Option<(u64, bool)>,
    loading: bool,
    active: bool,
    dirty: bool,
    last_paint: Option<Instant>,
    next: i32,
    transcript_links: TokenGroup,
    trajectory_links: TokenGroup,
    active_links: TokenGroup,
    task_links: TokenGroup,
    detail_links: TokenGroup,
    reveal_pending: Option<i32>,
}

pub(super) fn connect(a: &App, tx: &Tx) {
    let tx = tx.clone();
    a.on_open_local(move |id| {
        let _ = tx.send(Event::OpenLocal(id));
    });
}

impl State {
    fn activity_roots(&self) -> Roots {
        Roots {
            conversation: (self.missing.is_none() && !self.history_root_unbound)
                .then(|| self.folder.clone()),
            task: None,
        }
    }

    pub(super) fn reset_activity(&mut self) {
        // IDs remain monotonic for this running app, including across changes
        // of conversation, and are never bound to a different path.
        let next = self.activities.next;
        let loading = self.activities.loading;
        self.activities = ActivityState {
            next,
            loading,
            dirty: true,
            ..Default::default()
        };
    }

    pub(super) fn begin_activity(&mut self, active: bool, trail: Trail) {
        self.activities.pending = trail;
        self.activities.active = active;
        self.activities.wait = None;
        self.activities.dirty = true;
        self.activities.last_paint = None;
        self.activities.active_links.clear();
    }

    pub(super) fn activity_update(&mut self, update: Update) {
        match update {
            Update::Waiting {
                started_ms,
                loading,
            } => {
                self.activities.active = true;
                self.activities.wait = Some((started_ms, loading));
            }
            Update::Idle => self.activities.wait = None,
            Update::Trail(trail) => {
                self.record_task_activity(&trail);
            }
        }
    }

    pub(super) fn activity_health(&mut self, health: &serde_json::Value) {
        self.activities.loading = health["loading"] == true
            || matches!(health["status"].as_str(), Some("loading" | "starting"));
    }

    pub(super) fn link_history(&mut self, rows: &mut [Turn]) {
        let roots = self.activity_roots();
        let panel = &mut self.activities;
        panel.transcript_links.clear();
        let mut links = Projection {
            next: &mut panel.next,
            group: &mut panel.transcript_links,
            file: self.file.as_deref(),
            folder: &self.folder,
        };
        // New replies receive the bounded I/O budget first.
        for (i, turn) in rows.iter_mut().enumerate().rev() {
            if turn.mine {
                continue;
            }
            let trail = panel.history.get(i / 2);
            let turn_roots = roots.with_task(trail.and_then(|entry| entry.workdir.as_deref()));
            let mut blocks = Vec::with_capacity(turn.blocks.row_count());
            for mut block in turn.blocks.iter() {
                if !block.code {
                    let mut runs = links.runs(&block.text, &turn_roots);
                    if let Some(rich) = ui_text::assistant(&block.text, &mut runs) {
                        block.rich = rich;
                        block.runs = ModelRc::new(VecModel::from(runs));
                    }
                }
                blocks.push(block);
            }
            turn.blocks = ModelRc::new(VecModel::from(blocks));
            if let Some(trail) = trail.filter(|t| t.count() > 0) {
                turn.activity = links.rows(trail, &roots);
                turn.activity_summary = summary(trail, "Análise concluída").into();
            }
        }
    }

    /// Rebuild the selected read-only view only on navigation, filter changes,
    /// or a finalized transcript. Streaming/live ticks never reread history.
    pub(super) fn refresh_shell_view(&mut self, a: &App) {
        match a.get_conversation_view() {
            1 => {
                let roots = self.activity_roots();
                let filter = a.get_trajectory_filter();
                let panel = &mut self.activities;
                const PAGE: usize = 24;
                let pairs = self.history.len() / 2;
                let pages = pairs.div_ceil(PAGE).max(1);
                let page = usize::try_from(a.get_trajectory_page())
                    .unwrap_or(0)
                    .min(pages - 1);
                a.set_trajectory_page_count(i32::try_from(pages).unwrap_or(i32::MAX));
                let actual = i32::try_from(page).unwrap_or(i32::MAX);
                if a.get_trajectory_page() != actual {
                    a.set_trajectory_page(actual);
                }
                let mut groups = if pairs <= PAGE {
                    crate::conversation_views::groups(&self.history, &panel.history, filter)
                } else {
                    let end = pairs.saturating_sub(page.saturating_mul(PAGE));
                    let start = end.saturating_sub(PAGE);
                    crate::conversation_views::groups_page(
                        &self.history,
                        &panel.history,
                        filter,
                        start,
                        end - start,
                    )
                };
                if page == 0 {
                    if panel.interrupted.count() > 0 {
                        groups.push(crate::conversation_views::group(
                            "Atividade interrompida",
                            Some(&panel.interrupted),
                            filter,
                        ));
                    }
                    if !self.task_running
                        && let Some(task) = self.current_task.as_ref()
                        && task.phase != Phase::Completed
                        && task.trail.count() > 0
                        && task.trail != panel.interrupted
                    {
                        groups.push(crate::conversation_views::group(
                            "Tarefa sem resposta final",
                            Some(&task.trail),
                            filter,
                        ));
                    }
                }
                panel.trajectory_links.clear();
                let mut projection = Projection {
                    next: &mut panel.next,
                    group: &mut panel.trajectory_links,
                    file: self.file.as_deref(),
                    folder: &self.folder,
                };
                let data = groups
                    .into_iter()
                    .map(|group| {
                        // Recorded action paths already use the conversation root
                        // (creation tools prefix their workspace before persisting).
                        let rows = group
                            .trail
                            .as_deref()
                            .map_or_else(ModelRc::default, |trail| projection.rows(trail, &roots));
                        TrajectoryGroup {
                            title: group.title.into(),
                            subtitle: group.subtitle.into(),
                            rows,
                        }
                    })
                    .collect::<Vec<_>>();
                a.set_trajectory_groups(ModelRc::new(VecModel::from(data)));
            }
            2 => {
                let usage = self
                    .current_task
                    .as_ref()
                    .filter(|_| !self.task_running)
                    .map(|task| &task.usage);
                let metrics = crate::conversation_views::metrics(
                    self.history.len() / 2,
                    &self.telemetry,
                    &self.sources,
                    &self.activities.history,
                    usage,
                );
                a.set_stat_metrics(ModelRc::new(VecModel::from(
                    metrics
                        .into_iter()
                        .map(|metric| StatMetric {
                            label: metric.label.into(),
                            value: metric.value.into(),
                            detail: metric.detail.into(),
                        })
                        .collect::<Vec<_>>(),
                )));
            }
            _ => {}
        }
    }

    pub(super) fn link_task_summary(&mut self, a: &App, text: &str, artifacts: &[(usize, String)]) {
        // The task summary lists artifact paths already relative to the
        // conversation root (including the workspace prefix, if applicable).
        let roots = self.activity_roots();
        self.activities.task_links.clear();
        let mut links = Projection {
            next: &mut self.activities.next,
            group: &mut self.activities.task_links,
            file: self.file.as_deref(),
            folder: &self.folder,
        };
        let runs = links.structured_runs(text, artifacts, &roots);
        a.set_task_summary_rich(ui_text::styled(text, &runs));
        a.set_task_summary_runs(ModelRc::new(VecModel::from(runs)));
    }

    pub(super) fn link_task_details(&mut self, a: &App, text: &str, artifacts: &[(usize, String)]) {
        let roots = self.activity_roots();
        self.activities.detail_links.clear();
        let mut links = Projection {
            next: &mut self.activities.next,
            group: &mut self.activities.detail_links,
            file: self.file.as_deref(),
            folder: &self.folder,
        };
        // Only controlled artifact lines: no linkification of the user's
        // objective, tool output, source URLs or generic model plan text.
        let runs = links.structured_runs(text, artifacts, &roots);
        a.set_overview_detail_rich(ui_text::styled(text, &runs));
        a.set_overview_detail_runs(ModelRc::new(VecModel::from(runs)));
    }

    pub(super) fn tick_activity(&mut self, a: &App) {
        let panel = &self.activities;
        let active = panel.active && a.get_working();
        let t = self.current_task.as_ref();
        let wait = if active {
            panel.wait.map_or_else(String::new, |(start, loading)| {
                if loading || panel.loading {
                    "Carregando modelo…".to_owned()
                } else {
                    format!(
                        "Modelo local analisando há {}",
                        duration(task::wall_ms().saturating_sub(start))
                    )
                }
            })
        } else {
            String::new()
        };
        if a.get_live_activity_wait().as_str() != wait {
            a.set_live_activity_wait(wait.into());
        }
        let running = panel
            .pending
            .entries
            .iter()
            .rev()
            .find(|entry| entry.status == Status::Running);
        let heading = if active {
            match (
                running.map(|entry| entry.kind),
                t.filter(|_| self.task_running).map(|task| task.phase),
            ) {
                (Some(Kind::Verify), _) | (_, Some(Phase::Verifying)) => "Verificando…",
                (Some(Kind::WebSearch | Kind::WebRead), _)
                | (_, Some(Phase::Researching | Phase::Consolidating)) => "Pesquisando…",
                (Some(_), _) => "Executando…",
                _ => "Analisando…",
            }
        } else {
            ""
        };
        if a.get_live_activity_state().as_str() != heading {
            a.set_live_activity_state(heading.into());
        }
        if !self.activities.dirty
            || active
                && self
                    .activities
                    .last_paint
                    .is_some_and(|time| time.elapsed() < LIVE_BATCH)
        {
            return;
        }
        let roots = self.activity_roots();
        let panel = &mut self.activities;
        let (trail, label) = if active {
            (&panel.pending, "")
        } else if let Some(t) = t.filter(|t| t.phase != Phase::Completed && t.trail.count() > 0) {
            (
                &t.trail,
                match t.phase {
                    Phase::Failed => "Análise com erro",
                    Phase::Interrupted => "Análise interrompida",
                    _ => "Análise pausada",
                },
            )
        } else {
            (&panel.interrupted, "Análise interrompida")
        };
        panel.active_links.clear();
        let mut projection = Projection {
            next: &mut panel.next,
            group: &mut panel.active_links,
            file: self.file.as_deref(),
            folder: &self.folder,
        };
        a.set_live_activity(projection.rows(trail, &roots));
        a.set_live_activity_summary(if label.is_empty() {
            "".into()
        } else {
            summary(trail, label).into()
        });
        panel.dirty = false;
        panel.last_paint = Some(Instant::now());
    }

    pub(super) fn record_task_activity(&mut self, trail: &Trail) {
        let before = &self.activities.pending;
        if before != trail {
            self.activities.dirty |= before.entries != trail.entries
                || before.omitted != trail.omitted
                || before.workdir != trail.workdir;
            self.activities.pending = trail.clone();
        }
    }

    pub(super) fn activity_stopped(&mut self) {
        self.activities.wait = None;
        self.activities.active = false;
        self.activities.dirty = true;
        self.activities.pending.close();
    }

    pub(super) fn retain_interrupted_activity(&mut self, a: &App) -> Result<()> {
        if self.activities.pending.count() == 0 {
            return Ok(());
        }
        self.activities.interrupted = std::mem::take(&mut self.activities.pending);
        self.activities.dirty = true;
        if !self.testing {
            self.reserve_transcript();
            self.save_history()?;
            self.list(a)?;
        }
        Ok(())
    }

    pub(super) fn open_local(&mut self, a: &App, id: i32) {
        if id <= 0 || self.activities.reveal_pending.is_some() || !matches!(a.get_page(), 0 | 13) {
            return;
        }
        let panel = &self.activities;
        let groups: &[&TokenGroup] = if a.get_page() == 13 {
            &[&panel.detail_links]
        } else {
            match a.get_conversation_view() {
                1 => &[&panel.trajectory_links, &panel.task_links],
                2 => &[&panel.task_links],
                _ => &[
                    &panel.transcript_links,
                    &panel.active_links,
                    &panel.task_links,
                ],
            }
        };
        let Some(link) = groups
            .iter()
            .find_map(|group| group.links.get(&id))
            .filter(|link| self.file == link.file && self.folder == link.folder)
            .cloned()
        else {
            a.set_note("O link local mudou. Tente abrir a conversa de novo.".into());
            return;
        };
        self.activities.reveal_pending = Some(id);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let revealed = explorer::reveal(&link.raw, link.roots.scope(), &link.expected).is_ok();
            let _ = tx.send(Event::LocalRevealDone(id, revealed));
        });
    }

    pub(super) fn local_reveal_done(&mut self, a: &App, id: i32, revealed: bool) {
        if self.activities.reveal_pending == Some(id) {
            self.activities.reveal_pending = None;
            if !revealed {
                a.set_note(
                    "Não foi possível revelar o local. Ele pode ter sido movido ou removido."
                        .into(),
                );
            }
        }
    }
}
