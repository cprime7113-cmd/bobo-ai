//! Read-only projection of the v1 task journal. This module is a child of `task`.
//! No disk/network access and no deserialization or tool dispatch from a summary.
use super::{Disposition, Intent, Task, intent};
use serde_json::{Value, json};

/// Only the existing host-side artifact check may report a mismatch. An old
/// successful check is not a claim about the current contents of a workspace.
#[derive(Clone, Copy)]
pub(crate) enum Comparison {
    NotChecked,
    ArtifactChanged,
}

// A fixed vocabulary prevents free-form objectives, paths, tokens, validation
// output or remembered instructions from reaching this additional representation.
// Tags describe a request, never its fulfillment. Unknown terms remain unclassified.
fn topics<'a>(texts: impl Iterator<Item = &'a str>) -> Vec<&'static str> {
    let mut flags = [false; 8];
    for text in texts {
        for w in text.split(|c: char| !c.is_alphanumeric()) {
            let word = w.to_ascii_lowercase();
            let k = match word.as_str() {
                "rust" | "cargo" => 0,
                "python" | "pytest" => 1,
                "web" | "site" | "frontend" | "html" | "website" => 2,
                "test" | "tests" | "teste" | "testes" | "testar" | "validar" => 3,
                "local" | "localhost" | "localmente" => 4,
                "interface" | "ui" | "layout" => 5,
                "api" | "backend" => 6,
                "documentacao" | "documentação" | "documentation" | "docs" => 7,
                _ => continue,
            };
            flags[k] = true;
        }
    }
    ["rust","python","web","testes","local","interface","api","documentacao"]
        .into_iter().zip(flags).filter_map(|(s, yes)| yes.then_some(s)).collect()
}

const fn unresolved(disposition: Disposition) -> bool {
    matches!(disposition, Disposition::Pending | Disposition::Uncertain)
}

/// An unresolved external effect cannot be certified by a previous green test.
pub(crate) fn has_unresolved_effect(task: &Task) -> bool {
    task.operations.iter().any(|op| unresolved(op.disposition))
}

/// Call *before* inserting a fresh pending record for the current tool. A
/// different argument spelling or command alias is not proof of a different
/// external effect. This negative guard grants no rights to any read operation.
pub(crate) fn blocks_new_effect(task: &Task, can_affect: bool) -> bool {
    can_affect && has_unresolved_effect(task)
}

pub(crate) fn summary(task: &Task, comparison: Comparison) -> Value {
    let goal = match intent(&task.objective) {
        Intent::Implement => "implementacao",
        Intent::Research => "pesquisa",
        Intent::Answer => "resposta",
    };
    let count = |f: fn(&super::Operation) -> bool| task.operations.iter().filter(|o| f(o)).count();
    let verification = match &task.verification {
        None => "sem_registro",
        Some(v) if v.passed => "historico_positivo_nao_revalidado",
        Some(_) => "historico_negativo",
    };
    json!({
        "resumo_v": 1, "fase":task.phase,
        "objetivo":{"classe":goal,"temas":topics(std::iter::once(task.objective.as_str()))},
        "decisoes_registradas":{
            "temas_das_restricoes":topics(task.contract.constraints.iter().map(String::as_str)),
            "restricoes":task.contract.constraints.len(),"premissas":task.contract.assumptions.len(),
            "entregas_planejadas":task.contract.deliverables.len(),
            "efeitos_com_recibo":count(|o| o.disposition == Disposition::Applied)
        },
        "pendencias":{"efeitos_sem_resultado":count(|o| unresolved(o.disposition)),
                     "rascunhos":task.drafts.len(),"criterios_no_plano":task.contract.acceptance.len()},
        "verificacoes":{"registro":verification,
                        "checagens_no_registro":task.verification.as_ref().map_or(0, |v|v.checks.len()),
                        "limitacoes_no_registro":task.verification.as_ref().map_or(0, |v|v.limitations.len())},
        "alteracoes":{"artefatos_registrados":task.artifacts.len(),"comparacao_dos_artefatos":match comparison {
            Comparison::NotChecked => "nao_reverificado_neste_resumo",
            Comparison::ArtifactChanged => "divergencia_observada_na_retomada",
        }}
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::{Budget, Phase, Verification};

    fn record() -> Task {
        Task::new("fixture".into(),"conversa".into(),std::env::temp_dir(),
            "Crie uma API em Rust e teste localmente".into(),Budget::default()).unwrap()
    }

    #[test]
    fn continuity_filters_unbounded_free_text_and_preserves_typed_facts() {
        let mut t = record();
        t.objective = format!("Crie um site no projeto Y:\\dados\\cliente .env CANARIO {}", "x".repeat(20_000));
        t.workspace = Some("path-CANARIO".into());
        t.contract.constraints = vec!["CANARIO: testes locais; não enviar segredo".into()];
        t.verification = Some(Verification{passed:true,checks:vec!["CANARIO OK".into()],limitations:vec![]});
        t.fact_detail("read_file","ok",Some("CANARIO"));
        let old=t.encode().unwrap();
        let s=summary(&t,Comparison::NotChecked);
        let text=serde_json::to_string(&s).unwrap();
        assert!(text.len()<1024);
        for secret in ["CANARIO", "cliente", ".env", "Y:", "path-"] { assert!(!text.contains(secret)); }
        assert_eq!(s["objetivo"]["temas"],json!(["web"]));
        assert_eq!(s["verificacoes"]["registro"],"historico_positivo_nao_revalidado");
        assert_eq!(old,t.encode().unwrap()); // no migration or state write
    }

    #[test]
    fn continuity_restart_never_replays_an_uncertain_effect_with_new_arguments() {
        let mut t=record();
        t.pending_operation("a".repeat(64),"run_command").unwrap();
        assert!(blocks_new_effect(&t,true));
        let mut reopened=Task::decode(t.encode().unwrap()).unwrap();
        reopened.phase=Phase::Interrupted;
        reopened.begin_resume();
        // A different digest would not match the old exact-call check.
        assert!(reopened.blocked_operation(&"b".repeat(64), false).is_none());
        assert!(blocks_new_effect(&reopened,true));
        assert!(!blocks_new_effect(&reopened,false));
        assert_eq!(summary(&reopened,Comparison::NotChecked)["pendencias"]["efeitos_sem_resultado"],1);
    }

    #[test]
    fn settled_failure_blocks_replay_but_does_not_mask_other_pending_effects() {
        let mut t = record();
        let failed = "e".repeat(64);
        let pending = "b".repeat(64);
        t.pending_operation(failed.clone(), "edit_file").unwrap();
        t.resolve_operation(&failed, false);
        assert!(t.blocked_operation(&failed, false).is_some());
        assert!(!blocks_new_effect(&t, true));
        t.pending_operation(pending, "run_command").unwrap();
        t.resolve_operation(&failed, false);
        assert!(blocks_new_effect(&t, true));
        assert!(!blocks_new_effect(&t, false));
    }

    #[test]
    fn rejected_edit_survives_restart_without_unblocking_an_interrupted_edit() {
        let mut t = record();
        let rejected = "e".repeat(64);
        let corrected = "c".repeat(64);
        t.pending_operation(rejected.clone(), "edit_file").unwrap();
        t.resolve_operation(&rejected, false);
        let mut resumed = Task::decode(t.encode().unwrap()).unwrap();
        resumed.begin_resume();
        assert!(resumed.blocked_operation(&rejected, false).is_some());
        assert!(resumed.blocked_operation(&corrected, false).is_none());
        assert!(!blocks_new_effect(&resumed, true));
        resumed.pending_operation(corrected.clone(), "edit_file").unwrap();
        let mut interrupted = Task::decode(resumed.encode().unwrap()).unwrap();
        interrupted.begin_resume();
        assert!(interrupted.blocked_operation(&corrected, false).is_some());
        assert!(blocks_new_effect(&interrupted, true));
        assert!(!blocks_new_effect(&interrupted, false));
        assert_eq!(summary(&interrupted, Comparison::NotChecked)["pendencias"]["efeitos_sem_resultado"], 1);
    }

    #[test]
    fn continuity_finalization_distinguishes_unresolved_from_known_outcomes() {
        let mut t = record();
        assert!(!has_unresolved_effect(&t));
        let edit = "b".repeat(64);
        t.pending_operation(edit.clone(), "edit_file").unwrap();
        assert!(has_unresolved_effect(&t)); // before a terminal result
        t.begin_resume();
        assert!(has_unresolved_effect(&t)); // after reopening
        t.resolve_operation(&edit, false); // known pre-write rejection
        assert!(!has_unresolved_effect(&t));
        t.pending_operation("c".repeat(64), "run_command").unwrap();
        t.resolve_operation(&"c".repeat(64), true);
        assert!(!has_unresolved_effect(&t)); // a known effect is not an unknown one
    }

    #[test]
    fn continuity_legacy_state_is_not_a_new_receipt_or_permission() {
        let t=record();
        let mut v=t.encode().unwrap();
        let obj=v.as_object_mut().unwrap();
        for k in ["trail","drafts","project_supervision","research_record"] { obj.remove(k); }
        let legacy=Task::decode(v.clone()).unwrap();
        assert!(!blocks_new_effect(&legacy,true));
        let s=summary(&legacy,Comparison::NotChecked);
        assert_eq!(s["alteracoes"]["comparacao_dos_artefatos"],"nao_reverificado_neste_resumo");
        assert_eq!(s["verificacoes"]["registro"],"sem_registro");
        v["version"]=json!(42);
        assert!(Task::decode(v).is_err());
        assert!(Task::decode(s).is_err()); // summary is not resumable state
    }

    #[test]
    fn continuity_reports_only_observed_drift_and_typed_goal() {
        let t=record();
        assert_eq!(summary(&t,Comparison::NotChecked)["objetivo"]["temas"],json!(["rust","testes","local","api"]));
        assert_eq!(summary(&t,Comparison::ArtifactChanged)["alteracoes"]["comparacao_dos_artefatos"],"divergencia_observada_na_retomada");
    }
}
