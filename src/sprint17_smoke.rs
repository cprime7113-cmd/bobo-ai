#[path = "sprint18_smoke.rs"]
mod sprint18;
#[path = "sprint18_sidebar_smoke.rs"]
mod sidebar;
use super::*;
use activity::{Kind, Status, Trail, Update};
use slint::platform::{PointerEventButton, WindowEvent};
use std::{cell::RefCell, rc::Rc, sync::mpsc::Receiver};

const ITEM: &str = "Seleção, QA/marcador.exe";
const USER_TEXT: &str = "Mensagem literal do usuário: `Seleção, QA/marcador.exe`.";
const MODES: [&str; 4] = ["default", "small", "wide", "full"];

pub(super) fn dispatch_click(a: &App, x: f32, y: f32) -> Result<()> {
    if x <= 0. || y <= 0. || y >= a.get_qa_s17_window_height() {
        return Err(format!("Ponto de clique QA fora da área: {x},{y}.").into());
    }
    let position = slint::LogicalPosition::new(x, y);
    a.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    a.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
    Ok(())
}

fn enter(a: &App) {
    // The rendered link's FocusScope must receive and handle the native event.
    let text: SharedString = char::from(slint::platform::Key::Return).to_string().into();
    a.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    a.window().dispatch_event(WindowEvent::KeyReleased { text });
}

fn token(runs: &ModelRc<TextRun>, contains: &str) -> Result<i32> {
    runs.iter()
        .find(|run| run.link_id > 0 && run.text.contains(contains))
        .map(|run| run.link_id)
        .ok_or_else(|| format!("Link real não projetado para {contains}.").into())
}

fn message(a: &App) -> Result<Turn> {
    let turns = a.get_turns();
    turns
        .row_data(turns.row_count().saturating_sub(1))
        .filter(|turn| !turn.mine)
        .ok_or_else(|| "Resposta QA ausente no modelo real.".into())
}

fn text_token(a: &App, contains: &str) -> Result<i32> {
    let response = message(a)?;
    for block in response.blocks.iter().filter(|block| !block.code) {
        if let Ok(id) = token(&block.runs, contains) {
            return Ok(id);
        }
    }
    Err(format!("Não há link clicável na resposta QA: {contains}.").into())
}

fn expect_open(events: &Receiver<Event>, expected: i32) -> Result<Event> {
    match events.try_recv()? {
        event @ Event::OpenLocal(id) if id == expected => Ok(event),
        _ => Err("O clique não usou o token opaco vinculado ao item real.".into()),
    }
}

fn history_fixture(
    state: &mut State,
    a: &App,
    project: Option<&Path>,
    body: &str,
) -> Result<(PathBuf, Vec<u8>)> {
    fs::create_dir_all(state.root.join("historico"))?;
    let path = state
        .root
        .join("historico")
        .join(format!("qa-{}.json", stamp()));
    let saved = project.map_or_else(
        || serde_json::json!([USER_TEXT, body]),
        |project| serde_json::json!({ "messages":[USER_TEXT,body], "workspace_dir":project }),
    );
    let raw = serde_json::to_vec(&saved)?;
    history::save(&state.root, &path, None, &raw)?;
    state.change(a, Some(path.clone()))?;
    Ok((path, raw))
}

fn actual_pointer(a: &App) -> Result<()> {
    // The first prose begins with a backtick followed by the path. This lands
    // inside the first word of the decorated span, not in its punctuation.
    dispatch_click(a, a.get_qa_s17_text_x() + 15., a.get_qa_s17_text_y() + 8.)
}

fn require(condition: bool, message: &str) -> Result<()> {
    if !condition {
        return Err(message.to_owned().into());
    }
    Ok(())
}

fn explorer(a: &App, mut state: State, events: Receiver<Event>) -> Result<()> {
    let project = state.root.join("project");
    let (printed, component, directory) = if std::env::args().any(|x| x == "--s18-explorer-bare") {
        ("index.html", "index.html", false)
    } else if std::env::args().any(|x| x == "--s18-explorer-folder") {
        ("assets/", "assets", true)
    } else {
        (ITEM, "marcador.exe", false)
    };
    let item = project.join(printed);
    require(
        if directory {
            item.is_dir()
        } else {
            windows::regular(&item).is_ok()
        },
        "Fixture Explorer ausente ou irregular.",
    )?;
    history_fixture(
        &mut state,
        a,
        Some(&project),
        &format!("`{printed}`\nDestino inerte de QA."),
    )?;
    let expected = text_token(a, component)?;
    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let result = Rc::new(RefCell::new(None::<String>));
    let failed = result.clone();
    let mut tick = 0;
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(260),
        move || {
            let Some(a) = weak.upgrade() else {
                return;
            };
            let stage = tick;
            tick += 1;
            let step = (|| -> Result<()> {
                match stage {
                    0 => a.invoke_qa_s17_probe(),
                    1 => {
                        actual_pointer(&a)?;
                        let event = expect_open(&events, expected)?;
                        state.on(&a, event)?;
                    }
                    _ => match events.try_recv() {
                        Ok(event @ Event::LocalRevealDone(id, ok)) if id == expected => {
                            state.on(&a, event)?;
                            require(ok, "O revelador de produção recusou o clique da fixture.")?;
                            fs::write(
                                "s17-explorer-dispatched.ok",
                                "Clique nativo + evento + revelador de produção.",
                            )?;
                            slint::quit_event_loop()?;
                        }
                        Ok(_) | Err(mpsc::TryRecvError::Empty) if stage < 80 => {}
                        _ => {
                            return Err(
                                "Nenhum resultado confirmado do Explorer nesta fixture.".into()
                            );
                        }
                    },
                }
                Ok(())
            })();
            if let Err(error) = step {
                *failed.borrow_mut() = Some(error.to_string());
                let _ = slint::quit_event_loop();
            }
        },
    );
    a.run()?;
    if let Some(error) = result.borrow_mut().take() {
        return Err(error.into());
    }
    require(
        Path::new("s17-explorer-dispatched.ok").is_file(),
        "Teste Explorer não concluiu.",
    )
}

pub(super) fn run(a: &App, mut state: State, explorer_mode: bool) -> Result<()> {
    if std::env::args().any(|arg| arg == "--sprint18-window") {
        return sprint18::window(a);
    }
    if std::env::args().any(|arg| arg == "--sprint18") {
        return sprint18::run(a, state);
    }
    if std::env::args().any(|arg| arg == "--sprint18-sidebar") {
        return sidebar::run(a);
    }
    let (tx, events) = mpsc::channel();
    state.tx = tx.clone();
    app_activity::connect(a, &tx);
    a.on_copy(move |i| {
        let _ = tx.send(Event::Copy(i));
    });
    if explorer_mode {
        return explorer(a, state, events);
    }

    const STAGES: usize = 23;
    let project = state.root.join("project");
    let short_path = project.join(ITEM);
    fs::create_dir_all(short_path.parent().ok_or("Fixture sem parte pai.")?)?;
    const SENTINEL: &[u8] = b"Arquivo inerte para selecao do caminho, nao executavel.";
    fs::write(&short_path, SENTINEL)?;
    let long_name = format!(
        "Área-{}/Código-{}/relatório-{}.html",
        "a".repeat(38),
        "m".repeat(38),
        "z".repeat(40)
    );
    let long_path = project.join(&long_name);
    fs::create_dir_all(long_path.parent().ok_or("Fixture longa sem parte pai.")?)?;
    fs::write(&long_path, b"fixture visual")?;
    let body = format!(
        "`{ITEM}`, arquivo da conversa.\n\n`{long_name}`.\n\nMarcadores literais: [exemplo](https://example.org) e <tag>.\n\n```text\n{ITEM}\n```"
    );
    let cfg = engine::config(&state.root);
    require(!cfg.exists(), "QA não pode usar configuração do motor.")?;
    let (with_root, original) = history_fixture(&mut state, a, Some(&project), &body)?;
    require(
        state.folder.join(ITEM).is_file(),
        "A raiz anterior precisa conter o alvo de QA.",
    )?;
    let (without_root, _) = history_fixture(&mut state, a, None, &format!("`{ITEM}`"))?;
    require(
        text_token(a, "marcador.exe").is_err(),
        "Conversa antiga sem raiz ganhou caminho relativo.",
    )?;
    state.change(a, Some(with_root.clone()))?;
    require(
        text_token(a, "marcador.exe").is_ok(),
        "Conversa antiga com raiz não ganhou link existente.",
    )?;
    let plain_user = a
        .get_turns()
        .row_data(0)
        .ok_or("Turno do usuário ausente.")?;
    require(
        plain_user.mine
            && plain_user
                .blocks
                .iter()
                .all(|block| block.runs.iter().all(|run| run.link_id == 0)),
        "A prosa do usuário foi erroneamente linkificada.",
    )?;
    require(
        message(a)?
            .blocks
            .iter()
            .filter(|block| block.code)
            .all(|b| b.runs.row_count() == 0),
        "CodeCard não deve conter link local.",
    )?;

    let weak = a.as_weak();
    let timer = slint::Timer::default();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    let mut report = serde_json::json!({"modes":{},"checks":{}});
    let mut tick = 0;
    let mut trail = Trail::default();
    let mut action_id = 0;
    let mut active_row_id = SharedString::default();
    let mut active_token = 0;
    let mut scroll_retries = 0;
    let mut response_token = 0;
    let mut first_wait = SharedString::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(360), move || {
        let Some(a) = weak.upgrade() else { return; };
        let step = tick;
        tick += 1;
        let check = (|| -> Result<()> {
            let nth = step / STAGES;
            let stage = step % STAGES;
            let Some(&mode) = MODES.get(nth) else { return Ok(()); };
            let capture = |phase: &str| snapshot_size(&a, &format!("s17-{mode}-{phase}.png"));
            match stage {
                0 => {
                    if mode=="small" {a.window().set_size(slint::LogicalSize::new(760.,575.));}
                    if mode=="wide" {a.window().set_size(slint::LogicalSize::new(1280.,800.));}
                    if mode=="full" {a.window().set_fullscreen(true);}
                    a.set_working(false);
                    a.set_busy(false);
                    a.set_note("".into());
                    a.set_agent(true);
                    a.set_online(true);
                    a.set_engine_name("Modelo local · fixture sem inferência".into());
                    state.change(&a, Some(with_root.clone()))?;
                    a.set_working(true);
                    a.set_busy(true);
                    // Same reset as start_turn, including its render throttle.
                    state.begin_activity(true, Trail::default());
                    trail = Trail::default();
                    action_id = trail.start(Kind::Read, ITEM.into(), Some(ITEM.into()));
                    state.on(&a, Event::Activity(Update::Waiting{started_ms:task::wall_ms().saturating_sub(2_000),loading:false}))?;
                    state.on(&a, Event::Activity(Update::Trail(trail.clone())))?;
                    state.tick_activity(&a);
                }
                1 => {
                    state.tick_activity(&a);
                    let rows=a.get_live_activity();
                    let row=rows.row_data(0).ok_or("Ação em andamento não publicada após iniciar o ciclo e aguardar o batch.")?;
                    require(rows.row_count()==1 && row.status=="running","A ação em andamento deve aparecer uma única vez.")?;
                    active_row_id=row.id;
                    active_token=token(&row.runs,"marcador.exe")?;
                    first_wait=a.get_live_activity_wait();
                    require(first_wait.contains("Modelo local analisando"),"Cronômetro não entrou em análise.")?;
                    a.invoke_qa_s17_focus(active_token);
                }
                2 => {
                    require(a.get_qa_s17_focused_id()==active_token,"Link da trilha não recebeu foco.")?;
                    enter(&a);
                    let _ = expect_open(&events,active_token)?; // não abre Explorer na matriz visual
                    trail.finish(action_id, Status::Completed,None);
                    state.on(&a, Event::Activity(Update::Trail(trail.clone())))?;
                    state.tick_activity(&a);
                }
                3 => {
                    let rows=a.get_live_activity();
                    let updated=rows.row_data(0).ok_or("Ação concluída não publicada.")?;
                    require(rows.row_count()==1 && updated.status=="completed" && updated.id==active_row_id,"A mesma ação deve atualizar status sem duplicar.")?;
                }
                4 => {
                    state.tick_activity(&a);
                    require(a.get_live_activity_wait()!=first_wait && a.get_live_activity_wait().contains("Modelo local analisando"),"Cronômetro não avançou.")?;
                    let (width,height)=capture("active")?;
                    let native=a.window().is_fullscreen();
                    require(mode!="full" || native,"A janela não entrou em tela cheia nativa.")?;
                    report["modes"][mode]=serde_json::json!({"width":width,"height":height,"native_fullscreen":native});
                    for j in 1..=17 {
                        let id=trail.start(Kind::Search,format!("Referência local {j}"),None);
                        trail.finish(id,Status::Completed,None);
                    }
                    trail.close();
                    state.activity_stopped();
                    a.set_working(false);
                    a.set_busy(false);
                    state.activities.history=vec![trail.clone()];
                    state.display(&a,None);
                    // The new Details disclosure wraps the same independently collapsed trail.
                    a.invoke_qa_set_details_fixture_open(true);
                    state.tick_activity(&a);
                }
                5 => {a.invoke_qa_s17_probe();}
                6 => {
                    require(!a.get_qa_s17_trail_open() && message(&a)?.activity_summary.contains("Análise concluída"),"Trilha concluída não recolheu.")?;
                    capture("collapsed")?;
                    dispatch_click(&a,a.get_qa_s17_heading_x(),a.get_qa_s17_heading_y())?;
                }
                7 => {a.invoke_down();a.invoke_qa_s17_probe();}
                8 => {
                    require(a.get_qa_s17_trail_open() && a.get_qa_s17_row_count()==18,"O cabeçalho real não expandiu a trilha.")?;
                    require(a.get_qa_s17_trail_height()>0. && a.get_qa_s17_composer_bottom()<=a.get_qa_s17_window_height(),"O painel encobriu o compositor.")?;
                    capture("expanded")?;
                    a.invoke_qa_s17_scroll();
                }
                9 => {a.invoke_qa_s17_probe();}
                10 => {
                    require(a.get_qa_s17_trail_y()<0. && a.get_qa_s17_trail_overflow_x()<=1.,"A rolagem da trilha não é só vertical.")?;
                    state.activities.history.clear();
                    state.display(&a,None);
                    a.set_working(true);
                    a.set_busy(true);
                    state.begin_activity(true,Trail::default());
                    let mut err=Trail::default();
                    let id=err.start(Kind::Edit,ITEM.into(),Some(ITEM.into()));
                    err.finish(id,Status::Error,Some("Não foi possível ler a fixture.".into()));
                    state.on(&a,Event::Activity(Update::Waiting{started_ms:task::wall_ms(),loading:false}))?;
                    state.on(&a,Event::Activity(Update::Trail(err)))?;
                    state.tick_activity(&a);
                }
                11 => {
                    require(a.get_live_activity().row_data(0).is_some_and(|row| row.status=="error"),"Estado de erro ausente no modelo live.")?;
                    capture("error")?;
                    state.activity_stopped();
                    a.set_working(false);
                    a.set_busy(false);
                    state.change(&a,Some(with_root.clone()))?;
                    a.set_note("".into());
                }
                12 => {
                    // The history in stage 11 replaced the repeater. Wait for the
                    // new row before measuring Copy (previous turn can be offscreen).
                    scroll_retries=0;
                    a.invoke_qa_s17_probe();
                }
                13 => {
                    if a.get_qa_s17_copy_y()<=a.get_qa_s17_feed_top()+13. {
                        a.invoke_qa_s17_position_copy();
                    }
                }
                14 => { a.invoke_qa_s17_probe(); }
                15 => {
                    let top=a.get_qa_s17_feed_top();
                    if a.get_qa_s17_copy_y()<=top+13. && scroll_retries<3 {
                        // Use a genuine wheel event within this fixture's viewport
                        // if the layout changed again after the initial correction.
                        scroll_retries+=1;
                        let pos=slint::LogicalPosition::new(a.get_qa_s17_text_x()+15.,top+38.);
                        a.window().dispatch_event(WindowEvent::PointerScrolled{
                            position:pos,delta_x:0.,delta_y:140.,
                        });
                        tick=step-1;
                    } else {
                        require(a.get_qa_s17_copy_y()>top+13. && a.get_qa_s17_text_y()+8.>top,"Link/Copiar não estão no viewport real após rolar.")?;
                    }
                }
                16 => {
                    require(a.get_qa_s17_text_width()>0. && a.get_qa_s17_text_height()>=56. && a.get_qa_s17_text_natural()>a.get_qa_s17_text_width(),"Texto misto ou quebra visual ausente.")?;
                    require(a.get_qa_s17_feed_overflow_x()<=1. && a.get_qa_s17_composer_bottom()<=a.get_qa_s17_window_height(),"A resposta larga quebrou a geometria.")?;
                    capture("long-link")?;
                    if mode=="small" {
                        capture("copy-and-first-link")?;
                        eprintln!("QA click: feed top {}, offset {}, copy {}, text {}",a.get_qa_s17_feed_top(),a.get_qa_s17_feed_offset(),a.get_qa_s17_copy_y(),a.get_qa_s17_text_y());
                    }
                    response_token=text_token(&a,"marcador.exe")?;
                    actual_pointer(&a)?;
                    let _ = expect_open(&events,response_token)?; // mesma ação, destino ainda existe
                    require(a.get_qa_s17_copy_y() > a.get_qa_s17_feed_top()+13.,"Centro de Copiar ficou recortado pelo topo da conversa mesmo após rolar.")?;
                    dispatch_click(&a,a.get_qa_s17_copy_x(),a.get_qa_s17_copy_y())?;
                    match events.try_recv()? {
                        Event::Copy(index) if index==1 && message(&a)?.body.as_str()==body => {}
                        _ => return Err("Copiar não apontou para o texto original byte a byte.".into()),
                    }
                    a.invoke_qa_s17_focus(response_token);
                }
                17 => {
                    require(a.get_qa_s17_focused_id()==response_token,"Link de resposta não recebeu foco de teclado.")?;
                    fs::remove_file(&short_path)?;
                    enter(&a);
                    let click=expect_open(&events,response_token)?;
                    state.on(&a,click)?;
                }
                18..=21 => {
                    if let Ok(event)=events.try_recv() {
                        require(matches!(event,Event::LocalRevealDone(id,false) if id==response_token),"O caminho removido não falhou fechado.")?;
                        state.on(&a,event)?;
                    }
                }
                22 => {
                    require(a.get_note().contains("revelar o local"),"Caminho removido não apresentou aviso.")?;
                    fs::write(&short_path,SENTINEL)?;
                    require(fs::read(&with_root)?==original && without_root.is_file() && !cfg.exists(),"QA alterou história legada ou configuração.")?;
                    for check in ["live_clock","states_single_row","collapsed_expand","internal_scroll",
                            "keyboard_focus","missing_click","copy_original","composer_visible","long_path_wrap",
                            "no_horizontal_scroll","activity_link","legacy_history","profile_preserved"] {
                        report["modes"][mode]["checks"][check]=true.into();
                    }
                    if mode=="full" {
                        fs::write("s17-manifest.json",serde_json::to_vec_pretty(&report)?)?;
                        fs::write("s17-smoke.ok","QA 17: 4 dimensões, trilha, caminho, cópia e foco.")?;
                        slint::quit_event_loop()?;
                    }
                }
                _=>unreachable!(),
            }
            Ok(())
        })();
        if let Err(error) = check {
            *failed.borrow_mut() = Some(format!("S17 etapa {step}: {error}"));
            let _ = slint::quit_event_loop();
        }
    });
    a.run()?;
    if let Some(error) = failure.borrow_mut().take() {
        return Err(error.into());
    }
    require(
        Path::new("s17-smoke.ok").is_file(),
        "Gate visual Sprint 17 não concluiu.",
    )
}
