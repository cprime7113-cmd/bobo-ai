//! Advisory only: static classification scoped to an explicit criterion and host-indexed artifact.
//! No filesystem, model, tool, receipt, path discovery, mutation, or retry is performed here.
use crate::{index::{Index, ignored}, parse::Symbol};
use serde_json::{Value, json};

const LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    Unbound, Ambiguous, Missing, PartialIndex, NoBaseline, Unchanged,
    MissingImplementation, EmptyBody, NeedsBehaviorCheck,
}

impl Issue {
    pub fn message(self) -> (&'static str, &'static str) {
        match self {
            Self::Unbound => ("sem_vinculo", "Identifique arquivo e símbolo do critério; um relato genérico não o verifica."),
            Self::Ambiguous => ("vinculo_ambiguo", "Separe os alvos do critério antes de atribuir uma observação."),
            Self::Missing => ("alvo_nao_indexado", "Confirme a identidade do alvo em leitura; ausência no índice não prova ausência no projeto."),
            Self::PartialIndex => ("inspecao_parcial", "A amostra não permite atribuir um alerta com segurança."),
            Self::NoBaseline => ("sem_comparacao", "Sem referência válida, não atribua mudança à tarefa."),
            Self::Unchanged => ("alvo_inalterado", "O símbolo não mudou; confira se já satisfaz o critério com um caso independente."),
            Self::MissingImplementation => ("marcador_de_implementacao", "Confira o marcador no símbolo e confronte o caso pedido com uma observação independente."),
            Self::EmptyBody => ("corpo_sem_implementacao", "Confira se o corpo vazio é intencional; valide o caso pedido antes de sugerir correção."),
            Self::NeedsBehaviorCheck => ("comportamento_nao_verificado", "Nenhum marcador decisivo nesta amostra. Verifique o comportamento pedido, não o nome do teste."),
        }
    }
}

fn valid_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= 160 && !path.contains([':', '\\'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|p| !p.is_empty() && !ignored(p))
}

fn valid_symbol(s: &str) -> bool {
    !s.is_empty() && s.len() <= 120 && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

fn unique<'a>(symbols: &'a [Symbol], name: &str) -> Result<Option<&'a Symbol>, Issue> {
    if symbols.len() > LIMIT { return Err(Issue::PartialIndex); }
    let mut matches = symbols.iter().filter(|s| s.name == name && !s.test);
    let first = matches.next();
    if matches.next().is_some() { Err(Issue::Ambiguous) } else { Ok(first) }
}

/// Explicitly bounded association. No implementation -> success shortcut. A parser finding inside
/// a nested declaration or another declaration on the same line is not assigned to this symbol.
pub fn diagnose(index: &Index, base: Option<&Index>, path: &str, name: &str) -> Issue {
    if !valid_path(path) || !valid_symbol(name) { return Issue::Unbound; }
    let Some(entry) = index.files.get(path) else { return Issue::Missing; };
    if entry.incomplete || entry.flags.len() > LIMIT || entry.symbols.len().saturating_mul(entry.flags.len()) > 32_768 { return Issue::PartialIndex; }
    let target = match unique(&entry.symbols, name) {
        Ok(Some(s)) => s, Ok(None) => return Issue::Missing, Err(i) => return i,
    };
    let Some(base) = base else { return Issue::NoBaseline; };
    if let Some(old) = base.files.get(path) {
        if old.incomplete { return Issue::PartialIndex; }
        match unique(&old.symbols, name) {
            Ok(Some(s)) if s.digest == target.digest => return Issue::Unchanged,
            Err(i) => return i, _ => (),
        }
    } else if base.excluded != 0 || base.skipped != 0 {
        // Missing from a bounded index is not evidence of creation.
        return Issue::NoBaseline;
    }
    if entry.flags.iter().any(|f| f.line == target.line && f.rule == "contrato_abstrato_revisar") {
        // A deliberately abstract interface may contain pass/NotImplementedError.
        // No import/type inference is attempted; never automatically suggest edits.
        return Issue::NeedsBehaviorCheck;
    }
    let mut empty = false;
    for f in entry.flags.iter().filter(|f| (target.line..=target.end).contains(&f.line)) {
        if !matches!(f.rule, "macro_pendente" | "implementacao_pendente" | "corpo_vazio_revisar") { continue; }
        if entry.symbols.iter().any(|other| !std::ptr::eq(other, target)
            && (other.line..=other.end).contains(&f.line)
            && !(other.line <= target.line && other.end >= target.end
                && (other.line < target.line || other.end > target.end))) {
            // Line-only provenance cannot distinguish co-located AST nodes.
            return Issue::PartialIndex;
        }
        if f.rule == "corpo_vazio_revisar" { empty = true; } else { return Issue::MissingImplementation; }
    }
    if empty { Issue::EmptyBody } else { Issue::NeedsBehaviorCheck }
}

// Only explicit Markdown code spans have standing as textual references. No fuzzy match,
// no extracting private source text into responses, and no model-authored receipts.
fn bound<'a>(requirement: &'a str, artifacts: &[&str]) -> Result<(&'a str, &'a str), Issue> {
    if requirement.len() > 450 || requirement.chars().any(char::is_control) || artifacts.len() > 32 {
        return Err(Issue::PartialIndex);
    }
    let parts: Vec<_> = requirement.split('`').collect();
    if parts.len() % 2 == 0 { return Err(Issue::Unbound); }
    let tokens: Vec<_> = parts.iter().skip(1).step_by(2).copied().collect();
    let mut pair = None;
    for &token in &tokens {
        if let Some((p, s)) = token.split_once('#') {
            if !valid_path(p) || !artifacts.contains(&p) || !valid_symbol(s) { return Err(Issue::Unbound); }
            if pair.replace((p,s)).is_some() { return Err(Issue::Ambiguous); }
        }
    }
    if let Some(pair) = pair {
        return if tokens.len() == 1 { Ok(pair) } else { Err(Issue::Ambiguous) };
    }
    if tokens.len() != 2 { return Err(if tokens.len() > 2 { Issue::Ambiguous } else { Issue::Unbound }); }
    let (a,b) = (tokens[0],tokens[1]);
    match (valid_path(a) && artifacts.contains(&a) && valid_symbol(b),
           valid_path(b) && artifacts.contains(&b) && valid_symbol(a)) {
        (true,false) => Ok((a,b)), (false,true) => Ok((b,a)),
        (true,true) => Err(Issue::Ambiguous), (false,false) => Err(Issue::Unbound),
    }
}

/// One advisory per bounded criterion (IDs are ordinal, not derived from the model's verdict).
/// Fixed vocabulary only; no source snippet, path, credentials, or user text is echoed.
pub fn explicit_diagnostics(current: &Index, baseline: Option<&Index>, requirements: &[String], paths: &[&str]) -> Vec<Value> {
    requirements.iter().take(8).enumerate().map(|(i, req)| {
        let issue = bound(req, paths).map(|(p,s)| diagnose(current,baseline,p,s)).unwrap_or_else(|e|e);
        let (code, hint) = issue.message();
        json!({"criterio":i+1,"observacao_estatica":code,"orientacao":hint,"prova_de_conclusao":false})
    }).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope { AnalysisOnly, WriteNotGranted, AlreadyAuthorizedEdit }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next { Stop, ObserveOnly, NoNewObservation, SuggestScopedCorrection }

/// Per-run guidance only. The caller still owns consent, deadlines, steps, tokens and Stop.
/// Two distinct observations at most; an A -> B -> A variation cannot reset history.
#[derive(Default)]
pub struct CorrectionWindow { seen: Vec<(u8,Issue)> }
impl CorrectionWindow {
    pub fn advise(&mut self, criterion: u8, issue: Issue, scope: Scope, stopped: bool,
        has_step_and_token_budget: bool) -> Next {
        if stopped || !has_step_and_token_budget { return Next::Stop; }
        if scope != Scope::AlreadyAuthorizedEdit || !matches!(issue, Issue::MissingImplementation | Issue::EmptyBody)
            || !(1..=8).contains(&criterion) { return Next::ObserveOnly; }
        if self.seen.contains(&(criterion,issue)) { return Next::NoNewObservation; }
        if self.seen.len() == 2 { return Next::Stop; }
        self.seen.push((criterion,issue));
        Next::SuggestScopedCorrection
    }
}
