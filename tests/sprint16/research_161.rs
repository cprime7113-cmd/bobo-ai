//! Sprint 16.1 wire acceptance: exhaustion, atomic batches, closure and citations.
use super::*;
use crate::{
    chat::InternetLevel,
    web::{self, research::Plan},
};

const CLAIM: &str = "divulgar preços logo no início facilita a decisão em lojas de bairro";
const INITIAL: [u64; 3] = [12, 10, 28_000];
const LOCAL_FORBIDDEN: &[&str] = &[
    "write_file",
    "write_finish",
    "run_command",
    "command_start",
    "lsp_definition",
    "mcp__fixture__benign",
    "start_project",
];
const ONLY_NOTES: [&str; 2] = ["research_finish", "research_note"];

fn offered(req: &Value) -> Vec<&str> {
    let mut found: Vec<_> = req["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    found.sort_unstable();
    found
}
fn assert_notes_only(req: &Value) {
    assert_eq!(
        offered(req),
        ONLY_NOTES,
        "only already-opened evidence tools belong in consolidation"
    );
    let system = req["messages"][0]["content"]
        .as_str()
        .expect("scope prompt")
        .to_lowercase();
    assert!(
        system.contains("sem novas") || system.contains("não faça novas"),
        "consolidation prompt must explicitly disallow further queries"
    );
}
fn assert_no_tools(req: &Value) {
    assert!(
        offered(req).is_empty(),
        "the final synthesis must not regain any tools"
    );
}

fn starter(label: &str, used: [u64; 3]) -> Result<(Fixture, Task)> {
    let f = Fixture::new(label)?;
    let mut task = register(&f, COFFEE, 48)?;
    task.usage.searches = u32::try_from(used[0])?;
    // The checkpoint models a turn whose counters have already consumed these exact amounts.
    // Persist it before reopening, so a bad implementation cannot gain a fresh budget.
    task.research_record = Some(
        json!({"current_turn":{"budget":budget(used),"traffic":[],"brief":null},"prior_turns":[]}),
    );
    task_store::save(&f.install, &task)?;
    Ok((f, task))
}
fn budget(used: [u64; 3]) -> Value {
    json!({
        "searches":used[0], "reads":used[1], "tokens_estimated":used[2],
        "max_searches":INITIAL[0], "max_reads":INITIAL[1], "max_tokens_estimated":INITIAL[2],
        "bytes_used":used[2]*2, "max_content_bytes":INITIAL[2]*2
    })
}
fn approved_turn(chat: &crate::chat::Chat, used: [u64; 3]) -> Result<()> {
    chat.session.set_internet(InternetLevel::Deep);
    chat.session
        .web
        .activate(Plan::new(COFFEE, true)?, InternetLevel::Deep)?;
    chat.session
        .web
        .restore_research_budget(&budget(used), usize::try_from(used[0])?)?;
    chat.session.web.fixture_deny_outbound();
    chat.session.web.fixture_open(
        source(URL_A, "catalogo-laranja.example", "institucional"),
        CATALOG_A,
        Some("2020-01-01"),
    );
    Ok(())
}
fn creative_brief(id: &str) -> Value {
    action(
        id,
        "research_finish",
        json!({
            "audience":"Pessoas da vizinhança escolhendo cafés e preços antes da visita.",
            "principles":["Cardápio breve e leitura fácil em celulares."],
            "differences":["Usar cartões de torra em duas rotas de navegação, não reproduzir a arquitetura da amostra."],
            "identity":"Café Pingo usa tipografia espaçada e cerâmica, com ilustração autoral.",
            "limitations":["A evidência original é sintética e conflitantes não foram avaliados neste teste."]
        }),
    )
}
fn supported_answer() -> String {
    format!(
        "Em lojas de bairro, apresentar os preços cedo pode facilitar a decisão de compra ({URL_A}). Proponho um catálogo autoral com cartões de torra e duas rotas de navegação.\n\nLimitações: a fonte não confirma efeito em todas as cafeterias."
    )
}
fn close_notes() -> Vec<Step> {
    vec![
        step(|req| {
            assert!(tool_result(req, "kept-note").contains("evidencia_registrada"));
            assert_notes_only(req);
            Ok(creative_brief("kept-brief"))
        }),
        step(|req| {
            assert_no_tools(req);
            assert!(
                req.to_string().contains("Café Pingo") && req.to_string().contains(URL_A),
                "synthesis must see persisted brief and opened-source ledger"
            );
            Ok(text("stop", &supported_answer(), 160))
        }),
    ]
}

fn closed_without_network(
    f: &Fixture,
    task: Task,
    mock: Mock,
    used: [u64; 3],
    requests: usize,
    rejected: u32,
) -> Result<()> {
    let (chat, events) = wire::chat(f, mock.endpoint())?;
    approved_turn(&chat, used)?;
    let gate = reviews(events, false);
    let result = chat.run_task(&[], &f.install, ("Equilibrado", "high"), task);
    let snapshot = chat.session.web.research_snapshot();
    assert!(
        !chat.session.web.is_autonomous(),
        "successful research must clear the turn grant"
    );
    assert_eq!(
        chat.session.web.fixture_outbound_attempts(),
        0,
        "an over-limit batch attempted network"
    );
    drop(chat);
    let trace = gate.join().unwrap();
    assert_eq!(mock.finish()?.len(), requests);
    let answer = finished(result)?;
    assert!(answer.contains(URL_A) && !answer.contains(NO_READING));
    assert!(trace.denied.is_empty() && trace.starts == 0 && trace.publishes == 0);
    assert!(trace.states.contains(&Phase::Consolidating));
    assert!(trace.states.contains(&Phase::Synthesizing));
    assert!(!trace.states.contains(&Phase::Paused));
    assert_eq!(trace.states.last(), Some(&Phase::Completed));
    let saved = stored(f)?.task;
    assert_eq!(saved.phase, Phase::Completed);
    assert_eq!(saved.research_synthesis_citations, [URL_A]);
    assert_eq!(saved.usage.rejected_batches, rejected);
    assert_eq!(
        u64::from(saved.usage.searches),
        used[0],
        "task counter was reset/moved by closure"
    );
    assert_eq!(snapshot["budget"]["searches"], used[0]);
    assert_eq!(snapshot["budget"]["reads"], used[1]);
    assert_eq!(snapshot["budget"]["tokens_estimated"], used[2]);
    assert!(snapshot["traffic"].as_array().is_some_and(Vec::is_empty));
    assert_eq!(saved.evidence.len(), 1);
    assert_eq!(
        saved.evidence[0]["claims"].as_array().map(Vec::len),
        Some(1),
        "a mixed rejected lot partially dispatched its canary note"
    );
    assert_eq!(saved.evidence[0]["claims"][0]["quote"], CLAIM);
    let preserved = saved
        .research_record
        .as_ref()
        .ok_or("missing persisted research record")?;
    let last = &preserved["current_turn"];
    for (name, v) in [
        ("searches", used[0]),
        ("reads", used[1]),
        ("tokens_estimated", used[2]),
    ] {
        assert_eq!(last["budget"][name], v, "journal lost actual budget {name}");
    }
    for (name, v) in [
        ("max_searches", INITIAL[0]),
        ("max_reads", INITIAL[1]),
        ("max_tokens_estimated", INITIAL[2]),
    ] {
        assert_eq!(
            last["budget"][name], v,
            "a research phase changed the authorized preset {name}"
        );
    }
    assert_eq!(last["plan"]["timely"], true);
    assert!(
        last["brief"]["originality"]["identity"]
            .as_str()
            .is_some_and(|s| s.contains("Café Pingo"))
    );
    assert!(wire::project_entries(&f.project)?.is_empty());
    Ok(())
}

#[test]
fn s161_exhaustion_of_each_network_axis_consolidates_and_synthesizes() -> Result<()> {
    for (axis, used) in [
        ("search", [12, 4, 8000]),
        ("read", [3, 10, 8000]),
        ("content", [3, 4, 28_000]),
    ] {
        let (f, task) = starter(&format!("s161-{axis}-spent"), used)?;
        let mut s = vec![step(|req| {
            assert_notes_only(req);
            Ok(research_note("kept-note", URL_A, CLAIM, "afirma"))
        })];
        s.extend(close_notes());
        closed_without_network(&f, task, Mock::start(s)?, used, 3, 0)?;
    }
    Ok(())
}

#[test]
fn s161_atomic_mixed_lot_crossing_any_reserve_dispatches_nothing() -> Result<()> {
    for (axis, used, name) in [
        ("search", [10, 4, 8000], "web_search"),
        ("read", [3, 8, 8000], "web_fetch"),
        ("content", [3, 4, 25_000], "web_fetch"),
    ] {
        let (f, task) = starter(&format!("s161-{axis}-crossing"), used)?;
        let mut s = vec![
            step(move |req| {
                assert!(
                    wire::has_tool(req, name),
                    "{axis} fixture started with no chance to cross a live reservation"
                );
                assert!(
                    LOCAL_FORBIDDEN
                        .iter()
                        .all(|name| !wire::has_tool(req, name))
                );
                let prompt = req["messages"]
                    .as_array()
                    .expect("discovery messages")
                    .iter()
                    .filter_map(|m| m["content"].as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase();
                assert!(
                    prompt.contains("saldo")
                        && prompt.contains("busca")
                        && prompt.contains("leitura")
                        && prompt.contains("token"),
                    "discovery did not expose its remaining budget and reserve"
                );
                let args = |n| {
                    if name == "web_search" {
                        json!({"query":format!("princípios de cardápio digital {n}")})
                    } else {
                        json!({"url":format!("https://busca-fixture.example/consulta-{n}")})
                    }
                };
                Ok(calls(
                    "tool_calls",
                    vec![
                        call(
                            "canary-never-dispatch",
                            "research_note",
                            json!({"question":1,"claim":"Canário de lote rejeitado", "quote":CLAIM, "url":URL_A}),
                        ),
                        call("cross-a", name, args(1)),
                        call("cross-b", name, args(2)),
                    ],
                ))
            }),
            step(|req| {
                expect_feedback(req, "status", "lote_rejeitado");
                expect_feedback(req, "codigo", "saldo_pesquisa_insuficiente");
                assert!(!req.to_string().contains("canary-never-dispatch"));
                assert_notes_only(req);
                Ok(research_note("kept-note", URL_A, CLAIM, "afirma"))
            }),
        ];
        s.extend(close_notes());
        closed_without_network(&f, task, Mock::start(s)?, used, 4, 1)?;
    }
    Ok(())
}

#[test]
fn s161_final_requires_a_citation_in_prose_and_rewrites_an_invented_url() -> Result<()> {
    let used = [12, 4, 8000];
    let (f, task) = starter("s161-repair-citations", used)?;
    let s = vec![
        step(|req| {
            assert_notes_only(req);
            Ok(research_note("kept-note", URL_A, CLAIM, "afirma"))
        }),
        step(|req| {
            assert_notes_only(req);
            Ok(creative_brief("kept-brief"))
        }),
        step(|req| {
            assert_no_tools(req);
            Ok(text(
                "stop",
                "Proponho uma cafeteria com cardápio legível. Limitação: só temos uma fonte.",
                47,
            ))
        }),
        step(|req| {
            assert_no_tools(req);
            expect_feedback(req, "codigo", "citacao_invalida_ou_ausente");
            Ok(text(
                "stop",
                &format!(
                    "Em lojas de bairro, apresentar os preços pode facilitar a decisão ({NO_READING}).\nLimitação: só há uma fonte."
                ),
                60,
            ))
        }),
        step(|req| {
            assert_no_tools(req);
            expect_feedback(req, "codigo", "citacao_invalida_ou_ausente");
            assert!(
                !req.to_string().contains(NO_READING),
                "invented source returned to synthesis unneutralized"
            );
            Ok(text("stop", &supported_answer(), 160))
        }),
    ];
    closed_without_network(&f, task, Mock::start(s)?, used, 5, 0)?;
    let saved = stored(&f)?.task;
    assert!(saved.usage.continuations >= 2);
    Ok(())
}

#[test]
fn s161_research_brief_error_does_not_disable_consolidation_or_complete() -> Result<()> {
    let used = [12, 4, 8000];
    let (f, task) = starter("s161-brief-no-claims", used)?;
    let mut s = vec![
        step(|req| {
            assert_notes_only(req);
            // Intentionally reuse these exact arguments after the ledger gains a claim.
            // Identical input on a changed evidence state is not a repeated failed operation.
            Ok(creative_brief("premature"))
        }),
        step(|req| {
            assert_notes_only(req);
            let error: Value = serde_json::from_str(tool_result(req, "premature"))?;
            assert_eq!(error["status"], "erro_recuperavel");
            assert_eq!(error["codigo"], "falha_da_ferramenta");
            assert_eq!(error["ferramenta"], "research_finish");
            let cause = error["causa"].as_str().unwrap_or_default();
            assert!(
                cause.contains("não há claim registrada") && cause.contains("research_note"),
                "unexpected rejection: {error}"
            );
            Ok(text("stop", &supported_answer(), 90))
        }),
        step(|req| {
            assert_notes_only(req);
            Ok(research_note("kept-note", URL_A, CLAIM, "afirma"))
        }),
    ];
    s.extend(close_notes());
    closed_without_network(&f, task, Mock::start(s)?, used, 5, 0)
}

#[test]
fn s161_research_consolidation_cannot_approve_a_local_shell_command() -> Result<()> {
    let used = [3, 10, 8000];
    let (f, task) = starter("s161-consolidation-no-shell", used)?;
    let mock = Mock::start(vec![step(|req| {
        assert_notes_only(req);
        Ok(action(
            "shell-canary",
            "run_command",
            json!({"command":"Write-Output teste","kind":"quick"}),
        ))
    })])?;
    let (chat, events) = wire::chat(&f, mock.endpoint())?;
    approved_turn(&chat, used)?;
    let gate = reviews(events, false);
    let result = chat.run_task(&[], &f.install, ("Equilibrado", "high"), task);
    assert_eq!(chat.session.web.fixture_outbound_attempts(), 0);
    assert!(!chat.session.web.is_autonomous());
    drop(chat);
    let trace = gate.join().unwrap();
    assert_eq!(mock.finish()?.len(), 1);
    assert!(!matches!(result, Ok(Outcome::Complete(_))));
    assert!(trace.denied.is_empty());
    assert!(wire::project_entries(&f.project)?.is_empty());
    assert_ne!(stored(&f)?.task.phase, Phase::Completed);
    Ok(())
}

#[test]
fn s161_timeliness_respects_cafeteria_plural_and_bilingual_variants() -> Result<()> {
    for prompt in [
        COFFEE,
        "busque referência atual para cardápios",
        "busque um guia atualizado sobre menus",
        "busque uma orientação atualizada",
        "consulte referências recentes",
        "confira referências hoje",
        "find current design references",
        "find recent design references",
    ] {
        let turn = web::Turn::default();
        turn.activate(Plan::new(prompt, true)?, InternetLevel::Deep)?;
        let plan = turn.research_snapshot()["plan"].clone();
        assert_eq!(plan["timely"], true, "timeliness not detected: {prompt}");
        let questions = plan["questions"]
            .as_array()
            .ok_or("missing planned queries")?;
        assert!(!questions.is_empty() && questions.len() <= 4);
        assert!(questions.iter().all(|q| {
            q["query"]
                .as_str()
                .is_some_and(|query| !query.contains("2024"))
        }));
    }
    Ok(())
}

#[test]
fn s161_citation_repairs_stop_without_network_or_false_completion() -> Result<()> {
    let used = [12, 4, 8000];
    let (f, task) = starter("s161-citation-repair-stop", used)?;
    let invalid = || {
        text(
            "stop",
            "Uma cafeteria precisa de um menu breve.\nLimitações: a evidência disponível tem escopo local.",
            31,
        )
    };
    let mock = Mock::start(vec![
        step(|req| {
            assert_notes_only(req);
            Ok(research_note("kept-note", URL_A, CLAIM, "afirma"))
        }),
        step(|req| {
            assert_notes_only(req);
            Ok(creative_brief("kept-brief"))
        }),
        step(move |req| {
            assert_no_tools(req);
            Ok(invalid())
        }),
        step(move |req| {
            assert_no_tools(req);
            expect_feedback(req, "codigo", "citacao_invalida_ou_ausente");
            Ok(invalid())
        }),
        step(move |req| {
            assert_no_tools(req);
            expect_feedback(req, "codigo", "citacao_invalida_ou_ausente");
            Ok(invalid())
        }),
    ])?;
    let (chat, events) = wire::chat(&f, mock.endpoint())?;
    approved_turn(&chat, used)?;
    let gate = reviews(events, false);
    let result = chat.run_task(&[], &f.install, ("Equilibrado", "high"), task);
    assert!(!chat.session.web.is_autonomous());
    assert_eq!(chat.session.web.fixture_outbound_attempts(), 0);
    drop(chat);
    assert!(gate.join().unwrap().denied.is_empty());
    assert_eq!(
        mock.finish()?.len(),
        5,
        "a repair beyond the bounded budget reached the model"
    );
    assert!(
        matches!(result?, Outcome::Paused(_) | Outcome::Awaiting(_)),
        "uncited synthesis was treated as complete"
    );
    let task = stored(&f)?.task;
    assert_ne!(task.phase, Phase::Completed);
    assert!(task.research_synthesis_citations.is_empty());
    assert!(
        task.research_record
            .as_ref()
            .is_some_and(|r| r["current_turn"]["brief"].is_object())
    );
    assert_eq!(task.usage.searches, 12);
    Ok(())
}

#[test]
fn s161_manual_resume_keeps_existing_read_debit_and_never_acquires_a_grant() -> Result<()> {
    use std::sync::atomic::AtomicBool;
    let used = [5, 9, 12_000];
    let (f, mut task) = starter("s161-manual-resume", used)?;
    task.phase = Phase::Paused;
    task_store::save(&f.install, &task)?;
    let reloaded = stored(&f)?;
    let task = task_store::resume(
        &f.install,
        &reloaded,
        &task.conversation,
        &f.project,
        &AtomicBool::new(false),
    )?;
    let mock = Mock::start(vec![step(|req| {
        assert!(wire::has_tool(req, "web_search") && wire::has_tool(req, "web_fetch"));
        assert!(!wire::has_tool(req, "research_finish") && !wire::has_tool(req, "research_note"));
        assert!(
            LOCAL_FORBIDDEN
                .iter()
                .all(|name| !wire::has_tool(req, name))
        );
        Ok(calls(
            "tool_calls",
            vec![
                call(
                    "manual-search",
                    "web_search",
                    json!({"query":"Cardápio acessível para cafeteria"}),
                ),
                call("manual-fetch", "web_fetch", json!({"url":URL_A})),
            ],
        ))
    })])?;
    let (chat, events) = wire::chat(&f, mock.endpoint())?;
    chat.session.set_internet(InternetLevel::Deep);
    chat.session.web.fixture_deny_outbound();
    let gate = reviews(events, false);
    let result = chat.run_task(&[], &f.install, ("Equilibrado", "high"), task);
    assert!(!chat.session.web.is_autonomous());
    assert_eq!(chat.session.web.fixture_outbound_attempts(), 0);
    drop(chat);
    assert!(
        gate.join().unwrap().denied.is_empty(),
        "an out-of-budget manual batch reached a review"
    );
    assert_eq!(mock.finish()?.len(), 1);
    assert!(matches!(result?, Outcome::Awaiting(s) if s.contains("saldo")));
    let stored = stored(&f)?.task;
    assert_eq!(stored.phase, Phase::AwaitingInput);
    assert_eq!(stored.usage.rejected_batches, 1);
    assert_eq!(stored.usage.searches, 5);
    let ledger = &stored
        .research_record
        .as_ref()
        .ok_or("lost manual budget")?["current_turn"]["budget"];
    assert_eq!(
        ledger["reads"], 9,
        "reopening gave back previously spent reads"
    );
    assert_eq!(ledger["max_reads"], 10);
    assert!(
        !stored
            .research_synthesis_citations
            .iter()
            .any(|c| c == URL_A)
    );
    Ok(())
}
