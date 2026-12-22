//! Only reducer events and Slint software: no engine, sockets, or desktop.
use super::{
    App, Event, InternetLevel, LiveEngine, Result, State, chat, engine, history, research,
};
use slint::{ComponentHandle, Model};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
};

pub(crate) fn state(root: PathBuf) -> State {
    let folder = root.clone();
    let profile = engine::EngineProfile::default();
    let (tx, _) = mpsc::channel();
    let (cmd, _) = mpsc::channel();
    let mut session = chat::Session::default();
    session.engine = profile.clone();
    session.set_internet(InternetLevel::Off);
    let engine_ready = true;
    let engine_health = Arc::new(Mutex::new(Some(LiveEngine { epoch: 0, profile })));
    State {
        site: None,
        b4: Default::default(),
        root,
        memory_at_open: String::new(),
        folder,
        paths: vec![],
        meta: Default::default(),
        catalog: vec![],
        managing: None,
        filter: String::new(),
        file: None,
        revision: None,
        history: vec![],
        timestamps: vec![],
        sent_at: String::new(),
        missing: None,
        history_root_unbound: false,
        compact_pairs: 0,
        session,
        image: None,
        image_region: 0,
        image_in_flight: false,
        engine_ready,
        engine_health,
        engine_epoch: 0,
        engine_probe: 0,
        engine_folder_pick: None,
        worker: None,
        connection: Default::default(),
        generation: 0,
        tools: vec![],
        pending_tools: vec![],
        activities: Default::default(),
        sources: vec![],
        pending_sources: vec![],
        articles: vec![],
        pending_articles: vec![],
        telemetry: vec![],
        reasoning: vec![],
        checkpoints: vec![],
        chat_turns: vec![],
        pending_telemetry: None,
        pending_reasoning: String::new(),
        pending_checkpoint: None,
        pending_chat: false,
        replacing: false,
        editing_last: false,
        recent_paths: vec![],
        suggestions: vec![],
        prompt: String::new(),
        tx,
        cmd,
        review: None,
        xray: None,
        xray_ticket: 0,
        memory_budget: Default::default(),
        knowledge_panel: None,
        knowledge_job: None,
        knowledge_ticket: 0,
        current_task: None,
        task_running: false,
        task_started: None,
        solution_draft: None,
        pending_solution: None,
        skill_draft: None,
        pending_skill: None,
        cancel: Default::default(),
        exiting: false,
        quit_pending: false,
        testing: true,
        step: 0,
    }
}

fn prepare_turn(a: &App, s: &mut State, prompt: &str) {
    s.cancel = Default::default();
    s.pending_chat = true;
    s.prompt = prompt.into();
    a.set_draft("".into());
    a.set_busy(true);
    a.set_working(true);
    s.display(a, Some("."));
}

#[test]
#[ignore = "exclusive Slint software fixture; no network or engine"]
fn stop_discards_public_receipt_and_never_leaks_to_next_done() -> Result<()> {
    let expected = Path::new(&std::env::var_os("GUME_QA_CARDS_DIR").ok_or("GUME_QA_CARDS_DIR")?)
        .canonicalize()?;
    let root = std::env::current_dir()?.canonicalize()?;
    assert_eq!(root, expected);
    super::chat_preview_qa::install_platform()?;
    let a = App::new()?;
    a.set_online(false);
    a.set_internet_level(0);
    a.set_page(0);
    let mut s = state(root.clone());
    let canceled_prompt = "Pergunta sintética que deve retornar ao rascunho.";
    let url = "https://example.org/notas/horario";
    let evidence = history::WebSource {
        url: url.into(),
        title: "Título de fixture".into(),
        domain: "example.org".into(),
        authority: "geral".into(),
        from_cache: false,
        fetched_at: None,
    };
    let receipt = research::ArticleCitation {
        url: url.into(),
        title: "Biblioteca amplia horário no sábado".into(),
    };

    prepare_turn(&a, &mut s, canceled_prompt);
    s.on(&a, Event::WebSources(vec![evidence.clone()]))?;
    s.on(&a, Event::PublicArticles(vec![receipt.clone()]))?;
    assert_eq!(s.pending_sources.len(), 1);
    assert_eq!(s.pending_articles.len(), 1);
    assert_eq!(a.get_turns().row_data(1).unwrap().articles.row_count(), 0);
    s.on(&a, Event::Chunk("Parcial descartável.".into()))?;
    s.action(&a, "stop")?;
    s.on(&a, Event::PublicArticles(vec![receipt.clone()]))?;
    s.on(&a, Event::Done(Ok("Conclusão tardia.".into())))?;
    assert_eq!(a.get_draft().as_str(), canceled_prompt);
    assert_eq!(a.get_turns().row_count(), 0);
    assert!(s.pending_articles.is_empty() && s.pending_sources.is_empty());
    assert!(s.history.is_empty() && s.articles.is_empty() && s.worker.is_none());
    assert!(!a.get_busy() && !a.get_working());

    prepare_turn(&a, &mut s, "Outro turno com a mesma URL.");
    s.on(&a, Event::WebSources(vec![evidence.clone()]))?;
    s.on(&a, Event::Done(Ok("Conclusão normal, sem recibo.".into())))?;
    let first = a.get_turns().row_data(1).unwrap();
    assert_eq!(first.body.as_str(), "Conclusão normal, sem recibo.");
    assert_eq!(first.sources.row_count(), 1);
    assert_eq!(first.articles.row_count(), 0);
    assert_eq!(s.history.len(), 2);

    prepare_turn(&a, &mut s, "Turno positivo com recibo próprio.");
    s.on(&a, Event::WebSources(vec![evidence]))?;
    s.on(&a, Event::PublicArticles(vec![receipt]))?;
    assert_eq!(a.get_turns().row_data(3).unwrap().articles.row_count(), 0);
    s.on(&a, Event::Done(Ok("Conclusão normal com fonte.".into())))?;
    assert_eq!(a.get_turns().row_data(1).unwrap().articles.row_count(), 0);
    assert_eq!(a.get_turns().row_data(3).unwrap().articles.row_count(), 1);
    assert_eq!(s.history.len(), 4);
    assert!(s.file.is_none() && !root.join("historico").exists() && !a.window().is_visible());
    assert!(!s.session.online() && !s.session.auto_research());
    Ok(())
}

#[test]
#[ignore = "exclusive software UI, new disposable test-profile, no network or engine"]
fn b4_tools_callbacks_preserve_original_and_session_scope() -> Result<()> {
    use std::time::{Duration, Instant};
    let root = std::env::current_dir()?.canonicalize()?;
    if root.file_name().and_then(|v| v.to_str()) != Some("test-profile")
        || root.parent().and_then(|v| v.parent()) != Some(std::env::temp_dir().canonicalize()?.as_path())
        || std::fs::read_dir(&root)?.next().is_some() { return Err("requires a new empty test-profile below redirected TEMP".into()) }
    super::chat_preview_qa::install_platform()?;
    let a = App::new()?;
    a.set_page(0);
    let mut s = state(root.clone());
    let size = slint::LogicalSize::new(760.0, 560.0);
    a.window().set_size(size);
    a.window().dispatch_event(slint::platform::WindowEvent::Resized { size });
    let key = |code: slint::platform::Key| {
        let text: slint::SharedString = char::from(code).to_string().into();
        a.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
        a.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
    };
    let (tx, events) = mpsc::channel();
    super::connect_b4_tools(&a, &tx);
    let copy_tx = tx.clone();
    a.on_action(move |op| { let _ = copy_tx.send(Event::Action(op.to_string())); });
    let step = |s: &mut State| s.on(&a, events.try_recv()?);
    prepare_turn(&a, &mut s, "Mensagem sintética.");
    let base = Instant::now() - Duration::from_millis(50);
    s.b4.pending = Some(super::B4Turn::accepted(s.generation, base));
    s.on(&a, Event::Chunk("[\"x\"".into()))?;
    let original = "[\"x\",\"y\"]";
    let mut timeline = crate::response_metrics::ResponseTimeline::new(base + Duration::from_millis(1));
    timeline.first_content = Some(base + Duration::from_millis(17));
    s.on(&a, Event::ResponseEvidence(Box::new(crate::response_metrics::ResponseEvidence {
        end: crate::response_metrics::EngineEnd::Stop, raw_visible_bytes:Some(original.len()), timeline,
    })))?;
    s.on(&a, Event::Done(Ok(original.into())))?;
    a.invoke_b4_inspect(1);
    step(&mut s)?;
    assert_eq!(a.get_page(), 15);
    assert!(a.get_b4_headline().as_str().contains("Primeiro texto aplicado"));
    assert!(a.get_b4_details().as_str().contains("Pintura de pixels não medida"));
    assert!(a.get_b4_details().as_str().contains("Primeiro conteúdo disponível ao cliente: 17,0 ms"));
    assert!(a.get_b4_details().as_str().contains("RAM e VRAM deste turno: indisponíveis"));
    slint::platform::update_timers_and_animations();
    let frame = a.window().take_snapshot()?;
    assert_eq!((frame.width(), frame.height()), (760, 560));
    assert!(!a.get_b4_expanded());
    key(slint::platform::Key::Return);
    assert!(a.get_b4_expanded(), "Enter did not activate the focused details button.");
    key(slint::platform::Key::Escape);
    step(&mut s)?;
    assert_eq!(a.get_page(), 0);
    a.invoke_b4_verify(1);
    step(&mut s)?;
    assert_eq!(a.get_page(), 16);
    let before = a.get_b4_verify_result();
    s.on(&a, Event::B4VerifyRun(1, "".into(), a.get_b4_verify_serial().wrapping_sub(1)))?;
    assert_eq!(a.get_b4_verify_result(), before, "old verifier action escaped modal identity");
    a.invoke_b4_verify_run(2, "2".into());
    step(&mut s)?;
    assert!(a.get_b4_verify_result().as_str().contains("Atende"));
    a.invoke_b4_verify_run(2, "3".into());
    step(&mut s)?;
    assert!(a.get_b4_verify_result().as_str().contains("Não atende"));
    a.invoke_b4_verify_run(4, "".into());
    step(&mut s)?;
    assert!(a.get_b4_verify_result().as_str().contains("conclusão normal"));
    assert_eq!(s.history[1], original);
    assert_eq!(a.get_turns().row_data(1).unwrap().body.as_str(), original);
    a.invoke_action("b4-close".into());
    step(&mut s)?;
    a.invoke_b4_inspect(1); // queue from the old view
    s.change(&a, None)?;
    step(&mut s)?;
    assert_eq!(a.get_page(), 0); // stale activation did not move to another reply
    prepare_turn(&a, &mut s, "Nova mensagem sintética.");
    s.on(&a, Event::Done(Ok("\x60\x60\x60json\n[]\n\x60\x60\x60".into())))?;
    a.invoke_b4_verify(1);
    step(&mut s)?;
    a.invoke_b4_verify_run(1, "".into());
    step(&mut s)?;
    assert!(a.get_b4_verify_result().as_str().contains("Não atende"));
    a.invoke_action("b4-close".into());
    step(&mut s)?;

    assert_eq!(a.get_page(), 0);
    prepare_turn(&a, &mut s, "Teste pós-ferramentas.");
    s.on(&a, Event::Done(Ok("Resposta íntegra.".into())))?;
    assert_eq!(a.get_turns().row_data(3).unwrap().body.as_str(), "Resposta íntegra.");
    prepare_turn(&a, &mut s, "Não deve permanecer no histórico.");
    s.b4.pending = Some(super::B4Turn::accepted(s.generation, Instant::now()));
    s.on(&a, Event::Action("stop".into()))?;
    s.on(&a, Event::Done(Ok("resposta atrasada".into())))?;
    a.invoke_b4_verify(-1);
    step(&mut s)?;
    assert_eq!(a.get_page(), 16);
    a.invoke_b4_verify_run(4, "".into());
    step(&mut s)?;
    assert!(a.get_b4_verify_result().as_str().contains("Parar foi acionado"));
    assert_eq!(s.history.len(), 4);
    a.invoke_action("b4-close".into());
    step(&mut s)?;
    Ok(())
}

// Exercício de regressão B4. Só existe no binário do cargo test com QA.
#[test]
#[ignore = "100 ciclos Slint isolados, requer perfil de ensaio B4 vazio"]
fn b4_cem_ciclos_de_parar() -> Result<()> {
    use std::sync::atomic::Ordering;
    let root = std::env::current_dir()?.canonicalize()?;
    assert_eq!(root.file_name().and_then(|n| n.to_str()), Some("test-profile"));
    assert!(root.join("b4-latencia.sentinel").is_file());
    assert_eq!(std::fs::read(root.join("b4-latencia.sentinel"))?, b"B4-STOP-100");
    assert!(!root.join("historico").exists());
    super::chat_preview_qa::install_platform()?;
    for i in 0..100 {
        let stage = i % 5;
        let a = App::new()?;
        a.set_online(false); a.set_page(0);
        let mut s = state(root.clone());
        let mut monitor = super::context::Monitor::default();
        // Exercise the debounced preview's real key, but do not wait past the
        // debounce deadline or start an inference. It is invalidated by entering a turn.
        let mut preview_key=0_u64;
        if stage==1 {
            use std::hash::{DefaultHasher,Hash,Hasher};
            let peer=std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST,0))?;
            let endpoint=format!("http://127.0.0.1:{}/v1",peer.local_addr()?.port());
            s.session.engine=engine::EngineProfile::new(engine::EngineKind::Custom,Some(&endpoint),Some("qa-rascunho"),Some(4096))?;
            a.set_draft("prévia a invalidar".into());
            monitor.tick(&a,&s);
            assert!(a.get_count().as_str().contains("Contando contexto"));
            let mut h=DefaultHasher::new();
            (a.get_draft().as_str(),a.get_agent(),a.get_internet_level(),s.session.plan,s.history.len(),s.compact_pairs,s.generation,&s.file,&s.folder,a.get_profile().as_str(),a.get_effort().as_str(),(s.session.engine.endpoint(),s.session.engine.model(),s.session.engine.is_basalt())).hash(&mut h);
            preview_key=h.finish();assert_ne!(preview_key,0);
            monitor.update(&a,preview_key,"50 4096 128");
            assert!(a.get_context_used().as_str().starts_with("50 /")); // positive control: valid key
        }
        let first = format!("rascunho-{i}");
        prepare_turn(&a, &mut s, &first);
        if stage==1 {
            monitor.tick(&a,&s); // the busy turn invalidates the previous preview
            monitor.update(&a,preview_key,"699 4096 128");
            assert!(!a.get_context_used().as_str().starts_with("699 /"));
        }
        let (tx,rx) = mpsc::channel(); s.worker=Some(rx);
        let rel = s.cancel.clone();
        if stage == 2 { s.on(&a,Event::Chunk(format!("parcial-{i}")))?; }
        if stage == 3 {
            monitor.tick(&a,&s);
            monitor.update(&a,41,"contagem velha 41");
            assert!(!a.get_count().as_str().contains("velha"));
        }
        if stage == 4 { tx.send(Event::Done(Ok("final já enfileirado".into())))?; }
        // The transport connection phase is represented here by an ongoing turn without
        // content. The external receipt, not this reducer, is the TCP-boundary witness.
        s.action(&a,"stop")?;
        assert!(rel.load(Ordering::Acquire) && a.get_working());
        s.action(&a,"new")?; // old worker is not allowed to hand over to a new view yet
        assert!(s.worker.is_some() && a.get_working());
        if stage != 4 { tx.send(Event::Done(Ok("final atrasado".into())))?; }
        s.on(&a,Event::Chunk("descartar".into()))?;
        s.on(&a,Event::Info("diagnóstico velho".into()))?;
        let done = s.worker.as_ref().unwrap().try_recv()?;
        s.on(&a,done)?;
        assert_eq!(a.get_draft().as_str(),first);
        assert!(!a.get_busy() && !a.get_working() && s.history.is_empty());
        assert_eq!(a.get_turns().row_count(),0);
        assert!(s.worker.is_none());
        assert!(tx.send(Event::Chunk("canal antigo".into())).is_err());
        let next = format!("outro-{i}");
        let response = format!("resposta-{i}");
        prepare_turn(&a,&mut s,&next);
        s.on(&a,Event::Chunk("prefixo".into()))?;
        s.on(&a,Event::Done(Ok(response.clone())))?;
        assert_eq!(s.history,[next,response.clone()]);
        assert_eq!(a.get_turns().row_data(1).unwrap().body.as_str(),response);
        s.change(&a,None)?;
        assert!(s.history.is_empty() && s.file.is_none() && a.get_draft().is_empty());
        assert_eq!(a.get_turns().row_count(),0);
        if i%4 == 0 {
            prepare_turn(&a,&mut s,"fechar-sem-gravar");s.action(&a,"exit")?;
            assert!(s.exiting && s.cancel.load(Ordering::Acquire));
            s.on(&a,Event::Done(Ok("velho ao fechar".into())))?;
            assert!(s.quit_pending && s.history.is_empty());
        } else {
            s.action(&a,"exit")?;assert!(s.exiting && s.quit_pending);
        }
        assert!(!a.window().is_visible());
        slint::platform::update_timers_and_animations();
    }
    // Opening a new conversation may create the empty history directory for its catalog.
    let history_dir=root.join("historico");
    assert!(!history_dir.exists() || std::fs::read_dir(&history_dir)?.next().is_none());
    println!("B4: 100 ciclos; cinco posições, 20 cada; 100 reenvios, 100 trocas, 100 fechamentos, 25 durante turno; sem Gpu, rede ou janela visível.");
    Ok(())
}
