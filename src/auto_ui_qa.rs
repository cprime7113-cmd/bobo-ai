//! Hidden action-level smoke. No OS input, no network provider, no production model.
use crate::{App, InternetLevel, Result, Review, State, engine};
use serde_json::{Value, json};
use slint::{ComponentHandle, platform::{Key, WindowEvent}};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    thread,
    time::{Duration, Instant},
};

const VERSION: &str = "Qual é a versão estável atual do Rust para ProjetoZINCO42?";
const STORE: &str = "Crie uma loja virtual de louça para a Serra Clara.";
const DESIGN: &str = "Crie uma apresentação de slides para um evento.";
const CONCEPT: &str = "Em design, explique a diferença entre contraste e hierarquia visual.";
const REPLY: &str = "Resposta exclusivamente sintética do teste de ações.";
const UNCERTAIN_PROMPT: &str = "Esta API do React aceita componentes?";
const UNCERTAIN_REPLY: &str = "Não tenho certeza se essa API do React aceita componentes.";

fn check(ok: bool, note: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(note.to_owned().into())
    }
}

fn set_fixture(state: &mut State, listener: &TcpListener) -> Result<()> {
    let port = listener.local_addr()?.port();
    state.session.engine = engine::EngineProfile::new(
        engine::EngineKind::Custom,
        Some(&format!("http://127.0.0.1:{port}/v1")),
        Some("qa-auto-research"),
        Some(4096),
    )?;
    Ok(())
}

fn no_model_request(listener: &TcpListener) -> Result<()> {
    match listener.accept() {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => Err("Uma ação sem autorização começou uma solicitação ao modelo.".into()),
    }
}

fn idle_without_grant(a: &App, state: &State) -> bool {
    !a.get_working()
        && !a.get_busy()
        && !a.get_task_research_active()
        && state.worker.is_none()
        && !state.session.web.is_autonomous()
}

fn setup(a: &App, state: &mut State, agent: bool) -> Result<()> {
    check(!a.get_busy(), "Caso anterior ainda está ocupado.")?;
    state.change(a, None)?;
    state.action(a, if agent { "agent-mode" } else { "chat-mode" })?;
    check(
        a.get_agent() == agent,
        "Não alternou Chat/Agente pela ação.",
    )?;
    a.set_online(true);
    Ok(())
}

fn send(a: &App, state: &mut State, prompt: &str) -> Result<()> {
    a.set_draft(prompt.into());
    state.action(a, "send")
}

fn propose(
    a: &App,
    state: &mut State,
    listener: &TcpListener,
    prompt: &str,
    agent: bool,
    action: &str,
) -> Result<Value> {
    setup(a, state, agent)?;
    state.action(a, "internet-auto")?;
    check(
        a.get_internet_level() == 3
            && state.session.auto_research()
            && state.session.internet_level() == InternetLevel::Off,
        "Auto deveria aguardar autorização com rede efetivamente desligada.",
    )?;
    send(a, state, prompt)?;
    check(
        a.get_page() == 2 && a.get_research_review() && idle_without_grant(a, state),
        "O envio não propôs revisão pública ou iniciou trabalho sem consentimento.",
    )?;
    let Some(Review::Research(scope)) = state.review.as_ref() else {
        return Err("Superfície de revisão sem proposta Rust correspondente.".into());
    };
    let queries = scope
        .plan
        .public_queries()
        .ok_or("A proposta não foi limitada a consultas públicas.")?;
    let preview = a.get_review().to_string();
    check(
        scope.agent == agent
            && scope.level == InternetLevel::Fast
            && (2..=3).contains(&queries.len())
            && !preview.contains("ZINCO42")
            && !preview.contains(prompt)
            && queries
                .iter()
                .all(|q| preview.contains(q) && !q.contains("ZINCO42")),
        "Prévia omitiu termos autorizáveis ou incluiu o pedido do usuário.",
    )?;
    no_model_request(listener)?;
    state.action(a, action)?;
    check(
        a.get_page() == 0
            && !a.get_research_review()
            && state.review.is_none()
            && idle_without_grant(a, state),
        "Recusa/veto não encerrou completamente a proposta.",
    )?;
    if action == "internet-off" {
        check(
            a.get_internet_level() == 0
                && !state.session.auto_research()
                && state.session.internet_level() == InternetLevel::Off,
            "Web Desligada não revogou Auto.",
        )?;
        state.action(a, "accept")?;
        check(
            idle_without_grant(a, state),
            "Aceite tardio reabriu proposta vetada.",
        )?;
    }
    no_model_request(listener)?;
    Ok(json!({
        "agent": agent, "public_queries_visible":queries, "action":action,
        "consent_granted":false, "model_requests":0, "web_active":false,
    }))
}

fn reply_once(listener: TcpListener, prompt: &'static str, reply: &'static str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut socket = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(e) => return Err(e.into()),
        }
    };
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut input = BufReader::new(&mut socket);
    let mut line = String::new();
    input.read_line(&mut line)?;
    check(
        line.trim() == "POST /v1/chat/completions HTTP/1.1",
        "O mock local recebeu rota inesperada.",
    )?;
    let mut size = 0usize;
    for _ in 0..20 {
        line.clear();
        if input.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            size = v.trim().parse()?;
        }
    }
    check(
        size > 0 && size < 64 * 1024,
        "Corpo inválido no mock de modelo.",
    )?;
    let mut data = vec![0; size];
    input.read_exact(&mut data)?;
    drop(input);
    let request: Value = serde_json::from_slice(&data)?;
    check(
        request["stream"] == true
            && request.get("tools").is_none()
            && request["messages"]
                .as_array()
                .and_then(|xs| xs.last())
                .is_some_and(|last| last["content"] == prompt),
        "O turno sem pesquisa mudou o prompt ou expôs ferramentas.",
    )?;
    let frame = json!({"choices":[{"delta":{"content":reply},"finish_reason":"stop"}]});
    let body = format!("data: {frame}\n\ndata: [DONE]\n\n");
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

fn without_web(
    a: &App,
    state: &mut State,
    listener: &TcpListener,
    prompt: &'static str,
    mode: &'static str,
    uncertain: bool,
) -> Result<Value> {
    setup(a, state, false)?;
    state.action(a, mode)?;
    check(
        state.session.internet_level() == InternetLevel::Off,
        "Rede real estava habilitada.",
    )?;
    let reply = if uncertain { UNCERTAIN_REPLY } else { REPLY };
    let peer = listener.try_clone()?;
    let mock = thread::spawn(move || reply_once(peer, prompt, reply));
    send(a, state, prompt)?;
    check(
        !a.get_research_review() && !state.session.web.is_autonomous(),
        "Uma pergunta sem pesquisa abriu proposta ou recebeu autorização.",
    )?;
    let deadline = Instant::now() + Duration::from_secs(9);
    while a.get_working() && Instant::now() < deadline {
        let event = state
            .worker
            .as_ref()
            .ok_or("Turno offline sem worker.")?
            .recv_timeout(Duration::from_secs(3))?;
        state.on(a, event)?;
    }
    mock.join()
        .map_err(|_| "Mock offline terminou com panic.")??;
    check(
        !a.get_working() && state.history.last().is_some_and(|x| x == reply),
        "Resposta sintética não concluiu o turno.",
    )?;
    if uncertain {
        check(
            a.get_page() == 2
                && a.get_research_review()
                && idle_without_grant(a, state)
                && state.session.internet_level() == InternetLevel::Off
                && state.history.len() == 2,
            "A dúvida local não propôs pesquisa opcional, ou iniciou nova atividade sozinha.",
        )?;
        let Some(Review::Research(scope)) = state.review.as_ref() else {
            return Err("Proposta de dúvida sem revisão Rust correspondente.".into());
        };
        let queries = scope
            .plan
            .public_queries()
            .ok_or("A revisão de dúvida usa termos não públicos.")?;
        check(
            scope.replacing
                && !scope.agent
                && scope.prompt == prompt
                && !queries.is_empty()
                && queries.iter().all(|q| a.get_review().contains(q.as_str())),
            "A proposta de dúvida não revisa o turno original com consultas visíveis.",
        )?;
        no_model_request(listener)?;
        let history = state.history.clone();
        state.action(a, "reject")?;
        check(
            a.get_page() == 0
                && !a.get_research_review()
                && state.review.is_none()
                && state.history == history
                && idle_without_grant(a, state),
            "Recusar a pesquisa não preservou o turno e a resposta locais.",
        )?;
    } else {
        check(
            a.get_page() == 0 && !a.get_research_review(),
            "Uma resposta local sem sinal de dúvida abriu pesquisa.",
        )?;
    }
    no_model_request(listener)?;
    Ok(json!({
        "mode":mode, "model_requests":1, "local_mock_only":true, "tools_advertised":[],
        "optional_review_after_model_doubt":uncertain, "research_approved":false,
        "history_preserved_after_refusal":uncertain, "web_active":false,
    }))
}

fn settings_key(a: &App, key: Key, reverse: bool) {
    let text: slint::SharedString = char::from(key).to_string().into();
    let shift = || char::from(Key::Shift).to_string().into();
    let w = a.window();
    if reverse {
        w.dispatch_event(WindowEvent::KeyPressed { text: shift() });
    }
    w.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    w.dispatch_event(WindowEvent::KeyReleased { text });
    if reverse {
        w.dispatch_event(WindowEvent::KeyReleased { text: shift() });
    }
}

fn settings_focus(a: &App, state: &mut State) -> Result<Value> {
    setup(a, state, false)?;
    let old_missing = a.get_missing();
    a.set_missing(false);
    a.window().set_size(slint::LogicalSize::new(760., 560.));
    let (tx, rx) = std::sync::mpsc::channel();
    a.on_action(move |op| { let _ = tx.send(op); });
    crate::sprint17_smoke::dispatch_click(a, a.invoke_qa_settings_gear_x(), a.invoke_qa_settings_gear_y())?;
    let action = rx.try_recv()?;
    check(action == "settings-hub", "A engrenagem não abriu Configurações.")?;
    state.action(a, &action)?;
    slint::platform::update_timers_and_animations();
    check(a.get_qa_settings_focus() == 0, "Ao abrir, o foco deve estar em Voltar.")?;
    for (reverse, expected) in [(false, &[1, 2, 3, 4, 0][..]), (true, &[4, 3, 2, 1, 0][..])] {
        for &index in expected {
            settings_key(a, Key::Tab, reverse);
            check(a.get_qa_settings_focus() == index, "O ciclo de foco escapou do modal ou pulou controle ativo.")?;
        }
    }
    a.set_busy(true);
    for reverse in [false,true] {
        settings_key(a, Key::Tab, reverse);
        check(a.get_qa_settings_focus() == 2, "A atividade continua acessível durante o turno.")?;
        settings_key(a, Key::Tab, reverse);
        check(a.get_qa_settings_focus() == 0, "Tab deve ignorar os três controles desativados.")?;
    }
    a.set_busy(false);
    a.set_missing(old_missing);
    settings_key(a, Key::Escape, false);
    let action = rx.try_recv()?;
    check(action == "settings-close", "Escape não pediu fechamento de Configurações.")?;
    state.action(a, &action)?;
    slint::platform::update_timers_and_animations();
    check(a.get_page()==0 && a.get_qa_settings_gear_focused() && !state.session.catalog_research(),
          "Escape não restaurou foco à engrenagem ou ativou a pesquisa.")?;
    settings_key(a, Key::Return, false); // Reopen from the restored gear.
    let action = rx.try_recv()?;
    check(action == "settings-hub", "A engrenagem não reabriu pelo teclado.")?;
    state.action(a, &action)?;
    slint::platform::update_timers_and_animations();
    a.set_research_panel_open(false);
    settings_key(a, Key::Tab, false);
    settings_key(a, Key::Tab, false);
    settings_key(a, Key::Return, false);
    for expected in ["settings-close","research-panel-toggle"] {
        let action=rx.try_recv()?;
        check(action==expected, "Atividade não abriu só a trilha de pesquisa.")?;
        state.action(a,&action)?;
    }
    check(a.get_page()==0 && a.get_research_panel_open() && !state.session.online()
        && !a.get_working(),"Abrir atividade iniciou trabalho ou não mostrou a trilha.")?;
    state.action(a,"research-panel-close")?;
    Ok(json!({"entry":"gear", "initial":"back", "tab":[1,2,3,4,0], "shift_tab":[4,3,2,1,0],
              "disabled_skipped":true,"escape_restored_gear":true,"activity_without_network":true}))
}

pub(crate) fn run(a: &App, mut state: State) -> Result<()> {
    // Existing CLI root guard is repeated here to protect accidental direct callers.
    let captures = state.root.join("captures").canonicalize()?;
    check(
        state
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("Bobo-Polish-QA-"))
            && std::env::current_dir()?.canonicalize()? == captures
            && fs::metadata(state.root.join("polish-fixture.empty"))?.len() == 0
            && !engine::config(&state.root).exists(),
        "Smoke Auto requer fixture descartável, sem configuração do motor.",
    )?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    set_fixture(&mut state, &listener)?;
    let mut rows = Vec::new();
    let result: Result<()> = (|| {
        for (case, prompt, agent, action) in [
            ("chat-current-version-refused", VERSION, false, "reject"),
            ("agent-store-design-refused", STORE, true, "reject"),
            ("agent-editorial-slides-refused", DESIGN, true, "reject"),
            (
                "chat-web-off-revokes-review",
                VERSION,
                false,
                "internet-off",
            ),
        ] {
            rows.push(json!({"case":case,"status":"started"}));
            rows.last_mut().unwrap()["result"] =
                propose(a, &mut state, &listener, prompt, agent, action)?;
        }
        for (case, prompt, mode, uncertain) in [
            (
                "chat-current-version-web-off",
                VERSION,
                "internet-off",
                false,
            ),
            (
                "chat-design-definition-no-search",
                CONCEPT,
                "internet-auto",
                false,
            ),
            (
                "chat-optional-review-after-model-doubt",
                UNCERTAIN_PROMPT,
                "internet-auto",
                true,
            ),
        ] {
            rows.push(json!({"case":case,"status":"started"}));
            rows.last_mut().unwrap()["result"] =
                without_web(a, &mut state, &listener, prompt, mode, uncertain)?;
        }
        rows.push(json!({"case":"research-panel-current-turn","result":crate::research_panel_qa::run(a,&mut state)?}));
        rows.push(json!({"case":"settings-keyboard-modal","result":settings_focus(a,&mut state)?}));
        // Real Settings -> Send -> Settings action path. Production network is
        // disabled before DNS in this disposable QA app, including worker races.
        for agent in [false,true] {
            setup(a,&mut state,agent)?;
            check(state.testing,"QA descartável obrigatória")?;
            state.action(a,"settings-public-toggle")?;
            check(!state.session.catalog_research(),"Ativou fora das configurações")?;
            state.action(a,"settings-hub")?;
            check(a.get_page()==31,"Painel de configurações não abriu")?;
            state.action(a,"settings-public-toggle")?;
            check(a.get_internet_level()==4 && state.session.catalog_research() && !state.session.online() && !state.session.enabled(),"Ativação não foi exclusiva de pesquisa")?;
            if !agent {
                for (width,height) in [(760.,575.),(540.,440.)] {
                    a.window().set_size(slint::LogicalSize::new(width,height));
                    crate::snapshot(a,&format!("settings-public-{}x{}.png",width as u32,height as u32))?;
                }
            }
            state.action(a,"reject")?; // Same action dispatched by Escape.
            send(a,&mut state,VERSION)?;
            check(a.get_page()==0 && !a.get_research_review() && a.get_working() && a.get_task_research_active()
                && state.worker.is_some() && !state.session.web.research_snapshot()["plan"].is_null(),
                "Envio do catálogo não iniciou sem modal")?;
            state.action(a,"settings-hub")?;
            state.action(a,"settings-public-toggle")?;
            check(!state.session.catalog_research() && !state.session.online() && !state.session.web.public_network_active() && a.get_internet_level()==0,"Desligar não revogou o turno")?;
            state.action(a,"settings-close")?;
            state.action(a,"stop")?;
            let deadline=Instant::now()+Duration::from_secs(12);
            while a.get_working() && Instant::now()<deadline {
                let event=state.worker.as_ref().ok_or("Worker ausente")?.recv_timeout(Duration::from_secs(6))?;
                state.on(a,event)?;
            }
            check(!a.get_working(),"O turno não encerrou após Parar")?;
            rows.push(json!({"case":"public-settings-catalog-send-revoke","agent":agent,"no_scope_modal":true,
                "outbound_transport":"denied before DNS (QA)","revoked_during_turn":true}));
        }
        Ok(())
    })();
    fs::write(
        captures.join("auto-research.json"),
        serde_json::to_vec_pretty(&json!({
            "schema":1, "ok":result.is_ok(),
            "error":result.as_ref().err().map(ToString::to_string),
            "scope":"Ações do App e teclado em fixture: revisão, veto, envio local, foco em Configurações e consulta de catálogo sem acesso a provedor público.",
            "cases":rows,
        }))?,
    )?;
    result
}
