//! Host-only criterion ledger. A successful project check is a prerequisite, never
//! proof of a particular behavior. Bind a narrow, literal user predicate to an
//! artifact already registered by this task and independently re-read its bytes.
//! No paths from model output are opened, and no new tool or permission is added.
use super::{Outcome, Receipt, SourceStamp};
use crate::{activity_privacy, executor::{AnchoredRoot, open_dir, open_regular}, task::Artifact};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read, path::Path, sync::atomic::{AtomicBool, Ordering}};

const MAX_OBSERVATION: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status { Confirmado, Parcial, Falhou, NaoVerificado }

#[derive(Debug, Serialize)]
pub(crate) struct Row {
    criterio: usize,
    artefato: Option<String>,
    estado: Status,
    observacao: &'static str,
}

#[derive(Clone, Copy)]
enum Predicate<'a> { Present(&'a str), Exact(&'a str, &'a str) }

// Complete, intentionally small predicate grammar. Never match a substring of
// "must not", a compound behavior, or the designer's proposed criterion alone.
fn predicate(line: &str) -> Option<Predicate<'_>> {
    let line = line.strip_suffix('.').unwrap_or(line);
    for (prefix, suffix) in [("O arquivo `", "` existe"), ("The file `", "` exists")] {
        if let Some(path) = line.strip_prefix(prefix).and_then(|p| p.strip_suffix(suffix))
            && !path.contains('`') { return Some(Predicate::Present(path)); }
    }
    for (prefix, separator) in [
        ("O conteúdo exato de `", "` é `"), ("O conteudo exato de `", "` e `"),
        ("The exact contents of `", "` are `"),
    ] {
        if let Some((path, content)) = line.strip_prefix(prefix)
            .and_then(|s| s.strip_suffix('`')).and_then(|s| s.split_once(separator))
            && !path.contains('`') && !content.contains('`') && !content.chars().any(char::is_control)
        { return Some(Predicate::Exact(path, content)); }
    }
    None
}

// In a prose objective an incidental example is not an acceptance criterion.
// Require a dedicated, unquoted trailing acceptance block (or the exact entire
// objective). Unknown formats fall back to partial/unverified; never execute.
fn declared(objective: &str, criterion: &str) -> bool {
    if objective.lines().any(|l| {
        let l = l.trim_start();
        l.starts_with("```") || l.starts_with("~~~")
    }) { return false; }
    if objective.trim_matches(['\r', '\n']) == criterion { return true; }
    let mut declared = false;
    let mut found = false;
    for line in objective.trim_end_matches(['\r', '\n']).lines() {
        if matches!(line, "Critérios de aceitação:" | "Criterios de aceitacao:" | "Acceptance criteria:") {
            if declared { return false; }
            declared = true;
        } else if declared {
            // The complete trailing block must be a flat list of criteria. A
            // blank, new heading, example section, indentation or quote makes
            // attribution ambiguous, even if a candidate appeared earlier.
            let Some(entry) = line.strip_prefix("- ") else { return false; };
            if entry.is_empty() || entry.trim() != entry || entry.ends_with(':')
                || entry.starts_with(['>', '#', '-']) { return false; }
            found |= entry == criterion;
        }
    }
    declared && found
}

fn display_path(path: &str) -> Option<String> {
    let p = activity_privacy::relative_path(path)?;
    if p == "." || p.len() > 160 || p.split('/').any(gume_inspecao::index::ignored)
    { return None; }
    Some(p)
}

#[derive(Clone)]
struct Bytes { digest: [u8; 32], len: u64 }

fn stopped(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Acquire) || crate::task::time_elapsed()
}

fn read_registered(root: &AnchoredRoot, artifact: &Artifact, cancel: &AtomicBool) -> Option<Bytes> {
    if stopped(cancel) || artifact.bytes > MAX_OBSERVATION { return None; }
    let rel = display_path(&artifact.path)?;
    let mut at = root.scope().0.to_path_buf();
    let mut guards = Vec::new();
    let mut segments = rel.split('/').peekable();
    while let Some(part) = segments.next() {
        at.push(part);
        if segments.peek().is_some() { guards.push(open_dir(&at).ok()?); }
    }
    root.recheck().ok()?;
    let mut file = open_regular(&at, true).ok()?;
    let len = file.metadata().ok()?.len();
    if len != artifact.bytes || len > MAX_OBSERVATION { return None; }
    let mut hasher = Sha256::new();
    let mut read = 0u64;
    let mut buf = [0u8; 8192];
    loop {
        if stopped(cancel) { return None; }
        let n = file.read(&mut buf).ok()?;
        if n == 0 { break; }
        read += n as u64;
        if read > len { return None; }
        hasher.update(&buf[..n]);
    }
    let hash = hasher.finalize();
    if read != len || format!("{hash:x}") != artifact.sha256 { return None; }
    root.recheck().ok()?;
    Some(Bytes { digest: hash.into(), len })
}

fn candidate(name: &str, artifacts: &[Artifact]) -> Option<String> {
    let path = display_path(name)?;
    let mut matches = artifacts.iter().filter(|a| display_path(&a.path).as_deref() == Some(&path));
    matches.next()?;
    matches.next().is_none().then_some(path)
}

fn mentioned(text: &str, path: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric() && !"/._-\\".contains(c))
        .any(|token| token.trim_end_matches('.').replace('\\', "/") == path)
}

/// A pending observation cannot be rendered until the independent final stamp
/// and the *latest* real verification receipt have been checked.
pub(crate) struct Pending { rows: Vec<Row>, started: SourceStamp }

pub(crate) fn inspect(
    objective: &str, requirements: &[String], root: &Path,
    artifacts: &[Artifact], started: SourceStamp, cancel: &AtomicBool,
) -> Pending {
    let mut rows = Vec::new();
    let mut anchor = None;
    let mut cache = BTreeMap::<String, Option<Bytes>>::new();
    for (index, criterion) in requirements.iter().take(8).enumerate() {
        let mut row = Row { criterio: index + 1, artefato: None,
            estado: Status::NaoVerificado, observacao: "sem observacao independente correspondente" };
        // Only the exact original user clause may define an exact predicate.
        let trusted = declared(objective, criterion);
        let pred = trusted.then(|| predicate(criterion)).flatten();
        let path = match pred {
            Some(Predicate::Present(p) | Predicate::Exact(p, _)) => candidate(p, artifacts),
            None => {
                let mut matched = artifacts.iter().filter_map(|a| display_path(&a.path))
                    .filter(|p| mentioned(criterion, p) && mentioned(objective, p));
                let first = matched.next();
                if matched.next().is_some() { None } else { first }
            }
        };
        if let Some(path) = path {
            row.artefato = Some(path.clone());
            let bytes = cache.entry(path.clone()).or_insert_with(|| {
                if stopped(cancel) { return None; }
                let pinned = anchor.get_or_insert_with(|| AnchoredRoot::open(root).ok()).as_ref()?;
                let artifact = artifacts.iter().find(|a| display_path(&a.path).as_ref() == Some(&path))?;
                read_registered(pinned, artifact, cancel)
            });
            if let Some(bytes) = bytes {
                (row.estado, row.observacao) = match pred {
                    Some(Predicate::Present(_)) => (Status::Confirmado, "arquivo regular relido; tamanho e SHA-256 conferidos"),
                    Some(Predicate::Exact(_, goal)) if bytes.len == goal.len() as u64 &&
                        bytes.digest == <[u8; 32]>::from(Sha256::digest(goal.as_bytes())) =>
                        (Status::Confirmado, "conteudo UTF-8 integral confere com o valor literal solicitado"),
                    Some(Predicate::Exact(_, _)) => (Status::Falhou, "conteudo integral diverge do valor literal solicitado"),
                    None => (Status::Parcial, "arquivo registrado relido; comportamento solicitado nao foi observado"),
                };
            }
        }
        rows.push(row);
    }
    Pending { rows, started }
}

impl Pending {
    pub(crate) fn seal(mut self, now: Option<SourceStamp>, latest: Option<&Receipt>, cancel: &AtomicBool) -> Vec<Row> {
        let current = now == Some(self.started) && !stopped(cancel)
            && latest.is_some_and(|r| matches!(r.assess(now), Outcome::Passed { tests: Some(n) } if n > 0));
        if !current {
            for row in &mut self.rows {
                row.estado = Status::NaoVerificado;
                row.observacao = "observacao invalidada: cancelamento, escopo mudou ou ultima verificacao sem sucesso";
            }
        }
        self.rows
    }
}

impl Row {
    pub(crate) fn summarize(rows: &[Self]) -> String {
        rows.iter().map(|r| {
            let status = match r.estado {
                Status::Confirmado => "confirmado", Status::Parcial => "parcial",
                Status::Falhou => "falhou", Status::NaoVerificado => "nao verificado",
            };
            format!("C{} | {} | {} | {}", r.criterio, r.artefato.as_deref().unwrap_or("sem artefato associado"), status, r.observacao)
        }).collect::<Vec<_>>().join("\n")
    }

    pub(crate) fn has_failure(rows: &[Self]) -> bool {
        rows.iter().any(|r| r.estado == Status::Falhou)
    }
}

// Pure/text verdicts cannot mint an observation. These tests read only files
// packaged with the fixture; never run a process or open the network.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::{CommandReport, CommandStatus};
    use crate::project_evidence::Check;
    const DATA: &[u8] = include_bytes!("../tests/b5/criterios-fixture/resultado.txt");
    const P: &str = "resultado.txt";
    fn stamp(n: u8) -> SourceStamp { SourceStamp::new([n; 32]) }
    fn success() -> Receipt {
        let check = Check::CargoTests;
        let r = CommandReport { id: 17, command: check.command().into(),
            status: CommandStatus::Exited, exit_code: Some(0), duration_ms: 1,
            stdout: "running 1 test\ntest completely_unrelated ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s".into(),
            stderr: String::new(), truncated: false, diagnostic: None };
        check.record(Some(stamp(1)), Some(stamp(1)), &r)
    }
    fn artifact() -> Artifact { Artifact { path: P.into(), bytes: DATA.len() as u64, sha256: format!("{:x}", Sha256::digest(DATA)) } }
    fn frame(goal: &str, reqs: &[&str], a: Artifact) -> Pending {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/b5/criterios-fixture");
        let list: Vec<_> = reqs.iter().map(|s| (*s).to_owned()).collect();
        inspect(goal, &list, &root, &[a], stamp(1), &AtomicBool::new(false))
    }
    #[test]
    fn critic_real_bytes_bind_presence_and_value_but_not_behavior() {
        let reqs = ["O arquivo `resultado.txt` existe.", "The exact contents of `resultado.txt` are `42`.",
            "O conteúdo exato de `resultado.txt` é `24`.", "Execute o fluxo de resultado.txt no navegador.", "A compra funciona."];
        let r = frame(&format!("Critérios de aceitação:\n- {}", reqs.join("\n- ")), &reqs, artifact()).seal(Some(stamp(1)), Some(&success()), &AtomicBool::new(false));
        assert_eq!(r.iter().map(|r| r.estado).collect::<Vec<_>>(),
            [Status::Confirmado, Status::Confirmado, Status::Falhou, Status::Parcial, Status::NaoVerificado]);
        assert!(Row::has_failure(&r));
        assert!(Row::summarize(&r).contains("C5 | sem artefato associado | nao verificado"));
    }
    #[test]
    fn critic_no_model_approval_or_test_name_can_define_the_goal() {
        let reqs = ["O arquivo `resultado.txt` existe.", "O arquivo `completely_unrelated` existe."];
        let rows = frame("Investigue resultado.txt sem alterar nada.", &reqs, artifact())
            .seal(Some(stamp(1)), Some(&success()), &AtomicBool::new(false));
        assert!(!rows.iter().any(|r| r.estado == Status::Confirmado));
        assert_eq!(rows[1].estado, Status::NaoVerificado);
        for s in ["O arquivo `a.py` existe e está funcionando.", "The file `x.txt` does not exist.",
            "The exact contents of `x` are `42` and `42`."] { assert!(predicate(s).is_none()); }
    }
    #[test]
    fn critic_prose_or_quoted_example_is_not_a_user_acceptance_clause() {
        let goal = "O arquivo `resultado.txt` existe.";
        for objective in [
            format!("Apenas explique este exemplo:\n{goal}"),
            format!("Critérios de aceitação:\n> {goal}"),
            format!("Apenas explique:\n```text\nCritérios de aceitação:\n{goal}\n```"),
            format!("Critérios de aceitação:\n    {goal}"),
            format!("Acceptance criteria:\n- tarefa\n\nExample:\n{goal}"),
            format!("Acceptance criteria:\n- {goal}\n\nExample:\n- outra coisa"),
            format!("Acceptance criteria:\n- Exemplo:\n- {goal}"),
            format!("Acceptance criteria:\n- primeira\nAcceptance criteria:\n- {goal}"),
        ] {
            assert!(!declared(&objective, goal));
        }
        assert!(declared(goal, goal));
        assert!(declared(&format!("Acceptance criteria:\n- {goal}"), goal));
    }
    #[test]
    fn critic_invalidation_cancel_failure_change_and_artifact_drift() {
        let s = "O arquivo `resultado.txt` existe.";
        let ok = success();
        let mut later_failed = ok.clone();
        later_failed.outcome = Outcome::Failed;
        for (now, last, cancel) in [(Some(stamp(2)), Some(&ok), false), (None, Some(&ok), false),
            (Some(stamp(1)), Some(&ok), true), (Some(stamp(1)), Some(&later_failed), false),
            (Some(stamp(1)), None, false)] {
            assert_eq!(frame(s, &[s], artifact()).seal(now,last,&AtomicBool::new(cancel))[0].estado, Status::NaoVerificado);
        }
        let mut altered = artifact(); altered.sha256 = "a".repeat(64);
        assert_eq!(frame(s,&[s],altered).seal(Some(stamp(1)),Some(&ok),&AtomicBool::new(false))[0].estado,Status::NaoVerificado);
    }
    #[test]
    fn critic_scope_is_narrow_and_ambiguous_files_are_not_guessed() {
        for p in ["../bad.py","target/binary.rs",".git/config","C:\\outside.rs", ".env", "private/secrets.py","node_modules/a.js", "backups/old.txt", "logs/event.txt", "v.min.js", "cache/index.js"] {
            assert!(display_path(p).is_none(), "{p}");
        }
        let mut at = artifact(); let another = Artifact{path:"out.rs".into(),bytes:4,sha256:"a".repeat(64)};
        let rows=inspect("Verificar resultado.txt e out.rs.", &["Verificar resultado.txt e out.rs.".into()],
            Path::new("."), &[at.clone(),another],stamp(1), &AtomicBool::new(false))
            .seal(Some(stamp(1)),Some(&success()),&AtomicBool::new(false));
        assert_eq!(rows[0].estado,Status::NaoVerificado); assert!(rows[0].artefato.is_none());
        at.path = "../resultado.txt".into(); assert!(candidate("../resultado.txt",&[at]).is_none());
    }
}
