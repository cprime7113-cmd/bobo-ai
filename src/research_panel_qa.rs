//! Action/model smoke for the research side panel. No window is shown, no page is fetched.
use crate::{App, InternetLevel, Result, State, auto_policy, center_box, history::WebSource, web};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, platform::WindowEvent};

const PROMPT: &str = "Qual é a versão estável atual do Rust?";
const USED: &str = "https://example.org/qa/releases/4.7.2";
const OPEN: &str = "https://example.net/qa/archive/4.4.1";
const UNOPENED: &str = "https://example.com/qa/pista-nao-aberta";
const PRIVATE: &str = "https://example.org/qa/a?token=QA_PANEL_PRIVADO_735";

fn require(ok: bool, note: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(note.to_owned().into())
    }
}

fn source(url: &str, title: &str) -> WebSource {
    WebSource {
        url: url.into(),
        title: title.into(),
        domain: url.split('/').nth(2).unwrap_or_default().into(),
        authority: "oficial".into(),
        from_cache: false,
        fetched_at: None,
    }
}

fn model(a: &App) -> Vec<(String, String, i32)> {
    a.get_research_steps()
        .iter()
        .map(|row| {
            (
                row.title.to_string(),
                row.detail.to_string(),
                row.source_index,
            )
        })
        .collect()
}

fn no_network_or_model(a: &App, state: &State) -> bool {
    !a.get_working()
        && !a.get_busy()
        && !a.get_task_research_active()
        && state.worker.is_none()
        && !state.session.web.is_autonomous()
}

fn propose_and_decline(a: &App, state: &mut State, reject_action: &str) -> Result<()> {
    state.change(a, None)?;
    state.action(a, "chat-mode")?;
    state.action(a, "internet-auto")?;
    a.set_online(true); // Like the preceding isolated Auto smoke. No inference is started.
    a.set_draft(PROMPT.into());
    state.action(a, "send")?;
    state.refresh_research_panel(a);
    require(
        a.get_research_review()
            && no_network_or_model(a, state)
            && state.session.internet_level() == InternetLevel::Off
            && model(a).is_empty()
            && state.session.web.panel_rows().is_empty(),
        "Prévia não pode gerar pesquisa observada ou chamar o modelo.",
    )?;
    state.action(a, reject_action)?;
    state.refresh_research_panel(a);
    require(
        !a.get_research_review()
            && no_network_or_model(a, state)
            && model(a).is_empty()
            && state.session.web.panel_rows().is_empty(),
        "Recusa/veto deixou operações fantasmas no painel.",
    )
}

fn authorized_fixture(a: &App, state: &mut State) -> Result<String> {
    state.change(a, None)?;
    state.action(a, "chat-mode")?;
    state.action(a, "internet-auto")?;
    let plan = auto_policy::suggest(PROMPT).ok_or("Fixture desconhecida na política Auto.")?;
    let query = plan
        .public_queries()
        .and_then(|q| q.first().cloned())
        .ok_or("Plano da fixture sem consulta pública.")?;
    let turn = web::Turn::new(state.root.clone());
    turn.activate(plan, InternetLevel::Fast)?;
    state.session.web = turn;
    a.set_research_panel_open(false);
    Ok(query)
}

fn closed_and_no_resolution(a: &App, state: &State, link: i32) -> bool {
    !a.get_research_panel_open() && state.research_link(link).is_none()
}

pub(crate) fn run(a: &App, state: &mut State) -> Result<Value> {
    // Called only after the existing CLI already verified the disposable QA root.
    require(
        !a.window().is_visible(),
        "O painel de QA nunca deve mostrar janela.",
    )?;
    propose_and_decline(a, state, "reject")?;
    propose_and_decline(a, state, "internet-off")?;

    let query = authorized_fixture(a, state)?;
    state.session.web.panel_sent(Some(&query), "Bing");
    state.session.web.panel_failed();
    state.session.web.panel_finished(None);
    state.action(a, "research-panel-toggle")?;
    let failed_only = model(a);
    for expected in ["Consulta enviada", "Falha", "Não verificado"] {
        require(
            failed_only.iter().any(|r| r.0 == expected),
            "Faltam consulta, falha ou não verificado.",
        )?;
    }
    require(
        failed_only.iter().all(|r| r.2 < 0)
            && !failed_only
                .iter()
                .any(|r| r.0 == "Página aberta" || r.0 == "Fonte citada"),
        "Uma busca que falhou não pode virar página lida ou link.",
    )?;

    state.action(a, "research-panel-close")?;
    let query = authorized_fixture(a, state)?;
    {
        let turn = &state.session.web;
        turn.panel_sent(Some(&query), "Bing");
        turn.panel_sent(
            Some(r"Rust C:\Users\QA_PANEL_PRIVADO_735\projeto.txt"),
            "Bing",
        );
        turn.panel_opened(&source(UNOPENED, "Pista de busca não aberta"));
        turn.panel_fixture_open(&source(PRIVATE, "QA_PANEL_PRIVADO_735"));
        turn.panel_fixture_open(&source(USED, "Referência pública A"));
        turn.panel_fixture_open(&source(OPEN, "Referência pública B, não citada"));
        turn.panel_finished(Some(&format!(
            "Comparação sintética. Fonte: {USED}. Marcador privado QA_PANEL_PRIVADO_735. Pista {UNOPENED}."
        )));
    }
    state.action(a, "research-panel-toggle")?;
    let observed = model(a);
    state.action(a, "research-panel-close")?;
    let all_text = observed
        .iter()
        .map(|(title, detail, _)| format!("{title}\n{detail}"))
        .collect::<Vec<_>>()
        .join("\n");
    require(
        all_text.contains(&query)
            && !all_text.contains("QA_PANEL_PRIVADO_735")
            && !all_text.contains("Pista de busca não aberta")
            && !all_text.contains("Comparação sintética."),
        "O painel exibiu pista, consulta sensível ou texto integral da resposta.",
    )?;
    require(
        observed.iter().filter(|r| r.0 == "Página aberta").count() == 2
            && observed.iter().filter(|r| r.0 == "Fonte citada").count() == 1,
        "Ler, citar e descartar pistas devem produzir categorias distintas.",
    )?;
    let cited_id = observed
        .iter()
        .find(|r| r.0 == "Fonte citada")
        .filter(|r| r.2 >= 0)
        .map(|r| r.2)
        .ok_or("A fonte citada verificada perdeu o índice de link.")?;
    require(
        closed_and_no_resolution(a, state, cited_id) && state.research_link(-1).is_none(),
        "Houve destino acionável no painel recolhido ou em linha sem fonte.",
    )?;

    // Inject only virtual Slint geometry. No native focus, keys, screenshot or show.
    a.window()
        .dispatch_event_with_result(WindowEvent::Resized {
            size: slint::LogicalSize::new(760., 575.),
        })?;
    let composer_before = center_box(a, 1)?[2];
    let lane_before = a.get_qa_research_lane_width();
    require(
        composer_before > 200. && lane_before > 200. && lane_before <= 760.,
        "A largura lógica estreita não foi aplicada à fixture de layout.",
    )?;
    state.action(a, "research-panel-toggle")?;
    let composer_after = center_box(a, 1)?[2];
    let lane_after = a.get_qa_research_lane_width();
    let pane = a.get_qa_research_pane_width();
    require(
        a.get_research_panel_open()
            && a.get_research_panel_compact()
            && (composer_before - composer_after).abs() < 1.1
            && (lane_before - lane_after).abs() < 1.1
            && pane > 0.
            && pane <= 760.,
        "A 760 px, painel não entrou no modo compacto ou comprimiu o editor.",
    )?;
    require(
        state.research_link(cited_id).as_deref() == Some(USED)
            && state.research_link(-1).is_none()
            && state.research_link(i32::MAX).is_none(),
        "Resolver não preservou a URL verificada exata ou aceitou índice inválido.",
    )?;
    let opened_urls = observed
        .iter()
        .filter(|r| r.0 == "Página aberta")
        .filter_map(|r| state.research_link(r.2))
        .collect::<Vec<_>>();
    require(
        opened_urls.len() == 2
            && opened_urls.iter().any(|x| x == USED)
            && opened_urls.iter().any(|x| x == OPEN)
            && !opened_urls.iter().any(|x| x == UNOPENED || x == PRIVATE),
        "Os links do painel não correspondem exatamente às páginas públicas lidas.",
    )?;

    state.action(a, "research-panel-close")?;
    require(
        closed_and_no_resolution(a, state, cited_id) && model(a).is_empty(),
        "O painel recolhido continuou observando ou resolvendo fonte.",
    )?;
    state.action(a, "research-panel-toggle")?;
    require(model(a) == observed, "Recolher apagou ou alterou a trilha.")?;
    state.action(a, "internet-off")?;
    require(
        state.research_link(cited_id).is_none(),
        "Veto Web Desligada ainda permitiu abrir fonte.",
    )?;
    state.action(a, "research-panel-close")?;
    state.change(a, None)?;
    state.refresh_research_panel(a);
    require(
        model(a).is_empty() && closed_and_no_resolution(a, state, cited_id),
        "Nova conversa conservou operações ou índice de uma conversa anterior.",
    )?;
    require(!a.window().is_visible(), "O smoke mostrou uma janela.")?;
    let memory = match memory_probe(a, state) {
        Ok(report) => report,
        Err(e) => json!({"status":"unavailable","reason":e.to_string(),"qwen_loaded":false}),
    };
    Ok(json!({
        "memory_probe":memory,
        "fixture":"eventos observados sintéticos; nenhum provedor consultado",
        "decline_and_web_off_empty":true,"failure_and_unverified_distinct":true,
        "public_pages_opened":2,"sources_cited":1,"results_snippets_not_sources":true,
        "private_sentinels_redacted":true,"exact_verified_source_resolved_without_launch":USED,
        "closing_keeps_rows":true,"off_and_new_conversation_invalidate_ids":true,
        "layout_at_760":{"composer_closed":composer_before,"composer_open":composer_after,
            "chat_lane_closed":lane_before,"chat_lane_open":lane_after,"pane_width":pane,"compact":true},
        "native_open":false,"native_focus":false,
    }))
}

#[derive(Clone, Copy, Default)]
struct ProcessMem {
    working_set: u64,
    private_bytes: u64,
}

fn process_mem() -> Result<ProcessMem> {
    // Windows PROCESS_MEMORY_COUNTERS_EX, mirrored here to keep release Cargo features unchanged.
    #[repr(C)]
    #[derive(Default)]
    struct CountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_ws: usize,
        ws: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        commit: usize,
        peak_commit: usize,
        private_usage: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(
            process: windows_sys::Win32::Foundation::HANDLE,
            counters: *mut CountersEx,
            cb: u32,
        ) -> i32;
    }
    let cb = std::mem::size_of::<CountersEx>() as u32;
    let mut counters = CountersEx {
        cb,
        ..Default::default()
    };
    // SAFETY: pseudo-handle is the current process; a writable C-layout buffer covers cb bytes.
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
            &mut counters,
            cb,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(ProcessMem {
        working_set: counters.ws as u64,
        private_bytes: counters.private_usage as u64,
    })
}

fn memory_probe(a: &App, state: &mut State) -> Result<Value> {
    use std::{thread, time::Duration};

    if a.window().is_visible() {
        return Err("A amostragem de RAM só roda com a janela oculta.".into());
    }
    let change = |state: &mut State, open: bool, count: usize| -> Result<ProcessMem> {
        if open && a.get_research_panel_open() {
            state.action(a, "research-panel-close")?;
        }
        state.action(
            a,
            if open {
                "research-panel-toggle"
            } else {
                "research-panel-close"
            },
        )?;
        // The real action rebuilds the visible Slint model or drops it when closed.
        require(
            a.get_research_panel_open() == open
                && a.get_research_steps().row_count() == if open { count } else { 0 },
            "A ação de memória não reconstruiu ou esvaziou o modelo do painel.",
        )?;
        // Evaluate bindings/layout; do not ask Windows to show or render anything.
        let _size = (a.get_qa_research_pane_width(), center_box(a, 1)?);
        thread::sleep(Duration::from_millis(15));
        process_mem()
    };
    let mem_value =
        |m: ProcessMem| json!({"working_set_bytes":m.working_set,"private_bytes":m.private_bytes});
    fn med(mut values: [i64; 7]) -> i64 {
        values.sort_unstable();
        values[3]
    }

    let mut by_rows = Vec::new();
    for count in [0usize, 16, 48] {
        let query = authorized_fixture(a, state)?;
        let turn = &state.session.web;
        // Each simulated event goes through the production logger. There are no network calls.
        for i in 0..count {
            match i % 3 {
                0 => turn.panel_sent(Some(&query), "Bing"),
                1 => turn.panel_failed(),
                _ => {
                    let host = if i % 2 == 0 {
                        "example.org"
                    } else {
                        "example.net"
                    };
                    let url = format!("https://{host}/qa/memory/page-{i}");
                    turn.panel_fixture_open(&source(&url, "Página pública sintética de memória"));
                }
            }
        }
        require(
            turn.panel_rows().len() == count,
            "A trilha de RAM não tem o volume sintético esperado.",
        )?;
        let first_closed = change(state, false, count)?;
        let first_open = change(state, true, count)?;
        let _ = change(state, false, count)?;
        let _ = change(state, true, count)?;
        let mut closed = [ProcessMem::default(); 7];
        let mut open = [ProcessMem::default(); 7];
        for i in 0..7 {
            if i % 2 == 0 {
                closed[i] = change(state, false, count)?;
                open[i] = change(state, true, count)?;
            } else {
                open[i] = change(state, true, count)?;
                closed[i] = change(state, false, count)?;
            }
        }
        let dws =
            std::array::from_fn(|i| open[i].working_set as i64 - closed[i].working_set as i64);
        let dpr =
            std::array::from_fn(|i| open[i].private_bytes as i64 - closed[i].private_bytes as i64);
        by_rows.push(json!({
            "rows":count,
            "first_open_for_this_list":{"closed":mem_value(first_closed),"open":mem_value(first_open),
                "open_minus_closed":{"working_set_bytes":first_open.working_set as i64 - first_closed.working_set as i64,
                    "private_bytes":first_open.private_bytes as i64 - first_closed.private_bytes as i64}},
            "closed_samples":closed.map(mem_value),"open_samples":open.map(mem_value),
            "closed_median":{"working_set_bytes":med(closed.map(|m| m.working_set as i64)),
                "private_bytes":med(closed.map(|m| m.private_bytes as i64))},
            "open_median":{"working_set_bytes":med(open.map(|m| m.working_set as i64)),
                "private_bytes":med(open.map(|m| m.private_bytes as i64))},
            "paired_open_minus_closed_median":{"working_set_bytes":med(dws),"private_bytes":med(dpr)},
            "pairs":7,
        }));
        state.action(a, "research-panel-close")?;
    }
    state.action(a, "internet-off")?;
    state.change(a, None)?;
    Ok(json!({
        "status":"measured", "pid":std::process::id(),"counts":by_rows,
        "method":"Mesmo processo e mesma trilha de eventos; ações reais fecham (modelo Slint de zero linhas) ou abrem (reconstroem o modelo do logger), primeira abertura por lista e sete pares alternados após aquecimento.",
        "limits":"Não é comparação com S19 nem custo de processo frio. Janela oculta, layout avaliado sem renderização nativa; cache e alocador podem dominar diferenças pequenas. Sem Qwen; sem VRAM.",
    }))
}
