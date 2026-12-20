use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const VERSION: u32 = 1;
const MAX_STATE_BYTES: usize = 512 * 1024;
const MAX_OPERATIONS: usize = 512;
const MAX_FACTS: usize = 96;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Understanding,
    Planned,
    Researching,
    Consolidating,
    Synthesizing,
    Executing,
    Verifying,
    Completed,
    AwaitingInput,
    Paused,
    Interrupted,
    Failed,
}
impl Phase {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Understanding => "Entendendo",
            Self::Planned => "Planejado",
            Self::Researching => "Pesquisando",
            Self::Consolidating => "Consolidando fontes, sem novas consultas",
            Self::Synthesizing => "Preparando síntese, sem ferramentas",
            Self::Executing => "Executando",
            Self::Verifying => "Verificando",
            Self::Completed => "Concluído",
            Self::AwaitingInput => "Aguardando entrada",
            Self::Paused => "Pausado por orçamento ou falta de avanço",
            Self::Interrupted => "Interrompido",
            Self::Failed => "Falhou",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Budget {
    pub max_steps: u32,
    pub max_tokens: u64,
    pub max_seconds: u64,
    pub max_searches: u32,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            max_steps: 48,
            max_tokens: 65_536,
            max_seconds: 1_200,
            max_searches: 12,
        }
    }
}
impl Budget {
    fn valid(self) -> bool {
        (1..=192).contains(&self.max_steps)
            && (128..=262_144).contains(&self.max_tokens)
            && (1..=3_600).contains(&self.max_seconds)
            && self.max_searches <= 24
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResearchBalance {
    pub searches_remaining: usize,
    pub reads_remaining: usize,
    pub content_tokens_remaining: usize,
    pub max_searches: usize,
    pub max_reads: usize,
    pub max_content_tokens: usize,
    pub searches_used: usize,
    pub reads_used: usize,
    pub content_tokens_used: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ResearchStage {
    #[default]
    None,
    Discovery,
    Consolidation,
    Synthesis,
    Finished,
}

/// Conservative charge if a process stopped before an observed snapshot.
/// No authorization is serialized.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResearchDebit {
    pub search: bool,
    pub read: bool,
    pub content_bytes: usize,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Usage {
    pub steps: u32,
    pub tokens: u64,
    pub elapsed_ms: u64,
    pub searches: u32,
    pub continuations: u32,
    pub rejected_batches: u32,
    pub tool_errors: u32,
    #[serde(default)]
    pub estimated_tokens: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Contract {
    pub assumptions: Vec<String>,
    pub deliverables: Vec<String>,
    pub constraints: Vec<String>,
    pub acceptance: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Artifact {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Verification {
    pub passed: bool,
    pub checks: Vec<String>,
    pub limitations: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Disposition {
    Pending,
    Applied,
    Error,
    Uncertain,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    digest: String,
    tool: String,
    disposition: Disposition,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fact {
    step: u32,
    tool: String,
    status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftProgress {
    path: String,
    bytes: u64,
    sha256: String,
    remaining_bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Task {
    pub version: u32,
    pub id: String,
    pub conversation: String,
    pub project: PathBuf,
    pub objective: String,
    pub workspace: Option<String>,
    pub contract: Contract,
    pub phase: Phase,
    pub next_step: String,
    pub activity: String,
    #[serde(
        default,
        serialize_with = "crate::activity_privacy::serialize_trail",
        deserialize_with = "crate::activity_privacy::deserialize_trail"
    )]
    pub trail: crate::activity::Trail,
    pub budget: Budget,
    pub usage: Usage,
    pub artifacts: Vec<Artifact>,
    pub verification: Option<Verification>,
    pub evidence: Vec<Value>,
    #[serde(default)]
    pub research_record: Option<Value>,
    #[serde(default)]
    pub research_pending: bool,
    #[serde(default)]
    pub research_stage: ResearchStage,
    #[serde(default)]
    pub research_balance: Option<ResearchBalance>,
    #[serde(default)]
    pub research_debit: Option<ResearchDebit>,
    #[serde(default)]
    pub research_generation_debit: u64,
    #[serde(default)]
    pub research_repairs: u32,
    #[serde(default)]
    pub research_synthesis_citations: Vec<String>,
    pub updated_ms: u64,
    facts: Vec<Fact>,
    #[serde(default)]
    drafts: Vec<DraftProgress>,
    operations: Vec<Operation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Complete(String),
    Paused(String),
    Awaiting(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Intent {
    Answer,
    Implement,
    Research,
}

fn valid_id(id: &str) -> bool {
    (1..=96).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn short(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}

pub(crate) fn bounded_text(text: &str, max: usize) -> String {
    let text = text.trim();
    text[..text.floor_char_boundary(text.len().min(max))]
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

fn hex_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn relative(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && !s.contains([':', '\r', '\n', '\0'])
        && !s.starts_with(['/', '\\'])
        && Path::new(s)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn strings(values: &[String], max_count: usize, max_bytes: usize) -> bool {
    values.len() <= max_count && values.iter().all(|v| short(v, max_bytes))
}

pub(crate) fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

pub(crate) fn path_key(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}

pub(crate) fn intent(objective: &str) -> Intent {
    let text = objective.trim().to_lowercase();
    let words = text
        .split(|c: char| !c.is_alphanumeric())
        .collect::<Vec<_>>();
    if words.iter().any(|w| {
        matches!(
            *w,
            "crie"
                | "criando"
                | "criar"
                | "implemente"
                | "implementar"
                | "corrija"
                | "corrigir"
                | "altere"
                | "alterar"
                | "edite"
                | "editar"
                | "gere"
                | "gerar"
                | "monte"
                | "montar"
                | "construa"
                | "construir"
                | "write"
                | "fix"
                | "build"
                | "create"
                | "implement"
        )
    }) {
        return Intent::Implement;
    }
    if words.iter().any(|w| {
        matches!(
            *w,
            "pesquise"
                | "pesquisar"
                | "investigue"
                | "investigar"
                | "referências"
                | "referencias"
                | "inspiração"
                | "evidências"
                | "atualidade"
                | "research"
                | "references"
        )
    }) {
        return Intent::Research;
    }
    Intent::Answer
}

pub(crate) fn is_creative_research(objective: &str) -> bool {
    if intent(objective) == Intent::Implement {
        return true;
    }
    let lower = objective.to_lowercase();
    let terms = lower
        .split(|c: char| !c.is_alphanumeric())
        .collect::<Vec<_>>();
    let design = terms.iter().any(|word| {
        matches!(
            *word,
            "site"
                | "website"
                | "página"
                | "pagina"
                | "layout"
                | "design"
                | "identidade"
                | "interface"
        )
    });
    let create = terms.iter().any(|word| {
        matches!(
            *word,
            "proponha"
                | "propor"
                | "original"
                | "originalidade"
                | "sugira"
                | "inspire"
                | "inspiração"
                | "inspiracao"
        )
    });
    design && create
}

impl Task {
    pub(crate) fn new(
        id: String,
        conversation: String,
        project: PathBuf,
        objective: String,
        budget: Budget,
    ) -> Result<Self> {
        let objective = objective.replace("\r\n", "\n");
        let task = Self {
            version: VERSION,
            id,
            conversation,
            project: project.canonicalize()?,
            objective,
            workspace: None,
            contract: Contract::default(),
            phase: Phase::Understanding,
            next_step: "Definir o plano desta tarefa e agir pelas ferramentas aprovadas.".into(),
            activity: "Interpretando o pedido".into(),
            trail: crate::activity::Trail::default(),
            budget,
            usage: Usage::default(),
            artifacts: vec![],
            verification: None,
            evidence: vec![],
            research_record: None,
            research_pending: false,
            research_stage: ResearchStage::None,
            research_balance: None,
            research_debit: None,
            research_generation_debit: 0,
            research_repairs: 0,
            research_synthesis_citations: vec![],
            updated_ms: wall_ms(),
            facts: vec![],
            drafts: vec![],
            operations: vec![],
        };
        task.validate()?;
        Ok(task)
    }

    pub(crate) fn encode(&self) -> Result<Value> {
        self.validate()?;
        let data = serde_json::to_value(self)?;
        if serde_json::to_vec(&data)?.len() > MAX_STATE_BYTES {
            return Err("Registro de tarefa acima do limite.".into());
        }
        Ok(data)
    }

    pub(crate) fn decode(value: Value) -> Result<Self> {
        if serde_json::to_vec(&value)?.len() > MAX_STATE_BYTES {
            return Err("Registro de tarefa acima do limite.".into());
        }
        let task: Self = serde_json::from_value(value)?;
        task.validate()?;
        Ok(task)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.version != VERSION
            || !valid_id(&self.id)
            || !valid_id(&self.conversation)
            || !self.project.is_absolute()
            || !short(&self.objective, 24_000)
            || !self.budget.valid()
            || !short(&self.next_step, 1536)
            || !short(&self.activity, 512)
            || self.trail.entries.len() > crate::activity_privacy::MAX_ACTIONS
            || self.workspace.as_deref().is_some_and(|s| !relative(s))
            || !strings(&self.contract.assumptions, 12, 768)
            || !strings(&self.contract.deliverables, 24, 512)
            || !strings(&self.contract.constraints, 12, 768)
            || !strings(&self.contract.acceptance, 12, 768)
            || self.artifacts.len() > 64
            || self
                .artifacts
                .iter()
                .any(|a| !relative(&a.path) || !hex_sha256(&a.sha256))
            || self
                .verification
                .as_ref()
                .is_some_and(|v| !strings(&v.checks, 48, 768) || !strings(&v.limitations, 16, 768))
            || self.evidence.len() > 48
            || self.facts.len() > MAX_FACTS
            || self.drafts.len() > 16
            || self.drafts.iter().any(|d| {
                !relative(&d.path)
                    || !hex_sha256(&d.sha256)
                    || d.bytes > 131_072
                    || d.remaining_bytes.is_some_and(|n| n > 131_072)
            })
            || self.operations.len() > MAX_OPERATIONS
            || self
                .operations
                .iter()
                .any(|o| !hex_sha256(&o.digest) || !short(&o.tool, 128))
            || self.facts.iter().any(|f| {
                !short(&f.tool, 128)
                    || !short(&f.status, 384)
                    || f.detail.as_deref().is_some_and(|s| !short(s, 384))
            })
        {
            return Err("Registro de tarefa inválido ou fora de seu limite.".into());
        }
        Ok(())
    }

    pub(crate) fn has_finished_research(&self) -> bool {
        let Some(brief) = self
            .research_record
            .as_ref()
            .and_then(|record| record["current_turn"].get("brief"))
            .filter(|brief| brief.is_object())
        else {
            return false;
        };
        let Some(refs) = brief["reference"].as_array() else {
            return false;
        };
        let linked = refs.iter().any(|entry| {
            let Some(url) = entry["url"].as_str() else {
                return false;
            };
            let has_claim = |v: &Value| {
                v["claims"].as_array().is_some_and(|claims| {
                    claims.iter().any(|claim| {
                        claim["claim"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty())
                            && claim["quote"]
                                .as_str()
                                .is_some_and(|s| !s.trim().is_empty())
                    })
                })
            };
            has_claim(entry)
                && self
                    .evidence
                    .iter()
                    .any(|source| source["url"].as_str() == Some(url) && has_claim(source))
        });
        if !linked {
            return false;
        }
        if !is_creative_research(&self.objective) {
            return true;
        }
        let design = &brief["originality"];
        ["audience", "identity"]
            .iter()
            .all(|key| design[*key].as_str().is_some_and(|s| !s.trim().is_empty()))
            && ["principles", "differences"]
                .iter()
                .all(|key| design[*key].as_array().is_some_and(|rows| !rows.is_empty()))
    }

    pub(crate) fn begin_resume(&mut self) {
        for operation in &mut self.operations {
            if operation.disposition == Disposition::Pending {
                operation.disposition = Disposition::Uncertain;
            }
        }
    }

    pub(crate) fn prompt_state(&self) -> Result<String> {
        let recent = self.facts.iter().rev().take(8).collect::<Vec<_>>();
        let uncertain = self
            .operations
            .iter()
            .filter(|o| o.disposition == Disposition::Uncertain)
            .map(|o| o.tool.as_str())
            .take(16)
            .collect::<Vec<_>>();
        Ok(serde_json::to_string(&json!({
            "objetivo": self.objective,
            "fase": self.phase,
            "raiz_relativa": self.workspace,
            "contrato": self.contract,
            "proximo_passo": self.next_step,
            "artefatos": self.artifacts,
            "verificacao": self.verification,
            "uso_cumulativo": self.usage,
            "ultimos_fatos":recent,
            "rascunhos_ainda_nao_publicados":self.drafts,
            "acoes_incerta_apos_parada":uncertain,
        }))?)
    }

    pub(crate) fn set_plan(&mut self, args: &Value) -> Result<String> {
        let contract = Contract {
            assumptions: decode_strings(&args["assumptions"], 12, 768)?,
            deliverables: decode_strings(&args["deliverables"], 24, 512)?,
            constraints: decode_strings(&args["constraints"], 12, 768)?,
            acceptance: decode_strings(&args["acceptance"], 12, 768)?,
        };
        let next_step = args["next_step"]
            .as_str()
            .filter(|s| short(s, 1536))
            .ok_or("Próximo passo inválido.")?;
        self.contract = contract;
        self.next_step = next_step.trim().to_owned();
        self.phase = Phase::Planned;
        Ok(json!({"status":"ok","orientacao":"Use as ferramentas para produzir e verificar o resultado; o plano sozinho não conclui a tarefa."}).to_string())
    }

    pub(crate) fn artifact(&mut self, record: Artifact) -> Result<()> {
        let key = path_key(&record.path);
        if let Some(at) = self.artifacts.iter().position(|a| path_key(&a.path) == key) {
            self.artifacts[at] = record;
        } else if self.artifacts.len() == 64 {
            return Err("Limite de artefatos nesta tarefa.".into());
        } else {
            self.artifacts.push(record);
        }
        self.verification = None;
        Ok(())
    }

    pub(crate) fn observe_draft(&mut self, result: &Value) {
        let Some(qualified) = result["path"].as_str() else {
            return;
        };
        let path = if let Some(dir) = &self.workspace {
            let Some(relative) = qualified
                .strip_prefix(dir)
                .and_then(|p| p.strip_prefix('/'))
            else {
                return;
            };
            relative
        } else {
            qualified
        };
        if !relative(path) {
            return;
        }
        let key = path_key(path);
        if result["status"] == "published" {
            self.drafts.retain(|d| path_key(&d.path) != key);
            return;
        }
        if result["status"] != "draft" {
            return;
        }
        let Some(bytes) = result["bytes"].as_u64().filter(|n| *n <= 131_072) else {
            return;
        };
        let Some(sha256) = result["sha256"].as_str().filter(|s| hex_sha256(s)) else {
            return;
        };
        let record = DraftProgress {
            path: path.to_owned(),
            bytes,
            sha256: sha256.to_owned(),
            remaining_bytes: result["remaining_bytes"].as_u64().filter(|n| *n <= 131_072),
        };
        if let Some(found) = self.drafts.iter_mut().find(|d| path_key(&d.path) == key) {
            *found = record;
        } else if self.drafts.len() < 16 {
            self.drafts.push(record);
        }
    }

    pub(crate) fn fact(&mut self, tool: &str, status: &str) {
        self.fact_detail(tool, status, None);
    }

    pub(crate) fn fact_detail(&mut self, tool: &str, status: &str, detail: Option<&str>) {
        if self.facts.len() == MAX_FACTS {
            self.facts.remove(0);
        }
        self.facts.push(Fact {
            step: self.usage.steps,
            tool: bounded_text(tool, 128),
            status: bounded_text(status, 384),
            detail: detail
                .map(|s| bounded_text(s, 384))
                .filter(|s| !s.is_empty()),
        });
    }

    pub(crate) fn blocked_operation(
        &self,
        digest: &str,
        repeat_reads: bool,
    ) -> Option<&'static str> {
        self.operations.iter().rev().find(|o| o.digest == digest).and_then(|o| {
            match o.disposition {
                Disposition::Uncertain | Disposition::Pending => Some("Já iniciada antes de interrupção e sem confirmação de resultado. Inspecione o estado real sem repetir a mutação."),
                Disposition::Applied if !repeat_reads => Some("A mesma operação já foi aplicada. Confira o resultado existente antes de decidir um novo passo."),
                Disposition::Error => Some("A mesma chamada falhou nesta tarefa. Após ler o diagnóstico, corrija os argumentos ou use outra estratégia."),
                Disposition::Applied => None,
            }
        })
    }

    pub(crate) fn pending_operation(&mut self, digest: String, name: &str) -> Result<()> {
        if self.operations.len() >= MAX_OPERATIONS {
            return Err(
                "Registro de operações cheio; execução interrompida sem reusar autorizações."
                    .into(),
            );
        }
        self.operations.push(Operation {
            digest,
            tool: name.to_owned(),
            disposition: Disposition::Pending,
        });
        Ok(())
    }

    pub(crate) fn resolve_operation(&mut self, digest: &str, success: bool) {
        if let Some(op) = self
            .operations
            .iter_mut()
            .rev()
            .find(|op| op.digest == digest)
        {
            op.disposition = if success {
                Disposition::Applied
            } else {
                Disposition::Error
            };
        }
    }
}

pub(crate) fn decode_strings(value: &Value, count: usize, max: usize) -> Result<Vec<String>> {
    let values = value.as_array().ok_or("Lista estruturada ausente.")?;
    if values.len() > count {
        return Err("Lista estruturada longa demais.".into());
    }
    values
        .iter()
        .map(|v| {
            let s = v
                .as_str()
                .filter(|v| short(v, max))
                .ok_or("Texto estruturado inválido ou longo demais.")?;
            Ok(s.trim().to_owned())
        })
        .collect()
}

pub(crate) fn call_digest(tool: &str, args: &Value) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(tool.as_bytes());
    hash.update([0]);
    hash.update(serde_json::to_vec(args)?);
    Ok(format!("{:x}", hash.finalize()))
}

/// A note-dependent brief can be retried after real ledger progress, but not
/// just because the model changed its call ID or the clock/budget changed.
pub(crate) fn research_finish_digest(call: &str, evidence: &[Value]) -> Result<String> {
    let mut notes = Vec::new();
    for source in evidence {
        let Some(url) = source["url"].as_str().filter(|url| !url.is_empty()) else {
            continue;
        };
        for note in source["claims"].as_array().into_iter().flatten() {
            let (Some(claim), Some(quote)) = (note["claim"].as_str(), note["quote"].as_str())
            else {
                continue;
            };
            if !claim.is_empty() && !quote.is_empty() {
                notes.push((
                    url,
                    note["question"].as_u64(),
                    claim,
                    quote,
                    note["conflict_key"].as_str(),
                    note["stance"].as_str(),
                ));
            }
        }
    }
    notes.sort_unstable();
    notes.dedup();
    call_digest("research_finish/ledger-v1", &json!([call, notes]))
}

#[derive(Debug)]
pub(crate) struct TimeLimit;
impl std::fmt::Display for TimeLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tempo autorizado da tarefa esgotado.")
    }
}
impl std::error::Error for TimeLimit {}

thread_local! {
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) struct TimeGuard(Option<Instant>);
impl TimeGuard {
    pub(crate) fn begin(duration: Duration) -> Self {
        let limit = Instant::now() + duration;
        Self(DEADLINE.replace(Some(limit)))
    }
}
impl Drop for TimeGuard {
    fn drop(&mut self) {
        DEADLINE.set(self.0);
    }
}

pub(crate) fn remaining_time() -> Option<Duration> {
    DEADLINE
        .get()
        .map(|limit| limit.saturating_duration_since(Instant::now()))
}
pub(crate) fn time_elapsed() -> bool {
    remaining_time().is_some_and(|remaining| remaining.is_zero())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durable_state_never_grants_replay_after_uncertain_effect() -> Result<()> {
        let root = std::env::temp_dir().canonicalize()?;
        let mut task = Task::new(
            "fixture-task".into(),
            "fixture-conv".into(),
            root,
            "Crie um site".into(),
            Budget::default(),
        )?;
        let digest = call_digest("write_finish", &json!({"path":"index.html","bytes":4}))?;
        task.pending_operation(digest.clone(), "write_finish")?;
        let mut opened = Task::decode(task.encode()?)?;
        opened.begin_resume();
        assert!(
            opened
                .blocked_operation(&digest, false)
                .unwrap()
                .contains("Inspecione")
        );
        assert!(opened.prompt_state()?.contains("write_finish"));
        assert!(!opened.prompt_state()?.contains("index.html"));
        assert_eq!(opened.usage.steps, 0);
        assert!(matches!(intent(&opened.objective), Intent::Implement));
        Ok(())
    }

    #[test]
    fn research_finish_error_remains_blocked_until_evidence_changes() -> Result<()> {
        let mut task = Task::new(
            "t-brief".into(),
            "c-brief".into(),
            std::env::current_dir()?,
            "Pesquise o cardápio".into(),
            Budget::default(),
        )?;
        let call = call_digest("research_finish", &json!({"identity":"Café Pingo"}))?;
        let before = research_finish_digest(&call, &[])?;
        task.pending_operation(before.clone(), "research_finish")?;
        task.resolve_operation(&before, false);
        let mut row = json!({
            "url":"https://example.org/cardapio",
            "fetched_at":11,
            "claims":[],
        });
        assert_eq!(research_finish_digest(&call, &[row.clone()])?, before);
        assert!(task.blocked_operation(&before, true).is_some());
        let note = json!({
            "claim":"Preços no início do cardápio.",
            "quote":"O cardápio apresenta os preços no início de cada seção.",
            "question":1,
        });
        row["claims"] = json!([note]);
        let after = research_finish_digest(&call, &[row.clone()])?;
        assert_ne!(after, before);
        assert!(task.blocked_operation(&after, true).is_none());
        task.pending_operation(after.clone(), "research_finish")?;
        task.resolve_operation(&after, false);
        row["fetched_at"] = json!(99);
        row["restored_from_saved_excerpt"] = json!(true);
        row["claims"] = json!([note, note]);
        let same = research_finish_digest(
            &call,
            &[
                json!({"url":"https://example.org/not-open","claims":[]}),
                row,
            ],
        )?;
        assert_eq!(same, after);
        assert!(task.blocked_operation(&same, true).is_some());
        Ok(())
    }

    #[test]
    fn durable_limits_and_intents() -> Result<()> {
        let root = std::env::temp_dir().canonicalize()?;
        assert!(
            Task::new(
                "../fixture".into(),
                "conv".into(),
                root.clone(),
                "Teste".into(),
                Budget::default()
            )
            .is_err()
        );
        assert!(
            Task::new(
                "task".into(),
                "conv".into(),
                root,
                "Teste".into(),
                Budget {
                    max_seconds: 3_601,
                    ..Budget::default()
                }
            )
            .is_err()
        );
        assert_eq!(
            intent("Pesquise referências atuais e proponha um site"),
            Intent::Research
        );
        assert!(is_creative_research(
            "Pesquise referências atuais e proponha um site original para uma pequena cafeteria"
        ));
        assert!(!is_creative_research(
            "Pesquise as versões atuais do Rust e do Slint"
        ));
        assert_eq!(intent("Qual é o objetivo deste exemplo?"), Intent::Answer);
        Ok(())
    }
}
