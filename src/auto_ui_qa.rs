//! Hidden action-level smoke. No OS input, no network provider, no production model.
use crate::{App, InternetLevel, Result, Review, State, engine};
use serde_json::{Value, json};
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
        Ok(())
    })();
    fs::write(
        captures.join("auto-research.json"),
        serde_json::to_vec_pretty(&json!({
            "schema":1, "ok":result.is_ok(),
            "error":result.as_ref().err().map(ToString::to_string),
            "scope":"Ações reais do App em janela não mostrada; somente revisão, recusa, veto e envio offline. Nenhuma busca aprovada ou provedor real.",
            "cases":rows,
        }))?,
    )?;
    result
}
