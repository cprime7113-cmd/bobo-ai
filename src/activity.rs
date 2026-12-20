//! Observable activity only. Never receives model reasoning or raw tool output.
use crate::{Event, Tx, activity_privacy, task::wall_ms};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) const MAX_ENTRIES: usize = 200;
const KEEP_RECENT: usize = 100;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Read,
    Search,
    List,
    Edit,
    Write,
    Command,
    Verify,
    WebSearch,
    WebRead,
    Plan,
    Backup,
    #[default]
    Other,
}

impl Kind {
    pub(crate) const fn verb(self) -> &'static str {
        match self {
            Self::Read => "Ler arquivo",
            Self::Search => "Pesquisar no projeto",
            Self::List => "Listar arquivos",
            Self::Edit => "Editar arquivo",
            Self::Write => "Gravar arquivo",
            Self::Command => "Executar comando",
            Self::Verify => "Verificar projeto",
            Self::WebSearch => "Pesquisar na web",
            Self::WebRead => "Consultar fonte pública",
            Self::Plan => "Plano atualizado",
            Self::Backup => "Criar backup",
            Self::Other => "Usar ferramenta",
        }
    }
}

pub(crate) fn classify(tool: &str) -> Kind {
    match tool {
        "read_file" => Kind::Read,
        "search_files" | "repo_map" => Kind::Search,
        "list_files" => Kind::List,
        "edit_file" => Kind::Edit,
        "write_file" | "write_finish" | "start_project" => Kind::Write,
        "run_command" | "command_start" => Kind::Command,
        "verify_project" => Kind::Verify,
        "web_search" => Kind::WebSearch,
        "web_fetch" | "repo_read" => Kind::WebRead,
        "task_plan" => Kind::Plan,
        _ => Kind::Other,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Running,
    Completed,
    Error,
    Interrupted,
}

impl Status {
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Error => "error",
            Self::Interrupted => "interrupted",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub id: u64,
    pub sequence: u64,
    pub kind: Kind,
    pub target: String,
    pub path: Option<String>,
    pub detail: Option<String>,
    pub status: Status,
    pub started_ms: u64,
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Trail {
    pub entries: Vec<Entry>,
    pub omitted: u32,
    pub sequence: u64,
    pub started_ms: Option<u64>,
    pub ended_ms: Option<u64>,
    pub active_ms: Option<u64>,
    pub workdir: Option<String>,
}

impl Trail {
    pub(crate) fn normalize(&mut self) {
        self.entries
            .retain(|entry| entry.id != 0 && entry.id == entry.sequence);
        self.entries.sort_unstable_by_key(|entry| entry.sequence);
        self.entries.dedup_by_key(|entry| entry.id);
        self.sequence = self
            .entries
            .last()
            .map_or(u64::from(self.omitted), |entry| entry.sequence);
        while self.entries.len() > MAX_ENTRIES {
            let old = self.entries.len().saturating_sub(KEEP_RECENT);
            let remove = self.entries[..old]
                .iter()
                .position(|entry| matches!(entry.status, Status::Completed))
                .unwrap_or(0);
            self.entries.remove(remove);
            self.omitted = self.omitted.saturating_add(1);
        }
    }

    pub(crate) fn start(&mut self, kind: Kind, target: String, path: Option<String>) -> u64 {
        let now = wall_ms();
        self.started_ms.get_or_insert(now);
        self.ended_ms = None;
        let next = self.sequence.saturating_add(1);
        if next == self.sequence {
            self.omitted = self.omitted.saturating_add(1);
            return 0;
        }
        self.sequence = next;
        self.entries.push(Entry {
            id: next,
            sequence: next,
            kind,
            target,
            path,
            detail: None,
            status: Status::Running,
            started_ms: now,
            duration_ms: None,
        });
        self.normalize();
        next
    }

    pub(crate) fn start_tool(&mut self, tool: &str, args: &Value) -> u64 {
        let (target, path) = activity_privacy::target(tool, args);
        self.start(classify(tool), target, path)
    }

    pub(crate) fn label(&mut self, id: u64, target: String) {
        if let Some(entry) = self.entries.iter_mut().rev().find(|entry| entry.id == id) {
            entry.target = target;
        }
    }

    pub(crate) fn finish(&mut self, id: u64, status: Status, detail: Option<String>) {
        if let Some(entry) = self.entries.iter_mut().rev().find(|entry| entry.id == id)
            && entry.status == Status::Running
            && status != Status::Running
        {
            entry.status = status;
            entry.duration_ms = Some(wall_ms().saturating_sub(entry.started_ms));
            entry.detail = detail;
        }
    }

    pub(crate) fn interrupt_running(&mut self, now_ms: u64) {
        for entry in self
            .entries
            .iter_mut()
            .filter(|entry| entry.status == Status::Running)
        {
            entry.status = Status::Interrupted;
            // A recovery cannot know when the original operation actually stopped.
            entry.duration_ms = None;
        }
        if self.started_ms.is_some() {
            self.ended_ms = Some(self.ended_ms.unwrap_or(now_ms));
        }
    }

    pub(crate) fn close(&mut self) {
        self.interrupt_running(wall_ms());
    }

    pub(crate) fn count(&self) -> usize {
        self.entries.len().saturating_add(self.omitted as usize)
    }

    pub(crate) fn elapsed(&self) -> u64 {
        self.active_ms.unwrap_or_else(|| {
            self.started_ms.map_or(0, |time| {
                self.ended_ms.unwrap_or_else(wall_ms).saturating_sub(time)
            })
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Update {
    Waiting { started_ms: u64, loading: bool },
    Trail(Trail),
    Idle,
}

pub(crate) struct Wait<'a>(Option<&'a Tx>);

impl<'a> Wait<'a> {
    pub(crate) fn begin(tx: &'a Tx, enabled: bool) -> Self {
        if enabled {
            let _ = tx.send(Event::Activity(Update::Waiting {
                started_ms: wall_ms(),
                // App overlays "Carregando" only with actually observed engine health.
                loading: false,
            }));
        }
        Self(enabled.then_some(tx))
    }
}

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        if let Some(tx) = self.0 {
            let _ = tx.send(Event::Activity(Update::Idle));
        }
    }
}

pub(crate) fn traffic_count(web: &crate::web::Turn) -> usize {
    web.research_snapshot()["traffic"]
        .as_array()
        .map_or(0, Vec::len)
}

pub(crate) fn sent_query(web: &crate::web::Turn, before: usize) -> Option<String> {
    let snapshot = web.research_snapshot();
    snapshot["traffic"]
        .as_array()?
        .iter()
        .skip(before)
        .rev()
        .find_map(|row| {
            let query = row["query"].as_str()?;
            let label = activity_privacy::approved_public_query(query);
            (!label.is_empty()).then_some(label)
        })
}

pub(crate) fn publish(tx: &Tx, trail: &Trail) {
    let _ = tx.send(Event::Activity(Update::Trail(trail.clone())));
}

pub(crate) struct Recorder<'a> {
    trail: Trail,
    tx: &'a Tx,
    cancel: &'a AtomicBool,
    enabled: bool,
    clock: std::time::Instant,
}

impl<'a> Recorder<'a> {
    pub(crate) fn new(tx: &'a Tx, cancel: &'a AtomicBool, enabled: bool) -> Self {
        let mut trail = Trail::default();
        if enabled {
            trail.started_ms = Some(wall_ms());
        }
        Self {
            trail,
            tx,
            cancel,
            enabled,
            clock: std::time::Instant::now(),
        }
    }
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn start(&mut self, kind: Kind) -> u64 {
        if !self.enabled {
            return 0;
        }
        let id = self.trail.start(kind, String::new(), None);
        self.publish();
        id
    }

    pub(crate) fn tool(&mut self, tool: &str, args: &Value) -> u64 {
        if !self.enabled {
            return 0;
        }
        let id = self.trail.start_tool(tool, args);
        self.publish();
        id
    }

    pub(crate) fn label(&mut self, id: u64, target: String) {
        self.trail.label(id, target);
    }

    pub(crate) fn finish(&mut self, id: u64, ok: bool, detail: Option<String>) {
        if !self.enabled {
            return;
        }
        let status = if self.cancel.load(Ordering::Acquire) {
            Status::Interrupted
        } else if ok {
            Status::Completed
        } else {
            Status::Error
        };
        self.trail.finish(id, status, detail);
        self.publish();
    }

    fn publish(&self) {
        publish(self.tx, &self.trail);
    }
}

impl Drop for Recorder<'_> {
    fn drop(&mut self) {
        if self.enabled {
            self.trail.close();
            self.trail.active_ms =
                Some(self.clock.elapsed().as_millis().min(u64::MAX as u128) as u64);
            self.publish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_update_in_place_after_error_and_history_compaction() {
        let mut trail = Trail::default();
        let first = trail.start(
            Kind::Read,
            "src/example.rs".into(),
            Some("src/example.rs".into()),
        );
        assert_eq!(trail.entries[0].status, Status::Running);
        trail.finish(first, Status::Error, Some("A leitura falhou.".into()));
        trail.finish(first, Status::Completed, None);
        assert_eq!(trail.entries.len(), 1);
        assert_eq!(trail.entries[0].status, Status::Error);
        for _ in 0..MAX_ENTRIES + 10 {
            let id = trail.start(Kind::Plan, String::new(), None);
            trail.finish(id, Status::Completed, None);
        }
        assert_eq!(trail.entries.len(), MAX_ENTRIES);
        assert_eq!(trail.omitted, 11);
        assert_eq!(trail.entries[0].id, first);
        let last = trail.start(Kind::Edit, String::new(), None);
        trail.close();
        assert_eq!(trail.entries.last().unwrap().status, Status::Interrupted);
        assert_eq!(trail.entries.last().unwrap().duration_ms, None);
        let mut restored: Trail =
            serde_json::from_value(serde_json::to_value(&trail).unwrap()).unwrap();
        restored.normalize();
        assert!(restored.start(Kind::Verify, String::new(), None) > last);
    }
}
